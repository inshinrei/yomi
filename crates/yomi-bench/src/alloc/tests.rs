use super::{AllocTag, NoAllocGuard, guard_noted};
use std::alloc::{Layout, alloc, dealloc};
use std::cell::RefCell;
use std::mem::size_of;
use std::panic::catch_unwind;

fn mutation_site() {}

fn payload_text(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("")
}

#[test]
fn guarded_path_stays_quiet() {
    let _guard = NoAllocGuard::new();
    mutation_site();
}

#[test]
fn guarded_region_leaves_ours_count_unchanged() {
    let before = AllocTag::Ours.count();
    let bytes = AllocTag::Ours.live_bytes();
    {
        let _guard = NoAllocGuard::new();
        let _value = 1u64.wrapping_add(2);
        assert_eq!(AllocTag::Ours.count(), before);
        assert_eq!(AllocTag::Ours.live_bytes(), bytes);
    }
}

#[test]
fn ours_box_trips_guard() {
    let caught = catch_unwind(|| {
        let _guard = NoAllocGuard::new();
        let _boxed = Box::new(1u32);
    });
    assert_eq!(caught.is_err(), cfg!(debug_assertions));
}

#[test]
fn other_tags_do_not_trip_guard() {
    let tags = [
        AllocTag::Scratch,
        AllocTag::Storage,
        AllocTag::Wire,
        AllocTag::Host,
    ];
    for tag in tags {
        let ours_count = AllocTag::Ours.count();
        let ours_bytes = AllocTag::Ours.live_bytes();
        let tag_count = tag.count();
        let tag_bytes = tag.live_bytes();
        {
            let _guard = NoAllocGuard::new();
            let boxed = tag.with(|| Box::new(1u32));
            assert_eq!(
                tag.live_bytes(),
                tag_bytes.wrapping_add(size_of::<u32>() as u64)
            );
            assert_eq!(AllocTag::Ours.count(), ours_count);
            assert_eq!(AllocTag::Ours.live_bytes(), ours_bytes);
            drop(boxed);
            assert_eq!(tag.live_bytes(), tag_bytes);
        }
        assert_eq!(tag.count(), tag_count + 1);
        assert_eq!(AllocTag::Ours.count(), ours_count);
        assert_eq!(AllocTag::Ours.live_bytes(), ours_bytes);
    }
}

#[test]
fn grown_vec_returns_its_live_bytes() {
    let before = AllocTag::Wire.live_bytes();
    let allocs = AllocTag::Wire.count();
    AllocTag::Wire.with(|| {
        let mut values = Vec::<u64>::with_capacity(1);
        values.extend([1, 2]);
        assert!(AllocTag::Wire.count() > allocs);
        drop(values);
    });
    assert_eq!(AllocTag::Wire.live_bytes(), before);
}

#[test]
fn aligned_box_keeps_alignment_and_bytes() {
    #[repr(align(64))]
    struct Aligned(u8);

    let before = AllocTag::Ours.live_bytes();
    let boxed = Box::new(Aligned(1));
    assert_eq!(boxed.0, 1);
    assert_eq!(std::ptr::from_ref(&*boxed).addr() % 64, 0);
    assert_eq!(
        AllocTag::Ours.live_bytes(),
        before.wrapping_add(size_of::<Aligned>() as u64)
    );
    drop(boxed);
    assert_eq!(AllocTag::Ours.live_bytes(), before);
}

#[test]
#[allow(unsafe_code)]
fn prefix_keeps_alignment_and_live_bytes() {
    for align in [1usize, 2, 4, 8, 16, 32, 64] {
        let layout = Layout::from_size_align(3, align).unwrap();
        let before = AllocTag::Ours.live_bytes();
        let ptr = unsafe { alloc(layout) };
        assert!(!ptr.is_null());
        assert_eq!(ptr.addr() % align, 0);
        assert_eq!(AllocTag::Ours.live_bytes(), before + 3);
        unsafe { dealloc(ptr, layout) };
        assert_eq!(AllocTag::Ours.live_bytes(), before);
    }
}

#[test]
#[allow(unsafe_code)]
fn cross_thread_free_restores_the_allocating_thread() {
    let before = AllocTag::Ours.live_bytes();
    let boxed = Box::new([0u8; 100]);
    assert_eq!(AllocTag::Ours.live_bytes(), before + 100);
    let addr = Box::into_raw(boxed).expose_provenance();
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                let start = AllocTag::Ours.live_bytes();
                let ptr = std::ptr::with_exposed_provenance_mut::<[u8; 100]>(addr);
                unsafe { drop(Box::from_raw(ptr)) };
                assert_eq!(AllocTag::Ours.live_bytes(), start);
            })
            .join()
            .unwrap();
    });
    assert_eq!(AllocTag::Ours.live_bytes(), before);
}

