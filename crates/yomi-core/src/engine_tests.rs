use smallvec::SmallVec;
use yomi_id::{EntityKey, EntityKind};
use yomi_prim::{Counter, FairScheduler, Lane};

use crate::{
    BatchScratch, CachedRow, CappedInterner, CommandBytes, CoreEngine, CoreError, DbOp,
    DomainReducer, Effect, Event, LifecycleEvent, NetOutcomeBytes, PendingWork, ReadSpec, StepCtx,
    WorkingSet,
};

fn key(id: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(1),
        local_raw: id,
    }
}

struct Probe {
    commands: u32,
    inbound: u32,
    timers: u32,
    batches: u32,
    life: u32,
    fail: bool,
}

impl Probe {
    fn new() -> Self {
        Self {
            commands: 0,
            inbound: 0,
            timers: 0,
            batches: 0,
            life: 0,
            fail: false,
        }
    }
}

impl DomainReducer for Probe {
    fn on_command(&mut self, ctx: &mut StepCtx<'_>, cmd: &[u8]) -> Result<(), CoreError> {
        self.commands = self.commands.saturating_add(1);
        if self.fail {
            return Err(CoreError::Reducer);
        }
        if let Some(row) = ctx.working_set().get(key(1)) {
            let _ = row.payload();
        }
        let _ = ctx.scratch().try_alloc_slice_copy(cmd);
        if cmd.first() == Some(&1) {
            ctx.emit(Effect::CancelTimer { timer_id: 1 })?;
        }
        if cmd.first() == Some(&2) {
            ctx.schedule_work(Lane::P0Interactive, PendingWork::Idle)?;
        }
        if cmd.first() == Some(&3) {
            ctx.emit(Effect::DbWriteBatch {
                tx_id: 7,
                ops: vec![DbOp::Put {
                    key: key(1),
                    parent: crate::ParentWrite::Keep,
                    rank: crate::RankWrite::Keep,
                    bytes: cmd.to_vec(),
                }],
            })?;
        }
        Ok(())
    }

    fn on_inbound_batch(
        &mut self,
        ctx: &mut StepCtx<'_>,
        decoded_events: &[u8],
    ) -> Result<(), CoreError> {
        self.inbound = self.inbound.saturating_add(1);
        ctx.emit(Effect::DbRead {
            read_id: decoded_events.len() as u64,
            spec: ReadSpec::Key(key(1)),
        })?;
        Ok(())
    }

    fn on_timer(
        &mut self,
        ctx: &mut StepCtx<'_>,
        timer_id: u32,
        now_ms: u64,
    ) -> Result<(), CoreError> {
        self.timers = self.timers.saturating_add(1);
        ctx.emit(Effect::ScheduleTimer {
            timer_id,
            delay_ms: now_ms,
        })?;
        Ok(())
    }

    fn on_db_batch(
        &mut self,
        ctx: &mut StepCtx<'_>,
        tx_id: u64,
        dirty_keys: &[EntityKey],
    ) -> Result<(), CoreError> {
        self.batches = self.batches.saturating_add(1);
        ctx.emit(Effect::EmitQueryDeltas {
            frame_bytes: u32::try_from(dirty_keys.len())
                .unwrap_or(u32::MAX)
                .to_le_bytes()
                .to_vec(),
        })?;
        let _ = tx_id;
        Ok(())
    }

    fn on_lifecycle(
        &mut self,
        ctx: &mut StepCtx<'_>,
        event: LifecycleEvent,
    ) -> Result<(), CoreError> {
        self.life = self.life.saturating_add(1);
        let _ = (ctx, event);
        Ok(())
    }
}

fn engine() -> CoreEngine<Probe> {
    CoreEngine::new(Probe::new())
}

