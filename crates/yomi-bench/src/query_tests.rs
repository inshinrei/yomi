use yomi_core::DbOp;
use yomi_id::{EntityKey, EntityKind};
use yomi_query::{QueryEngine, QuerySpec};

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
    for i in 0..8 {
        engine
            .subscribe(QuerySpec::List {
                kind: EntityKind(1),
            })
            .unwrap();
        engine.subscribe(QuerySpec::Key { key: key(1, i) }).unwrap();
        engine
            .subscribe(QuerySpec::List {
                kind: EntityKind(2),
            })
            .unwrap();
    }
    let keys = [
        key(1, 0),
        key(1, 3),
        key(1, 99),
        key(2, 1),
        key(3, 1),
        key(9, 9),
    ];
    let ops = [
        DbOp::Put {
            key: key(1, 0),
            bytes: b"a".to_vec(),
        },
        DbOp::Delete { key: key(2, 1) },
        DbOp::Put {
            key: key(3, 7),
            bytes: b"b".to_vec(),
        },
    ];
    {
        let _guard = NoAllocGuard::new();
        query_mark_dirty_mutation_site();
        for _ in 0..500 {
            engine.mark_dirty(&keys);
            engine.note_ops(&ops);
        }
    }
}
