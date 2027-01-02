use core::hash::{Hash, Hasher};

use crate::hash::hash_one;
use crate::index::bucket_count;
use crate::policy::Full;
use crate::table::HotColdTable;
use crate::table_check::{Rng, assert_invariants};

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

#[test]
fn colliding_random_walk_covers_probe_and_shift() {
    let cap = 8usize;
    let tag = wrap_tag(cap);
    let steps = if cfg!(miri) { 48 } else { 200 };
    let mut table = HotColdTable::with_capacity(cap);
    let mut rng = Rng::new(0x51F7);
    let buckets = table.index_buckets();
    for step in 0..steps {
        let id = rng.usize(12) as u16;
        let key = Collide { id, tag };
        match rng.usize(3) {
            0 => {
                let _ = table.insert(key, step as u16, (step as u16).wrapping_add(1));
            }
            1 => {
                let _ = table.remove(&key);
            }
            _ => {
                if table.len() == cap {
                    let live = table.keys_slice()[rng.usize(table.len())];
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
