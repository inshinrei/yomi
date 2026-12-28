use yomi_id::EntityKey;

use crate::ctx::StepCtx;
use crate::error::CoreError;
use crate::hash::StateHasher;
use crate::lifecycle::LifecycleEvent;
use crate::work::PendingWork;

pub trait DomainReducer {
    fn on_command(&mut self, ctx: &mut StepCtx<'_>, cmd: &[u8]) -> Result<(), CoreError>;

    fn on_inbound_batch(
        &mut self,
        ctx: &mut StepCtx<'_>,
        decoded_events: &[u8],
    ) -> Result<(), CoreError>;

    fn on_timer(
        &mut self,
        ctx: &mut StepCtx<'_>,
        timer_id: u32,
        now_ms: u64,
    ) -> Result<(), CoreError> {
        let _ = (ctx, timer_id, now_ms);
        Ok(())
    }

    fn on_db_batch(
        &mut self,
        ctx: &mut StepCtx<'_>,
        tx_id: u64,
        dirty_keys: &[EntityKey],
    ) -> Result<(), CoreError> {
        let _ = (ctx, tx_id, dirty_keys);
        Ok(())
    }

    fn on_lifecycle(
        &mut self,
        ctx: &mut StepCtx<'_>,
        event: LifecycleEvent,
    ) -> Result<(), CoreError> {
        let _ = (ctx, event);
        Ok(())
    }

    fn on_net_result(
        &mut self,
        ctx: &mut StepCtx<'_>,
        req_id: u64,
        outcome: &[u8],
    ) -> Result<(), CoreError> {
        let _ = req_id;
        self.on_inbound_batch(ctx, outcome)
    }

    fn on_work(&mut self, ctx: &mut StepCtx<'_>, work: PendingWork) -> Result<(), CoreError> {
        match work {
            PendingWork::Command { payload, .. } => self.on_command(ctx, payload.as_slice()),
            PendingWork::Inbound(bytes) => self.on_inbound_batch(ctx, &bytes),
            PendingWork::Timer { timer_id } => self.on_timer(ctx, timer_id, ctx.now_ms()),
            PendingWork::Idle => Ok(()),
        }
    }

    fn hash_state(&self, hasher: &mut StateHasher) {
        let _ = hasher;
    }
}

pub struct NoopReducer;

impl DomainReducer for NoopReducer {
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
}
