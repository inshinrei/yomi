use yomi_core::{
    BatchScratch, CachedRow, CappedInterner, CommandBytes, CoreEngine, CoreError, DomainReducer,
    Effect, Event, StepCtx, WorkingSet,
};
use yomi_id::{EntityKey, EntityKind};

use crate::alloc::{AllocTag, NoAllocGuard};

fn key(id: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(1),
        local_raw: id,
    }
}

#[test]
fn working_set_get_allocates_nothing() {
    let mut set = WorkingSet::with_byte_budget(8_192);
    set.upsert(key(1), CachedRow::from_slice(&[1, 2, 3, 4]));
    assert!(set.get(key(1)).is_some());
    let guard = NoAllocGuard::new();
    for _ in 0..100 {
        let row = set.get(key(1)).unwrap();
        assert_eq!(row.payload(), &[1, 2, 3, 4]);
    }
    drop(guard);
}

#[test]
fn intern_existing_allocates_nothing() {
    let mut intern = CappedInterner::with_cap(16);
    let first = intern.intern("collection");
    let guard = NoAllocGuard::new();
    for _ in 0..100 {
        let again = intern.intern("collection");
        assert_eq!(again, first);
        assert_eq!(intern.resolve(&again), "collection");
    }
    drop(guard);
}

#[test]
fn scratch_reset_reuses_without_alloc() {
    let mut scratch = BatchScratch::with_cap(4_096);
    scratch.try_alloc_slice_copy(&[1u8; 256]).unwrap();
    scratch.reset();
    scratch.try_alloc_slice_copy(&[2u8; 256]).unwrap();
    scratch.reset();
    let guard = NoAllocGuard::new();
    for _ in 0..50 {
        scratch.try_alloc_slice_copy(&[3u8; 256]).unwrap();
        scratch.try_alloc_str("batch").unwrap();
        scratch.reset();
    }
    drop(guard);
}

fn fill_near_cap(scratch: &BatchScratch, buf: &[u8]) {
    while scratch.try_alloc_slice_copy(buf).is_ok() {}
}

#[test]
fn full_cap_reset_allocates_nothing_after_warmup() {
    let mut scratch = BatchScratch::new();
    let big = vec![1u8; 4_096];
    let mid = vec![1u8; 1_000];
    fill_near_cap(&scratch, &big);
    scratch.reset();
    fill_near_cap(&scratch, &mid);
    scratch.reset();
    let guard = NoAllocGuard::new();
    for _ in 0..100 {
        fill_near_cap(&scratch, &big);
        scratch.reset();
        fill_near_cap(&scratch, &mid);
        scratch.reset();
    }
    drop(guard);
}

#[test]
fn empty_rows_stay_near_the_byte_budget() {
    let budget = 8 * 1024 * 1024;
    let mut set = WorkingSet::with_byte_budget(budget);
    let before = AllocTag::Ours.live_bytes();
    let mut id = 0u64;
    while set.estimated_bytes() + CachedRow::from_vec(Vec::new()).estimated_bytes() <= budget {
        set.upsert(key(id), CachedRow::from_vec(Vec::new()));
        id += 1;
        if id > 200_000 {
            break;
        }
    }
    let live = AllocTag::Ours.live_bytes().saturating_sub(before);
    assert!(set.estimated_bytes() <= budget);
    assert!(
        live <= (budget as u64).saturating_mul(2),
        "empty-row heap {live} exceeded 2x budget {budget}"
    );
}

#[test]
fn soak_heap_stays_flat_after_warmup() {
    let mut set = WorkingSet::with_byte_budget(8_192);
    let mut scratch = BatchScratch::with_cap(8_192);
    let mut intern = CappedInterner::with_cap(64);
    for id in 0..256u64 {
        set.upsert(key(id), CachedRow::from_vec(vec![1; 32]));
        let _ = intern.intern("vocab");
        scratch.try_alloc_slice_copy(&[0u8; 64]).unwrap();
        scratch.reset();
    }
    let warm = AllocTag::Ours.live_bytes();
    for id in 0..8_000u64 {
        set.upsert(key(id), CachedRow::from_vec(vec![2; 32]));
        let _ = set.get(key(id % 8));
        let symbol = intern.intern(if id < 64 { "vocab" } else { "overflow-token" });
        let _ = intern.resolve(&symbol);
        while scratch.try_alloc_slice_copy(&[3u8; 128]).is_ok() {}
        scratch.reset();
    }
    let after = AllocTag::Ours.live_bytes();
    assert!(
        after <= warm.saturating_mul(115) / 100 + 4_096,
        "heap grew from {warm} to {after}"
    );
}

struct CachedHit;

impl DomainReducer for CachedHit {
    fn on_command(&mut self, ctx: &mut StepCtx<'_>, cmd: &[u8]) -> Result<(), CoreError> {
        let row = ctx.working_set().get(key(1)).ok_or(CoreError::BadPayload)?;
        let _ = row.payload();
        ctx.scratch()
            .try_alloc_slice_copy(cmd)
            .map_err(|_| CoreError::ScratchFull)?;
        ctx.emit(Effect::CancelTimer { timer_id: 1 })?;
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

fn cached_engine() -> CoreEngine<CachedHit> {
    let mut engine = CoreEngine::new(CachedHit);
    engine
        .working_set_mut()
        .upsert(key(1), CachedRow::from_slice(&[1, 2, 3, 4]));
    engine
}

fn cached_event() -> Event {
    Event::UserCommand {
        cmd_id: 1,
        payload: CommandBytes::new(vec![1, 2, 3, 4]),
    }
}

#[test]
fn cached_command_step_allocates_nothing() {
    let mut engine = cached_engine();
    let mut effects = Vec::with_capacity(8);
    engine.step(cached_event(), 1, &mut effects).unwrap();
    effects.clear();
    engine.step(cached_event(), 2, &mut effects).unwrap();
    effects.clear();
    let mut events: Vec<Event> = (0..100).map(|_| cached_event()).collect();
    let guard = NoAllocGuard::new();
    for (now, event) in events.drain(..).enumerate() {
        engine.step(event, now as u64, &mut effects).unwrap();
        effects.clear();
    }
    drop(guard);
}

#[test]
#[allow(clippy::disallowed_methods)]
fn cached_command_step_stays_under_p99_budget() {
    let mut engine = cached_engine();
    let mut effects = Vec::with_capacity(8);
    for now in 0..32 {
        engine.step(cached_event(), now, &mut effects).unwrap();
        effects.clear();
    }
    let samples = if cfg!(miri) { 8 } else { 256 };
    let events: Vec<Event> = (0..samples).map(|_| cached_event()).collect();
    let mut nanos = Vec::with_capacity(samples);
    for (now, event) in events.into_iter().enumerate() {
        let start = std::time::Instant::now();
        engine.step(event, now as u64, &mut effects).unwrap();
        nanos.push(start.elapsed().as_nanos() as u64);
        effects.clear();
    }
    nanos.sort_unstable();
    let rank = samples.saturating_mul(99) / 100;
    let p99 = nanos[rank.min(samples.saturating_sub(1))];
    assert!(
        p99 <= 200_000,
        "cached command step p99 {p99} ns exceeded 0.20 ms"
    );
}
