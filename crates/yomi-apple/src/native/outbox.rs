use rusqlite::{CachedStatement, Connection, OptionalExtension, params};
use yomi_storage::{
    ACK_MARKER_MAX_BYTES, COUNT_FAILED_SQL, LeaseWrite, OUTBOX_AGE_SQL, OUTBOX_CLAIM_SQL,
    OUTBOX_COMPLETE_SQL, OUTBOX_DEMOTE_SQL, OUTBOX_EVICT_SQL, OUTBOX_FAIL_SQL, OUTBOX_LEASE_SQL,
    OUTBOX_PARK_SQL, OUTBOX_PROMOTE_SQL, OUTBOX_RECOVER_SQL, OUTBOX_REQUEUE_SQL, OUTBOX_STATE_SQL,
    OUTBOX_WAKE_SQL, OutboxClaim, OutboxFail, OutboxPark, OutboxState, SELECT_ACK_SQL,
    StorageError, UPSERT_ACK_SQL, put_u64, take_u64,
};

use super::sql::{map_err, map_row_err};

pub(crate) struct OutboxWrite<'conn> {
    conn: &'conn Connection,
    demote: CachedStatement<'conn>,
    promote: CachedStatement<'conn>,
    recover: CachedStatement<'conn>,
    claim: CachedStatement<'conn>,
    lease: CachedStatement<'conn>,
    state: CachedStatement<'conn>,
    fail: CachedStatement<'conn>,
    park: CachedStatement<'conn>,
    requeue: CachedStatement<'conn>,
    wake: CachedStatement<'conn>,
    age: CachedStatement<'conn>,
    failed_count: CachedStatement<'conn>,
    evict: CachedStatement<'conn>,
}

pub(crate) struct OutboxRead<'conn> {
    state: CachedStatement<'conn>,
}

impl<'conn> OutboxWrite<'conn> {
    pub(crate) fn prepare(conn: &'conn Connection) -> Result<Self, StorageError> {
        Ok(Self {
            conn,
            demote: conn.prepare_cached(OUTBOX_DEMOTE_SQL).map_err(map_err)?,
            promote: conn.prepare_cached(OUTBOX_PROMOTE_SQL).map_err(map_err)?,
            recover: conn.prepare_cached(OUTBOX_RECOVER_SQL).map_err(map_err)?,
            claim: conn.prepare_cached(OUTBOX_CLAIM_SQL).map_err(map_err)?,
            lease: conn.prepare_cached(OUTBOX_LEASE_SQL).map_err(map_err)?,
            state: conn.prepare_cached(OUTBOX_STATE_SQL).map_err(map_err)?,
            fail: conn.prepare_cached(OUTBOX_FAIL_SQL).map_err(map_err)?,
            park: conn.prepare_cached(OUTBOX_PARK_SQL).map_err(map_err)?,
            requeue: conn.prepare_cached(OUTBOX_REQUEUE_SQL).map_err(map_err)?,
            wake: conn.prepare_cached(OUTBOX_WAKE_SQL).map_err(map_err)?,
            age: conn.prepare_cached(OUTBOX_AGE_SQL).map_err(map_err)?,
            failed_count: conn.prepare_cached(COUNT_FAILED_SQL).map_err(map_err)?,
            evict: conn.prepare_cached(OUTBOX_EVICT_SQL).map_err(map_err)?,
        })
    }

    pub(crate) fn state(&mut self, seq_id: u64) -> Result<Option<OutboxState>, StorageError> {
        fetch_state(&mut self.state, seq_id)
    }

