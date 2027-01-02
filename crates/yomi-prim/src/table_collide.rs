use core::hash::{Hash, Hasher};

use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;

use crate::hash::hash_one;
use crate::index::bucket_count;
use crate::policy::Full;
use crate::table::HotColdTable;
use crate::table_check::assert_invariants;

/// All values with the same `tag` hash equal, so probes form one run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Collide {
    id: u16,
    tag: u8,
}

impl Hash for Collide {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.tag.hash(state);
    }
}

fn wrap_tag(max_entries: usize) -> u8 {
    let buckets = bucket_count(max_entries);
    let mask = buckets - 1;
    for tag in 0..=255u8 {
        let home = (hash_one(&Collide { id: 0, tag }) as usize) & mask;
        // At least two occupied slots after the wrap, so a middle delete sits past the end.
        if home + max_entries >= buckets + 2 {
            return tag;
        }
    }
    panic!("no colliding tag wraps the bucket array");
}

fn fill_wrap_run(max_entries: usize) -> (HotColdTable<Collide, u16, u16>, u8) {
    let tag = wrap_tag(max_entries);
    let mut table = HotColdTable::with_capacity(max_entries);
    for id in 0..max_entries as u16 {
        assert_eq!(table.insert(Collide { id, tag }, id, id + 100), Ok(None));
    }
    (table, tag)
}

#[test]
fn colliding_run_wraps_and_survives_middle_delete() {
    let max_entries = 8;
    let (mut table, tag) = fill_wrap_run(max_entries);
    let buckets = table.index_buckets();
    let mask = buckets - 1;
    let home = (hash_one(&Collide { id: 0, tag }) as usize) & mask;
    assert!(home + max_entries > buckets);
    assert_invariants(&table);

    // Delete a key whose probe slot sits after the wrap, in the middle of the run.
    let wrap_id = (buckets - home) as u16;
    assert!(wrap_id > 0 && (wrap_id as usize) + 1 < max_entries);
    let victim = Collide { id: wrap_id, tag };
    assert_eq!(
        table.remove(&victim),
        Some((victim, wrap_id, wrap_id + 100))
    );
    assert_invariants(&table);
    for id in 0..max_entries as u16 {
        let key = Collide { id, tag };
        if id == wrap_id {
            assert_eq!(table.slot_of(&key), None);
        } else {
            assert_eq!(table.get_hot(&key), Some(&id));
            assert_eq!(table.get_cold(&key), Some(&(id + 100)));
        }
    }

    assert_eq!(table.insert(Collide { id: 99, tag }, 1, 2), Ok(None));
    assert_eq!(
        table.insert(Collide { id: 100, tag }, 3, 4),
        Err(Full((Collide { id: 100, tag }, 3, 4)))
    );
    assert_invariants(&table);
}

#[derive(Clone, Debug)]
enum CollideOp {
    Insert { id: u16, hot: u16, cold: u16 },
    Remove { id: u16 },
    ReplaceOrReject,
}

fn collide_walk(ops: &[CollideOp]) {
    let cap = 8usize;
    let tag = wrap_tag(cap);
    let mut table = HotColdTable::with_capacity(cap);
    let buckets = table.index_buckets();
    for (step, op) in ops.iter().enumerate() {
        match *op {
            CollideOp::Insert { id, hot, cold } => {
                let _ = table.insert(Collide { id, tag }, hot, cold);
            }
            CollideOp::Remove { id } => {
                let _ = table.remove(&Collide { id, tag });
            }
            CollideOp::ReplaceOrReject => {
                if table.len() == cap {
                    let live = table.keys_slice()[step % table.len()];
                    assert!(table.insert(live, 7, 8).is_ok());
                    let fresh = Collide { id: 20, tag };
                    let before = table.len();
                    assert_eq!(table.insert(fresh, 9, 10), Err(Full((fresh, 9, 10))));
                    assert_eq!(table.len(), before);
                }
            }
        }
        assert_eq!(table.index_buckets(), buckets);
        assert_invariants(&table);
        for slot in 0..table.len() {
            let key = table.keys_slice()[slot];
            assert_eq!(table.cold_at(slot), table.get_cold(&key));
        }
    }
}

fn collide_op() -> impl Strategy<Value = CollideOp> {
    prop_oneof![
        (0u16..12, any::<u16>(), any::<u16>()).prop_map(|(id, hot, cold)| CollideOp::Insert {
            id,
            hot,
            cold
        }),
        (0u16..12).prop_map(|id| CollideOp::Remove { id }),
        Just(CollideOp::ReplaceOrReject),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: if cfg!(miri) { 4 } else { 64 },
        max_shrink_iters: if cfg!(miri) { 0 } else { 1024 },
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn colliding_random_walk_covers_probe_and_shift(
        ops in prop::collection::vec(collide_op(), 1..if cfg!(miri) { 24 } else { 96 }),
    ) {
        collide_walk(&ops);
    }
}
