use yomi_id::{EntityKey, EntityKind};
use yomi_storage::StorageError;

use crate::test_rows::{MemRows, key};
use crate::{EvictionEdge, ListWindow, PageRequest, QueryEngine, QueryRows, QuerySpec, WindowSpec};

const LIST: EntityKind = EntityKind(3);
const OTHER: EntityKind = EntityKind(9);

fn spec(page: u16, painted: u16, store: u32, eviction: EvictionEdge) -> WindowSpec {
    WindowSpec {
        page_size: page,
        painted_cap: painted,
        store_cap: store,
        eviction,
    }
}

fn open(parent: Option<EntityKey>, spec: WindowSpec) -> ListWindow {
    let mut engine = QueryEngine::new();
    let id = engine
        .subscribe(QuerySpec::Key { key: key(LIST, 1) })
        .expect("id");
    ListWindow::new(id, LIST, parent, spec)
}

fn fill(rows: &mut MemRows, n: u64) {
    for local in 1..=n {
        rows.put_ranked(key(LIST, local), None, local, b"m");
    }
}

#[test]
fn short_latest_jump_keeps_the_hole() {
    let mut rows = MemRows::new();
    fill(&mut rows, 120);
    let mut window = open(None, spec(50, 200, 200, EvictionEdge::EvictOldest));
    window
        .page(&rows, PageRequest::Latest { limit: 20 })
        .expect("latest");
    window
        .page(
            &rows,
            PageRequest::AroundAnchor {
                anchor: key(LIST, 40),
                before: 30,
                after: 20,
            },
        )
        .expect("jump");
    let gap = window.gap_bounds().expect("hole");
    assert!(gap.0 < gap.1);
    assert!(!window.painted_ids().contains(&80));
    assert!(window.painted_ids().contains(&40));
    assert!(window.painted_ids().contains(&120));
}

#[test]
fn deleted_gap_boundary_keeps_the_hole() {
    let mut rows = MemRows::new();
    fill(&mut rows, 120);
    let mut window = open(None, spec(50, 200, 200, EvictionEdge::EvictOldest));
    window
        .page(&rows, PageRequest::Latest { limit: 50 })
        .expect("latest");
    window
        .page(
            &rows,
            PageRequest::AroundAnchor {
                anchor: key(LIST, 40),
                before: 30,
                after: 20,
            },
        )
        .expect("jump");
    let (older_hi, newer_lo) = window.gap_bounds().expect("gap");
    rows.delete(key(LIST, older_hi));
    window.refresh(&rows).expect("refresh");
    let gap = window.gap_bounds().expect("gap survives");
    assert!(gap.0 < older_hi);
    assert_eq!(gap.1, newer_lo);
    assert!(!window.painted_ids().contains(&((older_hi + newer_lo) / 2)));
}

#[test]
fn foreign_kind_and_parent_anchors_are_rejected() {
    let mut rows = MemRows::new();
    let parent = key(EntityKind(1), 1);
    let other = key(EntityKind(1), 2);
    rows.put_ranked(key(LIST, 5), Some(parent), 5, b"a");
    rows.put_ranked(key(LIST, 9), Some(other), 9, b"b");
    rows.put_ranked(key(OTHER, 5), None, 5, b"c");
    let mut window = open(Some(parent), spec(50, 200, 200, EvictionEdge::EvictOldest));
    let kind_err = window.page(
        &rows,
        PageRequest::AroundAnchor {
            anchor: key(OTHER, 5),
            before: 1,
            after: 1,
        },
    );
    assert_eq!(kind_err, Err(StorageError::Constraint));
    let parent_err = window.page(
        &rows,
        PageRequest::AroundAnchor {
            anchor: key(LIST, 9),
            before: 1,
            after: 1,
        },
    );
    assert_eq!(parent_err, Err(StorageError::Constraint));
    assert!(!window.painted_ids().contains(&9));
}

