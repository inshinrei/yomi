use yomi_id::{EntityKey, EntityKind};
use yomi_prim::HotColdTable;
use yomi_storage::StorageError;

use crate::QueryId;
use crate::delta::Delta;
use crate::rows::QueryRows;

/// Deep scrollback evicts newest first. The default edge keeps the newest rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvictionEdge {
    EvictOldest,
    EvictNewestFirst,
}

/// Per-query window caps. `painted_cap` bounds emitted rows. `store_cap` bounds
/// the `HotColdTable` backing store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowSpec {
    pub page_size: u16,
    pub painted_cap: u16,
    pub store_cap: u32,
    pub eviction: EvictionEdge,
}

/// Bidirectional cursor and sparse around-anchor requests.
///
/// `cursor` is the `local` of the edge row. Keyset order is `(rank, local)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageRequest {
    Latest {
        limit: u16,
    },
    OlderThan {
        cursor: u64,
        limit: u16,
    },
    NewerThan {
        cursor: u64,
        limit: u16,
    },
    AroundAnchor {
        anchor: EntityKey,
        before: u16,
        after: u16,
    },
}

/// Phase 1 scratch. Reserved to `store_cap` and cleared before each scan.
pub struct SortScratch {
    pub(crate) slots: Vec<usize>,
}

#[derive(Clone, Copy)]
pub(crate) struct Hot {
    pub(crate) rank: u64,
    pub(crate) rev: u64,
    pub(crate) painted: bool,
    pub(crate) painted_rev: u64,
    pub(crate) seen: u32,
}

/// Gap edges are `(rank, local)` order keys. A deleted boundary row shrinks
/// the island; the stored key still names the hole.
#[derive(Clone, Copy)]
pub(crate) struct Gap {
    pub(crate) older_hi: (u64, u64),
    pub(crate) newer_lo: (u64, u64),
}

/// One list window backed by `HotColdTable`. Persistent keys are locals, never slots.
pub struct ListWindow {
    pub(crate) query_id: QueryId,
    pub(crate) kind: EntityKind,
    pub(crate) parent: Option<EntityKey>,
    pub(crate) spec: WindowSpec,
    pub(crate) version: u64,
    pub(crate) table: HotColdTable<u64, Hot, Vec<u8>>,
    pub(crate) scratch: SortScratch,
    pub(crate) painted: Vec<u64>,
    pub(crate) stamps: Vec<u64>,
    pub(crate) next_painted: Vec<u64>,
    pub(crate) next_stamps: Vec<u64>,
    pub(crate) gap: Option<Gap>,
    pub(crate) follow_latest: bool,
    pub(crate) latest_limit: u16,
    pub(crate) latest_lo: Option<(u64, u64)>,
    pub(crate) primed: bool,
    pub(crate) load_buf: Vec<(u64, u64, u64)>,
    pub(crate) older_buf: Vec<(u64, u64, u64)>,
    pub(crate) newer_buf: Vec<(u64, u64, u64)>,
    pub(crate) key_buf: Vec<u64>,
    pub(crate) payload: Vec<u8>,
    pub(crate) spare: Vec<u8>,
    pub(crate) scan_gen: u32,
    pub(crate) edge: EvictionEdge,
    pub(crate) undo: Vec<crate::window_undo::UndoRow>,
    pub(crate) undo_active: bool,
    pub(crate) saved_follow: bool,
    pub(crate) saved_limit: u16,
    pub(crate) saved_lo: Option<(u64, u64)>,
    pub(crate) saved_gap: Option<Gap>,
    pub(crate) saved_edge: EvictionEdge,
    #[cfg(test)]
    pub(crate) cold_reads: usize,
    #[cfg(test)]
    pub(crate) phase2_rows: usize,
}

impl WindowSpec {
    pub(crate) fn clamped(self) -> Self {
        let painted_cap = self.painted_cap.max(1);
        let store_cap = self.store_cap.max(u32::from(painted_cap)).max(1);
        Self {
            page_size: self.page_size.max(1),
            painted_cap,
            store_cap,
            eviction: self.eviction,
        }
    }
}

