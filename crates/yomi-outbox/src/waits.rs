use alloc::vec::Vec;

use yomi_id::{
    EntityKey, HighWater, IdPersist, LocalId, ParkWrite, PersistError, RemoteCols, SendPrep,
    WaitPort,
};
use yomi_storage::{StorageError, StorageTx, TxIds};

use crate::{LeaseOutcome, OutboxWorker};

/// One caller transaction: identity persistence plus outbox park and wake.
pub struct OutboxWaits<'a> {
    ids: TxIds<'a>,
    worker: &'a mut OutboxWorker,
    now_ms: u64,
}

impl<'a> OutboxWaits<'a> {
    pub fn new(worker: &'a mut OutboxWorker, tx: &'a mut dyn StorageTx, now_ms: u64) -> Self {
        Self {
            ids: TxIds::new(tx),
            worker,
            now_ms,
        }
    }

    pub(crate) fn tx_mut(&mut self) -> &mut dyn StorageTx {
        self.ids.tx_mut()
    }

    pub(crate) fn worker_and_tx(&mut self) -> (&mut OutboxWorker, &mut dyn StorageTx) {
        (self.worker, self.ids.tx_mut())
    }
}

impl HighWater for OutboxWaits<'_> {
    fn high_water(&mut self) -> Result<u64, PersistError> {
        self.ids.high_water()
    }
}

impl IdPersist for OutboxWaits<'_> {
    fn id_by_local(&mut self, kind: u16, local: u64) -> Result<Option<RemoteCols>, PersistError> {
        self.ids.id_by_local(kind, local)
    }
    fn id_by_remote(
        &mut self,
        kind: u16,
        remote: &RemoteCols,
    ) -> Result<Option<u64>, PersistError> {
        self.ids.id_by_remote(kind, remote)
    }
    fn insert_id(
        &mut self,
        kind: u16,
        local: u64,
        remote: &RemoteCols,
    ) -> Result<(), PersistError> {
        self.ids.insert_id(kind, local, remote)
    }
    fn delete_id(&mut self, kind: u16, local: u64) -> Result<bool, PersistError> {
        self.ids.delete_id(kind, local)
    }
    fn alias_winner(&mut self, kind: u16, dropped: u64) -> Result<Option<u64>, PersistError> {
        self.ids.alias_winner(kind, dropped)
    }
    fn insert_alias(&mut self, kind: u16, dropped: u64, winner: u64) -> Result<(), PersistError> {
        self.ids.insert_alias(kind, dropped, winner)
    }
    fn retarget_alias(&mut self, kind: u16, from: u64, to: u64) -> Result<(), PersistError> {
        self.ids.retarget_alias(kind, from, to)
    }
    fn scoped_children(
        &mut self,
        parent_kind: u16,
        parent_local: u64,
    ) -> Result<Vec<(u16, u64, i64)>, PersistError> {
        self.ids.scoped_children(parent_kind, parent_local)
    }
    fn rewrite_outbox_local(
        &mut self,
        kind: u16,
        dropped: u64,
        winner: u64,
    ) -> Result<(), PersistError> {
        self.ids.rewrite_outbox_local(kind, dropped, winner)
    }
    fn evict_alias(&mut self) -> Result<(), PersistError> {
        self.ids.evict_alias()
    }
}

impl WaitPort for OutboxWaits<'_> {
    fn park(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
        dep: EntityKey,
    ) -> Result<ParkWrite, PersistError> {
        let Self { ids, worker, .. } = self;
        match worker
            .park_waiting_remote(ids.tx_mut(), seq_id, lease_gen, dep)
            .map_err(map_err)?
        {
            LeaseOutcome::Applied => Ok(ParkWrite::Applied),
            LeaseOutcome::Stale => Ok(ParkWrite::Stale),
        }
    }

    fn wake(&mut self, dep: EntityKey) -> Result<usize, PersistError> {
        let Self {
            ids,
            worker,
            now_ms,
        } = self;
        worker
            .on_remote_bound(ids.tx_mut(), dep, *now_ms)
            .map_err(map_err)
    }

    fn prepare_send(
        &mut self,
        seq_id: u64,
        lease_gen: u64,
        is_create: fn(u16) -> bool,
    ) -> Result<SendPrep, PersistError> {
        let Self { ids, worker, .. } = self;
        match worker
            .is_already_acked(ids.tx_mut(), seq_id, lease_gen, is_create)
            .map_err(map_err)?
        {
            crate::AckDecision::Stale => Ok(SendPrep::Stale),
            crate::AckDecision::Send { target_local } => {
                Ok(SendPrep::Ready(LocalId::from_raw(target_local)))
            }
            crate::AckDecision::Skip => {
                match worker
                    .complete_ack(ids.tx_mut(), seq_id, lease_gen, None)
                    .map_err(map_err)?
                {
                    LeaseOutcome::Applied => Ok(SendPrep::Acked),
                    LeaseOutcome::Stale => Ok(SendPrep::Stale),
                }
            }
        }
    }

    fn row_pending(&mut self, seq_id: u64) -> Result<bool, PersistError> {
        let state = self
            .tx_mut()
            .outbox_state(seq_id)
            .map_err(map_err)?
            .ok_or(PersistError::Constraint)?;
        Ok(state.status == crate::OutboxStatus::Pending as u8)
    }
}

fn map_err(err: StorageError) -> PersistError {
    yomi_storage::map_err(err)
}