#[test]
fn deleted_and_reranked_cursors_keep_paging() {
    let mut rows = MemRows::new();
    fill(&mut rows, 40);
    let mut window = open(None, spec(10, 40, 40, EvictionEdge::EvictOldest));
    window
        .page(&rows, PageRequest::Latest { limit: 10 })
        .expect("latest");
    let cursor = *window.painted_ids().first().expect("edge");
    rows.delete(key(LIST, cursor));
    window
        .page(&rows, PageRequest::OlderThan { cursor, limit: 5 })
        .expect("deleted cursor");
    assert!(window.painted_ids().iter().any(|id| *id < cursor));

    let mut rows = MemRows::new();
    fill(&mut rows, 40);
    let mut window = open(None, spec(10, 40, 40, EvictionEdge::EvictOldest));
    window
        .page(&rows, PageRequest::Latest { limit: 10 })
        .expect("latest");
    let cursor = *window.painted_ids().first().expect("edge");
    rows.put_ranked(key(LIST, cursor), None, 1, b"moved");
    window
        .page(&rows, PageRequest::OlderThan { cursor, limit: 5 })
        .expect("reranked cursor");
    assert!(window.painted_ids().contains(&(cursor - 1)));

    let mut window = open(None, spec(10, 40, 40, EvictionEdge::EvictOldest));
    let err = window.page(
        &rows,
        PageRequest::OlderThan {
            cursor: 999,
            limit: 5,
        },
    );
    assert_eq!(err, Err(StorageError::Constraint));
}

#[test]
fn newer_than_back_to_tail_restores_follow_latest() {
    let mut rows = MemRows::new();
    fill(&mut rows, 40);
    let mut window = open(None, spec(10, 40, 40, EvictionEdge::EvictOldest));
    window
        .page(&rows, PageRequest::Latest { limit: 10 })
        .expect("latest");
    let cursor = *window.painted_ids().first().expect("edge");
    window
        .page(&rows, PageRequest::OlderThan { cursor, limit: 10 })
        .expect("older");
    let newest = *window.painted_ids().last().expect("tail");
    window
        .page(
            &rows,
            PageRequest::NewerThan {
                cursor: newest,
                limit: 10,
            },
        )
        .expect("newer");
    rows.put_ranked(key(LIST, 41), None, 41, b"new");
    window.refresh(&rows).expect("refresh");
    assert!(window.painted_ids().contains(&41));
}

#[test]
fn eviction_edges_keep_exact_ids() {
    let mut rows = MemRows::new();
    fill(&mut rows, 20);
    let mut newest = open(None, spec(6, 6, 6, EvictionEdge::EvictNewestFirst));
    newest
        .page(&rows, PageRequest::Latest { limit: 6 })
        .expect("latest");
    let cursor = *newest.painted_ids().first().expect("edge");
    newest
        .page(&rows, PageRequest::OlderThan { cursor, limit: 4 })
        .expect("older");
    assert_eq!(newest.painted_ids(), &[11, 12, 13, 14, 15, 16]);

    let mut oldest = open(None, spec(6, 6, 6, EvictionEdge::EvictOldest));
    oldest
        .page(&rows, PageRequest::Latest { limit: 6 })
        .expect("latest");
    let cursor = *oldest.painted_ids().first().expect("edge");
    oldest
        .page(&rows, PageRequest::OlderThan { cursor, limit: 4 })
        .expect("older");
    let edge = *oldest.painted_ids().last().expect("edge");
    oldest
        .page(
            &rows,
            PageRequest::NewerThan {
                cursor: edge,
                limit: 4,
            },
        )
        .expect("newer");
    assert_eq!(oldest.painted_ids(), &[15, 16, 17, 18, 19, 20]);

    let mut trim = open(None, spec(2, 2, 6, EvictionEdge::EvictOldest));
    trim.page(&rows, PageRequest::Latest { limit: 2 })
        .expect("latest");
    let cursor = *trim.painted_ids().first().expect("edge");
    trim.page(&rows, PageRequest::OlderThan { cursor, limit: 2 })
        .expect("older");
    assert_eq!(trim.painted_ids(), &[17, 18]);
    let edge = *trim.painted_ids().last().expect("edge");
    trim.page(
        &rows,
        PageRequest::NewerThan {
            cursor: edge,
            limit: 2,
        },
    )
    .expect("newer");
    assert_eq!(trim.painted_ids(), &[19, 20]);
}

