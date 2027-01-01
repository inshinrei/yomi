use smallvec::SmallVec;
use yomi_core::{
    BlobEffect, CachedRow, ClockPort, CommandBytes, CoreEngine, CoreError, DbOp, DomainReducer,
    Effect, Event, LifecycleEvent, NetEffect, NetOutcomeBytes, PendingWork, ReadSpec, RngPort,
    StateHasher, StepCtx,
};
use yomi_id::{EntityKey, EntityKind};
use yomi_prim::Lane;

use crate::rng::step;

pub struct ReplayClock {
    now_ms: u64,
}

impl ReplayClock {
    pub const fn new(now_ms: u64) -> Self {
        Self { now_ms }
    }

    pub fn advance(&mut self, by: u64) {
        self.now_ms = self.now_ms.saturating_add(by);
    }
}

impl ClockPort for ReplayClock {
    fn now_ms(&self) -> u64 {
        self.now_ms
    }
}

pub struct ReplayRng {
    state: u64,
}

impl ReplayRng {
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }
}

impl RngPort for ReplayRng {
    fn next_u64(&mut self) -> u64 {
        step(&mut self.state)
    }
}

struct ReplayReducer {
    rng: ReplayRng,
    draws: u64,
    lanes: u8,
}

impl DomainReducer for ReplayReducer {
    fn on_command(&mut self, ctx: &mut StepCtx<'_>, cmd: &[u8]) -> Result<(), CoreError> {
        apply_bytes(self, ctx, cmd)
    }

    fn on_inbound_batch(
        &mut self,
        ctx: &mut StepCtx<'_>,
        decoded_events: &[u8],
    ) -> Result<(), CoreError> {
        apply_bytes(self, ctx, decoded_events)
    }

    fn on_timer(
        &mut self,
        ctx: &mut StepCtx<'_>,
        timer_id: u32,
        now_ms: u64,
    ) -> Result<(), CoreError> {
        ctx.emit(Effect::ScheduleTimer {
            timer_id,
            delay_ms: now_ms,
        })
    }

    fn on_db_batch(
        &mut self,
        ctx: &mut StepCtx<'_>,
        tx_id: u64,
        dirty_keys: &[EntityKey],
    ) -> Result<(), CoreError> {
        if let Some(key) = dirty_keys.first().copied()
            && let Some(row) = ctx.working_set().get(key)
        {
            let _ = row.payload();
        }
        ctx.emit(Effect::DbRead {
            read_id: tx_id,
            spec: ReadSpec::Key(dirty_keys.first().copied().unwrap_or(EntityKey {
                kind: EntityKind(1),
                local_raw: 1,
            })),
        })?;
        ctx.emit(Effect::EmitQueryDeltas {
            frame_bytes: u32::try_from(dirty_keys.len())
                .unwrap_or(u32::MAX)
                .to_le_bytes()
                .to_vec(),
        })?;
        ctx.emit(Effect::Blob(BlobEffect::Stat {
            id: [tx_id as u8; 16],
        }))
    }

    fn on_lifecycle(
        &mut self,
        ctx: &mut StepCtx<'_>,
        event: LifecycleEvent,
    ) -> Result<(), CoreError> {
        let tag = match event {
            LifecycleEvent::Online => 1,
            LifecycleEvent::Offline => 2,
            LifecycleEvent::Visible => 3,
            LifecycleEvent::Hidden => 4,
            LifecycleEvent::LeaderAcquired => 5,
            LifecycleEvent::LeaderLost => 6,
            LifecycleEvent::Suspending { .. } => 7,
            LifecycleEvent::Resumed => 8,
        };
        ctx.emit(Effect::CancelTimer { timer_id: tag })
    }

    fn hash_state(&self, hasher: &mut StateHasher) {
        hasher.mix_u64(self.draws);
        hasher.mix_u64(u64::from(self.lanes));
    }

    fn on_work(&mut self, ctx: &mut StepCtx<'_>, work: PendingWork) -> Result<(), CoreError> {
        if matches!(
            work,
            PendingWork::Timer {
                timer_id: 0xffff_fffe
            }
        ) {
            return Err(CoreError::Reducer);
        }
        match work {
            PendingWork::Command { payload, .. } => self.on_command(ctx, payload.as_slice()),
            PendingWork::Inbound(bytes) => self.on_inbound_batch(ctx, &bytes),
            PendingWork::Timer { timer_id } => self.on_timer(ctx, timer_id, ctx.now_ms()),
            PendingWork::Idle => Ok(()),
        }
    }
}

fn enqueue(
    reducer: &mut ReplayReducer,
    ctx: &mut StepCtx<'_>,
    lane: Lane,
    lane_bits: u8,
    work: PendingWork,
) -> Result<(), CoreError> {
    let before = ctx.schedule_len(lane);
    ctx.schedule_work(lane, work)?;
    if ctx.schedule_len(lane) > before {
        reducer.lanes |= 1 << lane_bits;
    }
    Ok(())
}