    pub(crate) fn claim(
        &mut self,
        now_ms: u64,
        lease_ms: u64,
    ) -> Result<Option<OutboxClaim>, StorageError> {
        let now = put_u64(now_ms);
        self.demote.execute(params![now]).map_err(map_err)?;
        self.promote.execute(params![now]).map_err(map_err)?;
        self.recover.execute(params![now]).map_err(map_err)?;
        let found = self
            .claim
            .query_row(params![0i64, now], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, Vec<u8>>(10)?,
                    row.get::<_, i64>(12)?,
                ))
            })
            .optional()
            .map_err(map_row_err)?;
        let Some((
            seq,
            kind,
            local,
            wait_kind,
            wait_local,
            created,
            retry,
            attempts,
            payload,
            op_kind,
        )) = found
        else {
            return Ok(None);
        };
        let seq_id = take_u64(seq);
        let lease_until_ms = now_ms.saturating_add(lease_ms);
        let lease_gen = self
            .lease
            .query_row(params![seq, put_u64(lease_until_ms)], |row| {
                row.get::<_, i64>(0)
            })
            .optional()
            .map_err(map_row_err)?
            .ok_or(StorageError::Constraint)?;
        Ok(Some(OutboxClaim {
            state: OutboxState {
                seq_id,
                target_kind: u16::try_from(kind).map_err(|_| StorageError::Corrupt)?,
                target_local: take_u64(local),
                waiting_kind: opt_u16(wait_kind)?,
                waiting_local: wait_local.map(take_u64),
                created_at_ms: take_u64(created),
                lease_until_ms,
                next_retry_at_ms: take_u64(retry),
                attempts: u8::try_from(attempts).map_err(|_| StorageError::Corrupt)?,
                status: 1,
                claimable: false,
                op_kind: u16::try_from(op_kind).map_err(|_| StorageError::Corrupt)?,
                lease_gen: take_u64(lease_gen),
                failed_at_ms: 0,
            },
            payload,
        }))
    }

    pub(crate) fn fail(&mut self, fail: &OutboxFail) -> Result<LeaseWrite, StorageError> {
        let changed = self
            .fail
            .execute(params![
                put_u64(fail.seq_id),
                i64::from(fail.status),
                i64::from(fail.attempts),
                put_u64(fail.next_retry_at_ms),
                i64::from(fail.claimable),
                put_u64(fail.failed_at_ms),
                put_u64(fail.lease_gen),
            ])
            .map_err(map_err)?;
        if changed == 1 {
            Ok(LeaseWrite::Applied)
        } else {
            Ok(LeaseWrite::Stale)
        }
    }

    pub(crate) fn park(&mut self, park: &OutboxPark) -> Result<LeaseWrite, StorageError> {
        let changed = match (park.waiting_kind, park.waiting_local) {
            (Some(kind), Some(local)) => self
                .park
                .execute(params![
                    put_u64(park.seq_id),
                    i64::from(kind),
                    put_u64(local),
                    put_u64(park.lease_gen),
                ])
                .map_err(map_err)?,
            (None, None) => self
                .requeue
                .execute(params![put_u64(park.seq_id), put_u64(park.lease_gen)])
                .map_err(map_err)?,
            _ => return Err(StorageError::Constraint),
        };
        if changed == 1 {
            Ok(LeaseWrite::Applied)
        } else {
            Ok(LeaseWrite::Stale)
        }
    }

    pub(crate) fn wake(
        &mut self,
        waiting_kind: u16,
        waiting_local: u64,
    ) -> Result<usize, StorageError> {
        self.wake
            .execute(params![i64::from(waiting_kind), put_u64(waiting_local)])
            .map_err(map_err)
    }

    pub(crate) fn prune(
        &mut self,
        now_ms: u64,
        max_age_ms: u64,
        max_rows: usize,
    ) -> Result<usize, StorageError> {
        let aged = if now_ms < max_age_ms {
            0
        } else {
            self.age
                .execute(params![put_u64(now_ms - max_age_ms)])
                .map_err(map_err)?
        };
        let count: i64 = self
            .failed_count
            .query_row([], |row| row.get(0))
            .map_err(map_row_err)?;
        let count = usize::try_from(count).map_err(|_| StorageError::Corrupt)?;
        let extra = count.saturating_sub(max_rows);
        let evicted = if extra == 0 {
            0
        } else {
            self.evict
                .execute(params![
                    i64::try_from(extra).map_err(|_| StorageError::Constraint)?
                ])
                .map_err(map_err)?
        };
        aged.checked_add(evicted).ok_or(StorageError::Corrupt)
    }

    pub(crate) fn ack_marker(
        &mut self,
        kind: u16,
        local: u64,
    ) -> Result<Option<String>, StorageError> {
        self.conn
            .prepare_cached(SELECT_ACK_SQL)
            .map_err(map_err)?
            .query_row(params![i64::from(kind), put_u64(local)], |row| row.get(0))
            .optional()
            .map_err(map_row_err)
    }

    pub(crate) fn put_ack_marker(
        &mut self,
        kind: u16,
        local: u64,
        marker: &str,
    ) -> Result<(), StorageError> {
        if marker.len() > ACK_MARKER_MAX_BYTES {
            return Err(StorageError::Constraint);
        }
        self.conn
            .prepare_cached(UPSERT_ACK_SQL)
            .map_err(map_err)?
            .execute(params![i64::from(kind), put_u64(local), marker])
            .map_err(map_err)?;
        Ok(())
    }

    pub(crate) fn complete(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
    ) -> Result<LeaseWrite, StorageError> {
        let changed = self
            .conn
            .prepare_cached(OUTBOX_COMPLETE_SQL)
            .map_err(map_err)?
            .execute(params![put_u64(seq_id), put_u64(lease_gen)])
            .map_err(map_err)?;
        if changed == 1 {
            Ok(LeaseWrite::Applied)
        } else {
            Ok(LeaseWrite::Stale)
        }
    }

    pub(crate) fn lease_ack(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
    ) -> Result<yomi_storage::LeaseAck, StorageError> {
        super::sql_ack::lease_ack(self.conn, seq_id, lease_gen)
    }

    pub(crate) fn target_acked(&mut self, kind: u16, local: u64) -> Result<bool, StorageError> {
        super::sql_ack::target_acked(self.conn, kind, local)
    }

    pub(crate) fn canonical_local(&mut self, kind: u16, local: u64) -> Result<u64, StorageError> {
        super::sql_ack::canonical_local(self.conn, kind, local)
    }

    pub(crate) fn retarget_ack_marker(
        &mut self,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) -> Result<(), StorageError> {
        super::sql_ack::retarget_ack_marker(self.conn, kind, dropped, winner)
    }
}

