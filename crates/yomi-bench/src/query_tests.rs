use yomi_core::DbOp;
use yomi_id::{EntityKey, EntityKind};
use yomi_prim::DirtyBitset;
use yomi_query::{MAX_QUERIES, QueryEngine, QuerySpec};

use crate::alloc::NoAllocGuard;

fn query_mark_dirty_mutation_site() {}

fn key(kind: u16, id: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(kind),
        local_raw: id,
    }
}

#[test]
fn mark_dirty_allocates_nothing() {
    let mut engine = QueryEngine::new();
    let half = MAX_QUERIES / 2;
    for i in 0..half {
        engine
            .subscribe(QuerySpec::List {
                kind: EntityKind(i as u16),
            })
            .unwrap();
        engine
            .subscribe(QuerySpec::Key {
                key: key(1_000, i as u64),
            })
            .unwrap();
    }
    let keys = [
        key(0, 1),
        key(7, 3),
        key(1_000, 0),
        key(1_000, 9),
        key(2_000, 1),
    ];
    let ops = [
        DbOp::Put {
            key: key(0, 1),
            bytes: b"a".to_vec(),
        },
        DbOp::Delete { key: key(1_000, 0) },
        DbOp::Put {
            key: key(2_000, 1),
            bytes: b"b".to_vec(),
        },
    ];
    let mut left = DirtyBitset::<4>::default();
    let mut right = DirtyBitset::<4>::default();
    left.mark(0);
    left.mark(255);
    right.mark(255);
    {
        let _guard = NoAllocGuard::new();
        query_mark_dirty_mutation_site();
        for _ in 0..500 {
            engine.mark_dirty(&keys);
            engine.note_ops(&ops);
            assert!(left.intersects(&right));
        }
    }
}
