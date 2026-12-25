use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::cmp::min;
use std::marker::PhantomData;
use std::mem::size_of;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU64, AtomicUsize, Ordering};

const TAGS: usize = 5;
const SLOT_CAP: usize = 128;
const UNTRACKED: u8 = u8::MAX;
const UNCLAIMED: u16 = u16::MAX;
const PHASE_FREE: u8 = 0;
const PHASE_HELD: u8 = 1;
const PHASE_ABANDONED: u8 = 2;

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
        load(self as u8, true)
    }

    pub fn live_bytes(self) -> u64 {
        load(self as u8, false)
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
        #[cfg(debug_assertions)]
        clear_note();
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
        if AllocTag::Ours.count() == self.ours {
            return;
        }
        if std::thread::panicking() {
            note_guard();
            return;
        }
        #[allow(clippy::panic)]
        {
            panic!("NoAllocGuard saw an AllocTag::Ours allocation");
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
struct ThreadState {
    slot: u16,
    tag: u8,
    entered: bool,
    #[cfg(debug_assertions)]
    noted: bool,
}

impl ThreadState {
    const NEW: Self = Self {
        slot: UNCLAIMED,
        tag: 0,
        entered: false,
        #[cfg(debug_assertions)]
        noted: false,
    };
}

struct Slot {
    count: [AtomicU64; TAGS],
    live: [AtomicU64; TAGS],
    phase: AtomicU8,
    next: AtomicU16,
}

const fn zero_slot() -> Slot {
    Slot {
        count: [const { AtomicU64::new(0) }; TAGS],
        live: [const { AtomicU64::new(0) }; TAGS],
        phase: AtomicU8::new(PHASE_FREE),
        next: AtomicU16::new(UNCLAIMED),
    }
}

static SLOTS: [Slot; SLOT_CAP] = [const { zero_slot() }; SLOT_CAP];
static NEXT_SLOT: AtomicUsize = AtomicUsize::new(0);
static FREE_HEAD: AtomicU16 = AtomicU16::new(UNCLAIMED);
// One gate covers the free list and counters. Reuse needs exit and zero live bytes.
static GATE: AtomicBool = AtomicBool::new(false);

struct SlotRelease {
    slot: Cell<u16>,
}

impl Drop for SlotRelease {
    fn drop(&mut self) {
        let slot = self.slot.replace(UNCLAIMED);
        if slot != UNCLAIMED {
            release_slot(usize::from(slot));
        }
    }
}

thread_local! {
    static THREAD: Cell<ThreadState> = const { Cell::new(ThreadState::NEW) };
    static SLOT_RELEASE: SlotRelease = const { SlotRelease { slot: Cell::new(UNCLAIMED) } };
}

struct GateGuard;

impl GateGuard {
    fn enter() -> Self {
        while GATE.swap(true, Ordering::Acquire) {
            std::hint::spin_loop();
        }
        Self
    }
}

impl Drop for GateGuard {
    fn drop(&mut self) {
        GATE.store(false, Ordering::Release);
    }
}

#[repr(C)]
struct Prefix {
    tag: u8,
    slot: u16,
}

fn load(tag: u8, count: bool) -> u64 {
    let Some(index) = tag_index(tag) else {
        return 0;
    };
    let Some(slot) = thread_slot() else {
        return 0;
    };
    let values = if count {
        &SLOTS[slot].count
    } else {
        &SLOTS[slot].live
    };
    values[index].load(Ordering::Relaxed)
}

fn thread_slot() -> Option<usize> {
    THREAD
        .try_with(|cell| {
            let mut state = cell.get();
            if state.entered || !release_hook_live() {
                return None;
            }
            if state.slot != UNCLAIMED {
                return Some(usize::from(state.slot));
            }
            state.entered = true;
            cell.set(state);
            let slot = {
                let _gate = GateGuard::enter();
                ensure_slot(&mut state);
                state.slot
            };
            state.entered = false;
            cell.set(state);
            if slot == UNCLAIMED {
                return None;
            }
            publish_slot(slot);
            Some(usize::from(slot))
        })
        .ok()
        .flatten()
}

fn publish_slot(slot: u16) {
    let _ = SLOT_RELEASE.try_with(|release| {
        if release.slot.get() == UNCLAIMED {
            release.slot.set(slot);
        }
    });
}

fn release_hook_live() -> bool {
    SLOT_RELEASE.try_with(|_| ()).is_ok()
}

fn ensure_slot(state: &mut ThreadState) {
    if state.slot != UNCLAIMED {
        return;
    }
    let slot = match pop_free() {
        Some(slot) => slot,
        None => {
            let claimed = NEXT_SLOT.load(Ordering::Relaxed);
            if claimed >= SLOT_CAP {
                return;
            }
            NEXT_SLOT.store(claimed + 1, Ordering::Relaxed);
            claimed
        }
    };
    SLOTS[slot].phase.store(PHASE_HELD, Ordering::Relaxed);
    state.slot = slot as u16;
}

fn pop_free() -> Option<usize> {
    let head = FREE_HEAD.load(Ordering::Relaxed);
    if head == UNCLAIMED {
        return None;
    }
    let slot = usize::from(head);
    FREE_HEAD.store(SLOTS[slot].next.load(Ordering::Relaxed), Ordering::Relaxed);
    Some(slot)
}

fn push_free(slot: usize) {
    SLOTS[slot]
        .next
        .store(FREE_HEAD.load(Ordering::Relaxed), Ordering::Relaxed);
    FREE_HEAD.store(slot as u16, Ordering::Relaxed);
}

fn slot_idle(slot: usize) -> bool {
    SLOTS[slot]
        .live
        .iter()
        .all(|live| live.load(Ordering::Relaxed) == 0)
}

fn recycle(slot: usize) {
    let row = &SLOTS[slot];
    for index in 0..TAGS {
        row.count[index].store(0, Ordering::Relaxed);
        row.live[index].store(0, Ordering::Relaxed);
    }
    row.phase.store(PHASE_FREE, Ordering::Relaxed);
    push_free(slot);
}

fn release_slot(slot: usize) {
    if slot >= SLOT_CAP {
        return;
    }
    let _gate = GateGuard::enter();
    if SLOTS[slot].phase.load(Ordering::Relaxed) != PHASE_HELD {
        return;
    }
    if slot_idle(slot) {
        recycle(slot);
        return;
    }
    SLOTS[slot].phase.store(PHASE_ABANDONED, Ordering::Relaxed);
}

fn set_tag(next: u8) -> u8 {
    THREAD
        .try_with(|cell| {
            let mut state = cell.get();
            let previous = state.tag;
            state.tag = next;
            cell.set(state);
            previous
        })
        .unwrap_or(AllocTag::Ours as u8)
}

fn tag_index(tag: u8) -> Option<usize> {
    let index = usize::from(tag);
    (index < TAGS).then_some(index)
}

fn record_alloc(size: usize) -> (u8, u16) {
    if std::thread::panicking() {
        return (UNTRACKED, 0);
    }
    let mut charged = (UNTRACKED, UNCLAIMED);
    let _ = THREAD.try_with(|cell| {
        let mut state = cell.get();
        if state.entered || !release_hook_live() {
            return;
        }
        state.entered = true;
        cell.set(state);
        {
            let _gate = GateGuard::enter();
            ensure_slot(&mut state);
            if let Some(index) = tag_index(state.tag)
                && state.slot != UNCLAIMED
            {
                let slot = usize::from(state.slot);
                SLOTS[slot].count[index].fetch_add(1, Ordering::Relaxed);
                SLOTS[slot].live[index].fetch_add(size as u64, Ordering::Relaxed);
                charged = (state.tag, state.slot);
            }
        }
        if state.slot != UNCLAIMED {
            publish_slot(state.slot);
        }
        state.entered = false;
        cell.set(state);
    });
    charged
}

fn record_free(tag: u8, slot: u16, size: usize) {
    let Some(index) = tag_index(tag) else {
        return;
    };
    let slot = usize::from(slot);
    if slot >= SLOT_CAP {
        return;
    }
    let _gate = GateGuard::enter();
    if SLOTS[slot].phase.load(Ordering::Relaxed) == PHASE_FREE {
        return;
    }
    charge_free(slot, index, size);
    if SLOTS[slot].phase.load(Ordering::Relaxed) == PHASE_ABANDONED && slot_idle(slot) {
        recycle(slot);
    }
}

fn charge_free(slot: usize, index: usize, size: usize) {
    SLOTS[slot].live[index].fetch_sub(size as u64, Ordering::Relaxed);
}

fn prefix_tag(tag: u8) -> u8 {
    tag
}

fn block_layout(layout: Layout) -> Option<(Layout, usize)> {
    let (combined, offset) = Layout::new::<Prefix>().extend(layout).ok()?;
    Some((combined.pad_to_align(), offset))
}

#[cfg(debug_assertions)]
fn clear_note() {
    let _ = THREAD.try_with(|cell| {
        let mut state = cell.get();
        state.noted = false;
        cell.set(state);
    });
}

#[cfg(debug_assertions)]
fn note_guard() {
    let _ = THREAD.try_with(|cell| {
        let mut state = cell.get();
        state.noted = true;
        cell.set(state);
    });
    let _ = std::io::Write::write_all(
        &mut std::io::stderr(),
        b"NoAllocGuard saw an AllocTag::Ours allocation\n",
    );
}

#[cfg(test)]
fn guard_noted() -> bool {
    #[cfg(debug_assertions)]
    {
        THREAD.try_with(|cell| cell.get().noted).unwrap_or(false)
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

pub struct CountingAlloc;

impl CountingAlloc {
    pub const fn new() -> Self {
        Self
    }
}

impl Default for CountingAlloc {
    fn default() -> Self {
        Self::new()
    }
}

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
        let (tag, slot) = record_alloc(layout.size());
        unsafe {
            raw.cast::<Prefix>().write(Prefix {
                tag: prefix_tag(tag),
                slot,
            });
            raw.add(offset)
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let Some((full, offset)) = block_layout(layout) else {
            return;
        };
        unsafe {
            let raw = ptr.sub(offset);
            let prefix = raw.cast::<Prefix>().read();
            record_free(prefix.tag, prefix.slot, layout.size());
            System.dealloc(raw, full);
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        unsafe { counting_grow(self, ptr, layout, new_size) }
    }
}

#[allow(unsafe_code)]
unsafe fn counting_grow(
    alloc: &CountingAlloc,
    ptr: *mut u8,
    layout: Layout,
    new_size: usize,
) -> *mut u8 {
    let new_layout = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
    let new_ptr = unsafe { GlobalAlloc::alloc(alloc, new_layout) };
    if !new_ptr.is_null() {
        unsafe {
            ptr::copy_nonoverlapping(ptr, new_ptr, min(layout.size(), new_size));
            GlobalAlloc::dealloc(alloc, ptr, layout);
        }
    }
    new_ptr
}

#[cfg(any(test, feature = "count-alloc"))]
#[global_allocator]
static COUNTING_ALLOC: CountingAlloc = CountingAlloc::new();

#[cfg(test)]
mod tests;
