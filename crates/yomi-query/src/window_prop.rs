use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;
use yomi_id::EntityKind;

use crate::test_rows::{MemRows, key};
use crate::{EvictionEdge, ListWindow, PageRequest, QueryEngine, QuerySpec, WindowSpec};

const LIST: EntityKind = EntityKind(3);

#[derive(Clone, Debug)]
enum Op {
    Latest {
        limit: u16,
    },
    Older {
        limit: u16,
    },
    Newer {
        limit: u16,
    },
    Around {
        anchor: u64,
        before: u16,
        after: u16,
    },
    Insert {
        local: u64,
    },
    Remove {
        local: u64,
    },
}

fn op_strategy() -> impl Strategy<Value = Op> {
    prop_oneof![
        (1u16..20).prop_map(|limit| Op::Latest { limit }),
        (1u16..20).prop_map(|limit| Op::Older { limit }),
        (1u16..20).prop_map(|limit| Op::Newer { limit }),
        (1u64..80, 0u16..8, 0u16..8).prop_map(|(anchor, before, after)| Op::Around {
            anchor,
            before,
            after
        }),
        (1u64..90).prop_map(|local| Op::Insert { local }),
        (1u64..90).prop_map(|local| Op::Remove { local }),
    ]
}

fn config() -> ProptestConfig {
    ProptestConfig {
        cases: if cfg!(miri) { 4 } else { 32 },
        max_shrink_iters: if cfg!(miri) { 0 } else { 64 },
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

fn assert_caps(window: &ListWindow) {
    let spec = window.spec();
    assert!(window.painted_len() <= usize::from(spec.painted_cap));
    assert!(window.stored_len() <= spec.store_cap as usize);
}

proptest! {
    #![proptest_config(config())]
    #[test]
    fn random_pages_and_writes_never_exceed_caps(ops in prop::collection::vec(op_strategy(), 1..24)) {
        let mut engine = QueryEngine::new();
        let id = engine
            .subscribe(QuerySpec::Key { key: key(LIST, 1) })
            .expect("id");
        let spec = WindowSpec {
            page_size: 8,
            painted_cap: 16,
            store_cap: 24,
            eviction: EvictionEdge::EvictOldest,
        };
        let mut window = ListWindow::new(id, LIST, None, spec);
        let mut rows = MemRows::new();
        for local in 1..=40 {
            rows.put_ranked(key(LIST, local), None, local, b"m");
        }
        window.page(&rows, PageRequest::Latest { limit: 8 }).expect("seed");
        assert_caps(&window);
        for op in ops {
            match op {
                Op::Latest { limit } => {
                    window.page(&rows, PageRequest::Latest { limit }).expect("latest");
                }
                Op::Older { limit } => {
                    if let Some(&cursor) = window.painted_ids().first() {
                        window
                            .page(&rows, PageRequest::OlderThan { cursor, limit })
                            .expect("older");
                    }
                }
                Op::Newer { limit } => {
                    if let Some(&cursor) = window.painted_ids().last() {
                        window
                            .page(&rows, PageRequest::NewerThan { cursor, limit })
                            .expect("newer");
                    }
                }
                Op::Around { anchor, before, after } => {
                    window
                        .page(
                            &rows,
                            PageRequest::AroundAnchor {
                                anchor: key(LIST, anchor),
                                before,
                                after,
                            },
                        )
                        .expect("around");
                }
                Op::Insert { local } => {
                    rows.put_ranked(key(LIST, local), None, local, b"n");
                    window.refresh(&rows).expect("insert");
                }
                Op::Remove { local } => {
                    rows.delete(key(LIST, local));
                    window.refresh(&rows).expect("remove");
                }
            }
            assert_caps(&window);
        }
    }
}
