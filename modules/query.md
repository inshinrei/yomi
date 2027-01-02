# Module: `yomi-query`

**Pack:** 0.9 (2026-12-27) · **Layer:** `L3` · **Deps:** `yomi-prim`, `yomi-id`, `yomi-storage`, `yomi-core`, `yomi-net` · **Status:** APPROVED (Ivan, 2026-12-25) (`D9`); two-phase projection APPROVED (Ivan, 2026-12-27) (`D22`) · **Crate:** `yomi-query`

Normalized reactive query engine producing view-ready `Delta<Row>` streams with dirty-bitset IVM invalidation, cursor/keyset pagination, sparse anchor windows, FTS5 + remote search merge, and `CancelGen` stale-result dropping.

**0.9 (2026-12-27):** Two-phase projection now names its preallocated Phase 1 scratch buffer (`scratch_slots: Vec<usize>` / `SortScratch`, reserved to `max_entries`, cleared with `.clear()` before each scan) and states the slot-stability rule: slot indices are valid only until the next `HotColdTable::remove`; persistent or cross-scan state stores `K`.

## Types

```rust
pub type QueryId = u32;

/// View-ready incremental delta emitted to Web (postcard+zerocopy frame) and Apple (UniFFI).
/// Matches proven delta semantics without forcing full-list re-reads across WASM/FFI.
pub struct Delta<Row> {
    pub query_id: QueryId,
    pub version: u64,
    /// Present only when row order changed; carries LocalIds in painted order.
    pub order: Option<Vec<u64>>,
    pub upserted: Vec<Row>,
    pub removed: smallvec::SmallVec<[u64; 8]>,
}

/// Fixed header for binary Delta frames (24 B, align 8).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DeltaHeader {
    pub query_id: QueryId,
    pub cancel_gen: yomi_prim::CancelGen,
    pub version: u64,
    pub upserted_len: u32,
    pub removed_len: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvictionEdge { EvictOldest, EvictNewestFirst } // deep scrollback evicts newest first

pub struct WindowSpec {
    pub page_size: u16,              // e.g. 40 recents / 50 history
    pub painted_cap: u16,            // e.g. 120 recents / 200 history
    pub store_cap: u32,              // e.g. 5_000 recents
    pub eviction: EvictionEdge,
}

/// Bidirectional cursor / sparse anchor window (supports jump-to-message ±N and gap healing).
pub enum PageRequest {
    Latest { limit: u16 },
    OlderThan { cursor: u64, limit: u16 },
    NewerThan { cursor: u64, limit: u16 },
    AroundAnchor { anchor: yomi_id::EntityKey, before: u16, after: u16 },
}

/// Hybrid local FTS5 + remote overlay search with stale-generation cancellation.
pub struct SearchQuery {
    pub gen: yomi_prim::CancelGen,
    pub text: compact_str::CompactString,
    pub local_cap_hits: u16,         // e.g. 100 hits across bounded local scan
    pub scope: Option<yomi_id::EntityKey>,
}

/// Query registry tracking active subscriptions via DirtyBitset (256 inline queries, 0 alloc).
pub struct QueryEngine { /* SlotMap<QuerySlot>, DirtyBitset<4> per EntityKind/parent, CoalescingQueue<QueryId, ()> */ }
impl QueryEngine {
    pub fn subscribe(&mut self, spec: QuerySpec) -> QueryId;
    pub fn unsubscribe(&mut self, id: QueryId);
    pub fn mark_dirty(&mut self, keys: &[yomi_id::EntityKey]);
    pub fn drain_deltas(&mut self, ws: &yomi_core::WorkingSet, db: &dyn yomi_storage::StorageRead) -> Vec<DeltaFrame>;
}
```

## Responsibilities

- Maintain typed live subscriptions over normalized collections (list windows, keyed item/counter watches with late-subscribe replay, per-key KV/settings watches).
- Track dependency masks per query using `yomi_prim::DirtyBitset` so writes that do not touch a query's `EntityKind` or parent `LocalId` cost O(1) nanoseconds and trigger 0 recomputation.
- Coalesce burst invalidations via `yomi_prim::CoalescingQueue` before emitting one compact `Delta<Row>` per query per batch.
- Support bidirectional cursor/keyset pagination, sparse around-anchor windows (e.g. jump-to-message ±30/±20 with gap tracking), and per-query eviction caps (e.g. 200 history msgs/chat, 5,000 recents, newest-first eviction on deep scrollback).
- Support hybrid search: fast local SQLite FTS5 / title index merged with remote search overlay, dropping stale responses whenever `CancelGen` advances.
- Provide monotonic watermark and LWW helpers (e.g. `lastRead` never moves backward; drafts LWW on frozen timestamp).

