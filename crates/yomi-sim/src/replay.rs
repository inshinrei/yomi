use smallvec::SmallVec;
use yomi_core::{
    CachedRow, ClockPort, CommandBytes, CoreEngine, DomainReducer, Effect, Event, LifecycleEvent,
    NetOutcomeBytes, PendingWork, RngPort, StepCtx,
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

struct ReplayReducer;

impl DomainReducer for ReplayReducer {
    fn on_command(
        &mut self,
        ctx: &mut StepCtx<'_>,
        cmd: &[u8],
    ) -> Result<(), yomi_core::CoreError> {
        apply_bytes(ctx, cmd)
    }

    fn on_inbound_batch(
        &mut self,
        ctx: &mut StepCtx<'_>,
        decoded_events: &[u8],
    ) -> Result<(), yomi_core::CoreError> {
        apply_bytes(ctx, decoded_events)
    }

    fn on_timer(
        &mut self,
        ctx: &mut StepCtx<'_>,
        timer_id: u32,
        now_ms: u64,
    ) -> Result<(), yomi_core::CoreError> {
        ctx.emit(Effect::ScheduleTimer {
            timer_id,
            delay_ms: now_ms,
        });
        Ok(())
    }

    fn on_db_batch(
        &mut self,
        ctx: &mut StepCtx<'_>,
        tx_id: u64,
        dirty_keys: &[EntityKey],
    ) -> Result<(), yomi_core::CoreError> {
        if let Some(key) = dirty_keys.first().copied()
            && let Some(row) = ctx.working_set().get(key)
        {
            let _ = row.payload();
        }
        ctx.emit(Effect::CancelTimer {
            timer_id: tx_id as u32,
        });
        Ok(())
    }

    fn on_lifecycle(
        &mut self,
        ctx: &mut StepCtx<'_>,
        event: LifecycleEvent,
    ) -> Result<(), yomi_core::CoreError> {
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
        ctx.emit(Effect::CancelTimer { timer_id: tag });
        Ok(())
    }
}

fn apply_bytes(ctx: &mut StepCtx<'_>, bytes: &[u8]) -> Result<(), yomi_core::CoreError> {
    let op = bytes.first().copied().unwrap_or(0);
    let id = u64::from(bytes.get(1).copied().unwrap_or(1));
    let key = EntityKey {
        kind: EntityKind(1),
        local_raw: id,
    };
    match op % 5 {
        0 => {
            if ctx.working_set().get(key).is_none() {
                ctx.working_set().upsert(key, CachedRow::from_slice(bytes));
            }
            let _ = ctx.working_set().get(key);
            ctx.emit(Effect::CancelTimer {
                timer_id: op as u32,
            });
        }
        1 => {
            ctx.working_set().upsert(key, CachedRow::from_slice(bytes));
            ctx.emit(Effect::ScheduleTimer {
                timer_id: id as u32,
                delay_ms: ctx.now_ms(),
            });
        }
        2 => {
            let _ = ctx.interner().intern("cmd");
            ctx.emit(Effect::Net(yomi_core::NetEffect {
                req_id: id,
                body: bytes.to_vec(),
            }));
        }
        3 => {
            ctx.schedule_work(
                match op % 4 {
                    0 => Lane::P0Interactive,
                    1 => Lane::P1ActiveView,
                    2 => Lane::P2Background,
                    _ => Lane::P3Maintenance,
                },
                PendingWork::Idle,
            )?;
        }
        _ => {
            let _ = ctx.scratch().try_alloc_slice_copy(bytes);
            ctx.emit(Effect::CancelTimer {
                timer_id: bytes.len() as u32,
            });
        }
    }
    Ok(())
}

pub struct ReplayLog {
    pub effects: Vec<Effect>,
    pub hash: u64,
}

pub fn replay(events: &[Event]) -> ReplayLog {
    let mut engine = CoreEngine::new(ReplayReducer);
    let clock = ReplayClock::new(0);
    let mut effects = Vec::new();
    let mut now = clock.now_ms();
    for event in events {
        now = now.saturating_add(1);
        let _ = engine.step(event.clone(), now, &mut effects);
        let _ = engine.drain_scheduled(4, now, &mut effects);
    }
    ReplayLog {
        effects,
        hash: engine.state_hash(),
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