fn apply_bytes(
    reducer: &mut ReplayReducer,
    ctx: &mut StepCtx<'_>,
    bytes: &[u8],
) -> Result<(), CoreError> {
    let op = bytes.first().copied().unwrap_or(0);
    let id = u64::from(bytes.get(1).copied().unwrap_or(1));
    let key = EntityKey {
        kind: EntityKind(1),
        local_raw: id,
    };
    match op % 8 {
        0 => {
            if ctx.working_set().get(key).is_none() {
                ctx.working_set().upsert(key, CachedRow::from_slice(bytes));
            }
            let _ = ctx.working_set().get(key);
            ctx.emit(Effect::CancelTimer {
                timer_id: op as u32,
            })?;
        }
        1 => {
            ctx.working_set().upsert(key, CachedRow::from_slice(bytes));
            ctx.emit(Effect::ScheduleTimer {
                timer_id: id as u32,
                delay_ms: ctx.now_ms(),
            })?;
        }
        2 => {
            let _ = ctx.interner().intern("cmd");
            ctx.emit(Effect::Net(NetEffect {
                req_id: id,
                body: bytes.to_vec(),
            }))?;
        }
        3 => {
            let lane_bits = bytes.get(1).copied().unwrap_or(0) % 4;
            let lane = match lane_bits {
                0 => Lane::P0Interactive,
                1 => Lane::P1ActiveView,
                2 => Lane::P2Background,
                _ => Lane::P3Maintenance,
            };
            enqueue(
                reducer,
                ctx,
                lane,
                lane_bits,
                PendingWork::Command {
                    cmd_id: id as u32,
                    payload: CommandBytes::new(bytes.to_vec()),
                },
            )?;
            if bytes.get(1).copied().unwrap_or(0) & 0x80 != 0 {
                ctx.schedule_work(lane, PendingWork::Inbound(vec![0; 200]))?;
            }
        }
        4 => {
            ctx.emit(Effect::DbWriteBatch {
                tx_id: id,
                ops: vec![DbOp::Put {
                    key,
                    parent: yomi_core::ParentWrite::Keep,
                    rank: yomi_core::RankWrite::Keep,
                    bytes: bytes.to_vec(),
                }],
            })?;
        }
        5 => {
            ctx.emit(Effect::DbRead {
                read_id: id,
                spec: ReadSpec::Kind {
                    kind: EntityKind(1),
                    limit: 8,
                },
            })?;
        }
        6 => {
            ctx.emit(Effect::EmitQueryDeltas {
                frame_bytes: bytes.to_vec(),
            })?;
            ctx.emit(Effect::Blob(BlobEffect::Evict { max_bytes: id }))?;
        }
        _ => {
            let _ = ctx.scratch().try_alloc_slice_copy(bytes);
            reducer.draws = reducer.draws.saturating_add(1);
            let draw = reducer.rng.next_u64();
            ctx.emit(Effect::CancelTimer {
                timer_id: draw as u32,
            })?;
            enqueue(
                reducer,
                ctx,
                Lane::P2Background,
                2,
                PendingWork::Inbound(vec![0; 64]),
            )?;
            enqueue(
                reducer,
                ctx,
                Lane::P3Maintenance,
                3,
                PendingWork::Inbound(vec![1; 64]),
            )?;
            if draw & 1 == 1 {
                enqueue(
                    reducer,
                    ctx,
                    Lane::P0Interactive,
                    0,
                    PendingWork::Timer {
                        timer_id: 0xffff_fffe,
                    },
                )?;
            }
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub struct ReplayLog {
    pub effects: Vec<Effect>,
    pub hash: u64,
    pub step_errors: Vec<CoreError>,
    pub drain_errors: Vec<CoreError>,
    pub dropped: u64,
    pub lanes: u8,
}

pub fn replay(seed: u64, events: &[Event]) -> ReplayLog {
    let mut engine = CoreEngine::new(ReplayReducer {
        rng: ReplayRng::new(seed),
        draws: 0,
        lanes: 0,
    });
    engine.set_limits(32, 128, 192);
    let mut clock = ReplayClock::new(0);
    let mut effects = Vec::new();
    let mut step_errors = Vec::new();
    let mut drain_errors = Vec::new();
    for event in events {
        clock.advance(1);
        match engine.step_clock(event.clone(), &clock, &mut effects) {
            Ok(()) => {}
            Err(error) => step_errors.push(error),
        }
        let drained = engine.drain_clock(1, &clock, &mut effects);
        if drained > 0
            && let Some(error) = engine.last_error()
        {
            drain_errors.push(error);
        }
    }
    ReplayLog {
        effects,
        hash: engine.state_hash(),
        step_errors,
        drain_errors,
        dropped: engine.low_prio_dropped(),
        lanes: engine.reducer().lanes,
    }
}

pub fn mixed_events(seed: u64, count: usize) -> Vec<Event> {
    let mut rng = ReplayRng::new(seed);
    let mut events = Vec::with_capacity(count);
    for index in 0..count {
        let draw = rng.next_u64();
        let kind = (draw % 5) as u8;
        let payload = vec![(draw & 0xff) as u8, ((draw >> 8) & 0xff) as u8, index as u8];
        let event = match kind {
            0 => Event::UserCommand {
                cmd_id: index as u32,
                payload: CommandBytes::new(payload),
            },
            1 => {
                let mut dirty = SmallVec::new();
                dirty.push(EntityKey {
                    kind: EntityKind(1),
                    local_raw: draw % 32,
                });
                Event::DbBatchApplied {
                    tx_id: draw,
                    dirty_keys: dirty,
                }
            }
            2 => Event::NetResult {
                req_id: draw,
                outcome: NetOutcomeBytes::new(payload),
            },
            3 => Event::TimerFired {
                timer_id: (draw % 64) as u32,
                now_ms: index as u64,
            },
            _ => Event::Lifecycle(life(draw)),
        };
        events.push(event);
    }
    events
}

fn life(draw: u64) -> LifecycleEvent {
    match draw % 8 {
        0 => LifecycleEvent::Online,
        1 => LifecycleEvent::Offline,
        2 => LifecycleEvent::Visible,
        3 => LifecycleEvent::Hidden,
        4 => LifecycleEvent::LeaderAcquired,
        5 => LifecycleEvent::LeaderLost,
        6 => LifecycleEvent::Suspending { deadline_ms: draw },
        _ => LifecycleEvent::Resumed,
    }
}
