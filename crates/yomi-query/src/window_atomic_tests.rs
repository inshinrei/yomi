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

struct FailProbe<'a> {
    inner: &'a MemRows,
}

impl QueryRows for FailProbe<'_> {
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
        if limit == 1 {
            return Err(StorageError::Io);
        }
        self.inner
            .visit_page_stamps(kind, parent, scan, limit, visit)
    }
    fn entity_row_into(
        &self,
        key: EntityKey,
        out: &mut Vec<u8>,
    ) -> Result<Option<u64>, StorageError> {
        self.inner.entity_row_into(key, out)
    }
}

fn gap_spec() -> WindowSpec {
    WindowSpec {
        page_size: 4,
        painted_cap: 10,
        store_cap: 10,
        eviction: EvictionEdge::EvictOldest,
    }
}

fn gapped() -> (MemRows, ListWindow) {
    let mut rows = MemRows::new();
    fill(&mut rows, 40);
    let mut engine = QueryEngine::new();
    let id = engine
        .subscribe(QuerySpec::Key { key: key(LIST, 1) })
        .expect("id");
    let mut window = ListWindow::new(id, LIST, None, gap_spec());
    window
        .page(&rows, PageRequest::Latest { limit: 4 })
        .expect("latest");
    window
        .page(
            &rows,
            PageRequest::AroundAnchor {
                anchor: key(LIST, 10),
                before: 2,
                after: 2,
            },
        )
        .expect("jump");
    assert!(window.gap_bounds().is_some());
    (rows, window)
}

fn check_probe(req: PageRequest) {
    let (rows, mut window) = gapped();
    let before = snapshot(&window);
    let err = window.page(&FailProbe { inner: &rows }, req);
    assert_eq!(err, Err(StorageError::Io));
    assert_eq!(snapshot(&window), before);
    let (_, mut clean) = gapped();
    let expected = clean.page(&rows, req).expect("clean");
    let retry = window.page(&rows, req).expect("retry");
    assert_eq!(retry, expected);
    assert_eq!(snapshot(&window), snapshot(&clean));
}

#[test]
fn failed_gap_and_tail_probes_leave_the_window_unchanged() {
    let (rows, window) = gapped();
    let (older, _) = window.gap_bounds().expect("gap");
    let newer = window.painted_ids().last().copied().expect("tail");
    let _ = rows;
    check_probe(PageRequest::OlderThan {
        cursor: older,
        limit: 2,
    });
    check_probe(PageRequest::NewerThan {
        cursor: newer,
        limit: 2,
    });
    check_probe(PageRequest::AroundAnchor {
        anchor: key(LIST, 20),
        before: 2,
        after: 2,
    });
    let mut rows = MemRows::new();
    fill(&mut rows, 40);
    let mut engine = QueryEngine::new();
    let id = engine
        .subscribe(QuerySpec::Key { key: key(LIST, 1) })
        .expect("id");
    let mut window = ListWindow::new(id, LIST, None, gap_spec());
    window
        .page(&rows, PageRequest::Latest { limit: 4 })
        .expect("latest");
    assert!(window.follow_latest);
    let before = snapshot(&window);
    let err = window.page(
        &FailProbe { inner: &rows },
        PageRequest::AroundAnchor {
            anchor: key(LIST, 10),
            before: 2,
            after: 2,
        },
    );
    assert_eq!(err, Err(StorageError::Io));
    assert_eq!(snapshot(&window), before);
    assert!(window.follow_latest);
}

fn cap_spec(eviction: EvictionEdge) -> WindowSpec {
    WindowSpec {
        page_size: 4,
        painted_cap: 8,
        store_cap: 8,
        eviction,
    }
}

fn open_cap(eviction: EvictionEdge) -> ListWindow {
    let mut engine = QueryEngine::new();
    let id = engine
        .subscribe(QuerySpec::Key { key: key(LIST, 1) })
        .expect("id");
    ListWindow::new(id, LIST, None, cap_spec(eviction))
}

fn stored_ids(window: &ListWindow) -> Vec<u64> {
    let mut ids = window.table.keys_slice().to_vec();
    ids.sort_unstable();
    ids
}

#[test]
fn planned_eviction_keeps_ids_and_gap_at_store_cap() {
    let mut rows = MemRows::new();
    fill(&mut rows, 40);

    let mut newest = open_cap(EvictionEdge::EvictNewestFirst);
    newest
        .page(&rows, PageRequest::Latest { limit: 4 })
        .expect("latest");
    newest
        .page(
            &rows,
            PageRequest::AroundAnchor {
                anchor: key(LIST, 10),
                before: 2,
                after: 2,
            },
        )
        .expect("jump");
    assert_eq!(newest.stored_len(), 8);
    let cursor = stored_ids(&newest)[0];
    newest
        .page(&rows, PageRequest::OlderThan { cursor, limit: 4 })
        .expect("older");
    assert_eq!(stored_ids(&newest), vec![4, 5, 6, 7, 8, 9, 10, 11]);
    assert_eq!(newest.gap_bounds(), None);

    let mut oldest = open_cap(EvictionEdge::EvictOldest);
    oldest
        .page(&rows, PageRequest::Latest { limit: 4 })
        .expect("latest");
    oldest
        .page(
            &rows,
            PageRequest::AroundAnchor {
                anchor: key(LIST, 10),
                before: 2,
                after: 2,
            },
        )
        .expect("jump");
    assert_eq!(oldest.stored_len(), 8);
    oldest
        .page(
            &rows,
            PageRequest::NewerThan {
                cursor: 12,
                limit: 4,
            },
        )
        .expect("newer");
    assert_eq!(stored_ids(&oldest), vec![13, 14, 15, 16, 37, 38, 39, 40]);
    assert_eq!(oldest.gap_bounds(), Some((16, 37)));
}
