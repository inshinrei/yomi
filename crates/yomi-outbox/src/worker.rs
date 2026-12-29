use yomi_id::{EntityKey, EntityKind};
use yomi_prim::Counter;
use yomi_storage::{
    IdRow, LeaseWrite, OutboxClaim, OutboxFail, OutboxPark, OutboxState, StorageError, StorageTx,
};

use crate::backoff::failure_delay_ms;
use crate::{OutboxConfig, OutboxEntryMeta, OutboxStatus};

/// Result of a lease-holder write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseOutcome {
    Applied,
    Stale,
}

pub struct OutboxWorker {
    config: OutboxConfig,
    in_flight_seq: u64,
    dead_letter_pruned: u64,
}

impl OutboxWorker {
    pub const fn new(config: OutboxConfig) -> Self {
        Self {
            config,
            in_flight_seq: 0,
            dead_letter_pruned: 0,
        }
    }

    pub const fn with_defaults() -> Self {
        Self::new(OutboxConfig::DEFAULT)
    }

    pub const fn in_flight_seq(&self) -> u64 {
        self.in_flight_seq
    }

    pub fn count(&self, counter: Counter) -> u64 {
        match counter {
            Counter::DeadLetterPruned => self.dead_letter_pruned,
            _ => 0,
        }
    }

