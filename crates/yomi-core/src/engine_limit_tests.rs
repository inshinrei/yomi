use yomi_prim::{Counter, FairScheduler, Lane};

use crate::{
    BatchScratch, CappedInterner, CommandBytes, CoreEngine, CoreError, DomainReducer, Effect,
    Event, PendingWork, StateHasher, StepCtx, WorkingSet,
};

struct Stateful {
    value: u64,
}

impl DomainReducer for Stateful {
    fn on_command(&mut self, _ctx: &mut StepCtx<'_>, cmd: &[u8]) -> Result<(), CoreError> {
        self.value = self
            .value
            .saturating_add(u64::from(cmd.first().copied().unwrap_or(0)));
        Ok(())
    }

    fn on_inbound_batch(
        &mut self,
        _ctx: &mut StepCtx<'_>,
        _decoded_events: &[u8],
    ) -> Result<(), CoreError> {
        Ok(())
    }

    fn hash_state(&self, hasher: &mut StateHasher) {
        hasher.mix_u64(self.value);
    }
}

#[test]
fn reducer_state_changes_the_hash() {
    let mut left = CoreEngine::new(Stateful { value: 1 });
    let mut right = CoreEngine::new(Stateful { value: 2 });
    assert_ne!(left.state_hash(), right.state_hash());
    let mut effects = Vec::new();
    left.step(
        Event::UserCommand {
            cmd_id: 1,
            payload: CommandBytes::new(vec![1]),
        },
        1,
        &mut effects,
    )
    .unwrap();
    right
        .step(
            Event::UserCommand {
                cmd_id: 1,
                payload: CommandBytes::new(vec![0]),
            },
            1,
            &mut effects,
        )
        .unwrap();
    assert_eq!(left.reducer().value, 2);
    assert_eq!(right.reducer().value, 2);
    left.reducer_mut().value = 9;
    assert_ne!(left.state_hash(), right.state_hash());
}

struct Flood;