#[test]
fn window_drain_emits_inside_writes_and_page_deltas() {
    let mut rows = MemRows::new();
    fill(&mut rows, 30);
    let mut engine = QueryEngine::new();
    let id = engine
        .subscribe(QuerySpec::Window {
            kind: LIST,
            parent: None,
            spec: spec(10, 20, 20, EvictionEdge::EvictOldest),
        })
        .expect("window");
    let mut out = Vec::new();
    engine.drain_deltas(&rows, &mut out).expect("empty");
    assert!(out.is_empty());
    engine
        .page(id, &rows, PageRequest::Latest { limit: 10 })
        .expect("page");
    engine.drain_deltas(&rows, &mut out).expect("latest");
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].query_id, id);

    rows.put_ranked(key(LIST, 30), None, 30, b"edit");
    engine.mark_dirty(&[key(LIST, 30)]);
    engine.drain_deltas(&rows, &mut out).expect("inside");
    assert_eq!(out.len(), 1);

    rows.put_ranked(key(LIST, 1), None, 1, b"outside");
    engine.mark_dirty(&[key(LIST, 1)]);
    engine.drain_deltas(&rows, &mut out).expect("outside");
    assert!(out.is_empty());

    engine
        .page(
            id,
            &rows,
            PageRequest::AroundAnchor {
                anchor: key(LIST, 5),
                before: 2,
                after: 2,
            },
        )
        .expect("jump");
    engine.drain_deltas(&rows, &mut out).expect("jump drain");
    assert_eq!(out.len(), 1);
    engine
        .page(
            id,
            &rows,
            PageRequest::NewerThan {
                cursor: 7,
                limit: 4,
            },
        )
        .expect("scroll");
    engine.drain_deltas(&rows, &mut out).expect("scroll drain");
    assert_eq!(out.len(), 1);
}

#[test]
fn parent_window_ignores_foreign_parent_writes() {
    let mut rows = MemRows::new();
    let parent = key(EntityKind(1), 1);
    let other = key(EntityKind(1), 2);
    for local in 1..=8 {
        rows.put_ranked(key(LIST, local), Some(parent), local, b"a");
        rows.put_ranked(key(LIST, 100 + local), Some(other), local, b"b");
    }
    let mut engine = QueryEngine::new();
    let id = engine
        .subscribe(QuerySpec::Window {
            kind: LIST,
            parent: Some(parent),
            spec: spec(8, 8, 8, EvictionEdge::EvictOldest),
        })
        .expect("window");
    engine
        .page(id, &rows, PageRequest::Latest { limit: 8 })
        .expect("page");
    let mut out = Vec::new();
    engine.drain_deltas(&rows, &mut out).expect("load");
    rows.put_ranked(key(LIST, 101), Some(other), 1, b"edit");
    engine.note_applied(&[crate::AppliedOp {
        key: key(LIST, 101),
        write: yomi_core::ParentWrite::Set(other),
        previous: Some(other),
    }]);
    engine.drain_deltas(&rows, &mut out).expect("foreign");
    assert!(out.is_empty());
}

struct FailAfter<'a> {
    inner: &'a MemRows,
    left: core::cell::Cell<u32>,
}

impl QueryRows for FailAfter<'_> {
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
        let left = self.left.get();
        if left == 0 {
            return Err(StorageError::Corrupt);
        }
        self.left.set(left - 1);
        self.inner
            .visit_page_stamps(kind, parent, scan, limit, visit)
    }
}

