use yomi_id::{EntityKey, EntityKind};

/// 56 B / align 8 on both 64-bit and wasm32.
///
/// Target and waiting keys are stored as `(local, kind)` so every timestamp
/// and local id stays a full `u64`.
#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxEntryMeta {
    seq_id: u64,
    target_local: u64,
    created_at_ms: u64,
    lease_until_ms: u64,
    next_retry_at_ms: u64,
    waiting_local: u64,
    target_kind: u16,
    waiting_kind: u16,
    op_kind: u16,
    attempts: u8,
    status: OutboxStatus,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboxStatus {
    Pending = 0,
    Leased = 1,
    WaitingRemote = 2,
    Failed = 3,
}

impl OutboxStatus {
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Pending),
            1 => Some(Self::Leased),
            2 => Some(Self::WaitingRemote),
            3 => Some(Self::Failed),
            _ => None,
        }
    }
}

impl OutboxEntryMeta {
    pub const fn pending(
        seq_id: u64,
        target: EntityKey,
        created_at_ms: u64,
        lease_until_ms: u64,
        next_retry_at_ms: u64,
    ) -> Self {
        Self {
            seq_id,
            target_local: target.local_raw,
            created_at_ms,
            lease_until_ms,
            next_retry_at_ms,
            waiting_local: 0,
            target_kind: target.kind.0,
            waiting_kind: 0,
            op_kind: 0,
            attempts: 0,
            status: OutboxStatus::Pending,
        }
    }

    pub fn from_store(
        seq_id: u64,
        target: EntityKey,
        created_at_ms: u64,
        lease_until_ms: u64,
        next_retry_at_ms: u64,
        attempts: u8,
        status: OutboxStatus,
    ) -> Self {
        Self {
            seq_id,
            target_local: target.local_raw,
            created_at_ms,
            lease_until_ms,
            next_retry_at_ms,
            waiting_local: 0,
            target_kind: target.kind.0,
            waiting_kind: 0,
            op_kind: 0,
            attempts,
            status,
        }
    }

    pub fn set_op_kind(&mut self, op_kind: u16) {
        self.op_kind = op_kind;
    }

    pub const fn seq_id(self) -> u64 {
        self.seq_id
    }

    pub const fn target(self) -> EntityKey {
        EntityKey {
            kind: EntityKind(self.target_kind),
            local_raw: self.target_local,
        }
    }

    pub const fn op_kind(self) -> u16 {
        self.op_kind
    }

    /// Stored target local that forms `reqId`. Collapse and lease recovery
    /// keep this local, so `to_req_id()` stays constant across retries.
    pub const fn req_local(self) -> yomi_id::LocalId<()> {
        yomi_id::LocalId::from_raw(self.target_local)
    }

    pub const fn created_at_ms(self) -> u64 {
        self.created_at_ms
    }

    pub const fn lease_until_ms(self) -> u64 {
        self.lease_until_ms
    }

    pub const fn next_retry_at_ms(self) -> u64 {
        self.next_retry_at_ms
    }

    pub const fn attempts(self) -> u8 {
        self.attempts
    }

    pub const fn status(self) -> OutboxStatus {
        self.status
    }

    pub fn waiting_on(self) -> Option<EntityKey> {
        if self.status != OutboxStatus::WaitingRemote {
            None
        } else {
            Some(EntityKey {
                kind: EntityKind(self.waiting_kind),
                local_raw: self.waiting_local,
            })
        }
    }

    pub fn set_waiting_on(&mut self, waiting_on: Option<EntityKey>) -> Result<(), WaitingError> {
        match waiting_on {
            None => {
                if self.status == OutboxStatus::WaitingRemote {
                    self.waiting_kind = 0;
                    self.waiting_local = 0;
                    self.status = OutboxStatus::Pending;
                    Ok(())
                } else if self.status == OutboxStatus::Pending {
                    Ok(())
                } else {
                    Err(WaitingError::Status)
                }
            }
            Some(key) => {
                if self.status != OutboxStatus::Pending
                    && self.status != OutboxStatus::WaitingRemote
                    && self.status != OutboxStatus::Leased
                {
                    return Err(WaitingError::Status);
                }
                self.waiting_kind = key.kind.0;
                self.waiting_local = key.local_raw;
                self.lease_until_ms = 0;
                self.status = OutboxStatus::WaitingRemote;
                Ok(())
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn force_status(&mut self, status: OutboxStatus) {
        self.status = status;
    }
}

/// `set_waiting_on` rejected a status that cannot park or unpark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitingError {
    Status,
}

const _: () = {
    assert!(core::mem::size_of::<OutboxEntryMeta>() == 56);
    assert!(core::mem::align_of::<OutboxEntryMeta>() == 8);
    assert!(core::mem::size_of::<OutboxStatus>() == 1);
};