impl ListWindow {
    pub fn new(
        query_id: QueryId,
        kind: EntityKind,
        parent: Option<EntityKey>,
        spec: WindowSpec,
    ) -> Self {
        let spec = spec.clamped();
        let cap = spec.store_cap as usize;
        Self {
            query_id,
            kind,
            parent,
            spec,
            version: 0,
            table: HotColdTable::with_capacity(cap),
            scratch: SortScratch {
                slots: Vec::with_capacity(cap),
            },
            painted: Vec::with_capacity(usize::from(spec.painted_cap)),
            stamps: Vec::with_capacity(usize::from(spec.painted_cap)),
            next_painted: Vec::with_capacity(usize::from(spec.painted_cap)),
            next_stamps: Vec::with_capacity(usize::from(spec.painted_cap)),
            gap: None,
            follow_latest: false,
            latest_limit: spec.page_size,
            latest_lo: None,
            primed: false,
            load_buf: Vec::with_capacity(cap),
            older_buf: Vec::with_capacity(cap),
            newer_buf: Vec::with_capacity(cap),
            key_buf: Vec::with_capacity(cap),
            payload: Vec::new(),
            spare: Vec::new(),
            scan_gen: 0,
            edge: spec.eviction,
            undo: Vec::with_capacity(cap.saturating_mul(2)),
            undo_active: false,
            saved_follow: false,
            saved_limit: spec.page_size,
            saved_lo: None,
            saved_gap: None,
            saved_edge: spec.eviction,
            #[cfg(test)]
            cold_reads: 0,
            #[cfg(test)]
            phase2_rows: 0,
        }
    }

    pub fn stored_len(&self) -> usize {
        self.table.len()
    }

    pub fn painted_len(&self) -> usize {
        self.painted.len()
    }

    pub fn painted_ids(&self) -> &[u64] {
        &self.painted
    }

    pub fn gap_bounds(&self) -> Option<(u64, u64)> {
        self.gap.map(|gap| (gap.older_hi.1, gap.newer_lo.1))
    }

    pub fn spec(&self) -> WindowSpec {
        self.spec
    }

    /// Apply a page request, then project a delta.
    pub fn page<R: QueryRows + ?Sized>(
        &mut self,
        rows: &R,
        req: PageRequest,
    ) -> Result<Option<Delta>, StorageError> {
        crate::window_load::apply_page(self, rows, req)?;
        Ok(crate::window_project::project(self))
    }

    /// Apply a page request without projecting. The engine drains the delta.
    pub fn apply<R: QueryRows + ?Sized>(
        &mut self,
        rows: &R,
        req: PageRequest,
    ) -> Result<(), StorageError> {
        crate::window_load::apply_page(self, rows, req)
    }

    /// Re-read stored keys after writes. Latest windows also pick up newer rows.
    pub fn refresh<R: QueryRows + ?Sized>(
        &mut self,
        rows: &R,
    ) -> Result<Option<Delta>, StorageError> {
        crate::window_load::refresh(self, rows)?;
        Ok(crate::window_project::project(self))
    }

    /// Phase 1 hot scan. Caller holds `NoAllocGuard`. Does not read cold payloads.
    pub fn scan_phase1(&mut self) {
        crate::window_project::phase1(self);
    }

    #[cfg(test)]
    pub(crate) fn reset_probe(&mut self) {
        self.cold_reads = 0;
        self.phase2_rows = 0;
    }
}

pub(crate) fn page_limit(spec: WindowSpec, limit: u16) -> u16 {
    let limit = if limit == 0 { spec.page_size } else { limit };
    limit.min(spec.painted_cap).max(1)
}

pub(crate) fn key_of(kind: EntityKind, local: u64) -> EntityKey {
    EntityKey {
        kind,
        local_raw: local,
    }
}

pub(crate) fn order_of(hot: Hot, local: u64) -> (u64, u64) {
    (hot.rank, local)
}

#[derive(Clone, Copy)]
pub(crate) enum Island {
    All,
    Older(Gap),
    Newer(Gap),
}
