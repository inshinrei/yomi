use rusqlite::{CachedStatement, Connection, OptionalExtension, params};
use yomi_storage::{
    COUNT_FAILED_SQL, LeaseWrite, OUTBOX_AGE_SQL, OUTBOX_ANY_DUE_SQL, OUTBOX_ANY_EXPIRED_SQL,
    OUTBOX_CLAIM_HEAD_SQL, OUTBOX_CLAIM_SQL, OUTBOX_DEMOTE_SQL, OUTBOX_DUE_SAMPLE_SQL,
    OUTBOX_EVICT_SQL, OUTBOX_EXPIRED_SAMPLE_SQL, OUTBOX_FAIL_SQL, OUTBOX_LEASE_SQL,
    OUTBOX_LEASED_HEAD_SQL, OUTBOX_LEASED_WALK_SQL, OUTBOX_PROMOTE_SQL, OUTBOX_RECONCILE_BATCH,
    OUTBOX_RECONCILE_SCAN, OUTBOX_RECOVER_SQL, OUTBOX_STATE_SQL, OUTBOX_UNREADY_HEAD_SQL,
    OUTBOX_UNREADY_WALK_SQL, OutboxClaim, OutboxFail, OutboxState, StorageError, put_u64, take_u64,
};

use super::sql::{map_err, map_row_err};

