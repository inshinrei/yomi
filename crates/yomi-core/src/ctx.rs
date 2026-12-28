use yomi_prim::{FairScheduler, Lane};

use crate::effect::Effect;
use crate::error::CoreError;
use crate::hash::mix_effect;
use crate::intern::CappedInterner;
use crate::lifecycle::LifecycleState;
use crate::scratch::BatchScratch;
use crate::work::PendingWork;
use crate::working_set::WorkingSet;

pub struct StepCtx<'a> {
    pub(crate) working_set: &'a mut WorkingSet,
    pub(crate) scratch: &'a mut BatchScratch,
    pub(crate) interner: &'a mut CappedInterner,
    pub(crate) scheduler: &'a mut FairScheduler<PendingWork>,
    pub(crate) lifecycle: LifecycleState,
    pub(crate) now_ms: u64,
    pub(crate) out_effects: &'a mut Vec<Effect>,
    pub(crate) effect_hash: &'a mut u64,
    pub(crate) effects_emitted: &'a mut usize,
    pub(crate) max_effects: usize,
    pub(crate) queued_bytes: &'a mut usize,
    pub(crate) max_work_item_bytes: usize,
    pub(crate) max_queued_bytes: usize,
    pub(crate) byte_dropped: &'a mut u64,
}

impl<'a> StepCtx<'a> {
    pub fn working_set(&mut self) -> &mut WorkingSet {
        self.working_set
    }

    pub fn scratch(&mut self) -> &mut BatchScratch {
        self.scratch
    }

    pub fn interner(&mut self) -> &mut CappedInterner {
        self.interner
    }

    pub fn now_ms(&self) -> u64 {
        self.now_ms
    }

    pub fn lifecycle(&self) -> LifecycleState {
        self.lifecycle
    }

    pub fn schedule_len(&self, lane: Lane) -> usize {
        self.scheduler.lane_len(lane)
    }

    pub fn schedule_work(&mut self, lane: Lane, work: PendingWork) -> Result<(), CoreError> {
        let bytes = work.payload_bytes();
        if bytes > self.max_work_item_bytes {
            return Err(CoreError::WorkTooLarge);
        }
        let next = self.queued_bytes.saturating_add(bytes);
        if next > self.max_queued_bytes {
            return match lane {
                Lane::P0Interactive | Lane::P1ActiveView => Err(CoreError::ScheduleFull),
                Lane::P2Background | Lane::P3Maintenance => {
                    *self.byte_dropped = self.byte_dropped.saturating_add(1);
                    Ok(())
                }
            };
        }
        let before = self.scheduler.lane_len(lane);
        self.scheduler
            .push_or_drop(lane, work)
            .map_err(|_| CoreError::ScheduleFull)?;
        if self.scheduler.lane_len(lane) > before {
            *self.queued_bytes = next;
        }
        Ok(())
    }

    pub fn emit(&mut self, effect: Effect) -> Result<(), CoreError> {
        if *self.effects_emitted >= self.max_effects {
            return Err(CoreError::EffectLimitExceeded);
        }
        *self.effects_emitted = self.effects_emitted.saturating_add(1);
        *self.effect_hash = mix_effect(*self.effect_hash, &effect);
        self.out_effects.push(effect);
        Ok(())
    }
}
