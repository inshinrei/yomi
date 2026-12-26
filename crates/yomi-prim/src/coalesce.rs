use alloc::vec::Vec;
use core::hash::Hash;
use hashbrown::HashTable;
use hashbrown::hash_table::Entry;

use crate::hash::hash_one;
use crate::policy::Full;

const SPARE_CAP: u32 = 1024;

struct Loc {
    hash: u64,
    index: u32,
}

enum Slot<K, V> {
    Live {
        key: K,
        val: V,
        prev: Option<u32>,
        next: Option<u32>,
    },
    Spare {
        next: Option<u32>,
    },
}

pub struct CoalescingQueue<K, V> {
    nodes: Vec<Slot<K, V>>,
    table: HashTable<Loc>,
    free_head: Option<u32>,
    free_len: u32,
    head: Option<u32>,
    tail: Option<u32>,
    live: u32,
    max_keys: u32,
    queue_full: u64,
    coalesced: u64,
}

impl<K, V> CoalescingQueue<K, V>
where
    K: Eq + Hash,
{
    pub fn with_capacity(max_keys: usize) -> Self {
        let max_keys = u32::try_from(max_keys).unwrap_or(u32::MAX);
        Self {
            nodes: Vec::new(),
            table: HashTable::with_capacity(max_keys as usize),
            free_head: None,
            free_len: 0,
            head: None,
            tail: None,
            live: 0,
            max_keys,
            queue_full: 0,
            coalesced: 0,
        }
    }

    #[inline]
    pub fn count(&self, counter: crate::policy::Counter) -> u64 {
        match counter {
            crate::policy::Counter::QueueFull => self.queue_full,
            crate::policy::Counter::Coalesced => self.coalesced,
            _ => 0,
        }
    }

    #[inline]
    pub fn put(&mut self, key: K, val: V) -> Result<bool, Full<(K, V)>> {
        let hash = hash_one(&key);
        if let Some(index) = find(&self.table, &self.nodes, hash, &key) {
            self.write(index, val);
            self.coalesced = self.coalesced.saturating_add(1);
            return Ok(true);
        }
        self.insert_new(hash, key, val)
    }

    pub fn pop(&mut self) -> Option<(K, V)> {
        let index = self.head?;
        let hash = match self.nodes.get(index as usize) {
            Some(Slot::Live { key, .. }) => hash_one(key),
            _ => return None,
        };
        self.remove_at(hash, index);
        let (key, val, prev, next) = self.take_live(index)?;
        self.unlink(prev, next);
        self.live = self.live.saturating_sub(1);
        if self.free_len < SPARE_CAP {
            self.nodes[index as usize] = Slot::Spare {
                next: self.free_head,
            };
            self.free_head = Some(index);
            self.free_len += 1;
        } else {
            self.destroy(index);
        }
        Some((key, val))
    }

    #[allow(clippy::len_without_is_empty)]
    #[inline]
    pub fn len(&self) -> usize {
        self.live as usize
    }

    fn reject(&mut self, key: K, val: V) -> Result<bool, Full<(K, V)>> {
        self.queue_full = self.queue_full.saturating_add(1);
        Err(Full((key, val)))
    }

    fn insert_new(&mut self, hash: u64, key: K, val: V) -> Result<bool, Full<(K, V)>> {
        if self.live >= self.max_keys {
            return self.reject(key, val);
        }
        if self.table.try_reserve(1, loc_hash).is_err() {
            return self.reject(key, val);
        }
        if self.free_head.is_none() && self.nodes.try_reserve(1).is_err() {
            return self.reject(key, val);
        }
        let Some(index) = self.claim() else {
            return self.reject(key, val);
        };
        self.nodes[index as usize] = Slot::Live {
            key,
            val,
            prev: self.tail,
            next: None,
        };
        self.link_tail(index);
        self.table
            .insert_unique(hash, Loc { hash, index }, loc_hash);
        self.live += 1;
        Ok(false)
    }

    fn claim(&mut self) -> Option<u32> {
        if let Some(index) = self.free_head {
            let next = match self.nodes.get(index as usize) {
                Some(Slot::Spare { next }) => *next,
                _ => None,
            };
            self.free_head = next;
            self.free_len = self.free_len.saturating_sub(1);
            return Some(index);
        }
        let index = u32::try_from(self.nodes.len()).ok()?;
        self.nodes.push(Slot::Spare { next: None });
        Some(index)
    }

    fn link_tail(&mut self, index: u32) {
        match self.tail {
            None => self.head = Some(index),
            Some(tail) => {
                if let Slot::Live { ref mut next, .. } = self.nodes[tail as usize] {
                    *next = Some(index);
                }
            }
        }
        self.tail = Some(index);
    }

    fn write(&mut self, index: u32, val: V) {
        if let Some(Slot::Live { val: slot, .. }) = self.nodes.get_mut(index as usize) {
            *slot = val;
        }
    }

    fn take_live(&mut self, index: u32) -> Option<(K, V, Option<u32>, Option<u32>)> {
        let place = self.nodes.get_mut(index as usize)?;
        let slot = core::mem::replace(place, Slot::Spare { next: None });
        match slot {
            Slot::Live {
                key,
                val,
                prev,
                next,
            } => Some((key, val, prev, next)),
            spare @ Slot::Spare { .. } => {
                if let Some(place) = self.nodes.get_mut(index as usize) {
                    *place = spare;
                }
                None
            }
        }
    }

    fn unlink(&mut self, prev: Option<u32>, next: Option<u32>) {
        match prev {
            None => self.head = next,
            Some(prev_index) => {
                if let Slot::Live {
                    next: ref mut link, ..
                } = self.nodes[prev_index as usize]
                {
                    *link = next;
                }
            }
        }
        match next {
            None => self.tail = prev,
            Some(next_index) => {
                if let Slot::Live {
                    prev: ref mut link, ..
                } = self.nodes[next_index as usize]
                {
                    *link = prev;
                }
            }
        }
    }

    fn remove_at(&mut self, hash: u64, index: u32) {
        match self
            .table
            .entry(hash, |loc| loc.hash == hash && loc.index == index, loc_hash)
        {
            Entry::Occupied(occ) => {
                let _ = occ.remove();
            }
            Entry::Vacant(_) => {}
        }
    }

    fn destroy(&mut self, hole: u32) {
        let Some(last) = self.nodes.len().checked_sub(1) else {
            return;
        };
        if hole as usize == last {
            self.nodes.pop();
            return;
        }
        let Some(moved) = self.nodes.pop() else {
            return;
        };
        match moved {
            Slot::Spare { next } => {
                self.unlink_spare(last as u32, next);
                self.nodes[hole as usize] = Slot::Spare {
                    next: self.free_head,
                };
                self.free_head = Some(hole);
            }
            Slot::Live {
                key,
                val,
                prev,
                next,
            } => self.relocate(hole, last as u32, key, val, prev, next),
        }
    }

    fn unlink_spare(&mut self, index: u32, next_of: Option<u32>) {
        if self.free_head == Some(index) {
            self.free_head = next_of;
            return;
        }
        let mut prev = self.free_head;
        while let Some(cursor) = prev {
            let follower = match self.nodes.get(cursor as usize) {
                Some(Slot::Spare { next }) => *next,
                _ => return,
            };
            if follower == Some(index) {
                if let Slot::Spare { ref mut next } = self.nodes[cursor as usize] {
                    *next = next_of;
                }
                return;
            }
            prev = follower;
        }
    }

    fn relocate(
        &mut self,
        hole: u32,
        from: u32,
        key: K,
        val: V,
        prev: Option<u32>,
        next: Option<u32>,
    ) {
        let hash = hash_one(&key);
        self.nodes[hole as usize] = Slot::Live {
            key,
            val,
            prev,
            next,
        };
        if self.head == Some(from) {
            self.head = Some(hole);
        }
        if self.tail == Some(from) {
            self.tail = Some(hole);
        }
        if let Some(prev_index) = prev
            && let Slot::Live { ref mut next, .. } = self.nodes[prev_index as usize]
            && *next == Some(from)
        {
            *next = Some(hole);
        }
        if let Some(next_index) = next
            && let Slot::Live { ref mut prev, .. } = self.nodes[next_index as usize]
            && *prev == Some(from)
        {
            *prev = Some(hole);
        }
        if let Some(loc) = self.table.find_mut(hash, |loc| loc.index == from) {
            loc.index = hole;
        }
    }
}

