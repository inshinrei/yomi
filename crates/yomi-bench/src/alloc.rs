use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::marker::PhantomData;
use std::mem::size_of;
use std::ptr;

const TAGS: usize = 5;
const UNTRACKED: u8 = u8::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AllocTag {
    Ours = 0,
    Scratch = 1,
    Storage = 2,
    Wire = 3,
    Host = 4,
}

const _: () = assert!(AllocTag::Ours as u8 == 0);
const _: () = assert!(AllocTag::Host as u8 as usize + 1 == TAGS);

impl AllocTag {
    pub fn count(self) -> u64 {
        read_counters().count[self as u8 as usize]
    }

    pub fn live_bytes(self) -> u64 {
        read_counters().live[self as u8 as usize]
    }

    pub fn with<T>(self, body: impl FnOnce() -> T) -> T {
        let previous = set_tag(self as u8);
        let _restore = TagRestore { tag: previous };
        body()
    }
}

#[must_use = "the guard stops when dropped"]
pub struct NoAllocGuard {
    #[cfg(debug_assertions)]
    ours: u64,
    _thread: PhantomData<*const ()>,
}

#[cfg(debug_assertions)]
const _: () = assert!(size_of::<NoAllocGuard>() == size_of::<u64>());
#[cfg(not(debug_assertions))]
const _: () = assert!(size_of::<NoAllocGuard>() == 0);

impl NoAllocGuard {
    pub fn new() -> Self {
        Self {
            #[cfg(debug_assertions)]
            ours: AllocTag::Ours.count(),
            _thread: PhantomData,
        }
    }
}

impl Default for NoAllocGuard {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(debug_assertions)]
impl Drop for NoAllocGuard {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        if AllocTag::Ours.count() != self.ours {
            #[allow(clippy::panic)]
            {
                panic!("NoAllocGuard saw an AllocTag::Ours allocation");
            }
        }
    }
}

struct TagRestore {
    tag: u8,
}

impl Drop for TagRestore {
    fn drop(&mut self) {
        set_tag(self.tag);
    }
}

#[derive(Clone, Copy)]
struct Counters {
    count: [u64; TAGS],
    live: [u64; TAGS],
    tag: u8,
    entered: bool,
}

impl Counters {
    const ZERO: Self = Self {
        count: [0; TAGS],
        live: [0; TAGS],
        tag: 0,
        entered: false,
    };
}

thread_local! {
    static COUNTERS: Cell<Counters> = const { Cell::new(Counters::ZERO) };
}

fn read_counters() -> Counters {
    COUNTERS.try_with(Cell::get).unwrap_or(Counters::ZERO)
}

fn set_tag(next: u8) -> u8 {
    COUNTERS
        .try_with(|cell| {
            let mut state = cell.get();
            let previous = state.tag;
            state.tag = next;
            cell.set(state);
            previous
        })
        .unwrap_or(AllocTag::Ours as u8)
}

fn update_counters(body: impl FnOnce(&mut Counters)) {
    let _ = COUNTERS.try_with(|cell| {
        let mut state = cell.get();
        if state.entered {
            return;
        }
        state.entered = true;
        cell.set(state);
        body(&mut state);
        state.entered = false;
        cell.set(state);
    });
}

fn tag_index(tag: u8) -> Option<usize> {
    let index = tag as usize;
    if index < TAGS { Some(index) } else { None }
}

fn record_alloc(size: usize) -> u8 {
    let mut charged = UNTRACKED;
    update_counters(|state| {
        let Some(index) = tag_index(state.tag) else {
            return;
        };
        state.count[index] = state.count[index].wrapping_add(1);
        state.live[index] = state.live[index].wrapping_add(size as u64);
        charged = state.tag;
    });
    charged
}

fn record_free(tag: u8, size: usize) {
    let Some(index) = tag_index(tag) else {
        return;
    };
    update_counters(|state| {
        state.live[index] = state.live[index].wrapping_sub(size as u64);
    });
}

fn block_layout(layout: Layout) -> Option<(Layout, usize)> {
    let (combined, offset) = Layout::new::<u8>().extend(layout).ok()?;
    Some((combined.pad_to_align(), offset))
}

struct CountingAlloc;

#[allow(unsafe_code)]
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some((full, offset)) = block_layout(layout) else {
            return ptr::null_mut();
        };
        let raw = unsafe { System.alloc(full) };
        if raw.is_null() {
            return raw;
        }
        let tag = record_alloc(layout.size());
        unsafe {
            raw.write(tag);
            raw.add(offset)
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let Some((full, offset)) = block_layout(layout) else {
            return;
        };
        unsafe {
            let raw = ptr.sub(offset);
            let tag = raw.read();
            record_free(tag, layout.size());
            System.dealloc(raw, full);
        }
    }
}

#[global_allocator]
static COUNTING_ALLOC: CountingAlloc = CountingAlloc;

#[cfg(test)]
mod tests {
    use super::{AllocTag, NoAllocGuard};
    use std::mem::size_of;
    use std::panic::catch_unwind;

    fn mutation_site() {}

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
    }
}
