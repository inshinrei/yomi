#![forbid(unsafe_code)]
#![no_std]

extern crate alloc;

mod ack;
mod backoff;
mod drive;
mod meta;
mod waits;
mod worker;

pub use backoff::{RETRY_AFTER_CAP_MS, retry_delay_ms};
pub use drive::{EdgeBody, edge_commit, open_edge};
pub use meta::{OutboxEntryMeta, OutboxStatus, WaitingError};
pub use waits::OutboxWaits;
pub use worker::{LeaseOutcome, OutboxWorker, failure_decision, park_decision};
pub use yomi_id::LocalPayload;

use yomi_id::{EntityKey, LocalPayload as Payload};
use yomi_storage::{OutboxInsert, StorageError, StorageTx};

/// Defaults from the outbox module spec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxConfig {
    pub lease_ms: u64,
    pub base_backoff_ms: u64,
    pub max_backoff_ms: u64,
    pub dead_letter_max_age_ms: u64,
    pub dead_letter_max_rows: usize,
    pub max_attempts: u8,
}

impl OutboxConfig {
    pub const DEFAULT: Self = Self {
        lease_ms: 30_000,
        base_backoff_ms: 1_000,
        max_backoff_ms: 30_000,
        dead_letter_max_age_ms: 90 * 24 * 60 * 60 * 1_000,
        dead_letter_max_rows: 200,
        max_attempts: 5,
    };
}

impl OutboxWorker {
    /// Decode-free enqueue checks: sealed payload header and cap.
    pub fn check_enqueue(
        target: EntityKey,
        op_kind: u16,
        payload: &Payload,
    ) -> Result<(), StorageError> {
        if payload.op_kind() != op_kind || payload.target() != target {
            return Err(StorageError::Constraint);
        }
        if payload.as_bytes().len() > yomi_id::PAYLOAD_CAP {
            return Err(StorageError::Constraint);
        }
        Ok(())
    }

    /// Enqueue and record the send-order parent in the same transaction.
    pub fn enqueue_in_tx_for_parent(
        tx: &mut dyn StorageTx,
        target: EntityKey,
        parent: EntityKey,
        op_kind: u16,
        payload: &Payload,
        now_ms: u64,
    ) -> Result<u64, StorageError> {
        let seq = Self::enqueue_in_tx(tx, target, op_kind, payload, now_ms)?;
        let parent = canonical_key(tx, parent)?;
        tx.set_outbox_parent(seq, parent.kind.0, parent.local_raw)?;
        Ok(seq)
    }

    /// Enqueue inside the same SQLite `write_tx` as the optimistic domain row.
    pub fn enqueue_in_tx(
        tx: &mut dyn StorageTx,
        target: EntityKey,
        op_kind: u16,
        payload: &Payload,
        now_ms: u64,
    ) -> Result<u64, StorageError> {
        Self::check_enqueue(target, op_kind, payload)?;
        let aliases = tx.alias_count()?;
        let mut high = target.local_raw;
        Payload::walk(payload.as_bytes(), |key| {
            high = high.max(key.local_raw);
        })
        .map_err(|_| StorageError::Constraint)?;
        tx.note_local(high)?;
        if aliases == 0 {
            return tx.insert_outbox(&OutboxInsert {
                target_kind: target.kind.0,
                target_local: target.local_raw,
                op_kind,
                payload: payload.as_bytes(),
                now_ms,
            });
        }
        let canon_target = canonical_key(tx, target)?;
        let mut changed = canon_target != target;
        let mut walk_err = None;
        Payload::walk(payload.as_bytes(), |key| match canonical_key(tx, key) {
            Ok(canon) if canon != key => changed = true,
            Ok(_) => {}
            Err(err) => walk_err = Some(err),
        })
        .map_err(|_| StorageError::Constraint)?;
        if let Some(err) = walk_err {
            return Err(err);
        }
        if !changed {
            return tx.insert_outbox(&OutboxInsert {
                target_kind: canon_target.kind.0,
                target_local: canon_target.local_raw,
                op_kind,
                payload: payload.as_bytes(),
                now_ms,
            });
        }
        let mut canon = alloc::vec::Vec::new();
        Payload::walk(payload.as_bytes(), |key| {
            canon.push(key);
        })
        .map_err(|_| StorageError::Constraint)?;
        let mut next = alloc::vec::Vec::with_capacity(canon.len());
        for key in canon {
            next.push(canonical_key(tx, key)?);
        }
        let (store_target, bytes) = match Payload::encode(op_kind, canon_target, &next) {
            Ok(rewritten) => (canon_target, rewritten.as_bytes().to_vec()),
            Err(_) => (target, payload.as_bytes().to_vec()),
        };
        tx.insert_outbox(&OutboxInsert {
            target_kind: store_target.kind.0,
            target_local: store_target.local_raw,
            op_kind,
            payload: &bytes,
            now_ms,
        })
    }
}

