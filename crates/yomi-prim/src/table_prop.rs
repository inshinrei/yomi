use alloc::vec::Vec;

use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;

use crate::policy::Full;
use crate::table::HotColdTable;
use crate::table_check::assert_invariants;

#[derive(Clone, Debug)]
enum Op {
    Insert { key: u16, hot: u32, cold: u32 },
    Remove { key: u16 },
    ReplaceOrReject,
}

struct Model {
    keys: Vec<u16>,
    hot: Vec<u32>,
    cold: Vec<u32>,
}

impl Model {
    fn new() -> Self {
        Self {
            keys: Vec::new(),
            hot: Vec::new(),
            cold: Vec::new(),
        }
    }

    fn find(&self, key: u16) -> Option<usize> {
        self.keys.iter().position(|found| *found == key)
    }
}

fn lookup_model(model: &Model, key: u16) -> Option<(u32, u32)> {
    let slot = model.find(key)?;
    Some((model.hot[slot], model.cold[slot]))
}

fn assert_matches(table: &HotColdTable<u16, u32, u32>, model: &Model) {
    assert_invariants(table);
    assert_eq!(table.len(), model.keys.len());
    for (slot, key) in table.keys_slice().iter().enumerate() {
        let model_slot = model.find(*key).expect("table key missing from model");
        assert_eq!(table.hot_slice()[slot], model.hot[model_slot]);
        assert_eq!(table.cold_slice()[slot], model.cold[model_slot]);
        assert_eq!(table.slot_of(key), Some(slot));
        assert_eq!(table.cold_at(slot), Some(&model.cold[model_slot]));
    }
    for key in 0..64u16 {
        match lookup_model(model, key) {
            Some((hot, cold)) => {
                assert_eq!(table.get_hot(&key), Some(&hot));
                assert_eq!(table.get_cold(&key), Some(&cold));
            }
            None => {
                assert_eq!(table.get_hot(&key), None);
                assert_eq!(table.slot_of(&key), None);
            }
        }
    }
}

fn apply_insert(
    table: &mut HotColdTable<u16, u32, u32>,
    model: &mut Model,
    key: u16,
    hot: u32,
    cold: u32,
    cap: usize,
) {
    let before_keys = table.keys_slice().to_vec();
    let before_hot = table.hot_slice().to_vec();
    let before_cold = table.cold_slice().to_vec();
    match table.insert(key, hot, cold) {
        Ok(None) => {
            assert!(model.find(key).is_none());
            assert!(model.keys.len() < cap);
            model.keys.push(key);
            model.hot.push(hot);
            model.cold.push(cold);
        }
        Ok(Some((old_hot, old_cold))) => {
            let slot = model.find(key).expect("replace of missing key");
            assert_eq!((old_hot, old_cold), (model.hot[slot], model.cold[slot]));
            model.hot[slot] = hot;
            model.cold[slot] = cold;
        }
        Err(Full((got_k, got_h, got_c))) => {
            assert_eq!((got_k, got_h, got_c), (key, hot, cold));
            assert!(model.find(key).is_none());
            assert_eq!(model.keys.len(), cap);
            assert_eq!(table.keys_slice(), before_keys.as_slice());
            assert_eq!(table.hot_slice(), before_hot.as_slice());
            assert_eq!(table.cold_slice(), before_cold.as_slice());
        }
    }
}

fn apply_remove(table: &mut HotColdTable<u16, u32, u32>, model: &mut Model, key: u16) {
    match (table.remove(&key), model.find(key)) {
        (None, None) => {}
        (Some((got_k, got_h, got_c)), Some(slot)) => {
            assert_eq!(got_k, key);
            assert_eq!(got_h, model.hot[slot]);
            assert_eq!(got_c, model.cold[slot]);
            model.keys.swap_remove(slot);
            model.hot.swap_remove(slot);
            model.cold.swap_remove(slot);
        }
        other => panic!("remove mismatch: {other:?}"),
    }
}

fn walk(cap: usize, ops: &[Op]) {
    let mut table = HotColdTable::with_capacity(cap);
    let mut model = Model::new();
    let buckets = table.index_buckets();
    for (step, op) in ops.iter().enumerate() {
        match *op {
            Op::Insert { key, hot, cold } => {
                apply_insert(&mut table, &mut model, key, hot, cold, cap);
            }
            Op::Remove { key } => apply_remove(&mut table, &mut model, key),
            Op::ReplaceOrReject => {
                if table.len() == cap && cap > 0 {
                    let live = table.keys_slice()[step % table.len()];
                    apply_insert(
                        &mut table,
                        &mut model,
                        live,
                        step as u32,
                        (step as u32).wrapping_add(9),
                        cap,
                    );
                    let fresh = 40 + (step as u16 % 8);
                    apply_insert(&mut table, &mut model, fresh, 1, 2, cap);
                }
            }
        }
        assert_eq!(table.index_buckets(), buckets);
        assert_matches(&table, &model);
    }
}

fn cases() -> u32 {
    if cfg!(miri) { 4 } else { 64 }
}

fn op_strategy() -> impl Strategy<Value = Op> {
    prop_oneof![
        (0u16..24, any::<u32>(), any::<u32>()).prop_map(|(key, hot, cold)| Op::Insert {
            key,
            hot,
            cold
        }),
        (0u16..24).prop_map(|key| Op::Remove { key }),
        Just(Op::ReplaceOrReject),
    ]
}

fn config() -> ProptestConfig {
    ProptestConfig {
        cases: cases(),
        max_shrink_iters: if cfg!(miri) { 0 } else { 1024 },
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn random_insert_remove_replace_holds_invariants(
        cap in 0usize..=16,
        ops in prop::collection::vec(op_strategy(), 1..if cfg!(miri) { 24 } else { 96 }),
    ) {
        walk(cap, &ops);
    }
}
