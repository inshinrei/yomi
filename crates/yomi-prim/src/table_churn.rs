use crate::table::HotColdTable;
use crate::table_check::assert_invariants;

fn churn(entries: usize, cycles: usize) {
    let mut table = HotColdTable::with_capacity(entries);
    for key in 0..entries as u64 {
        assert_eq!(table.insert(key, key as u32, key as u32 + 1), Ok(None));
    }
    let caps = table.backing_caps();
    let buckets = table.index_buckets();
    let mut next = entries as u64;
    for cycle in 0..cycles {
        let slot = cycle % table.len();
        let victim = table.keys_slice()[slot];
        assert!(table.remove(&victim).is_some());
        assert_eq!(table.insert(next, next as u32, next as u32 + 1), Ok(None));
        next = next.wrapping_add(1);
        assert_eq!(table.len(), entries);
        assert_eq!(table.backing_caps(), caps);
        assert_eq!(table.index_buckets(), buckets);
        assert_eq!(table.index_occupied(), table.index_len());
    }
    assert_invariants(&table);
}

#[test]
fn churn_at_cap_keeps_backing_capacity() {
    if cfg!(miri) {
        // Smaller miri variant: the 5_000 × 50_000 and 200 × 10_000 counts are gated off.
        churn(32, 64);
        churn(16, 48);
    } else {
        churn(5_000, 50_000);
        churn(200, 10_000);
    }
}