pub(crate) fn canonical_key(
    tx: &mut dyn StorageTx,
    key: EntityKey,
) -> Result<EntityKey, StorageError> {
    let Some(winner) = tx.alias_winner(key.kind.0, key.local_raw)? else {
        return Ok(key);
    };
    if tx.alias_winner(key.kind.0, winner)?.is_some() {
        return Err(StorageError::Constraint);
    }
    Ok(EntityKey {
        kind: key.kind,
        local_raw: winner,
    })
}

const _: () = {
    assert!(core::mem::size_of::<OutboxStatus>() == 1);
    assert!(core::mem::align_of::<OutboxStatus>() == 1);
    assert!(core::mem::size_of::<OutboxEntryMeta>() == 56);
    assert!(core::mem::align_of::<OutboxEntryMeta>() == 8);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::size_of::<OutboxConfig>() == 48);
    assert!(core::mem::align_of::<OutboxConfig>() == 8);
    assert!(core::mem::size_of::<OutboxWorker>() == 64);
    assert!(core::mem::align_of::<OutboxWorker>() == 8);
    assert!(core::mem::size_of::<LeaseOutcome>() == 1);
    assert!(core::mem::align_of::<LeaseOutcome>() == 1);
    assert!(core::mem::size_of::<yomi_storage::OutboxPark>() == 40);
    assert!(core::mem::align_of::<yomi_storage::OutboxPark>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(core::mem::size_of::<OutboxConfig>() == 40);
    assert!(core::mem::align_of::<OutboxConfig>() == 8);
    assert!(core::mem::size_of::<OutboxWorker>() == 56);
    assert!(core::mem::align_of::<OutboxWorker>() == 8);
    assert!(core::mem::size_of::<LeaseOutcome>() == 1);
    assert!(core::mem::align_of::<LeaseOutcome>() == 1);
    assert!(core::mem::size_of::<yomi_storage::OutboxPark>() == 40);
    assert!(core::mem::align_of::<yomi_storage::OutboxPark>() == 8);
};

#[cfg(test)]
mod tests {
    use super::{OutboxConfig, OutboxEntryMeta, OutboxStatus};
    use yomi_id::{EntityKey, EntityKind, LocalPayload};

    fn key(kind: u16, local: u64) -> EntityKey {
        EntityKey {
            kind: EntityKind(kind),
            local_raw: local,
        }
    }

    #[test]
    fn pending_meta_round_trips_target() {
        let meta = OutboxEntryMeta::pending(3, key(1, 9), 11, 0, 11);
        assert_eq!(meta.seq_id(), 3);
        assert_eq!(meta.target(), key(1, 9));
        assert_eq!(meta.created_at_ms(), 11);
        assert_eq!(meta.status(), OutboxStatus::Pending);
        assert_eq!(meta.waiting_on(), None);
        assert_eq!(meta.attempts(), 0);
    }