#[test]
fn lifecycle_transitions_stick() {
    let mut engine = engine();
    let mut effects = Vec::new();
    engine
        .step(Event::Lifecycle(LifecycleEvent::Online), 1, &mut effects)
        .unwrap();
    engine
        .step(Event::Lifecycle(LifecycleEvent::Visible), 2, &mut effects)
        .unwrap();
    engine
        .step(
            Event::Lifecycle(LifecycleEvent::LeaderAcquired),
            3,
            &mut effects,
        )
        .unwrap();
    engine
        .step(
            Event::Lifecycle(LifecycleEvent::Suspending { deadline_ms: 40 }),
            4,
            &mut effects,
        )
        .unwrap();
    let state = engine.lifecycle();
    assert!(state.online());
    assert!(state.visible());
    assert!(state.leader());
    assert!(state.suspending());
    assert_eq!(state.deadline_ms(), 40);

    engine
        .step(Event::Lifecycle(LifecycleEvent::Offline), 5, &mut effects)
        .unwrap();
    engine
        .step(Event::Lifecycle(LifecycleEvent::Hidden), 6, &mut effects)
        .unwrap();
    engine
        .step(
            Event::Lifecycle(LifecycleEvent::LeaderLost),
            7,
            &mut effects,
        )
        .unwrap();
    engine
        .step(Event::Lifecycle(LifecycleEvent::Resumed), 8, &mut effects)
        .unwrap();
    let state = engine.lifecycle();
    assert!(!state.online());
    assert!(!state.visible());
    assert!(!state.leader());
    assert!(!state.suspending());
    assert_eq!(state.deadline_ms(), 0);
    assert_eq!(engine.reducer().life, 8);
}

#[test]
fn every_event_variant_dispatches() {
    let mut engine = engine();
    engine
        .working_set_mut()
        .upsert(key(1), CachedRow::from_slice(&[9]));
    let mut effects = Vec::new();
    engine
        .step(
            Event::UserCommand {
                cmd_id: 1,
                payload: CommandBytes::new(vec![1]),
            },
            10,
            &mut effects,
        )
        .unwrap();
    engine
        .step(
            Event::DbBatchApplied {
                tx_id: 3,
                dirty_keys: SmallVec::from_slice(&[key(1)]),
            },
            11,
            &mut effects,
        )
        .unwrap();
    engine
        .step(
            Event::NetResult {
                req_id: 4,
                outcome: NetOutcomeBytes::new(vec![8, 8]),
            },
            12,
            &mut effects,
        )
        .unwrap();
    engine
        .step(
            Event::TimerFired {
                timer_id: 5,
                now_ms: 12,
            },
            12,
            &mut effects,
        )
        .unwrap();
    engine
        .step(Event::Lifecycle(LifecycleEvent::Online), 13, &mut effects)
        .unwrap();
    assert_eq!(engine.reducer().commands, 1);
    assert_eq!(engine.reducer().batches, 1);
    assert_eq!(engine.reducer().inbound, 1);
    assert_eq!(engine.reducer().timers, 1);
    assert_eq!(engine.reducer().life, 1);
    assert_eq!(effects[0], Effect::CancelTimer { timer_id: 1 });
    assert!(matches!(effects[1], Effect::EmitQueryDeltas { .. }));
    assert!(matches!(effects[2], Effect::DbRead { read_id: 2, .. }));
    assert_eq!(
        effects[3],
        Effect::ScheduleTimer {
            timer_id: 5,
            delay_ms: 12
        }
    );
}

#[test]
fn scratch_resets_after_every_step() {
    let mut engine = engine();
    let mut effects = Vec::new();
    let before = engine.scratch().count(Counter::ScratchResets);
    engine
        .step(
            Event::UserCommand {
                cmd_id: 1,
                payload: CommandBytes::new(vec![9, 9, 9]),
            },
            1,
            &mut effects,
        )
        .unwrap();
    assert_eq!(engine.scratch().count(Counter::ScratchResets), before + 1);
    engine.reducer_mut().fail = true;
    let err = engine.step(
        Event::UserCommand {
            cmd_id: 2,
            payload: CommandBytes::new(vec![1]),
        },
        2,
        &mut effects,
    );
    assert_eq!(err, Err(CoreError::Reducer));
    assert_eq!(engine.scratch().count(Counter::ScratchResets), before + 2);
    engine.scratch().try_alloc_slice_copy(&[1u8; 8]).unwrap();
}

#[test]
fn drain_runs_strict_lane_order() {
    let mut engine = CoreEngine::with_parts(
        OrderProbe { seen: Vec::new() },
        WorkingSet::with_byte_budget(4_096),
        BatchScratch::with_cap(4_096),
        CappedInterner::with_cap(16),
        FairScheduler::new([4, 4, 4, 4], [1, 1, 1, 1]),
    );
    let mut effects = Vec::new();
    engine
        .step(
            Event::UserCommand {
                cmd_id: 0,
                payload: CommandBytes::new(vec![0]),
            },
            1,
            &mut effects,
        )
        .unwrap();
    let drained = engine.drain_scheduled(8, 2, &mut effects);
    assert_eq!(drained, 4);
    assert_eq!(engine.reducer().seen, vec![0, 1, 2, 3]);
    assert_eq!(engine.drain_scheduled(8, 3, &mut effects), 0);
}