## Invariants

- Every row emitted in `Delta<Row>` is keyed by `LocalId<T>` and view-ready (UI never re-classifies or merges forward/thread chips in host code).
- Late subscribers to keyed counter/KV queries immediately receive the current snapshot.
- Stale search or pagination responses with an older `CancelGen` are dropped silently before touching query state or waking the UI.
- Active query windows never exceed their configured `painted_cap` / `store_cap`.

## Two-phase projection over `HotColdTable<K, H, C>` (`D22`; revised in pack 0.9)

Optional evaluation path for list windows whose backing store is a `yomi_prim::HotColdTable<K, H, C>` (`modules/prim.md`). It changes no public types.

1. **Phase 1, hot scan:** filter, sort, and roll up over the dense `hot_slice()` (`H`) together with `keys_slice()`, under `NoAllocGuard`. Candidate slot indices go into a preallocated scratch buffer, `scratch_slots: Vec<usize>` (a `SortScratch` owned by the query window), reserved to the table's `max_entries` when the query or window is created and cleared with `.clear()` before each scan, so Phase 1 filtering and sorting never allocate. Cold payloads are not read, cloned, or decoded in this phase.
2. **Phase 2, materialize:** only for entries whose painted row changed and that fall inside `painted_cap`, read the cold payload with `cold_at(slot)` (same slot index as the hot scan, no re-hash) and build the AoS `Row`.

**Slot stability:** Slot indices are ephemeral and valid only until the next `HotColdTable::remove`, because swap-remove relocates the last entry into the vacated slot. `slot_of(&k)`, `cold_at(slot)`, and the slots held in `scratch_slots` are only for a single-pass lookup within the same scan or mutation batch. Any persistent or cross-scan state (selected IDs, painted-window diff keys, cursor bookmarks) must store `K`, never slot indices.

The result is emitted as the existing `Delta<Row>` (`order`, `upserted`, `removed`). `WindowSpec` and the `Delta<Row>` / `DeltaHeader` ABI are unchanged, so Web (`postcard` frames) and Apple (UniFFI) still receive AoS row structs. `painted_cap` and `store_cap` keep their current meaning.

## F-031 window choices

List order is `(rank, local)` ascending, matching the v11 covering indexes. `Latest` paints the newest tail of that order. `PageRequest` cursors are the edge row's `local`; the window looks up that row's `rank` and walks the covering index. No schema migration.

A gap is one hole between two loaded islands. Jump-to-message keeps the previous latest island when it does not overlap the ±before/after neighborhood, then records that hole. Refresh walks each island with one `Between` stamp scan and keyed reads only for changed rows. Gap close is one `NewerThan(older_hi)` scan with limit 1: the hole is gone when that successor is `newer_lo`. Healing walks `NewerThan` from the older island or `OlderThan` from the newer island until that check passes.

`OlderThan` / deep scrollback evicts newest first. `NewerThan` and `Latest` evict oldest first. `AroundAnchor` uses `WindowSpec.eviction`. Painted and stored lengths stay within `painted_cap` and `store_cap` after every page, refresh, insert, and remove.

Unwindowed `QuerySpec::List` drain stays the membership prefix so B5 and the drain allocation bound stay on the existing path. Windows are `ListWindow`.

## Left out

- No arbitrary ad-hoc SQL strings exposed to UI components.
- No full DBSP differential-dataflow join graph in v1. B5 measured IVM dirty-bitset drain against indexed SQLite re-query at 40, 200, and 5,000 rows with 10 active queries. In the realistic mix A wins at every size. In the all-dirty mix the medians tie, and A's p99 is sometimes worse (tier1 200 rows: 519 vs 338 µs). DBSP is not needed.

## Performance & memory

- `mark_dirty` and `DirtyBitset::intersects` pass `NoAllocGuard` (0 `AllocTag::Ours` allocs).
- Two-phase projection: phase 1 over `hot_slice()` passes `NoAllocGuard`, using the preallocated `scratch_slots` / `SortScratch` buffer; phase 2 builds at most `painted_cap` AoS rows per delta.
- Target: 1 mutated row across 10 active queries (5,000-row store) ≤ 0.25 ms p99 native / ≤ 0.80 ms p99 WASM.
- B5 (`docs/b5-query-ivm.md`): IVM vs full re-query has no crossover. In the realistic mix A wins at every size. In the all-dirty mix the medians tie, and A's p99 is sometimes worse (tier1 200 rows: 519 vs 338 µs). `REQUERY_DIRTY_THRESHOLD` is `None`: dirty-only drain never switches to full re-query. Drain re-reads only dirty queries from committed storage at every size. List drain scans `(local, rev)` from the covering rank index, then fetches bytes only for new or changed rows.
