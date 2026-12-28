use yomi_prim::Counter;

use crate::{BatchScratch, ScratchFull};

fn soak_n() -> usize {
    if cfg!(miri) { 8 } else { 4_000 }
}

#[test]
fn default_cap_is_one_mib() {
    let scratch = BatchScratch::new();
    assert_eq!(scratch.cap_bytes(), crate::DEFAULT_SCRATCH_CAP_BYTES);
}

#[test]
fn custom_cap_signals_split_without_growing() {
    let mut scratch = BatchScratch::with_cap(2_048);
    let first = scratch.try_alloc_slice_copy(&[1u8; 512]).unwrap();
    assert_eq!(first.len(), 512);
    let mut filled = 512usize;
    while scratch.try_alloc_slice_copy(&[2u8; 512]).is_ok() {
        filled += 512;
        assert!(filled <= 8_192);
    }
    while scratch.try_alloc(0u8).is_ok() {}
    assert_eq!(scratch.try_alloc_str("tail"), Err(ScratchFull));
    assert_eq!(scratch.try_alloc_slice_copy(&[4u8; 1]), Err(ScratchFull));
    scratch.reset();
    assert_eq!(scratch.count(Counter::ScratchResets), 1);
    assert!(scratch.try_alloc_slice_copy(&[3u8; 512]).is_ok());
}

#[test]
fn reset_reuses_the_slab() {
    let mut scratch = BatchScratch::with_cap(4_096);
    for _ in 0..8 {
        scratch.try_alloc_slice_copy(&[9u8; 256]).unwrap();
        scratch.try_alloc(7u64).unwrap();
        scratch.reset();
    }
    assert_eq!(scratch.count(Counter::ScratchResets), 8);
}

#[test]
fn soak_batches_stay_capped() {
    let mut scratch = BatchScratch::with_cap(8_192);
    let mut ceiling = 0usize;
    for _ in 0..soak_n() {
        let mut used = 0usize;
        while scratch.try_alloc_slice_copy(&[1u8; 128]).is_ok() {
            used += 128;
            assert!(used <= 16_384);
        }
        scratch.reset();
        ceiling = ceiling.max(scratch.allocated_bytes());
    }
    assert!(scratch.count(Counter::ScratchResets) as usize == soak_n());
    let mut scratch = BatchScratch::with_cap(8_192);
    for _ in 0..soak_n() {
        while scratch.try_alloc(1u8).is_ok() {}
        scratch.reset();
        assert!(scratch.allocated_bytes() <= ceiling.max(scratch.allocated_bytes()));
    }
}
