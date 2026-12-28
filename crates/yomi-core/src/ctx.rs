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

    pub fn schedule_work(&mut self, lane: Lane, work: PendingWork) -> Result<(), CoreError> {
        self.scheduler
            .push_or_drop(lane, work)
            .map_err(|_| CoreError::ScheduleFull)
    }

    pub fn emit(&mut self, effect: Effect) {
        *self.effect_hash = mix_effect(*self.effect_hash, &effect);
        self.out_effects.push(effect);
    }
}