#[test]
fn failed_window_drain_rolls_back_and_retry_emits_both() {
    let mut rows = MemRows::new();
    fill(&mut rows, 10);
    let mut engine = QueryEngine::new();
    let first = engine
        .subscribe(QuerySpec::Window {
            kind: LIST,
            parent: None,
            spec: spec(5, 5, 10, EvictionEdge::EvictOldest),
        })
        .expect("first");
    let second = engine
        .subscribe(QuerySpec::Window {
            kind: LIST,
            parent: None,
            spec: spec(5, 5, 10, EvictionEdge::EvictOldest),
        })
        .expect("second");
    engine
        .page(first, &rows, PageRequest::Latest { limit: 5 })
        .expect("page first");
    engine
        .page(second, &rows, PageRequest::Latest { limit: 5 })
        .expect("page second");
    let mut out = Vec::new();
    engine.drain_deltas(&rows, &mut out).expect("initial");
    assert_eq!(out.len(), 2);
    rows.put_ranked(key(LIST, 10), None, 10, b"edit");
    engine.mark_dirty(&[key(LIST, 10)]);
    let before_first = engine.version_of(first);
    let before_second = engine.version_of(second);
    let painted_first = engine.painted_ids(first).expect("painted").to_vec();
    let painted_second = engine.painted_ids(second).expect("painted").to_vec();
    let failing = FailAfter {
        inner: &rows,
        left: core::cell::Cell::new(1),
    };
    let err = engine.drain_deltas(&failing, &mut out);
    assert_eq!(err, Err(StorageError::Corrupt));
    assert!(out.is_empty());
    assert_eq!(engine.version_of(first), before_first);
    assert_eq!(engine.version_of(second), before_second);
    assert_eq!(engine.painted_ids(first).expect("painted"), painted_first);
    assert_eq!(engine.painted_ids(second).expect("painted"), painted_second);
    engine.drain_deltas(&rows, &mut out).expect("retry");
    assert_eq!(out.len(), 2);
    assert!(out.iter().any(|delta| delta.query_id == first));
    assert!(out.iter().any(|delta| delta.query_id == second));
    assert_eq!(engine.version_of(first), before_first.map(|v| v + 1));
    assert_eq!(engine.version_of(second), before_second.map(|v| v + 1));
}

#[derive(Debug, PartialEq, Eq)]
struct Snap {
    painted: Vec<u64>,
    stored: Vec<u64>,
    gap: Option<(u64, u64)>,
    follow_latest: bool,
    edge: EvictionEdge,
    version: u64,
}

fn snapshot(window: &ListWindow) -> Snap {
    let mut stored = window.table.keys_slice().to_vec();
    stored.sort_unstable();
    Snap {
        painted: window.painted_ids().to_vec(),
        stored,
        gap: window.gap_bounds(),
        follow_latest: window.follow_latest,
        edge: window.edge,
        version: window.version,
    }
}

#[test]
fn rejected_page_leaves_window_state_and_tail_follow() {
    let mut rows = MemRows::new();
    let parent = key(EntityKind(1), 1);
    let other = key(EntityKind(1), 2);
    for local in 1..=10 {
        rows.put_ranked(key(LIST, local), Some(parent), local, b"a");
    }
    rows.put_ranked(key(LIST, 99), Some(other), 99, b"b");
    let mut window = open(Some(parent), spec(10, 10, 20, EvictionEdge::EvictOldest));
    window
        .page(&rows, PageRequest::Latest { limit: 10 })
        .expect("latest");
    let before = snapshot(&window);
    let err = window.page(
        &rows,
        PageRequest::AroundAnchor {
            anchor: key(LIST, 99),
            before: 1,
            after: 1,
        },
    );
    assert_eq!(err, Err(StorageError::Constraint));
    assert_eq!(snapshot(&window), before);
    let err = window.page(
        &rows,
        PageRequest::OlderThan {
            cursor: 999,
            limit: 2,
        },
    );
    assert_eq!(err, Err(StorageError::Constraint));
    assert_eq!(snapshot(&window), before);
    let err = window.page(
        &rows,
        PageRequest::NewerThan {
            cursor: 999,
            limit: 2,
        },
    );
    assert_eq!(err, Err(StorageError::Constraint));
    assert_eq!(snapshot(&window), before);
    rows.put_ranked(key(LIST, 11), Some(parent), 11, b"tail");
    window.refresh(&rows).expect("refresh");
    assert!(window.painted_ids().contains(&11));
}
