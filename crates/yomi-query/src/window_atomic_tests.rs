use yomi_id::{EntityKey, EntityKind};
use yomi_storage::StorageError;

use crate::test_rows::{MemRows, key};
use crate::window::Hot;
use crate::{EvictionEdge, ListWindow, PageRequest, QueryEngine, QueryRows, QuerySpec, WindowSpec};

const LIST: EntityKind = EntityKind(3);

fn spec() -> WindowSpec {
    WindowSpec {
        page_size: 6,
        painted_cap: 6,
        store_cap: 6,
        eviction: EvictionEdge::EvictOldest,
    }
}

fn open() -> ListWindow {
    let mut engine = QueryEngine::new();
    let id = engine
        .subscribe(QuerySpec::Key { key: key(LIST, 1) })
        .expect("id");
    ListWindow::new(id, LIST, None, spec())
}

fn fill(rows: &mut MemRows, n: u64) {
    for local in 1..=n {
        rows.put_ranked(key(LIST, local), None, local, b"m");
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Snap {
    painted: Vec<u64>,
    rows: Vec<(u64, u64, u64, Vec<u8>)>,
    gap: Option<(u64, u64)>,
    follow_latest: bool,
    edge: EvictionEdge,
    version: u64,
}

fn snapshot(window: &ListWindow) -> Snap {
    let mut rows = Vec::new();
    for local in window.table.keys_slice().iter().copied() {
        let hot = window.table.get_hot(&local).copied().unwrap_or(Hot {
            rank: 0,
            rev: 0,
            painted: false,
            painted_rev: 0,
            seen: 0,
        });
        let cold = window.table.get_cold(&local).cloned().unwrap_or_default();
        rows.push((local, hot.rank, hot.rev, cold));
    }
    rows.sort_unstable_by_key(|row| row.0);
    Snap {
        painted: window.painted_ids().to_vec(),
        rows,
        gap: window.gap_bounds(),
        follow_latest: window.follow_latest,
        edge: window.edge,
        version: window.version,
    }
}

struct FailRead<'a> {
    inner: &'a MemRows,
    left: core::cell::Cell<u32>,
}

impl QueryRows for FailRead<'_> {
    fn entity_bytes(&self, key: EntityKey) -> Result<Option<Vec<u8>>, StorageError> {
        self.inner.entity_bytes(key)
    }
    fn entity_rev(&self, key: EntityKey) -> Result<Option<u64>, StorageError> {
        self.inner.entity_rev(key)
    }
    fn list_entities(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        limit: u32,
    ) -> Result<Vec<crate::ListedRow>, StorageError> {
        self.inner.list_entities(kind, parent, limit)
    }
    fn entity_order(&self, key: EntityKey) -> Result<Option<(u64, u64)>, StorageError> {
        self.inner.entity_order(key)
    }
    fn entity_parent(&self, key: EntityKey) -> Result<Option<EntityKey>, StorageError> {
        self.inner.entity_parent(key)
    }
    fn visit_page_stamps(
        &self,
        kind: EntityKind,
        parent: Option<EntityKey>,
        scan: yomi_storage::PageScan,
        limit: u32,
        visit: &mut dyn FnMut(u64, u64, u64),
    ) -> Result<(), StorageError> {
        self.inner
            .visit_page_stamps(kind, parent, scan, limit, visit)
    }
    fn entity_row_into(
        &self,
        key: EntityKey,
        out: &mut Vec<u8>,
    ) -> Result<Option<u64>, StorageError> {
        let left = self.left.get();
        if left == 0 {
            return Err(StorageError::Io);
        }
        self.left.set(left - 1);
        self.inner.entity_row_into(key, out)
    }
}

fn check_variant(prep: &[PageRequest], req: PageRequest) {
    let mut rows = MemRows::new();
    fill(&mut rows, 40);
    let mut window = open();
    for step in prep {
        window.page(&rows, *step).expect("prep");
    }
    let before = snapshot(&window);
    let failing = FailRead {
        inner: &rows,
        left: core::cell::Cell::new(0),
    };
    let err = window.page(&failing, req);
    assert_eq!(err, Err(StorageError::Io));
    assert_eq!(snapshot(&window), before);

    let mut clean = open();
    for step in prep {
        clean.page(&rows, *step).expect("prep");
    }
    let expected = clean.page(&rows, req).expect("clean");
    let retry = window.page(&rows, req).expect("retry");
    assert_eq!(retry, expected);
    assert_eq!(snapshot(&window), snapshot(&clean));
}

#[test]
fn failed_page_reads_leave_every_variant_unchanged() {
    check_variant(&[], PageRequest::Latest { limit: 6 });
    check_variant(
        &[PageRequest::Latest { limit: 6 }],
        PageRequest::OlderThan {
            cursor: 35,
            limit: 6,
        },
    );
    check_variant(
        &[
            PageRequest::Latest { limit: 6 },
            PageRequest::OlderThan {
                cursor: 35,
                limit: 6,
            },
        ],
        PageRequest::NewerThan {
            cursor: 34,
            limit: 6,
        },
    );
    check_variant(
        &[PageRequest::Latest { limit: 6 }],
        PageRequest::AroundAnchor {
            anchor: key(LIST, 10),
            before: 2,
            after: 2,
        },
    );
}

#[test]
fn failed_older_page_still_follows_the_tail_on_the_next_drain() {
    let mut rows = MemRows::new();
    fill(&mut rows, 40);
    let mut engine = QueryEngine::new();
    let id = engine
        .subscribe(QuerySpec::Window {
            kind: LIST,
            parent: None,
            spec: spec(),
        })
        .expect("window");
    engine
        .page(id, &rows, PageRequest::Latest { limit: 6 })
        .expect("latest");
    let mut out = Vec::new();
    engine.drain_deltas(&rows, &mut out).expect("initial");
    assert_eq!(
        engine.painted_ids(id).expect("painted"),
        &[35, 36, 37, 38, 39, 40]
    );
    let failing = FailRead {
        inner: &rows,
        left: core::cell::Cell::new(0),
    };
    let err = engine.page(
        id,
        &failing,
        PageRequest::OlderThan {
            cursor: 35,
            limit: 6,
        },
    );
    assert_eq!(err, Err(StorageError::Io));
    engine.drain_deltas(&rows, &mut out).expect("failed drain");
    assert!(out.is_empty());
    rows.put_ranked(key(LIST, 41), None, 41, b"tail");
    engine.mark_dirty(&[key(LIST, 41)]);
    engine.drain_deltas(&rows, &mut out).expect("tail");
    assert_eq!(out.len(), 1);
    assert_eq!(
        engine.painted_ids(id).expect("painted"),
        &[36, 37, 38, 39, 40, 41]
    );
}
