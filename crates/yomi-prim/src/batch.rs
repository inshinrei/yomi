use alloc::collections::VecDeque;
use alloc::vec::Vec;

use crate::policy::{Counter, Full};

pub struct BatchingQueue<T> {
    items: VecDeque<T>,
    bytes: usize,
    max_items: usize,
    max_bytes: usize,
    window_ms: u64,
    opened_at: Option<u64>,
    batch_flushed: u64,
}

impl<T> BatchingQueue<T> {
    pub fn new(max_items: usize, max_bytes: usize, window_ms: u64) -> Self {
        Self {
            items: VecDeque::with_capacity(max_items),
            bytes: 0,
            max_items,
            max_bytes,
            window_ms,
            opened_at: None,
            batch_flushed: 0,
        }
    }

    #[inline]
    pub fn count(&self, counter: Counter) -> u64 {
        match counter {
            Counter::BatchFlushed => self.batch_flushed,
            _ => 0,
        }
    }

    pub fn push(&mut self, item: T, approx_bytes: usize, now_ms: u64) -> Result<bool, Full<T>> {
        if self.max_items == 0 || (!self.items.is_empty() && self.should_flush(now_ms)) {
            return Err(Full(item));
        }
        if self.items.is_empty() {
            self.opened_at = Some(now_ms);
        }
        self.items.push_back(item);
        self.bytes = self.bytes.saturating_add(approx_bytes);
        let flush = self.should_flush(now_ms);
        if flush {
            self.batch_flushed = self.batch_flushed.saturating_add(1);
        }
        Ok(flush)
    }

    pub fn should_flush(&self, now_ms: u64) -> bool {
        if self.items.is_empty() {
            return false;
        }
        if self.items.len() == self.max_items || self.bytes >= self.max_bytes {
            return true;
        }
        matches!(
            self.opened_at,
            Some(opened) if now_ms >= opened && now_ms - opened >= self.window_ms
        )
    }

    /// Appends the queued items to `out` and leaves `out`'s existing items in place. The caller clears and bounds `out`.
    pub fn drain_batch(&mut self, out: &mut Vec<T>) {
        self.take(out);
    }

    /// Appends the queued items to `out` and leaves `out`'s existing items in place. The caller clears and bounds `out`.
    pub fn shutdown_drain(&mut self, out: &mut Vec<T>) {
        self.take(out);
    }

    pub fn shutdown_discard(&mut self) -> usize {
        let count = self.items.len();
        self.items.clear();
        self.bytes = 0;
        self.opened_at = None;
        count
    }

    fn take(&mut self, out: &mut Vec<T>) {
        out.extend(self.items.drain(..));
        self.bytes = 0;
        self.opened_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::BatchingQueue;
    use crate::policy::{Counter, Full};
    use alloc::vec::Vec;

    #[test]
    fn window_rejects_until_drain() {
        let mut queue = BatchingQueue::new(4, 100, 16);
        assert_eq!(queue.push(b'a', 10, 0), Ok(false));
        assert!(!queue.should_flush(15));
        assert!(queue.should_flush(16));
        assert_eq!(queue.push(b'b', 10, 16), Err(Full(b'b')));
        let mut out = Vec::new();
        queue.drain_batch(&mut out);
        assert_eq!(out, [b'a']);
        assert!(!queue.should_flush(16));

        let mut queue = BatchingQueue::new(4, 100, 16);
        assert_eq!(queue.push(b'a', 10, 0), Ok(false));
        let mut out = Vec::new();
        out.push(b'z');
        queue.drain_batch(&mut out);
        assert_eq!(out, [b'z', b'a']);
    }

    #[test]
    fn bytes_and_count_flush() {
        let mut queue = BatchingQueue::new(10, 30, 1000);
        assert_eq!(queue.push(b'a', 20, 0), Ok(false));
        assert_eq!(queue.push(b'b', 10, 0), Ok(true));
        assert_eq!(queue.count(Counter::BatchFlushed), 1);
        assert_eq!(queue.push(b'c', 1, 0), Err(Full(b'c')));
        assert_eq!(queue.count(Counter::BatchFlushed), 1);
        let mut out = Vec::new();
        queue.drain_batch(&mut out);
        assert_eq!(out, [b'a', b'b']);

        let mut queue = BatchingQueue::new(2, 1000, 1000);
        assert_eq!(queue.push(1, 1, 0), Ok(false));
        assert_eq!(queue.push(2, 1, 0), Ok(true));
        assert_eq!(queue.push(3, 1, 0), Err(Full(3)));

        let mut queue = BatchingQueue::new(10, 10, 1000);
        assert_eq!(queue.push(b'a', 50, 0), Ok(true));
        assert_eq!(queue.push(b'b', 1, 0), Err(Full(b'b')));

        let mut queue = BatchingQueue::new(10, 30, 1000);
        assert_eq!(queue.push(1u8, 20, 0), Ok(false));
        assert_eq!(queue.push(2u8, 20, 0), Ok(true));
        assert_eq!(queue.push(3u8, 1, 0), Err(Full(3)));
        let mut out = Vec::new();
        queue.drain_batch(&mut out);
        assert_eq!(out, [1, 2]);
    }

    #[test]
    fn backwards_clock_and_shutdown() {
        let mut queue = BatchingQueue::new(4, 100, 16);
        assert_eq!(queue.push(b'a', 1, 100), Ok(false));
        assert!(!queue.should_flush(50));
        assert_eq!(queue.push(b'b', 1, 50), Ok(false));
        assert!(queue.should_flush(116));

        let mut queue = BatchingQueue::new(0, 100, 10);
        assert_eq!(queue.push(1, 1, 0), Err(Full(1)));
        assert_eq!(queue.push(2, 1, 5), Err(Full(2)));
        assert_eq!(queue.shutdown_discard(), 0);

        let mut queue = BatchingQueue::new(5, 100, 0);
        assert_eq!(queue.push(7, 1, 3), Ok(true));
        let mut out = Vec::new();
        queue.shutdown_drain(&mut out);
        assert_eq!(out, [7]);

        let mut kept = BatchingQueue::new(5, 100, 100);
        assert_eq!(kept.push(4, 1, 0), Ok(false));
        assert_eq!(kept.push(5, 1, 0), Ok(false));
        assert_eq!(kept.shutdown_discard(), 2);
        let mut out = Vec::new();
        kept.drain_batch(&mut out);
        assert!(out.is_empty());
    }
}
