use yomi_id::EntityKind;

use crate::test_rows::{MemRows, key};
use crate::{EvictionEdge, ListWindow, PageRequest, QueryEngine, QuerySpec, WindowSpec};

const LIST: EntityKind = EntityKind(3);

fn spec(store: u32) -> WindowSpec {
    WindowSpec {
        page_size: 4,
        painted_cap: 20,
        store_cap: store,
        eviction: EvictionEdge::EvictOldest,
    }
}

fn open(store: u32) -> ListWindow {
    let mut engine = QueryEngine::new();
    let id = engine
        .subscribe(QuerySpec::Key { key: key(LIST, 1) })
        .expect("id");
    ListWindow::new(id, LIST, None, spec(store))
}

fn fill_ranked(rows: &mut MemRows, rank_of: impl Fn(u64) -> u64) {
    for local in 1..=40 {
        rows.put_ranked(key(LIST, local), None, rank_of(local), b"m");
    }
}

fn sparse(rank_of: impl Fn(u64) -> u64, store: u32) -> (MemRows, ListWindow) {
    let mut rows = MemRows::new();
    fill_ranked(&mut rows, rank_of);
    let mut window = open(store);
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
    assert_eq!(window.gap_bounds(), Some((12, 37)));
    (rows, window)
}

fn stored_ids(window: &ListWindow) -> Vec<u64> {
    let mut ids = window.table.keys_slice().to_vec();
    ids.sort_unstable();
    ids
}

fn heal_from_newer(rank_of: impl Fn(u64) -> u64) {
    let (rows, mut window) = sparse(rank_of, 20);
    window
        .page(
            &rows,
            PageRequest::OlderThan {
                cursor: 37,
                limit: 3,
            },
        )
        .expect("partial");
    assert_eq!(window.gap_bounds(), Some((12, 34)));
    assert!(!window.painted_ids().contains(&20));
    assert!(window.painted_ids().contains(&34));
    assert!(window.painted_ids().contains(&12));
}

#[test]
fn older_than_from_the_newer_gap_edge_keeps_the_gap() {
    heal_from_newer(|local| local);
}

#[test]
fn older_than_from_the_newer_gap_edge_keeps_rank_ties() {
    heal_from_newer(|_| 5);
}

#[test]
fn older_than_from_the_newer_gap_edge_keeps_high_ranks() {
    heal_from_newer(|local| local | (1 << 63));
}

#[test]
fn repeated_older_than_clears_the_gap_only_when_the_islands_meet() {
    let (rows, mut window) = sparse(|local| local, 40);
    let mut cursor = 37;
    for _ in 0..8 {
        if window.gap_bounds().is_none() {
            break;
        }
        window
            .page(&rows, PageRequest::OlderThan { cursor, limit: 3 })
            .expect("older");
        if let Some((older, newer)) = window.gap_bounds() {
            assert_eq!(older, 12);
            assert!(newer > 13);
            cursor = newer;
        }
    }
    assert_eq!(window.gap_bounds(), None);
    assert!(window.painted_ids().contains(&13));
    assert!(
        window
            .painted_ids()
            .windows(2)
            .all(|pair| pair[1] == pair[0] + 1)
    );
}

#[test]
fn refresh_after_a_partial_newer_heal_keeps_the_newer_island() {
    let (rows, mut window) = sparse(|local| local, 20);
    window
        .page(
            &rows,
            PageRequest::OlderThan {
                cursor: 37,
                limit: 3,
            },
        )
        .expect("partial");
    window.refresh(&rows).expect("refresh");
    assert_eq!(window.gap_bounds(), Some((12, 34)));
    let stored = stored_ids(&window);
    assert!(stored.contains(&37));
    assert!(stored.contains(&40));
    assert!(!stored.contains(&20));
    assert_eq!(stored, vec![8, 9, 10, 11, 12, 34, 35, 36, 37, 38, 39, 40]);
}

#[test]
fn recompute_gap_keeps_both_partial_heals() {
    let (rows, mut window) = sparse(|local| local, 20);
    window
        .page(
            &rows,
            PageRequest::OlderThan {
                cursor: 37,
                limit: 3,
            },
        )
        .expect("newer side");
    window.refresh(&rows).expect("recompute newer");
    assert_eq!(window.gap_bounds(), Some((12, 34)));

    let (rows, mut window) = sparse(|local| local, 20);
    window
        .page(
            &rows,
            PageRequest::NewerThan {
                cursor: 12,
                limit: 3,
            },
        )
        .expect("older side");
    assert_eq!(window.gap_bounds(), Some((15, 37)));
    window.refresh(&rows).expect("recompute older");
    assert_eq!(window.gap_bounds(), Some((15, 37)));
    assert!(!window.painted_ids().contains(&20));

    let (rows, mut window) = sparse(|local| local, 20);
    window
        .page(
            &rows,
            PageRequest::OlderThan {
                cursor: 36,
                limit: 3,
            },
        )
        .expect("hole cursor");
    window
        .refresh(&rows)
        .expect("recompute with stored hole rows");
    assert_eq!(window.gap_bounds(), Some((12, 37)));
    assert!(!window.painted_ids().contains(&34));
}
