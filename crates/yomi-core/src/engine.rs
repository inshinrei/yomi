use yomi_prim::{Counter, FairScheduler, Lane};

use crate::ctx::StepCtx;
use crate::effect::Effect;
use crate::error::CoreError;
use crate::event::Event;
use crate::hash::{StateHasher, mix, mix_bytes, mix_key, mix_lifecycle, mix_work, start};
use crate::intern::CappedInterner;
use crate::lifecycle::LifecycleState;
use crate::ports::ClockPort;
use crate::reducer::DomainReducer;
use crate::scratch::BatchScratch;
use crate::work::PendingWork;
use crate::working_set::WorkingSet;

pub const DEFAULT_LANE_CAPS: [usize; 4] = [256, 512, 512, 256];
pub const DEFAULT_LANE_WEIGHTS: [u8; 4] = [8, 4, 2, 1];
pub const DEFAULT_MAX_EFFECTS_PER_STEP: usize = 1_024;
pub const DEFAULT_MAX_WORK_ITEM_BYTES: usize = 1_048_576;
pub const DEFAULT_MAX_QUEUED_BYTES: usize = 4_194_304;

pub struct CoreEngine<R: DomainReducer> {
    working_set: WorkingSet,
    scratch: BatchScratch,
    interner: CappedInterner,
    scheduler: FairScheduler<PendingWork>,
    lifecycle: LifecycleState,
    reducer: R,
    now_ms: u64,
    effect_hash: u64,
    last_error: Option<CoreError>,
    queued_bytes: usize,
    byte_dropped: u64,
    max_effects_per_step: usize,
    max_work_item_bytes: usize,
    max_queued_bytes: usize,
}

impl<R: DomainReducer> CoreEngine<R> {
    pub fn new(reducer: R) -> Self {
        Self::with_parts(
            reducer,
            WorkingSet::new(),
            BatchScratch::new(),
            CappedInterner::new(),
            FairScheduler::new(DEFAULT_LANE_CAPS, DEFAULT_LANE_WEIGHTS),
        )
    }

    pub fn with_parts(
        reducer: R,
        working_set: WorkingSet,
        scratch: BatchScratch,
        interner: CappedInterner,
        scheduler: FairScheduler<PendingWork>,
    ) -> Self {
        let queued_bytes = scheduler_payload_bytes(&scheduler);
        Self {
            working_set,
            scratch,
            interner,
            scheduler,
            lifecycle: LifecycleState::new(),
            reducer,
            now_ms: 0,
            effect_hash: start(),
            last_error: None,
            queued_bytes,
            byte_dropped: 0,
            max_effects_per_step: DEFAULT_MAX_EFFECTS_PER_STEP,
            max_work_item_bytes: DEFAULT_MAX_WORK_ITEM_BYTES,
            max_queued_bytes: DEFAULT_MAX_QUEUED_BYTES,
        }
    }

    pub fn working_set(&self) -> &WorkingSet {
        &self.working_set
    }

    pub fn working_set_mut(&mut self) -> &mut WorkingSet {
        &mut self.working_set
    }

    pub fn scratch(&self) -> &BatchScratch {
        &self.scratch
    }

    pub fn interner(&self) -> &CappedInterner {
        &self.interner
    }

    pub fn lifecycle(&self) -> LifecycleState {
        self.lifecycle
    }

    pub fn last_error(&self) -> Option<CoreError> {
        self.last_error
    }

    pub fn now_ms(&self) -> u64 {
        self.now_ms
    }

    pub fn reducer(&self) -> &R {
        &self.reducer
    }

    pub fn reducer_mut(&mut self) -> &mut R {
        &mut self.reducer
    }

    pub fn queued_bytes(&self) -> usize {
        self.queued_bytes
    }

    pub fn set_limits(
        &mut self,
        max_effects_per_step: usize,
        max_work_item_bytes: usize,
        max_queued_bytes: usize,
    ) {
        self.max_effects_per_step = max_effects_per_step;
        self.max_work_item_bytes = max_work_item_bytes;
        self.max_queued_bytes = max_queued_bytes;
    }

    pub fn reset_scratch(&mut self) {
        self.scratch.reset();
    }

    /// `now_ms` is the authoritative clock for this step. `TimerFired.now_ms` is ignored.
    pub fn step(
        &mut self,
        event: Event,
        now_ms: u64,
        out_effects: &mut Vec<Effect>,
    ) -> Result<(), CoreError> {
        self.now_ms = now_ms;
        if let Event::Lifecycle(lifecycle) = event {
            self.lifecycle.apply(lifecycle);
        }
        let result = self.dispatch(event, now_ms, out_effects);
        self.reset_scratch();
        self.last_error = result.err();
        result
    }

    pub fn step_clock<C: ClockPort>(
        &mut self,
        event: Event,
        clock: &C,
        out_effects: &mut Vec<Effect>,
    ) -> Result<(), CoreError> {
        self.step(event, clock.now_ms(), out_effects)
    }

