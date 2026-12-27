use alloc::vec::Vec;

use crate::alias;
use crate::evict::text_len;
use crate::map::{Cold, IdMap, Loc, erase_at, remote_hash};
use crate::remote::RemoteRaw;

impl IdMap {
    pub(crate) fn retarget_scoped(&mut self, kind: u16, dropped: u64, winner: u64) {
        if dropped == winner {
            return;
        }
        let mut queue = Vec::new();
        queue.push((kind, dropped, winner));
        let mut guard = 0usize;
        while let Some((kind, dropped, winner)) = queue.pop() {
            guard += 1;
            if dropped == winner
                || guard
                    > self
                        .slots
                        .len()
                        .saturating_add(self.cold.len())
                        .saturating_add(1)
            {
                continue;
            }
            self.retarget_hot(&mut queue, kind, dropped, winner);
            self.retarget_cold(&mut queue, kind, dropped, winner);
        }
    }

    fn retarget_hot(
        &mut self,
        queue: &mut Vec<(u16, u64, u64)>,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) {
        let mut hits = Vec::new();
        for (index, slot) in self.slots.iter().enumerate() {
            if slot.live
                && let RemoteRaw::ScopedInt64 {
                    parent_kind,
                    parent_local,
                    id,
                } = &slot.remote
                && *parent_kind == kind
                && *parent_local == dropped
            {
                hits.push((index as u32, *id));
            }
        }
        for (index, id) in hits {
            let child_kind = self.slots[index as usize].kind;
            let dropped_local = self.slots[index as usize].local;
            let new_remote = RemoteRaw::ScopedInt64 {
                parent_kind: kind,
                parent_local: winner,
                id,
            };
            if let Some(winner_local) = colliding_local(self, child_kind, &new_remote, None) {
                self.detach(index);
                alias::remember(self, child_kind, dropped_local, winner_local);
                queue.push((child_kind, dropped_local, winner_local));
                continue;
            }
            let old_remote = RemoteRaw::ScopedInt64 {
                parent_kind: kind,
                parent_local: dropped,
                id,
            };
            erase_at(
                &mut self.by_remote,
                remote_hash(child_kind, &old_remote),
                index,
            );
            self.slots[index as usize].remote = new_remote.clone();
            let hash = remote_hash(child_kind, &new_remote);
            self.by_remote
                .insert_unique(hash, Loc { hash, index }, |loc| loc.hash);
        }
    }

    fn retarget_cold(
        &mut self,
        queue: &mut Vec<(u16, u64, u64)>,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) {
        let mut index = 0usize;
        while index < self.cold.len() {
            let child_kind = self.cold[index].kind;
            let local = self.cold[index].local;
            let Some(id) = scoped_parent_id(&self.cold[index], kind, dropped) else {
                index += 1;
                continue;
            };
            let new_remote = RemoteRaw::ScopedInt64 {
                parent_kind: kind,
                parent_local: winner,
                id,
            };
            let winner_local = colliding_local(self, child_kind, &new_remote, Some(index));
            if let Some(winner_local) = winner_local {
                let Some(item) = self.cold.remove(index) else {
                    break;
                };
                self.text_bytes -= text_len(&item.remote);
                alias::remember(self, child_kind, local, winner_local);
                queue.push((child_kind, local, winner_local));
                continue;
            }
            self.cold[index].remote = new_remote;
            index += 1;
        }
    }
}

fn colliding_local(
    map: &IdMap,
    child_kind: u16,
    remote: &RemoteRaw,
    skip_cold: Option<usize>,
) -> Option<u64> {
    if let Some(index) = map.find_remote(child_kind, remote) {
        return Some(map.slots[index as usize].local);
    }
    map.cold.iter().enumerate().find_map(|(index, item)| {
        if Some(index) != skip_cold && item.kind == child_kind && &item.remote == remote {
            Some(item.local)
        } else {
            None
        }
    })
}

fn scoped_parent_id(item: &Cold, kind: u16, dropped: u64) -> Option<i64> {
    match &item.remote {
        RemoteRaw::ScopedInt64 {
            parent_kind,
            parent_local,
            id,
        } if *parent_kind == kind && *parent_local == dropped => Some(*id),
        _ => None,
    }
}
