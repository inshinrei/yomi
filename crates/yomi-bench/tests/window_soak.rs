#![cfg(all(not(target_arch = "wasm32"), not(miri)))]

use yomi_bench::alloc::AllocTag;
use yomi_id::{EntityKey, EntityKind};
use yomi_query::{
    EvictionEdge, ListWindow, ListedRow, PageRequest, QueryEngine, QueryRows, QuerySpec, WindowSpec,
};
use yomi_storage::{PageScan, StorageError};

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

#[test]
fn scroll_soak_heap_stays_within_warmup() {
    let rows = MemRows::fill(400);
    let mut engine = QueryEngine::new();
    let subscribed = engine.subscribe(QuerySpec::Key { key: key(1) });
    assert!(subscribed.is_ok());
    let Ok(id) = subscribed else {
        return;
    };
    let mut window = ListWindow::new(
        id,
        LIST,
        None,
        WindowSpec {
            page_size: 50,
            painted_cap: 200,
            store_cap: 200,
            eviction: EvictionEdge::EvictOldest,
        },
    );
    assert!(
        window
            .page(&rows, PageRequest::Latest { limit: 50 })
            .is_ok()
    );
    for step in 0..200 {
        scroll(&mut window, &rows, step);
    }
    let warm = AllocTag::Ours.live_bytes().max(1);
    for step in 0..50_000 {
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
            assert!(
                window
                    .page(rows, PageRequest::OlderThan { cursor, limit: 10 })
                    .is_ok()
            );
        }
        1 => {
            let cursor = window.painted_ids().last().copied().unwrap_or(1);
            assert!(
                window
                    .page(rows, PageRequest::NewerThan { cursor, limit: 10 })
                    .is_ok()
            );
        }
        2 => {
            assert!(
                window
                    .page(
                        rows,
                        PageRequest::AroundAnchor {
                            anchor: key(40 + (step % 80)),
                            before: 8,
                            after: 8,
                        },
                    )
                    .is_ok()
            );
        }
        _ => {
            assert!(window.refresh(rows).is_ok());
        }
    }
}
