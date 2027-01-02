#![cfg(all(test, not(target_arch = "wasm32")))]

use yomi_id::{EntityKey, EntityKind};
use yomi_query::{
    EvictionEdge, ListWindow, ListedRow, PageRequest, QueryEngine, QueryRows, QuerySpec, WindowSpec,
};
use yomi_storage::{PageScan, StorageError};

use crate::alloc::{AllocTag, NoAllocGuard};

const LIST: EntityKind = EntityKind(3);

struct MemRows {
    rows: Vec<(u64, u64, u64, Vec<u8>)>,
}

impl MemRows {
    fn fill(n: u64) -> Self {
        Self {
            rows: (1..=n)
                .map(|local| (local, local, 1, b"m".to_vec()))
                .collect(),
        }
    }
}

impl QueryRows for MemRows {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError> {
        Ok(self
            .rows
            .iter()
            .find(|row| row.0 == key.local_raw)
            .map(|row| row.3.clone()))
    }

    fn entity_rev(&self, key: EntityKey) -> Result<Option<u64>, StorageError> {
        Ok(self
            .rows
            .iter()
            .find(|row| row.0 == key.local_raw)
            .map(|row| row.2))
    }

    fn list_entities(
        &self,
        _kind: EntityKind,
        _parent: Option<EntityKey>,
        limit: u32,
    ) -> Result<Vec<ListedRow>, StorageError> {
        Ok(self
            .rows
            .iter()
            .take(limit as usize)
            .map(|row| ListedRow {
                local: row.0,
                parent: None,
                rank: row.1,
                rev: row.2,
                bytes: row.3.clone(),
            })
            .collect())
    }

    fn entity_parent(&self, _key: EntityKey) -> Result<Option<EntityKey>, StorageError> {
        Ok(None)
    }

    fn entity_order(&self, key: EntityKey) -> Result<Option<(u64, u64)>, StorageError> {
        Ok(self
            .rows
            .iter()
            .find(|row| row.0 == key.local_raw)
            .map(|row| (row.1, row.2)))
    }

    fn visit_page_stamps(
        &self,
        _kind: EntityKind,
        _parent: Option<EntityKey>,
        scan: PageScan,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, u64),
    ) -> Result<(), StorageError> {
        match scan {
            PageScan::Latest => {
                for row in self.rows.iter().rev().take(limit as usize) {
                    visit(row.0, row.1, row.2);
                }
            }
            PageScan::OlderThan { rank, local } => {
                let mut seen = 0;
                for row in self.rows.iter().rev() {
                    if (row.1, row.0) < (rank, local) {
                        visit(row.0, row.1, row.2);
                        seen += 1;
                        if seen >= limit {
                            break;
                        }
                    }
                }
            }
            PageScan::NewerThan { rank, local } => {
                let mut seen = 0;
                for row in &self.rows {
                    if (row.1, row.0) > (rank, local) {
                        visit(row.0, row.1, row.2);
                        seen += 1;
                        if seen >= limit {
                            break;
                        }
                    }
                }
            }
            PageScan::Between {
                lo_rank,
                lo_local,
                hi_rank,
                hi_local,
            } => {
                let mut seen = 0;
                for row in &self.rows {
                    let key = (row.1, row.0);
                    if key >= (lo_rank, lo_local) && key <= (hi_rank, hi_local) {
                        visit(row.0, row.1, row.2);
                        seen += 1;
                        if seen >= limit {
                            break;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn key(local: u64) -> EntityKey {
    EntityKey {
        kind: LIST,
        local_raw: local,
    }
}

fn spec() -> WindowSpec {
    WindowSpec {
        page_size: 50,
        painted_cap: 200,
        store_cap: 200,
        eviction: EvictionEdge::EvictOldest,
    }
}

fn open_window() -> ListWindow {
    let mut engine = QueryEngine::new();
    let id = engine
        .subscribe(QuerySpec::Key { key: key(1) })
        .expect("id");
    ListWindow::new(id, LIST, None, spec())
}

#[test]
fn phase1_hot_scan_allocates_nothing() {
    let rows = MemRows::fill(200);
    let mut window = open_window();
    window
        .page(&rows, PageRequest::Latest { limit: 50 })
        .expect("latest");
    let guard = NoAllocGuard::new();
    window.scan_phase1();
    drop(guard);
}

#[test]
fn unchanged_refresh_projects_with_no_alloc() {
    let rows = MemRows::fill(200);
    let mut window = open_window();
    window
        .page(&rows, PageRequest::Latest { limit: 50 })
        .expect("latest");
    let guard = NoAllocGuard::new();
    let delta = window.refresh(&rows).expect("refresh");
    drop(guard);
    assert!(delta.is_none());
}

#[test]
fn scroll_soak_heap_stays_within_warmup() {
    static SOAK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = SOAK.lock().unwrap_or_else(|poison| poison.into_inner());
    let rows = MemRows::fill(400);
    let mut window = open_window();
    window
        .page(&rows, PageRequest::Latest { limit: 50 })
        .expect("latest");
    let steps = if cfg!(miri) { 64 } else { 50_000 };
    let warmup = if cfg!(miri) { 8 } else { 200 };
    for step in 0..warmup {
        scroll(&mut window, &rows, step);
    }
    let warm = AllocTag::Ours.live_bytes().max(1);
    for step in 0..steps {
        scroll(&mut window, &rows, step);
        assert!(window.painted_len() <= 200);
        assert!(window.stored_len() <= 200);
    }
    let after = AllocTag::Ours.live_bytes();
    assert!(
        after <= warm.saturating_mul(115) / 100,
        "heap {after} > 1.15x warmup {warm}"
    );
}

fn scroll(window: &mut ListWindow, rows: &MemRows, step: u64) {
    match step % 4 {
        0 => {
            let cursor = window.painted_ids().first().copied().unwrap_or(1);
            window
                .page(rows, PageRequest::OlderThan { cursor, limit: 10 })
                .expect("older");
        }
        1 => {
            let cursor = window.painted_ids().last().copied().unwrap_or(1);
            window
                .page(rows, PageRequest::NewerThan { cursor, limit: 10 })
                .expect("newer");
        }
        2 => {
            window
                .page(
                    rows,
                    PageRequest::AroundAnchor {
                        anchor: key(40 + (step % 80)),
                        before: 8,
                        after: 8,
                    },
                )
                .expect("jump");
        }
        _ => {
            window.refresh(rows).expect("refresh");
        }
    }
}
