#![forbid(unsafe_code)]
#![no_std]

mod meta;

pub use meta::{OutboxEntryMeta, OutboxStatus};
pub use yomi_id::LocalPayload;

use yomi_id::{EntityKey, LocalPayload as Payload};
use yomi_storage::{OutboxInsert, StorageError, StorageTx};

/// Defaults from the outbox module spec. Leasing and prune consume these later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxConfig {
    pub lease_ms: u64,
    pub max_attempts: u8,
    pub base_backoff_ms: u64,
    pub max_backoff_ms: u64,
    pub dead_letter_max_rows: usize,
    pub dead_letter_max_age_ms: u64,
}

impl OutboxConfig {
    pub const DEFAULT: Self = Self {
        lease_ms: 30_000,
        max_attempts: 5,
        base_backoff_ms: 1_000,
        max_backoff_ms: 30_000,
        dead_letter_max_rows: 200,
        dead_letter_max_age_ms: 90 * 24 * 60 * 60 * 1_000,
    };
}

pub struct OutboxWorker;

impl OutboxWorker {
    /// Enqueue inside the same SQLite `write_tx` as the optimistic domain row.
    pub fn enqueue_in_tx(
        tx: &mut dyn StorageTx,
        target: EntityKey,
        op_kind: u16,
        payload: &Payload,
        now_ms: u64,
    ) -> Result<u64, StorageError> {
        let decoded = Payload::decode(payload.as_bytes()).map_err(|_| StorageError::Constraint)?;
        if decoded.0 != op_kind || decoded.1 != target {
            return Err(StorageError::Constraint);
        }
        tx.insert_outbox(&OutboxInsert {
            target_kind: target.kind.0,
            target_local: target.local_raw,
            op_kind,
            payload: payload.as_bytes(),
            now_ms,
        })
    }
}

const _: () = {
    assert!(core::mem::size_of::<OutboxStatus>() == 1);
    assert!(core::mem::align_of::<OutboxStatus>() == 1);
};

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::size_of::<OutboxEntryMeta>() <= 64);
    assert!(core::mem::align_of::<OutboxEntryMeta>() == 8);
    assert!(core::mem::size_of::<OutboxConfig>() == 48);
    assert!(core::mem::align_of::<OutboxConfig>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(core::mem::size_of::<OutboxEntryMeta>() <= 56);
    assert!(core::mem::align_of::<OutboxEntryMeta>() == 8);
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
        let meta = OutboxEntryMeta::pending(3, key(1, 9), 11, 0, 11).unwrap();
        assert_eq!(meta.seq_id(), 3);
        assert_eq!(meta.target(), key(1, 9));
        assert_eq!(meta.created_at_ms(), 11);
        assert_eq!(meta.status(), OutboxStatus::Pending);
        assert_eq!(meta.waiting_on(), None);
        assert_eq!(meta.attempts(), 0);
        let size = core::mem::size_of::<OutboxEntryMeta>();
        let align = core::mem::align_of::<OutboxEntryMeta>();
        assert_eq!(align, 8);
        if cfg!(target_pointer_width = "64") {
            assert!(size <= 64, "{size}");
        } else {
            assert!(size <= 56, "{size}");
        }
    }

    #[test]
    fn created_at_above_u32_is_rejected() {
        assert!(OutboxEntryMeta::pending(1, key(1, 1), u64::from(u32::MAX) + 1, 0, 0).is_none());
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
    fn payload_carries_only_entity_keys() {
        let payload = LocalPayload::encode(4, key(1, 2), &[key(3, 8)]).unwrap();
        let (op, target, keys) = LocalPayload::decode(payload.as_bytes()).unwrap();
        assert_eq!(op, 4);
        assert_eq!(target, key(1, 2));
        assert_eq!(keys, [key(3, 8)]);
    }
}
