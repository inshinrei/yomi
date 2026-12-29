use alloc::collections::VecDeque;

use crate::map::{Cold, IdMap, TEXT_BYTE_CAP, erase_at, local_hash, remote_hash};
use crate::remote::RemoteRaw;

pub(crate) enum Step {
    Freed,
    Requeued,
    Empty,
}

impl IdMap {
    pub(crate) fn make_room(&mut self) {
        let bound = self.pair_cap.saturating_mul(2).saturating_add(2);
        let mut steps = 0usize;
        while self.over_cap() {
            if self.text_bytes > TEXT_BYTE_CAP && self.drop_cold_front() {
                steps = steps.saturating_add(1);
                continue;
            }
            let force = steps >= bound;
            let discard = self.text_bytes > TEXT_BYTE_CAP;
            match self.evict_one(force, discard) {
                Step::Empty => break,
                Step::Freed | Step::Requeued => {}
            }
            steps = steps.saturating_add(1);
            if steps > bound.saturating_add(self.pair_cap) {
                break;
            }
        }
    }

    pub(crate) fn promote_cold(&mut self, kind: u16, remote: &RemoteRaw) -> Option<u64> {
        let scoped = scoped_key(self, remote);
        let remote = scoped.as_ref().unwrap_or(remote);
        let pos = self
            .cold
            .iter()
            .position(|item| item.kind == kind && &item.remote == remote)?;
        let item = self.cold.remove(pos)?;
        let local = item.local;
        self.text_bytes -= text_len(&item.remote);
        self.insert_pair(item.kind, item.local, item.remote);
        Some(local)
    }

    pub(crate) fn forget_cold(&mut self, kind: u16, local: u64, remote: &RemoteRaw) {
        let scoped = scoped_key(self, remote);
        let remote = scoped.as_ref().unwrap_or(remote);
        let mut kept = VecDeque::new();
        while let Some(item) = self.cold.pop_front() {
            if item.kind == kind && (item.local == local || &item.remote == remote) {
                self.text_bytes -= text_len(&item.remote);
            } else {
                kept.push_back(item);
            }
        }
        self.cold = kept;
    }

    pub(crate) fn forget_cold_local(&mut self, kind: u16, local: u64) {
        let mut kept = VecDeque::new();
        while let Some(item) = self.cold.pop_front() {
            if item.kind == kind && item.local == local {
                self.text_bytes -= text_len(&item.remote);
            } else {
                kept.push_back(item);
            }
        }
        self.cold = kept;
    }

    pub(crate) fn cold_remote(&self, kind: u16, local: u64) -> Option<&RemoteRaw> {
        self.cold
            .iter()
            .find(|item| item.kind == kind && item.local == local)
            .map(|item| &item.remote)
    }

    pub(crate) fn cold_local(&self, kind: u16, remote: &RemoteRaw) -> Option<u64> {
        let scoped = scoped_key(self, remote);
        let remote = scoped.as_ref().unwrap_or(remote);
        self.cold
            .iter()
            .find(|item| item.kind == kind && &item.remote == remote)
            .map(|item| item.local)
    }

    fn over_cap(&self) -> bool {
        self.live > self.pair_cap || self.text_bytes > TEXT_BYTE_CAP
    }

    fn evict_one(&mut self, force: bool, discard: bool) -> Step {
        let from_small = self.small_live > self.small_cap || self.main_live == 0;
        let from_small = if from_small && self.small_live > 0 {
            true
        } else if self.main_live > 0 {
            false
        } else {
            return Step::Empty;
        };
        let Some(index) = self.pop_live(from_small) else {
            return Step::Empty;
        };
        if self.slots[index as usize]
            .visited
            .load(core::sync::atomic::Ordering::Relaxed)
            && !force
        {
            self.slots[index as usize]
                .visited
                .store(false, core::sync::atomic::Ordering::Relaxed);
            self.slots[index as usize].queue = 1;
            if from_small {
                self.small_live -= 1;
                self.main_live += 1;
            }
            self.main.push_back(index);
            return Step::Requeued;
        }
        let kind = self.slots[index as usize].kind;
        let local = self.slots[index as usize].local;
        let remote = self.slots[index as usize].remote.clone();
        let hash = remote_hash(kind, &remote);
        self.free_popped(index);
        if !discard {
            self.push_cold(Cold {
                kind,
                local,
                remote,
            });
        }
        self.push_ghost(hash);
        self.evictions = self.evictions.saturating_add(1);
        Step::Freed
    }