#[test]
fn other_thread_alloc_does_not_trip_guard() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let ready = AtomicBool::new(false);
    let go = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            ready.store(true, Ordering::Release);
            while !go.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
            let _boxed = Box::new(1u32);
            done.store(true, Ordering::Release);
        });
        while !ready.load(Ordering::Acquire) {
            std::hint::spin_loop();
        }
        let _guard = NoAllocGuard::new();
        go.store(true, Ordering::Release);
        while !done.load(Ordering::Acquire) {
            std::hint::spin_loop();
        }
    });
}

#[test]
fn tag_restores_after_panic() {
    let caught = catch_unwind(std::panic::AssertUnwindSafe(|| {
        AllocTag::Host.with(|| panic!("tagged body"));
    }));
    assert!(caught.is_err());
    let before = AllocTag::Ours.count();
    let host = AllocTag::Host.count();
    let _boxed = Box::new(1u32);
    assert_eq!(AllocTag::Ours.count(), before + 1);
    assert_eq!(AllocTag::Host.count(), host);
}

#[test]
fn panic_inside_guard_is_one_panic() {
    let caught = catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = NoAllocGuard::new();
        panic!("inside");
    }));
    assert!(caught.is_err());
    assert!(!guard_noted());
}

#[test]
fn joined_threads_do_not_share_the_observers_slot() {
    use std::sync::atomic::{AtomicBool, Ordering};
    std::thread::scope(|scope| {
        for _ in 0..130 {
            scope.spawn(|| drop(Box::new(1u32))).join().unwrap();
        }
    });
    let ready = AtomicBool::new(false);
    let go = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    let intruder_counted = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            ready.store(true, Ordering::Release);
            while !go.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
            let start = AllocTag::Ours.count();
            drop(Box::new(1u32));
            intruder_counted.store(AllocTag::Ours.count() == start + 1, Ordering::Release);
            done.store(true, Ordering::Release);
        });
        scope.spawn(|| {
            while !ready.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
            let before = AllocTag::Ours.count();
            let _guard = NoAllocGuard::new();
            go.store(true, Ordering::Release);
            while !done.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
            assert_eq!(AllocTag::Ours.count(), before);
        });
    });
    assert!(intruder_counted.load(Ordering::Acquire));
}

#[test]
#[allow(unsafe_code)]
fn abandoned_slot_stays_put_until_its_bytes_are_freed() {
    let addr = std::thread::scope(|scope| {
        scope
            .spawn(|| Box::into_raw(Box::new([0u8; 32])).expose_provenance())
            .join()
            .unwrap()
    });
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                let before = AllocTag::Ours.live_bytes();
                let ptr = std::ptr::with_exposed_provenance_mut::<[u8; 32]>(addr);
                unsafe { drop(Box::from_raw(ptr)) };
                assert_eq!(AllocTag::Ours.live_bytes(), before);
            })
            .join()
            .unwrap();
    });
}

struct AllocOnDrop;

impl Drop for AllocOnDrop {
    fn drop(&mut self) {
        drop(Box::new(1u32));
    }
}

#[test]
fn early_thread_local_drop_does_not_leak_a_slot() {
    thread_local! {
        static EARLY: RefCell<Option<AllocOnDrop>> = const { RefCell::new(None) };
    }
    std::thread::scope(|scope| {
        for _ in 0..300 {
            scope
                .spawn(|| {
                    EARLY.with(|_| {});
                    drop(Box::new(1u32));
                    EARLY.with(|slot| *slot.borrow_mut() = Some(AllocOnDrop));
                })
                .join()
                .unwrap();
        }
    });
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let start = AllocTag::Ours.count();
                drop(Box::new(1u32));
                assert_eq!(AllocTag::Ours.count(), start + 1);
            })
            .join()
            .unwrap();
    });
}

#[test]
fn thread_local_free_after_release_returns_the_slot() {
    thread_local! {
        static HELD: RefCell<Option<Box<u32>>> = const { RefCell::new(None) };
    }
    std::thread::scope(|scope| {
        for _ in 0..300 {
            scope
                .spawn(|| {
                    HELD.with(|_| {});
                    HELD.with(|slot| *slot.borrow_mut() = Some(Box::new(1u32)));
                })
                .join()
                .unwrap();
        }
    });
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let start = AllocTag::Ours.count();
                drop(Box::new(1u32));
                assert_eq!(AllocTag::Ours.count(), start + 1);
            })
            .join()
            .unwrap();
    });
}

#[test]
fn alloc_then_panic_keeps_the_payload_and_notes_the_guard() {
    let caught = catch_unwind(std::panic::AssertUnwindSafe(|| -> () {
        let _guard = NoAllocGuard::new();
        let _boxed = Box::new(1u32);
        panic!("boom");
    }));
    let payload = caught.expect_err("body panic");
    assert_eq!(payload_text(payload.as_ref()), "boom");
    assert_eq!(guard_noted(), cfg!(debug_assertions));
}
