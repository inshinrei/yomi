use yomi_id::{EntityKey, EntityKind};

/// Packed to the F-003 budget: 64 B / align 8 on 64-bit, 56 B / align 8 on wasm32.
///
/// `created_at_ms` is stored as `u32` so the wasm32 layout fits. `waiting_on`
/// splits the local raw into pointer-width halves.
#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxEntryMeta {
    seq_id: u64,
    target: EntityKey,
    lease_until_ms: u64,
    next_retry_at_ms: u64,
    attempts: u8,
    status: OutboxStatus,
    waiting_kind: u16,
    created_at_ms: u32,
    waiting_hi: usize,
    waiting_lo: usize,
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
    pub fn pending(
        seq_id: u64,
        target: EntityKey,
        created_at_ms: u64,
        lease_until_ms: u64,
        next_retry_at_ms: u64,
    ) -> Option<Self> {
        let created = u32::try_from(created_at_ms).ok()?;
        Some(Self {
            seq_id,
            target,
            lease_until_ms,
            next_retry_at_ms,
            attempts: 0,
            status: OutboxStatus::Pending,
            waiting_kind: 0,
            created_at_ms: created,
            waiting_hi: 0,
            waiting_lo: 0,
        })
    }

    pub const fn seq_id(self) -> u64 {
        self.seq_id
    }

    pub const fn target(self) -> EntityKey {
        self.target
    }

    pub const fn created_at_ms(self) -> u64 {
        self.created_at_ms as u64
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
                local_raw: join_local(self.waiting_hi, self.waiting_lo),
            })
        }
    }

    pub fn set_waiting_on(&mut self, waiting_on: Option<EntityKey>) {
        match waiting_on {
            None => {
                self.waiting_kind = 0;
                self.waiting_hi = 0;
                self.waiting_lo = 0;
            }
            Some(key) => {
                self.waiting_kind = key.kind.0;
                let (hi, lo) = split_local(key.local_raw);
                self.waiting_hi = hi;
                self.waiting_lo = lo;
            }
        }
    }
}

fn split_local(raw: u64) -> (usize, usize) {
    if cfg!(target_pointer_width = "64") {
        (0, raw as usize)
    } else {
        ((raw >> 32) as usize, raw as usize)
    }
}

fn join_local(hi: usize, lo: usize) -> u64 {
    if cfg!(target_pointer_width = "64") {
        lo as u64
    } else {
        ((hi as u64) << 32) | (lo as u64 & 0xffff_ffff)
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::size_of::<OutboxEntryMeta>() <= 64);
    assert!(core::mem::align_of::<OutboxEntryMeta>() == 8);
    assert!(core::mem::size_of::<OutboxStatus>() == 1);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(core::mem::size_of::<OutboxEntryMeta>() <= 56);
    assert!(core::mem::align_of::<OutboxEntryMeta>() == 8);
    assert!(core::mem::size_of::<OutboxStatus>() == 1);
};
