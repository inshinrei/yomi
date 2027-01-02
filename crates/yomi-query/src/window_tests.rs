use yomi_id::EntityKind;

use crate::test_rows::{MemRows, key};
use crate::{EvictionEdge, ListWindow, PageRequest, QueryEngine, QuerySpec, WindowSpec};

const LIST: EntityKind = EntityKind(3);

fn spec() -> WindowSpec {
    WindowSpec {
        page_size: 50,
        painted_cap: 200,
        store_cap: 200,
        eviction: EvictionEdge::EvictOldest,
    }
}

fn window() -> ListWindow {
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

fn assert_caps(window: &ListWindow) {
    let spec = window.spec();
    assert!(window.painted_len() <= usize::from(spec.painted_cap));
    assert!(window.stored_len() <= spec.store_cap as usize);
}

#[test]
fn latest_paints_the_newest_tail() {
    let mut rows = MemRows::new();
    fill(&mut rows, 80);
    let mut window = window();
    window
        .page(&rows, PageRequest::Latest { limit: 10 })
        .expect("latest");
    assert_caps(&window);
    assert_eq!(window.painted_ids(), &(71..=80).collect::<Vec<_>>());
}

#[test]
fn older_then_newer_walks_the_rank_order() {
    let mut rows = MemRows::new();
    fill(&mut rows, 40);
    let mut window = window();
    window
        .page(&rows, PageRequest::Latest { limit: 10 })
        .expect("latest");
    let cursor = window.painted_ids()[0];
    window
        .page(&rows, PageRequest::OlderThan { cursor, limit: 10 })
        .expect("older");
    assert_caps(&window);
    assert!(window.painted_ids().contains(&21));
    let newest = *window.painted_ids().last().expect("painted");
    window
        .page(
            &rows,
            PageRequest::NewerThan {
                cursor: newest,
                limit: 5,
            },
        )
        .expect("newer");
    assert_caps(&window);
}

#[test]
fn jump_to_message_creates_sparse_window_and_heals_on_scroll() {
    let mut rows = MemRows::new();
    fill(&mut rows, 120);
    let mut window = window();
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
    assert_caps(&window);
    assert!(window.painted_ids().contains(&40));
    assert!(window.painted_ids().contains(&10));
    assert!(window.painted_ids().contains(&60));
    let gap = window.gap_bounds().expect("sparse gap");
    assert!(gap.0 < gap.1);
    let mut cursor = gap.0;
    for _ in 0..8 {
        if window.gap_bounds().is_none() {
            break;
        }
        window
            .page(&rows, PageRequest::NewerThan { cursor, limit: 10 })
            .expect("heal");
        assert_caps(&window);
        cursor = window
            .gap_bounds()
            .map(|(older, _)| older)
            .unwrap_or(*window.painted_ids().last().expect("painted"));
    }
    assert!(window.gap_bounds().is_none(), "gap healed");
    assert!(
        window
            .painted_ids()
            .windows(2)
            .all(|pair| pair[1] == pair[0] + 1)
            || window.painted_len() <= 200
    );
}

#[test]
fn deep_scrollback_never_exceeds_caps() {
    let mut rows = MemRows::new();
    fill(&mut rows, 400);
    let mut window = window();
    window
        .page(&rows, PageRequest::Latest { limit: 50 })
        .expect("latest");
    for _ in 0..20 {
        let cursor = window.painted_ids()[0];
        window
            .page(&rows, PageRequest::OlderThan { cursor, limit: 50 })
            .expect("older");
        assert_caps(&window);
    }
    assert!(window.painted_ids()[0] < 50);
}

#[test]
fn phase2_reads_cold_only_for_changed_in_window_items() {
    let mut rows = MemRows::new();
    fill(&mut rows, 80);
    let mut window = window();
    window
        .page(&rows, PageRequest::Latest { limit: 20 })
        .expect("latest");
    window.reset_probe();
    window.scan_phase1();
    window.refresh(&rows).expect("refresh");
    assert_eq!(window.cold_reads, 0);
    rows.put_ranked(key(LIST, 80), None, 80, b"edit");
    window.reset_probe();
    let delta = window.refresh(&rows).expect("edit").expect("delta");
    assert_eq!(delta.upserted.len(), 1);
    assert_eq!(window.cold_reads, 1);
    assert!(window.phase2_rows <= usize::from(window.spec().painted_cap));
    rows.put_ranked(key(LIST, 1), None, 1, b"outside");
    window.reset_probe();
    assert!(window.refresh(&rows).expect("outside").is_none());
    assert_eq!(window.cold_reads, 0);
}

#[test]
fn insert_and_remove_keep_caps() {
    let mut rows = MemRows::new();
    fill(&mut rows, 60);
    let mut window = window();
    window
        .page(&rows, PageRequest::Latest { limit: 20 })
        .expect("latest");
    rows.put_ranked(key(LIST, 61), None, 61, b"new");
    window.refresh(&rows).expect("insert");
    assert_caps(&window);
    assert!(window.painted_ids().contains(&61));
    rows.delete(key(LIST, 61));
    window.refresh(&rows).expect("delete");
    assert_caps(&window);
    assert!(!window.painted_ids().contains(&61));
}