fn loc_hash(loc: &Loc) -> u64 {
    loc.hash
}

fn find<K, V>(table: &HashTable<Loc>, nodes: &[Slot<K, V>], hash: u64, key: &K) -> Option<u32>
where
    K: Eq,
{
    table
        .find(hash, |loc| {
            loc.hash == hash && key_is(nodes, loc.index, key)
        })
        .map(|loc| loc.index)
}

fn key_is<K, V>(nodes: &[Slot<K, V>], index: u32, key: &K) -> bool
where
    K: Eq,
{
    match nodes.get(index as usize) {
        Some(Slot::Live { key: found, .. }) => found == key,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::CoalescingQueue;
    use crate::policy::{Counter, Full};
    use core::hash::{Hash, Hasher};

    #[test]
    fn cap_coalesce_and_fifo() {
        let mut queue = CoalescingQueue::with_capacity(0);
        assert_eq!(queue.put(1, 1), Err(Full((1, 1))));
        assert_eq!(queue.pop(), None);
        assert_eq!(queue.len(), 0);

        let mut queue = CoalescingQueue::with_capacity(2);
        assert_eq!(queue.put(1, 10), Ok(false));
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.put(1, 11), Ok(true));
        assert_eq!(queue.count(Counter::Coalesced), 1);
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.put(2, 20), Ok(false));
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.put(3, 30), Err(Full((3, 30))));
        assert_eq!(queue.count(Counter::QueueFull), 1);
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.put(1, 12), Ok(true));
        assert_eq!(queue.pop(), Some((1, 12)));
        assert_eq!(queue.pop(), Some((2, 20)));
        assert_eq!(queue.pop(), None);
        assert_eq!(queue.put(4, 40), Ok(false));
        assert_eq!(queue.pop(), Some((4, 40)));
    }

    #[test]
    fn key_need_not_be_clone() {
        #[derive(Debug, PartialEq, Eq)]
        struct Key(u8);
        impl Hash for Key {
            fn hash<H: Hasher>(&self, state: &mut H) {
                self.0.hash(state);
            }
        }
        let mut queue = CoalescingQueue::with_capacity(1);
        assert_eq!(queue.put(Key(1), 7), Ok(false));
        assert_eq!(queue.put(Key(1), 8), Ok(true));
        assert!(matches!(queue.pop(), Some((Key(1), 8))));
    }

    #[test]
    fn spare_cap_keeps_fifo_across_reuse() {
        let mut queue = CoalescingQueue::with_capacity(1025);
        for i in 0..1025 {
            assert_eq!(queue.put(i, i), Ok(false));
        }
        for i in 0..1025 {
            assert_eq!(queue.pop(), Some((i, i)));
        }
        assert_eq!(queue.len(), 0);
        for i in 0..1024 {
            assert_eq!(queue.put(i + 3000, i), Ok(false));
        }
        for i in 0..1024 {
            assert_eq!(queue.pop(), Some((i + 3000, i)));
        }
    }

    #[test]
    fn fifo_survives_spare_destroy() {
        let mut queue = CoalescingQueue::with_capacity(1100);
        for i in 0..1100 {
            assert_eq!(queue.put(i, i), Ok(false));
        }
        for i in 0..1100 {
            assert_eq!(queue.pop(), Some((i, i)));
        }
    }
}