    /// Claim next ready entry ordered by `(created_at_ms ASC, seq_id ASC)`.
    pub fn claim_next(
        &mut self,
        tx: &mut dyn StorageTx,
        now_ms: u64,
        is_online: bool,
    ) -> Result<Option<(OutboxEntryMeta, alloc::vec::Vec<u8>, u64)>, StorageError> {
        if !is_online {
            return Ok(None);
        }
        let Some(claim) = tx.claim_outbox(now_ms, self.config.lease_ms)? else {
            return Ok(None);
        };
        self.in_flight_seq = claim.state.seq_id;
        Ok(Some((
            meta_from_claim(&claim)?,
            claim.payload,
            claim.state.lease_gen,
        )))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_failure(
        &mut self,
        tx: &mut dyn StorageTx,
        seq_id: u64,
        lease_gen: u64,
        retryable: bool,
        is_online: bool,
        retry_after_ms: Option<u64>,
        now_ms: u64,
        jitter_u64: u64,
    ) -> Result<LeaseOutcome, StorageError> {
        let state = tx.outbox_state(seq_id)?.ok_or(StorageError::Constraint)?;
        if state.status != OutboxStatus::Leased as u8 || state.lease_gen != lease_gen {
            return Ok(LeaseOutcome::Stale);
        }
        let fail = failure_decision(
            self.config,
            state,
            retryable,
            is_online,
            retry_after_ms,
            now_ms,
            jitter_u64,
        );
        match tx.fail_outbox(&fail)? {
            LeaseWrite::Stale => Ok(LeaseOutcome::Stale),
            LeaseWrite::Applied => {
                if self.in_flight_seq == seq_id {
                    self.in_flight_seq = 0;
                }
                if fail.status == OutboxStatus::Failed as u8 {
                    let pruned = tx.prune_outbox_dead_letter(
                        now_ms,
                        self.config.dead_letter_max_age_ms,
                        self.config.dead_letter_max_rows,
                    )?;
                    self.dead_letter_pruned = self
                        .dead_letter_pruned
                        .saturating_add(u64::try_from(pruned).unwrap_or(u64::MAX));
                }
                Ok(LeaseOutcome::Applied)
            }
        }
    }

    /// Release a lease into `WaitingRemote` without burning an attempt.
    ///
    /// If `dep` is already bound in the persisted `id_map`, the row returns
    /// to `Pending` in this same transaction so a bind between encode and
    /// park cannot lose the wakeup. A stale `lease_gen` changes 0 rows.
    /// Waiting on the row's own target is a normal park: `claim_next` skips
    /// `WaitingRemote`, so the worker keeps draining other ready rows.
    pub fn park_waiting_remote(
        &mut self,
        tx: &mut dyn StorageTx,
        seq_id: u64,
        lease_gen: u64,
        dep: EntityKey,
        now_ms: u64,
    ) -> Result<LeaseOutcome, StorageError> {
        let state = tx.outbox_state(seq_id)?.ok_or(StorageError::Constraint)?;
        if state.status != OutboxStatus::Leased as u8 || state.lease_gen != lease_gen {
            return Ok(LeaseOutcome::Stale);
        }
        let bound = tx.id_by_local(dep.kind.0, dep.local_raw)?.is_some();
        let park = park_decision(seq_id, lease_gen, dep, bound, now_ms);
        match tx.park_outbox(&park)? {
            LeaseWrite::Stale => Ok(LeaseOutcome::Stale),
            LeaseWrite::Applied => {
                if self.in_flight_seq == seq_id {
                    self.in_flight_seq = 0;
                }
                Ok(LeaseOutcome::Applied)
            }
        }
    }

    /// Wake every row parked on `dep`. Indexed by `waiting_on`.
    pub fn on_remote_bound(
        &mut self,
        tx: &mut dyn StorageTx,
        dep: EntityKey,
        now_ms: u64,
    ) -> Result<usize, StorageError> {
        tx.wake_outbox(dep.kind.0, dep.local_raw, now_ms)
    }

    pub fn prune_dead_letter(
        &mut self,
        tx: &mut dyn StorageTx,
        now_ms: u64,
    ) -> Result<usize, StorageError> {
        let pruned = tx.prune_outbox_dead_letter(
            now_ms,
            self.config.dead_letter_max_age_ms,
            self.config.dead_letter_max_rows,
        )?;
        self.dead_letter_pruned = self
            .dead_letter_pruned
            .saturating_add(u64::try_from(pruned).unwrap_or(u64::MAX));
        Ok(pruned)
    }
}

/// Persist a remote bind and wake waiters in the same `write_tx`.
///
/// Production inbound decode must use this (or [`collapse_remote`]) so a
/// bind cannot land without waking `WaitingRemote` rows.
pub fn bind_remote(
    worker: &mut OutboxWorker,
    tx: &mut dyn StorageTx,
    row: &IdRow,
    now_ms: u64,
) -> Result<usize, StorageError> {
    replace_id(tx, row)?;
    worker.on_remote_bound(
        tx,
        EntityKey {
            kind: EntityKind(row.kind),
            local_raw: row.local,
        },
        now_ms,
    )
}

/// Persist a collapsed bind, drop the loser, and wake waiters on both keys.
pub fn collapse_remote(
    worker: &mut OutboxWorker,
    tx: &mut dyn StorageTx,
    winner: &IdRow,
    dropped: EntityKey,
    now_ms: u64,
) -> Result<usize, StorageError> {
    if dropped.kind.0 != winner.kind {
        return Err(StorageError::Constraint);
    }
    let _ = tx.delete_id(dropped.kind.0, dropped.local_raw)?;
    replace_id(tx, winner)?;
    let woke_winner = worker.on_remote_bound(
        tx,
        EntityKey {
            kind: EntityKind(winner.kind),
            local_raw: winner.local,
        },
        now_ms,
    )?;
    let woke_dropped = worker.on_remote_bound(tx, dropped, now_ms)?;
    woke_winner
        .checked_add(woke_dropped)
        .ok_or(StorageError::Corrupt)
}

fn replace_id(tx: &mut dyn StorageTx, row: &IdRow) -> Result<(), StorageError> {
    if tx.id_by_local(row.kind, row.local)?.is_some() {
        let _ = tx.delete_id(row.kind, row.local)?;
    }
    tx.insert_id(row)
}

/// Park when the dependency is still unbound; otherwise requeue as Pending.
pub fn park_decision(
    seq_id: u64,
    lease_gen: u64,
    dep: EntityKey,
    bound: bool,
    now_ms: u64,
) -> OutboxPark {
    if bound {
        OutboxPark {
            seq_id,
            lease_gen,
            waiting_kind: None,
            waiting_local: None,
            now_ms,
        }
    } else {
        OutboxPark {
            seq_id,
            lease_gen,
            waiting_kind: Some(dep.kind.0),
            waiting_local: Some(dep.local_raw),
            now_ms,
        }
    }
}

/// Pure failure decision used by `record_failure` and the no-alloc bench.
pub fn failure_decision(
    cfg: OutboxConfig,
    state: OutboxState,
    retryable: bool,
    is_online: bool,
    retry_after_ms: Option<u64>,
    now_ms: u64,
    jitter_u64: u64,
) -> OutboxFail {
    if !retryable {
        return OutboxFail {
            seq_id: state.seq_id,
            status: OutboxStatus::Failed as u8,
            attempts: state.attempts,
            next_retry_at_ms: state.next_retry_at_ms,
            claimable: false,
            lease_gen: state.lease_gen,
            failed_at_ms: now_ms,
        };
    }
    if !is_online {
        return OutboxFail {
            seq_id: state.seq_id,
            status: OutboxStatus::Pending as u8,
            attempts: state.attempts,
            next_retry_at_ms: now_ms,
            claimable: true,
            lease_gen: state.lease_gen,
            failed_at_ms: 0,
        };
    }
    let attempts = state.attempts.saturating_add(1);
    if attempts >= cfg.max_attempts {
        return OutboxFail {
            seq_id: state.seq_id,
            status: OutboxStatus::Failed as u8,
            attempts,
            next_retry_at_ms: state.next_retry_at_ms,
            claimable: false,
            lease_gen: state.lease_gen,
            failed_at_ms: now_ms,
        };
    }
    let delay = failure_delay_ms(cfg, attempts, retry_after_ms, jitter_u64);
    let next_retry_at_ms = now_ms.saturating_add(delay);
    OutboxFail {
        seq_id: state.seq_id,
        status: OutboxStatus::Pending as u8,
        attempts,
        next_retry_at_ms,
        claimable: delay == 0,
        lease_gen: state.lease_gen,
        failed_at_ms: 0,
    }
}

fn meta_from_claim(claim: &OutboxClaim) -> Result<OutboxEntryMeta, StorageError> {
    let status = OutboxStatus::from_code(claim.state.status).ok_or(StorageError::Corrupt)?;
    if claim.state.waiting_kind.is_some() != claim.state.waiting_local.is_some() {
        return Err(StorageError::Corrupt);
    }
    Ok(OutboxEntryMeta::from_store(
        claim.state.seq_id,
        EntityKey {
            kind: EntityKind(claim.state.target_kind),
            local_raw: claim.state.target_local,
        },
        claim.state.created_at_ms,
        claim.state.lease_until_ms,
        claim.state.next_retry_at_ms,
        claim.state.attempts,
        status,
    ))
}