impl DomainReducer for Flood {
    fn on_command(&mut self, ctx: &mut StepCtx<'_>, cmd: &[u8]) -> Result<(), CoreError> {
        let n = cmd.first().copied().unwrap_or(0);
        for timer_id in 0..n {
            ctx.emit(Effect::CancelTimer {
                timer_id: u32::from(timer_id),
            })?;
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
}

#[test]
fn emit_stops_at_the_per_step_cap() {
    let mut engine = CoreEngine::new(Flood);
    engine.set_limits(2, 64, 64);
    let mut effects = Vec::new();
    let err = engine.step(
        Event::UserCommand {
            cmd_id: 1,
            payload: CommandBytes::new(vec![3]),
        },
        1,
        &mut effects,
    );
    assert_eq!(err, Err(CoreError::EffectLimitExceeded));
    assert_eq!(effects.len(), 2);
    assert_eq!(engine.last_error(), Some(CoreError::EffectLimitExceeded));
}

struct QueueBytes;

impl DomainReducer for QueueBytes {
    fn on_command(&mut self, ctx: &mut StepCtx<'_>, cmd: &[u8]) -> Result<(), CoreError> {
        let lane = match cmd.first().copied().unwrap_or(0) {
            0 => Lane::P0Interactive,
            1 => Lane::P1ActiveView,
            2 => Lane::P2Background,
            _ => Lane::P3Maintenance,
        };
        let payload = cmd.get(1..).unwrap_or(&[]).to_vec();
        ctx.schedule_work(lane, PendingWork::Inbound(payload))
    }

    fn on_inbound_batch(
        &mut self,
        _ctx: &mut StepCtx<'_>,
        _decoded_events: &[u8],
    ) -> Result<(), CoreError> {
        Ok(())
    }
}

fn queue_engine() -> CoreEngine<QueueBytes> {
    let mut engine = CoreEngine::with_parts(
        QueueBytes,
        WorkingSet::with_byte_budget(1_024),
        BatchScratch::with_cap(1_024),
        CappedInterner::with_cap(4),
        FairScheduler::new([8, 8, 8, 8], [1, 1, 1, 1]),
    );
    engine.set_limits(16, 8, 10);
    engine
}

fn queue_cmd(lane: u8, payload: &[u8]) -> Event {
    let mut bytes = vec![lane];
    bytes.extend_from_slice(payload);
    Event::UserCommand {
        cmd_id: 1,
        payload: CommandBytes::new(bytes),
    }
}

#[test]
fn queued_byte_cap_backpressures_and_drops() {
    let mut engine = queue_engine();
    let mut effects = Vec::new();
    engine
        .step(queue_cmd(0, &[1, 2, 3, 4]), 1, &mut effects)
        .unwrap();
    assert_eq!(engine.queued_bytes(), 4);
    let full = engine.step(queue_cmd(0, &[5, 6, 7, 8, 9, 10, 11]), 2, &mut effects);
    assert_eq!(full, Err(CoreError::ScheduleFull));
    assert_eq!(engine.queued_bytes(), 4);
    engine
        .step(queue_cmd(2, &[1, 2, 3, 4, 5, 6, 7]), 3, &mut effects)
        .unwrap();
    assert_eq!(engine.queued_bytes(), 4);
    assert_eq!(engine.low_prio_dropped(), 1);
    let too_big = engine.step(queue_cmd(1, &[0; 9]), 4, &mut effects);
    assert_eq!(too_big, Err(CoreError::WorkTooLarge));
    assert_eq!(engine.drain_scheduled(1, 5, &mut effects), 1);
    assert_eq!(engine.queued_bytes(), 0);
}

struct ScratchFail;

impl DomainReducer for ScratchFail {
    fn on_command(&mut self, ctx: &mut StepCtx<'_>, cmd: &[u8]) -> Result<(), CoreError> {
        ctx.schedule_work(
            Lane::P0Interactive,
            PendingWork::Command {
                cmd_id: 1,
                payload: CommandBytes::new(cmd.to_vec()),
            },
        )
    }

    fn on_inbound_batch(
        &mut self,
        _ctx: &mut StepCtx<'_>,
        _decoded_events: &[u8],
    ) -> Result<(), CoreError> {
        Ok(())
    }

    fn on_work(&mut self, ctx: &mut StepCtx<'_>, work: PendingWork) -> Result<(), CoreError> {
        let _ = ctx.scratch().try_alloc_slice_copy(&[1u8; 16]);
        match work {
            PendingWork::Command { .. } => Err(CoreError::Reducer),
            _ => Err(CoreError::BadPayload),
        }
    }
}

#[test]
fn drain_error_resets_scratch() {
    let mut engine = CoreEngine::new(ScratchFail);
    let mut effects = Vec::new();
    engine
        .step(
            Event::UserCommand {
                cmd_id: 1,
                payload: CommandBytes::new(vec![1]),
            },
            1,
            &mut effects,
        )
        .unwrap();
    let before = engine.scratch().count(Counter::ScratchResets);
    assert_eq!(engine.drain_scheduled(4, 2, &mut effects), 1);
    assert_eq!(engine.last_error(), Some(CoreError::Reducer));
    assert_eq!(engine.scratch().count(Counter::ScratchResets), before + 1);
    engine.scratch().try_alloc_slice_copy(&[2u8; 16]).unwrap();
}

struct Reschedule;

impl DomainReducer for Reschedule {
    fn on_command(&mut self, ctx: &mut StepCtx<'_>, _cmd: &[u8]) -> Result<(), CoreError> {
        ctx.schedule_work(Lane::P0Interactive, PendingWork::Timer { timer_id: 1 })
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
        ctx: &mut StepCtx<'_>,
        timer_id: u32,
        _now_ms: u64,
    ) -> Result<(), CoreError> {
        ctx.schedule_work(Lane::P0Interactive, PendingWork::Timer { timer_id })
    }
}

#[test]
fn drain_honors_max_items_when_work_reschedules() {
    let mut engine = CoreEngine::new(Reschedule);
    let mut effects = Vec::new();
    engine
        .step(
            Event::UserCommand {
                cmd_id: 1,
                payload: CommandBytes::new(vec![1]),
            },
            1,
            &mut effects,
        )
        .unwrap();
    assert_eq!(engine.drain_scheduled(3, 2, &mut effects), 3);
    assert_eq!(engine.schedule_len(Lane::P0Interactive), 1);
}

struct ClockProbe {
    seen: u64,
}

impl DomainReducer for ClockProbe {
    fn on_command(&mut self, _ctx: &mut StepCtx<'_>, _cmd: &[u8]) -> Result<(), CoreError> {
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
        ctx: &mut StepCtx<'_>,
        _timer_id: u32,
        now_ms: u64,
    ) -> Result<(), CoreError> {
        self.seen = now_ms;
        assert_eq!(ctx.now_ms(), now_ms);
        Ok(())
    }
}

#[test]
fn noop_drain_preserves_last_error() {
    let mut engine = CoreEngine::new(ScratchFail);
    let mut effects = Vec::new();
    engine
        .step(
            Event::UserCommand {
                cmd_id: 1,
                payload: CommandBytes::new(vec![1]),
            },
            1,
            &mut effects,
        )
        .unwrap();
    assert_eq!(engine.drain_scheduled(1, 2, &mut effects), 1);
    assert_eq!(engine.last_error(), Some(CoreError::Reducer));
    let before = engine.state_hash();
    let clock = engine.now_ms();
    assert_eq!(engine.drain_scheduled(0, 99, &mut effects), 0);
    assert_eq!(engine.last_error(), Some(CoreError::Reducer));
    assert_eq!(engine.now_ms(), clock);
    assert_eq!(engine.state_hash(), before);
    assert_eq!(engine.drain_scheduled(4, 99, &mut effects), 0);
    assert_eq!(engine.last_error(), Some(CoreError::Reducer));
    assert_eq!(engine.now_ms(), clock);
    assert_eq!(engine.state_hash(), before);
}

#[test]
fn with_parts_sums_existing_queued_bytes() {
    let mut scheduler = FairScheduler::new([4, 4, 4, 4], [1, 1, 1, 1]);
    scheduler
        .push(
            Lane::P1ActiveView,
            PendingWork::Inbound(vec![1, 2, 3, 4, 5]),
        )
        .unwrap();
    scheduler
        .push(
            Lane::P2Background,
            PendingWork::Command {
                cmd_id: 1,
                payload: CommandBytes::new(vec![9, 9]),
            },
        )
        .unwrap();
    let engine = CoreEngine::with_parts(
        QueueBytes,
        WorkingSet::with_byte_budget(1_024),
        BatchScratch::with_cap(1_024),
        CappedInterner::with_cap(4),
        scheduler,
    );
    assert_eq!(engine.queued_bytes(), 7);
}

struct DrainFlood;

impl DomainReducer for DrainFlood {
    fn on_command(&mut self, ctx: &mut StepCtx<'_>, _cmd: &[u8]) -> Result<(), CoreError> {
        ctx.schedule_work(Lane::P0Interactive, PendingWork::Timer { timer_id: 1 })?;
        ctx.schedule_work(Lane::P0Interactive, PendingWork::Timer { timer_id: 2 })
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
        ctx: &mut StepCtx<'_>,
        timer_id: u32,
        _now_ms: u64,
    ) -> Result<(), CoreError> {
        ctx.emit(Effect::CancelTimer { timer_id })?;
        ctx.emit(Effect::CancelTimer {
            timer_id: timer_id.saturating_add(10),
        })
    }
}

#[test]
fn drain_shares_one_effect_cap() {
    let mut engine = CoreEngine::new(DrainFlood);
    engine.set_limits(3, 64, 64);
    let mut effects = Vec::new();
    engine
        .step(
            Event::UserCommand {
                cmd_id: 1,
                payload: CommandBytes::new(vec![1]),
            },
            1,
            &mut effects,
        )
        .unwrap();
    effects.clear();
    assert_eq!(engine.drain_scheduled(2, 2, &mut effects), 2);
    assert_eq!(effects.len(), 3);
    assert_eq!(engine.last_error(), Some(CoreError::EffectLimitExceeded));
}

#[test]
fn timer_uses_the_step_clock() {
    let mut engine = CoreEngine::new(ClockProbe { seen: 0 });
    let mut effects = Vec::new();
    engine
        .step(
            Event::TimerFired {
                timer_id: 1,
                now_ms: 99,
            },
            7,
            &mut effects,
        )
        .unwrap();
    assert_eq!(engine.reducer().seen, 7);
}