    pub fn drain_scheduled(
        &mut self,
        max_items: usize,
        now_ms: u64,
        out_effects: &mut Vec<Effect>,
    ) -> usize {
        if max_items == 0 || self.scheduler_empty() {
            return 0;
        }
        self.now_ms = now_ms;
        let mut done = 0usize;
        let mut effects_emitted = 0usize;
        while done < max_items {
            let Some((_, work)) = self.scheduler.pop_strict() else {
                break;
            };
            if done == 0 {
                self.last_error = None;
            }
            self.queued_bytes = self.queued_bytes.saturating_sub(work.payload_bytes());
            let result = {
                let mut ctx = StepCtx {
                    working_set: &mut self.working_set,
                    scratch: &mut self.scratch,
                    interner: &mut self.interner,
                    scheduler: &mut self.scheduler,
                    lifecycle: self.lifecycle,
                    now_ms,
                    out_effects,
                    effect_hash: &mut self.effect_hash,
                    effects_emitted: &mut effects_emitted,
                    max_effects: self.max_effects_per_step,
                    queued_bytes: &mut self.queued_bytes,
                    max_work_item_bytes: self.max_work_item_bytes,
                    max_queued_bytes: self.max_queued_bytes,
                    byte_dropped: &mut self.byte_dropped,
                };
                self.reducer.on_work(&mut ctx, work)
            };
            self.reset_scratch();
            done = done.saturating_add(1);
            if let Err(error) = result {
                self.last_error = Some(error);
                break;
            }
        }
        done
    }

    pub fn drain_clock<C: ClockPort>(
        &mut self,
        max_items: usize,
        clock: &C,
        out_effects: &mut Vec<Effect>,
    ) -> usize {
        self.drain_scheduled(max_items, clock.now_ms(), out_effects)
    }

    pub fn state_hash(&self) -> u64 {
        let mut hash = start();
        hash = mix(hash, 1);
        hash = mix_lifecycle(hash, self.lifecycle);
        hash = mix(hash, self.now_ms);
        hash = mix(hash, 2);
        let rows = self.working_set.sorted_rows();
        hash = mix(hash, rows.len() as u64);
        for (key, payload) in rows {
            hash = mix_key(hash, key);
            hash = mix_bytes(hash, &payload);
        }
        hash = mix(hash, 3);
        hash = mix(hash, self.interner.len() as u64);
        hash = mix(hash, self.interner.interned_bytes() as u64);
        hash = mix(hash, self.interner.count(Counter::InternerFull));
        for word in self.interner.sorted_vocab() {
            hash = mix_bytes(hash, word.as_bytes());
        }
        hash = mix(hash, 4);
        hash = mix(hash, self.queued_bytes as u64);
        for lane in [
            Lane::P0Interactive,
            Lane::P1ActiveView,
            Lane::P2Background,
            Lane::P3Maintenance,
        ] {
            hash = mix(hash, self.scheduler.lane_len(lane) as u64);
            for work in self.scheduler.queued(lane) {
                hash = mix_work(hash, lane, work);
            }
        }
        hash = mix(hash, self.low_prio_dropped());
        hash = mix(hash, 5);
        hash = mix(hash, self.effect_hash);
        hash = mix(hash, 6);
        hash = mix(hash, self.scratch.count(Counter::ScratchResets));
        hash = mix(hash, 7);
        let mut hasher = StateHasher::from_hash(hash);
        self.reducer.hash_state(&mut hasher);
        hash = hasher.finish();
        match self.last_error {
            Some(error) => mix(hash, error as u64),
            None => mix(hash, 0),
        }
    }

    fn dispatch(
        &mut self,
        event: Event,
        now_ms: u64,
        out_effects: &mut Vec<Effect>,
    ) -> Result<(), CoreError> {
        let mut effects_emitted = 0usize;
        let mut ctx = StepCtx {
            working_set: &mut self.working_set,
            scratch: &mut self.scratch,
            interner: &mut self.interner,
            scheduler: &mut self.scheduler,
            lifecycle: self.lifecycle,
            now_ms,
            out_effects,
            effect_hash: &mut self.effect_hash,
            effects_emitted: &mut effects_emitted,
            max_effects: self.max_effects_per_step,
            queued_bytes: &mut self.queued_bytes,
            max_work_item_bytes: self.max_work_item_bytes,
            max_queued_bytes: self.max_queued_bytes,
            byte_dropped: &mut self.byte_dropped,
        };
        match event {
            Event::UserCommand { payload, .. } => {
                self.reducer.on_command(&mut ctx, payload.as_slice())
            }
            Event::DbBatchApplied { tx_id, dirty_keys } => {
                self.reducer.on_db_batch(&mut ctx, tx_id, &dirty_keys)
            }
            Event::NetResult { req_id, outcome } => {
                self.reducer
                    .on_net_result(&mut ctx, req_id, outcome.as_slice())
            }
            Event::TimerFired { timer_id, .. } => self.reducer.on_timer(&mut ctx, timer_id, now_ms),
            Event::Lifecycle(lifecycle) => self.reducer.on_lifecycle(&mut ctx, lifecycle),
        }
    }
}

impl<R: DomainReducer> CoreEngine<R> {
    pub fn schedule_len(&self, lane: Lane) -> usize {
        self.scheduler.lane_len(lane)
    }

    fn scheduler_empty(&self) -> bool {
        self.scheduler.lane_len(Lane::P0Interactive) == 0
            && self.scheduler.lane_len(Lane::P1ActiveView) == 0
            && self.scheduler.lane_len(Lane::P2Background) == 0
            && self.scheduler.lane_len(Lane::P3Maintenance) == 0
    }

    pub fn low_prio_dropped(&self) -> u64 {
        self.scheduler
            .count(Counter::LowPrioDropped)
            .saturating_add(self.byte_dropped)
    }
}

fn scheduler_payload_bytes(scheduler: &FairScheduler<PendingWork>) -> usize {
    let mut total = 0usize;
    for lane in [
        Lane::P0Interactive,
        Lane::P1ActiveView,
        Lane::P2Background,
        Lane::P3Maintenance,
    ] {
        for work in scheduler.queued(lane) {
            total = total.saturating_add(work.payload_bytes());
        }
    }
    total
}
