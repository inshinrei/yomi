use yomi_storage::{IdRow, RemoteKey, RemoteShape, StorageError};

use super::outbox_mem::{MemOutbox, mem_high_water};

impl yomi_storage::IdWrite for MemOutbox {
    fn insert_id(&mut self, row: &IdRow) -> Result<(), StorageError> {
        row.canonical()?;
        if self
            .ids
            .iter()
            .any(|have| have.kind == row.kind && have.local == row.local)
        {
            return Err(StorageError::Constraint);
        }
        self.ids.push(row.clone());
        self.high = self.high.max(row.local).max(row.parent_local);
        self.markers
            .retain(|marker| !(marker.0 == row.kind && marker.1 == row.local));
        Ok(())
    }

    fn delete_id(&mut self, kind: u16, local: u64) -> Result<bool, StorageError> {
        let before = self.ids.len();
        self.ids
            .retain(|row| !(row.kind == kind && row.local == local));
        Ok(self.ids.len() != before)
    }

    fn id_by_local(&mut self, kind: u16, local: u64) -> Result<Option<IdRow>, StorageError> {
        Ok(self
            .ids
            .iter()
            .find(|row| row.kind == kind && row.local == local)
            .cloned())
    }

    fn id_by_remote(&mut self, key: &RemoteKey) -> Result<Option<u64>, StorageError> {
        key.canonical()?;
        Ok(self.ids.iter().find_map(|row| {
            (row.kind == key.kind
                && row.shape == key.shape
                && row.parent_kind == key.parent_kind
                && row.parent_local == key.parent_local
                && row.remote_int == key.remote_int
                && row.remote_text == key.remote_text)
                .then_some(row.local)
        }))
    }

    fn insert_alias(&mut self, kind: u16, dropped: u64, winner: u64) -> Result<(), StorageError> {
        if dropped == winner || dropped == 0 || winner == 0 {
            return Err(StorageError::Constraint);
        }
        if let Some(slot) = self
            .aliases
            .iter_mut()
            .find(|alias| alias.0 == kind && alias.1 == dropped)
        {
            slot.2 = winner;
        } else {
            self.alias_ord = self.alias_ord.saturating_add(1);
            self.aliases.push((kind, dropped, winner, self.alias_ord));
        }
        Ok(())
    }

    fn alias_winner(&mut self, kind: u16, dropped: u64) -> Result<Option<u64>, StorageError> {
        Ok(self
            .aliases
            .iter()
            .find(|alias| alias.0 == kind && alias.1 == dropped)
            .map(|alias| alias.2))
    }

    fn retarget_alias(&mut self, kind: u16, from: u64, to: u64) -> Result<(), StorageError> {
        for alias in &mut self.aliases {
            if alias.0 == kind && alias.2 == from {
                alias.2 = to;
            }
        }
        Ok(())
    }

    fn id_high_water(&mut self) -> Result<u64, StorageError> {
        Ok(self.high.max(mem_high_water(self)))
    }

    fn alias_count(&mut self) -> Result<u64, StorageError> {
        Ok(u64::try_from(self.aliases.len()).unwrap_or(u64::MAX))
    }

    fn note_local(&mut self, local: u64) -> Result<(), StorageError> {
        if local > self.high {
            self.high = local;
        }
        Ok(())
    }

    fn scoped_children(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<Vec<(u16, u64, i64)>, StorageError> {
        Ok(self
            .ids
            .iter()
            .filter(|row| {
                row.shape == RemoteShape::Scoped
                    && row.parent_kind == parent_kind
                    && row.parent_local == parent_local
            })
            .map(|row| (row.kind, row.local, row.remote_int))
            .collect())
    }

    fn rewrite_outbox_local(
        &mut self,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) -> Result<(), StorageError> {
        for row in &mut self.rows {
            let keep = yomi_storage::keeps_req_id(row.lease_gen, row.attempts, row.status);
            if row.status == 2
                && row.waiting_kind == Some(kind)
                && row.waiting_local == Some(dropped)
            {
                row.waiting_local = Some(winner);
            }
            if yomi_storage::holds_claim_bytes(row.status) {
                continue;
            }
            match yomi_storage::rewrite_payload(&row.payload, kind, dropped, winner, keep)? {
                yomi_storage::PayloadRewrite::Pin => {}
                rewrite => {
                    if !keep && row.target_kind == kind && row.target_local == dropped {
                        row.target_local = winner;
                    }
                    if let yomi_storage::PayloadRewrite::Bytes(next) = rewrite {
                        row.payload = next;
                    }
                }
            }
        }
        self.retarget_ack_marker(kind, dropped, winner)?;
        Ok(())
    }

    fn evict_alias(&mut self) -> Result<(), StorageError> {
        self.evict_excess()
    }
}

impl MemOutbox {
    fn evict_excess(&mut self) -> Result<(), StorageError> {
        let mut count = self.aliases.len() as u64;
        if count <= yomi_storage::ALIAS_RETENTION {
            return Ok(());
        }
        let pins = self.pinned_keys()?;
        let mut ordered = self.aliases.clone();
        ordered.sort_by_key(|alias| alias.3);
        let mut drop = Vec::new();
        for alias in ordered {
            if count <= yomi_storage::ALIAS_RETENTION {
                break;
            }
            if pins.contains(&(alias.0, alias.1)) {
                continue;
            }
            drop.push(alias.3);
            count -= 1;
        }
        self.aliases.retain(|alias| !drop.contains(&alias.3));
        Ok(())
    }

    fn pinned_keys(&self) -> Result<std::collections::HashSet<(u16, u64)>, StorageError> {
        let mut pins = std::collections::HashSet::new();
        for row in &self.rows {
            if !yomi_storage::pins_alias(row.status) {
                continue;
            }
            pins.insert((row.target_kind, row.target_local));
            if let (Some(kind), Some(local)) = (row.waiting_kind, row.waiting_local) {
                pins.insert((kind, local));
            }
            yomi_storage::payload_keys(&row.payload, |kind, local| {
                pins.insert((kind, local));
            })?;
        }
        Ok(pins)
    }
}
