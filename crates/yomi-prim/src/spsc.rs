use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::policy::{Counter, Full};

pub struct LocalSpsc<T> {
    buf: Box<[Option<T>]>,
    head: usize,
    tail: usize,
    len: usize,
    mask: usize,
    ring_full: u64,
}

impl<T> LocalSpsc<T> {
    pub fn with_capacity_pow2(cap: usize) -> Self {
        let cap = rounded(cap);
        let mut slots = Vec::with_capacity(cap);
        slots.resize_with(cap, || None);
        Self {
            buf: slots.into_boxed_slice(),
            head: 0,
            tail: 0,
            len: 0,
            mask: cap - 1,
            ring_full: 0,
        }
    }

    #[inline]
    pub fn count(&self, counter: Counter) -> u64 {
        match counter {
            Counter::RingFull => self.ring_full,
            _ => 0,
        }
    }

    #[inline]
    pub fn push(&mut self, item: T) -> Result<(), Full<T>> {
        if self.len == self.buf.len() {
            self.ring_full = self.ring_full.saturating_add(1);
            return Err(Full(item));
        }
        self.buf[self.tail] = Some(item);
        self.tail = (self.tail + 1) & self.mask;
        self.len += 1;
        Ok(())
    }

    #[inline]
    pub fn pop(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        let item = self.buf[self.head].take();
        self.head = (self.head + 1) & self.mask;
        self.len -= 1;
        item
    }
}

fn rounded(cap: usize) -> usize {
    if cap == 0 {
        return 1;
    }
    let limit = 1usize << (usize::BITS - 1);
    if cap > limit {
        limit
    } else {
        cap.next_power_of_two()
    }
}

#[cfg(test)]
mod tests {
    use super::LocalSpsc;
    use crate::policy::{Counter, Full};

    #[test]
    fn one_slot_ring_reuses_the_only_cell() {
        let mut ring = LocalSpsc::with_capacity_pow2(0);
        assert_eq!(ring.push(1), Ok(()));
        assert_eq!(ring.push(2), Err(Full(2)));
        assert_eq!(ring.count(Counter::RingFull), 1);
        assert_eq!(ring.pop(), Some(1));
        assert_eq!(ring.pop(), None);
        assert_eq!(ring.push(2), Ok(()));
        assert_eq!(ring.pop(), Some(2));

        let mut ring = LocalSpsc::with_capacity_pow2(1);
        assert_eq!(ring.push(1), Ok(()));
        assert_eq!(ring.push(2), Err(Full(2)));
    }

    #[test]
    fn rounds_up_and_keeps_every_slot() {
        let mut ring = LocalSpsc::with_capacity_pow2(3);
        assert_eq!(ring.push(1), Ok(()));
        assert_eq!(ring.push(2), Ok(()));
        assert_eq!(ring.push(3), Ok(()));
        assert_eq!(ring.push(4), Ok(()));
        assert_eq!(ring.push(5), Err(Full(5)));
        assert_eq!(ring.pop(), Some(1));
        assert_eq!(ring.pop(), Some(2));
        assert_eq!(ring.pop(), Some(3));
        assert_eq!(ring.pop(), Some(4));
        assert_eq!(ring.push(6), Ok(()));

        let mut ring = LocalSpsc::with_capacity_pow2(4);
        assert_eq!(ring.push(1), Ok(()));
        assert_eq!(ring.push(2), Ok(()));
        assert_eq!(ring.push(3), Ok(()));
        assert_eq!(ring.push(4), Ok(()));
        assert_eq!(ring.push(5), Err(Full(5)));
    }
}
