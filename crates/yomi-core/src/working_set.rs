use core::cell::Cell;
use std::rc::Rc;

use quick_cache::unsync::Cache;
use quick_cache::{DefaultHashBuilder, Lifecycle, Weighter};
use yomi_id::EntityKey;
use yomi_prim::Counter;

use crate::row::CachedRow;

pub const DEFAULT_WORKING_SET_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone)]
struct ByteWeighter;

impl Weighter<EntityKey, CachedRow> for ByteWeighter {
    fn weight(&self, _key: &EntityKey, row: &CachedRow) -> u64 {
        row.estimated_bytes().max(1) as u64
    }
}

#[derive(Clone)]
struct EvictHook {
    count: Rc<Cell<u64>>,
}

impl Lifecycle<EntityKey, CachedRow> for EvictHook {
    type RequestState = ();

    fn on_evict(&self, _state: &mut (), _key: EntityKey, _row: CachedRow) {
        self.count.set(self.count.get().saturating_add(1));
    }
}

type RowCache = Cache<EntityKey, CachedRow, ByteWeighter, DefaultHashBuilder, EvictHook>;

pub struct WorkingSet {
    cache: RowCache,
    budget: usize,
    evictions: u64,
    hook: Rc<Cell<u64>>,
    next_rev: u64,
}

impl Default for WorkingSet {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkingSet {
    pub fn new() -> Self {
        Self::with_byte_budget(DEFAULT_WORKING_SET_BYTES)
    }

    pub fn with_byte_budget(max_bytes: usize) -> Self {
        let hook = Rc::new(Cell::new(0));
        let cache = RowCache::with(
            max_bytes as u64,
            ByteWeighter,
            DefaultHashBuilder::default(),
            EvictHook {
                count: hook.clone(),
            },
        );
        Self {
            cache,
            budget: max_bytes,
            evictions: 0,
            hook,
            next_rev: 0,
        }
    }

    fn admission_limit(&self) -> usize {
        ((self.budget as f64) * 0.97) as usize
    }

    pub fn budget_bytes(&self) -> usize {
        self.budget
    }

    pub fn estimated_bytes(&self) -> usize {
        self.cache.weight() as usize
    }

    pub fn len(&self) -> usize {
        self.cache.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }

    /// Capacity-pressure removals only. `remove`, same-key replacement, and rejected inserts do not increment this.
    pub fn count(&self, counter: Counter) -> u64 {
        match counter {
            Counter::CacheEvictions => self.evictions,
            _ => 0,
        }
    }

    pub fn get(&self, key: EntityKey) -> Option<&CachedRow> {
        self.cache.get(&key)
    }

    pub fn upsert(&mut self, key: EntityKey, mut row: CachedRow) {
        self.next_rev = self.next_rev.saturating_add(1);
        row.set_rev(self.next_rev);
        let weight = row.estimated_bytes().max(1);
        if self.budget == 0 || weight > self.admission_limit() {
            return;
        }
        let replacing = self.cache.peek(&key).is_some();
        let before = self.hook.get();
        self.cache.insert(key, row);
        if self.cache.peek(&key).is_none() {
            return;
        }
        let mut delta = self.hook.get().saturating_sub(before);
        if replacing {
            delta = delta.saturating_sub(1);
        }
        self.evictions = self.evictions.saturating_add(delta);
    }

    pub fn remove(&mut self, key: EntityKey) -> Option<CachedRow> {
        self.cache.remove(&key).map(|(_, row)| row)
    }

    pub(crate) fn sorted_rows(&self) -> Vec<(EntityKey, Vec<u8>)> {
        let mut rows: Vec<(EntityKey, Vec<u8>)> = self
            .cache
            .iter()
            .map(|(key, row)| (*key, row.payload().to_vec()))
            .collect();
        rows.sort_by_key(|(key, _)| (key.kind.0, key.local_raw));
        rows
    }
}