struct OrderProbe {
    seen: Vec<u8>,
}

impl DomainReducer for OrderProbe {
    fn on_command(&mut self, ctx: &mut StepCtx<'_>, cmd: &[u8]) -> Result<(), CoreError> {
        if cmd == [0] {
            ctx.schedule_work(Lane::P3Maintenance, PendingWork::Timer { timer_id: 3 })?;
            ctx.schedule_work(Lane::P2Background, PendingWork::Timer { timer_id: 2 })?;
            ctx.schedule_work(Lane::P1ActiveView, PendingWork::Timer { timer_id: 1 })?;
            ctx.schedule_work(Lane::P0Interactive, PendingWork::Timer { timer_id: 0 })?;
        }
        Ok(())
    }

    fn on_inbound_batch(
        &mut self,
        _ctx: &mut StepCtx<'_>,
        _decoded_events: &[u8],
    ) -> Result<(), CoreError> {
        Ok(())
    }

    fn on_timer(
        &mut self,
        _ctx: &mut StepCtx<'_>,
        timer_id: u32,
        _now_ms: u64,
    ) -> Result<(), CoreError> {
        self.seen.push(timer_id as u8);
        Ok(())
    }
}

#[test]
fn scheduler_backpressure_and_low_prio_drop() {
    struct Fill;
    impl DomainReducer for Fill {
        fn on_command(&mut self, ctx: &mut StepCtx<'_>, cmd: &[u8]) -> Result<(), CoreError> {
            match cmd.first().copied() {
                Some(0) => ctx.schedule_work(Lane::P0Interactive, PendingWork::Idle),
                Some(2) => ctx.schedule_work(Lane::P2Background, PendingWork::Idle),
                _ => Ok(()),
            }
        }

        fn on_inbound_batch(
            &mut self,
            _ctx: &mut StepCtx<'_>,
            _decoded_events: &[u8],
        ) -> Result<(), CoreError> {
            Ok(())
        }
    }

    let mut engine = CoreEngine::with_parts(
        Fill,
        WorkingSet::with_byte_budget(1_024),
        BatchScratch::with_cap(1_024),
        CappedInterner::with_cap(4),
        FairScheduler::new([1, 1, 1, 1], [1, 1, 1, 1]),
    );
    let mut effects = Vec::new();
    engine
        .step(
            Event::UserCommand {
                cmd_id: 1,
                payload: CommandBytes::new(vec![0]),
            },
            1,
            &mut effects,
        )
        .unwrap();
    let full = engine.step(
        Event::UserCommand {
            cmd_id: 2,
            payload: CommandBytes::new(vec![0]),
        },
        2,
        &mut effects,
    );
    assert_eq!(full, Err(CoreError::ScheduleFull));
    engine
        .step(
            Event::UserCommand {
                cmd_id: 3,
                payload: CommandBytes::new(vec![2]),
            },
            3,
            &mut effects,
        )
        .unwrap();
    engine
        .step(
            Event::UserCommand {
                cmd_id: 4,
                payload: CommandBytes::new(vec![2]),
            },
            4,
            &mut effects,
        )
        .unwrap();
    assert_eq!(engine.low_prio_dropped(), 1);
    assert_eq!(engine.schedule_len(Lane::P2Background), 1);
}

#[test]
fn state_hash_ignores_working_set_insertion_order() {
    let mut left = engine();
    let mut right = engine();
    left.working_set_mut()
        .upsert(key(1), CachedRow::from_slice(&[1]));
    left.working_set_mut()
        .upsert(key(2), CachedRow::from_slice(&[2]));
    right
        .working_set_mut()
        .upsert(key(2), CachedRow::from_slice(&[2]));
    right
        .working_set_mut()
        .upsert(key(1), CachedRow::from_slice(&[1]));
    assert_eq!(left.state_hash(), right.state_hash());
    right
        .working_set_mut()
        .upsert(key(1), CachedRow::from_slice(&[9]));
    assert_ne!(left.state_hash(), right.state_hash());
}

#[test]
fn identical_steps_keep_the_same_hash() {
    let mut a = engine();
    let mut b = engine();
    let mut ea = Vec::new();
    let mut eb = Vec::new();
    let event = Event::UserCommand {
        cmd_id: 1,
        payload: CommandBytes::new(vec![1]),
    };
    a.step(event.clone(), 5, &mut ea).unwrap();
    b.step(event, 5, &mut eb).unwrap();
    assert_eq!(ea, eb);
    assert_eq!(a.state_hash(), b.state_hash());
}