impl<'conn> OutboxRead<'conn> {
    pub(crate) fn prepare(conn: &'conn Connection) -> Result<Self, StorageError> {
        Ok(Self {
            state: conn.prepare_cached(OUTBOX_STATE_SQL).map_err(map_err)?,
        })
    }

    pub(crate) fn state(&mut self, seq_id: u64) -> Result<Option<OutboxState>, StorageError> {
        fetch_state(&mut self.state, seq_id)
    }
}

fn fetch_state(
    stmt: &mut CachedStatement<'_>,
    seq_id: u64,
) -> Result<Option<OutboxState>, StorageError> {
    let found = stmt
        .query_row(params![put_u64(seq_id)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, i64>(9)?,
                row.get::<_, i64>(10)?,
                row.get::<_, i64>(11)?,
                row.get::<_, i64>(12)?,
            ))
        })
        .optional()
        .map_err(map_row_err)?;
    match found {
        None => Ok(None),
        Some((
            kind,
            local,
            wait_kind,
            wait_local,
            created,
            lease,
            retry,
            attempts,
            status,
            claim,
            lease_gen,
            failed_at,
            op_kind,
        )) => Ok(Some(OutboxState {
            seq_id,
            target_kind: u16::try_from(kind).map_err(|_| StorageError::Corrupt)?,
            target_local: take_u64(local),
            waiting_kind: opt_u16(wait_kind)?,
            waiting_local: wait_local.map(take_u64),
            created_at_ms: take_u64(created),
            lease_until_ms: take_u64(lease),
            next_retry_at_ms: take_u64(retry),
            attempts: u8::try_from(attempts).map_err(|_| StorageError::Corrupt)?,
            status: u8::try_from(status).map_err(|_| StorageError::Corrupt)?,
            claimable: claim != 0,
            op_kind: u16::try_from(op_kind).map_err(|_| StorageError::Corrupt)?,
            lease_gen: take_u64(lease_gen),
            failed_at_ms: take_u64(failed_at),
        })),
    }
}

fn opt_u16(value: Option<i64>) -> Result<Option<u16>, StorageError> {
    match value {
        None => Ok(None),
        Some(raw) => u16::try_from(raw)
            .map(Some)
            .map_err(|_| StorageError::Corrupt),
    }
}