    fn pop_live(&mut self, small: bool) -> Option<u32> {
        loop {
            let index = if small {
                self.small.pop_front()
            } else {
                self.main.pop_front()
            }?;
            if self.slots[index as usize].live {
                return Some(index);
            }
        }
    }

    pub(crate) fn free_popped(&mut self, index: u32) {
        let queue = self.slots[index as usize].queue;
        let kind = self.slots[index as usize].kind;
        let local = self.slots[index as usize].local;
        let remote_hash = remote_hash(kind, &self.slots[index as usize].remote);
        let local_hash = local_hash(kind, local);
        self.text_bytes -= text_len(&self.slots[index as usize].remote);
        erase_at(&mut self.by_local, local_hash, index);
        erase_at(&mut self.by_remote, remote_hash, index);
        let slot = &mut self.slots[index as usize];
        slot.live = false;
        slot.remote = RemoteRaw::Int64(0);
        self.live -= 1;
        if queue == 0 {
            self.small_live -= 1;
        } else {
            self.main_live -= 1;
        }
        self.free.push(index);
    }

    pub(crate) fn detach(&mut self, index: u32) {
        if !self.slots[index as usize].live {
            return;
        }
        let queue = self.slots[index as usize].queue;
        self.free_popped(index);
        if queue == 0 {
            remove_index(&mut self.small, index);
        } else {
            remove_index(&mut self.main, index);
        }
    }

    fn push_ghost(&mut self, hash: u64) {
        if self.ghost_cap == 0 {
            return;
        }
        while self.ghost.len() >= self.ghost_cap {
            self.ghost.pop_front();
        }
        self.ghost.push_back(hash);
    }

    pub(crate) fn take_ghost(&mut self, hash: u64) -> bool {
        let Some(pos) = self.ghost.iter().position(|item| *item == hash) else {
            return false;
        };
        self.ghost.remove(pos);
        true
    }

    fn push_cold(&mut self, item: Cold) {
        while self.cold.len() >= self.cold_cap {
            self.drop_cold_front();
        }
        self.text_bytes += text_len(&item.remote);
        self.cold.push_back(item);
    }

    fn drop_cold_front(&mut self) -> bool {
        let Some(item) = self.cold.pop_front() else {
            return false;
        };
        self.text_bytes -= text_len(&item.remote);
        true
    }
}

pub(crate) fn text_len(remote: &RemoteRaw) -> usize {
    match remote {
        RemoteRaw::Text(text) => text.len(),
        RemoteRaw::Int64(_) | RemoteRaw::ScopedInt64 { .. } => 0,
    }
}

pub(crate) fn scoped_key(map: &IdMap, remote: &RemoteRaw) -> Option<RemoteRaw> {
    match remote {
        RemoteRaw::ScopedInt64 {
            parent_kind,
            parent_local,
            id,
        } => Some(RemoteRaw::ScopedInt64 {
            parent_kind: *parent_kind,
            parent_local: map.canonical_raw(*parent_kind, *parent_local),
            id: *id,
        }),
        RemoteRaw::Int64(_) | RemoteRaw::Text(_) => None,
    }
}

fn remove_index(queue: &mut VecDeque<u32>, index: u32) {
    if let Some(pos) = queue.iter().position(|item| *item == index) {
        queue.remove(pos);
    }
}