    #[test]
    fn real_epoch_created_at_is_kept() {
        let now = 1_798_500_000_000;
        let meta = OutboxEntryMeta::pending(1, key(1, 1), now, 0, now);
        assert_eq!(meta.created_at_ms(), now);
        assert_eq!(meta.next_retry_at_ms(), now);
    }

    #[test]
    fn set_waiting_on_keeps_status_and_key_together() {
        let mut meta = OutboxEntryMeta::pending(1, key(1, 1), 11, 0, 11);
        meta.set_waiting_on(Some(key(2, 8))).unwrap();
        assert_eq!(meta.status(), OutboxStatus::WaitingRemote);
        assert_eq!(meta.waiting_on(), Some(key(2, 8)));
        meta.set_waiting_on(Some(key(2, 9))).unwrap();
        assert_eq!(meta.status(), OutboxStatus::WaitingRemote);
        assert_eq!(meta.waiting_on(), Some(key(2, 9)));
        meta.set_waiting_on(None).unwrap();
        assert_eq!(meta.status(), OutboxStatus::Pending);
        assert_eq!(meta.waiting_on(), None);
    }

    #[test]
    fn set_waiting_on_parks_a_lease_and_rejects_failed() {
        let mut leased = OutboxEntryMeta::pending(1, key(1, 1), 11, 0, 11);
        leased.force_status(OutboxStatus::Leased);
        leased.set_waiting_on(Some(key(2, 8))).unwrap();
        assert_eq!(leased.status(), OutboxStatus::WaitingRemote);
        assert_eq!(leased.waiting_on(), Some(key(2, 8)));
        assert_eq!(leased.lease_until_ms(), 0);

        let mut failed = OutboxEntryMeta::pending(1, key(1, 1), 11, 0, 11);
        failed.force_status(OutboxStatus::Failed);
        assert_eq!(
            failed.set_waiting_on(Some(key(2, 8))),
            Err(super::WaitingError::Status)
        );
        assert_eq!(failed.status(), OutboxStatus::Failed);
        assert_eq!(failed.waiting_on(), None);
        assert_eq!(
            failed.set_waiting_on(None),
            Err(super::WaitingError::Status)
        );
        assert_eq!(failed.status(), OutboxStatus::Failed);
    }

    #[test]
    fn default_config_matches_the_module_spec() {
        let cfg = OutboxConfig::DEFAULT;
        assert_eq!(cfg.lease_ms, 30_000);
        assert_eq!(cfg.max_attempts, 5);
        assert_eq!(cfg.base_backoff_ms, 1_000);
        assert_eq!(cfg.max_backoff_ms, 30_000);
        assert_eq!(cfg.dead_letter_max_rows, 200);
        assert_eq!(cfg.dead_letter_max_age_ms, 90 * 24 * 60 * 60 * 1_000);
    }

    #[test]
    fn backoff_schedule_doubles_until_the_cap() {
        let cfg = OutboxConfig::DEFAULT;
        assert_eq!(crate::retry_delay_ms(cfg, 1, 0), 1_000);
        assert_eq!(crate::retry_delay_ms(cfg, 2, 0), 2_000);
        assert_eq!(crate::retry_delay_ms(cfg, 3, 0), 4_000);
        assert_eq!(crate::retry_delay_ms(cfg, 4, 0), 8_000);
        assert_eq!(crate::retry_delay_ms(cfg, 5, 0), 16_000);
        assert_eq!(crate::retry_delay_ms(cfg, 6, 0), 30_000);
        assert_eq!(crate::retry_delay_ms(cfg, 1, 500), 1_500);
    }

    #[test]
    fn payload_carries_only_entity_keys() {
        let payload = LocalPayload::encode(4, key(1, 2), &[key(3, 8)]).unwrap();
        assert_eq!(payload.op_kind(), 4);
        assert_eq!(payload.target(), key(1, 2));
        let (op, target, keys) = LocalPayload::decode(payload.as_bytes()).unwrap();
        assert_eq!(op, 4);
        assert_eq!(target, key(1, 2));
        assert_eq!(keys, [key(3, 8)]);
    }
}
