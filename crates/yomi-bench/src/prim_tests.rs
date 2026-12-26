use yomi_prim::{
    BatchingQueue, CancelGen, CoalescingQueue, DirtyBitset, FairScheduler, Lane, LocalSpsc,
    TokenBucket,
};

use crate::alloc::{AllocTag, NoAllocGuard};

#[test]
fn idle_spares_cover_1024_new_keys() {
    let mut queue = CoalescingQueue::with_capacity(1025);
    for key in 0..1025 {
        assert_eq!(queue.put(key, key), Ok(false));
    }
    for _ in 0..1025 {
        assert!(queue.pop().is_some());
    }
    let before = AllocTag::Ours.count();
    for key in 0..1024 {
        assert_eq!(queue.put(key + 10_000, key), Ok(false));
    }
    assert_eq!(AllocTag::Ours.count(), before);
    assert_eq!(queue.put(99_999, 1), Ok(false));
    assert!(AllocTag::Ours.count() > before);
}

#[test]
fn existing_key_put_allocates_nothing() {
    let mut queue = CoalescingQueue::with_capacity(8);
    assert_eq!(queue.put(1, 1), Ok(false));
    {
        let _guard = NoAllocGuard::new();
        for _ in 0..100 {
            assert_eq!(queue.put(1, 2), Ok(true));
        }
    }
    assert_eq!(queue.pop(), Some((1, 2)));
}

#[test]
fn fair_push_reuses_reserved_slots() {
    let mut sched = FairScheduler::new([2, 2, 2, 2], [1, 1, 1, 1]);
    let _guard = NoAllocGuard::new();
    assert!(sched.push(Lane::P0Interactive, 1).is_ok());
    assert!(sched.push(Lane::P0Interactive, 2).is_ok());
    assert!(sched.pop().is_some());
    assert!(sched.pop().is_some());
    assert!(sched.push(Lane::P0Interactive, 3).is_ok());
    assert!(sched.push(Lane::P0Interactive, 4).is_ok());
}

#[test]
fn mark_allocates_nothing() {
    let mut bits = DirtyBitset::<4>::default();
    {
        let _guard = NoAllocGuard::new();
        for bit in 0..64 {
            bits.mark(bit);
        }
    }
    assert_eq!(bits.iter_ones().count(), 64);
}

#[test]
fn intersects_allocates_nothing() {
    let mut left = DirtyBitset::<4>::default();
    let mut right = DirtyBitset::<4>::default();
    left.mark(1);
    right.mark(1);
    let _guard = NoAllocGuard::new();
    assert!(left.intersects(&right));
}

#[test]
fn cancel_next_allocates_nothing() {
    let mut counter = CancelGen::default();
    let _guard = NoAllocGuard::new();
    let current = counter.next();
    assert!(current.is_current(counter));
}

#[test]
fn try_take_allocates_nothing() {
    let mut bucket = TokenBucket::new(10, 1000, 0);
    let _guard = NoAllocGuard::new();
    assert_eq!(bucket.try_take(1, 0), Ok(()));
}

#[test]
fn local_push_pop_allocates_nothing() {
    let mut ring = LocalSpsc::with_capacity_pow2(4);
    let _guard = NoAllocGuard::new();
    assert!(ring.push(1).is_ok());
    assert_eq!(ring.pop(), Some(1));
}

#[test]
fn batch_import_is_linked() {
    let mut queue = BatchingQueue::new(1, 1, 1);
    assert_eq!(queue.push(1u8, 1, 0), Ok(true));
}