pub(crate) struct OutboxWrite<'conn> {
    demote: CachedStatement<'conn>,
    unready_head: CachedStatement<'conn>,
    unready_walk: CachedStatement<'conn>,
    due_sample: CachedStatement<'conn>,
    any_due: CachedStatement<'conn>,
    leased_head: CachedStatement<'conn>,
    leased_walk: CachedStatement<'conn>,
    expired_sample: CachedStatement<'conn>,
    any_expired: CachedStatement<'conn>,
    claim_head: CachedStatement<'conn>,
    promote: CachedStatement<'conn>,
    recover: CachedStatement<'conn>,
    claim: CachedStatement<'conn>,
    lease: CachedStatement<'conn>,
    state: CachedStatement<'conn>,
    fail: CachedStatement<'conn>,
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
            demote: conn.prepare_cached(OUTBOX_DEMOTE_SQL).map_err(map_err)?,
            unready_head: conn
                .prepare_cached(OUTBOX_UNREADY_HEAD_SQL)
                .map_err(map_err)?,
            unready_walk: conn
                .prepare_cached(OUTBOX_UNREADY_WALK_SQL)
                .map_err(map_err)?,
            due_sample: conn
                .prepare_cached(OUTBOX_DUE_SAMPLE_SQL)
                .map_err(map_err)?,
            any_due: conn.prepare_cached(OUTBOX_ANY_DUE_SQL).map_err(map_err)?,
            leased_head: conn
                .prepare_cached(OUTBOX_LEASED_HEAD_SQL)
                .map_err(map_err)?,
            leased_walk: conn
                .prepare_cached(OUTBOX_LEASED_WALK_SQL)
                .map_err(map_err)?,
            expired_sample: conn
                .prepare_cached(OUTBOX_EXPIRED_SAMPLE_SQL)
                .map_err(map_err)?,
            any_expired: conn
                .prepare_cached(OUTBOX_ANY_EXPIRED_SQL)
                .map_err(map_err)?,
            claim_head: conn
                .prepare_cached(OUTBOX_CLAIM_HEAD_SQL)
                .map_err(map_err)?,
            promote: conn.prepare_cached(OUTBOX_PROMOTE_SQL).map_err(map_err)?,
            recover: conn.prepare_cached(OUTBOX_RECOVER_SQL).map_err(map_err)?,
            claim: conn.prepare_cached(OUTBOX_CLAIM_SQL).map_err(map_err)?,
            lease: conn.prepare_cached(OUTBOX_LEASE_SQL).map_err(map_err)?,
            state: conn.prepare_cached(OUTBOX_STATE_SQL).map_err(map_err)?,
            fail: conn.prepare_cached(OUTBOX_FAIL_SQL).map_err(map_err)?,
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
        self.reconcile(now)?;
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
                ))
            })
            .optional()
            .map_err(map_row_err)?;
        let Some((seq, kind, local, wait_kind, wait_local, created, retry, attempts, payload)) =
            found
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
                lease_gen: take_u64(lease_gen),
                failed_at_ms: 0,
            },
            payload,
        }))
    }

    fn reconcile(&mut self, now: i64) -> Result<(), StorageError> {
        let mut writes = 0;
        while writes < OUTBOX_RECONCILE_BATCH {
            let due = self.oldest_due(now)?;
            let expired = self.oldest_expired(now)?;
            let unready = pick(due, expired);
            if head_wins(self.claim_head_key(now)?, unready_key(due, expired)) {
                break;
            }
            match unready {
                Some(Pick::Due(seq)) => {
                    self.promote.execute(params![seq]).map_err(map_err)?;
                }
                Some(Pick::Lease(seq)) => {
                    self.recover.execute(params![seq, now]).map_err(map_err)?;
                }
                None => break,
            }
            writes += 1;
        }
        Ok(())
    }

    fn claim_head_key(&mut self, now: i64) -> Result<Option<(u64, u64)>, StorageError> {
        let found = self
            .claim_head
            .query_row(params![0i64, now], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })
            .optional()
            .map_err(map_row_err)?;
        Ok(found.map(|(seq, created)| (take_u64(created), take_u64(seq))))
    }

    fn oldest_due(&mut self, now: i64) -> Result<Option<(i64, u64)>, StorageError> {
        let Some(row) = fetch_unready(&mut self.unready_head, params![0i64])? else {
            return Ok(None);
        };
        if row.2 <= now {
            return Ok(Some((row.0, take_u64(row.1))));
        }
        if !exists(&mut self.any_due, now)? {
            return Ok(None);
        }
        if let Some(found) = walk_due(&mut self.unready_walk, now)? {
            return Ok(Some(found));
        }
        sample_oldest(&mut self.due_sample, now)
    }

    fn oldest_expired(&mut self, now: i64) -> Result<Option<(i64, u64)>, StorageError> {
        let Some(row) = fetch_leased(&mut self.leased_head, params![0i64])? else {
            return Ok(None);
        };
        if row.2 <= now {
            return Ok(Some((row.0, take_u64(row.1))));
        }
        if !exists(&mut self.any_expired, now)? {
            return Ok(None);
        }
        if let Some(found) = walk_expired(&mut self.leased_walk, now)? {
            return Ok(Some(found));
        }
        sample_oldest(&mut self.expired_sample, now)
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

enum Pick {
    Due(i64),
    Lease(i64),
}

fn unready_key(due: Option<(i64, u64)>, expired: Option<(i64, u64)>) -> Option<(u64, u64)> {
    match (due, expired) {
        (None, None) => None,
        (Some(due), None) => Some((due.1, take_u64(due.0))),
        (None, Some(lease)) => Some((lease.1, take_u64(lease.0))),
        (Some(due), Some(lease)) => {
            let due_key = (due.1, take_u64(due.0));
            let lease_key = (lease.1, take_u64(lease.0));
            Some(if due_key <= lease_key {
                due_key
            } else {
                lease_key
            })
        }
    }
}

fn head_wins(head: Option<(u64, u64)>, unready: Option<(u64, u64)>) -> bool {
    match (head, unready) {
        (_, None) => true,
        (None, Some(_)) => false,
        (Some(head), Some(unready)) => head <= unready,
    }
}

fn pick(due: Option<(i64, u64)>, expired: Option<(i64, u64)>) -> Option<Pick> {
    match (due, expired) {
        (None, None) => None,
        (Some(due), None) => Some(Pick::Due(due.0)),
        (None, Some(lease)) => Some(Pick::Lease(lease.0)),
        (Some(due), Some(lease)) => {
            if (due.1, take_u64(due.0)) <= (lease.1, take_u64(lease.0)) {
                Some(Pick::Due(due.0))
            } else {
                Some(Pick::Lease(lease.0))
            }
        }
    }
}

fn exists(stmt: &mut CachedStatement<'_>, now: i64) -> Result<bool, StorageError> {
    let found = stmt
        .query_row(params![now], |row| row.get::<_, i64>(0))
        .optional()
        .map_err(map_row_err)?;
    Ok(found.is_some())
}

fn fetch_unready(
    stmt: &mut CachedStatement<'_>,
    params: impl rusqlite::Params,
) -> Result<Option<(i64, i64, i64)>, StorageError> {
    stmt.query_row(params, |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .optional()
        .map_err(map_row_err)
}

fn fetch_leased(
    stmt: &mut CachedStatement<'_>,
    params: impl rusqlite::Params,
) -> Result<Option<(i64, i64, i64)>, StorageError> {
    stmt.query_row(params, |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .optional()
        .map_err(map_row_err)
}

fn walk_due(stmt: &mut CachedStatement<'_>, now: i64) -> Result<Option<(i64, u64)>, StorageError> {
    let mut rows = stmt.query(params![0i64]).map_err(map_err)?;
    let mut seen = 0;
    while seen < OUTBOX_RECONCILE_SCAN {
        let Some(row) = rows.next().map_err(map_err)? else {
            return Ok(None);
        };
        let retry: i64 = row.get(2).map_err(map_row_err)?;
        if retry <= now {
            let seq: i64 = row.get(0).map_err(map_row_err)?;
            let created: i64 = row.get(1).map_err(map_row_err)?;
            return Ok(Some((seq, take_u64(created))));
        }
        seen += 1;
    }
    Ok(None)
}

fn walk_expired(
    stmt: &mut CachedStatement<'_>,
    now: i64,
) -> Result<Option<(i64, u64)>, StorageError> {
    let mut rows = stmt.query(params![0i64]).map_err(map_err)?;
    let mut seen = 0;
    while seen < OUTBOX_RECONCILE_SCAN {
        let Some(row) = rows.next().map_err(map_err)? else {
            return Ok(None);
        };
        let until: i64 = row.get(2).map_err(map_row_err)?;
        if until <= now {
            let seq: i64 = row.get(0).map_err(map_row_err)?;
            let created: i64 = row.get(1).map_err(map_row_err)?;
            return Ok(Some((seq, take_u64(created))));
        }
        seen += 1;
    }
    Ok(None)
}

fn sample_oldest(
    stmt: &mut CachedStatement<'_>,
    now: i64,
) -> Result<Option<(i64, u64)>, StorageError> {
    let mut rows = stmt.query(params![now]).map_err(map_err)?;
    let mut best: Option<(i64, u64)> = None;
    while let Some(row) = rows.next().map_err(map_err)? {
        let seq: i64 = row.get(0).map_err(map_row_err)?;
        let created = take_u64(row.get::<_, i64>(1).map_err(map_row_err)?);
        let key = (created, take_u64(seq));
        let better = match best {
            None => true,
            Some((best_seq, best_created)) => key < (best_created, take_u64(best_seq)),
        };
        if better {
            best = Some((seq, created));
        }
    }
    Ok(best)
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
