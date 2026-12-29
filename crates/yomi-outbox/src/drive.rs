use yomi_id::{EdgeTx, IdEdge, PersistError};
use yomi_storage::{StorageError, StoragePort};

use crate::{OutboxWaits, OutboxWorker};

/// Run codec-edge work in `write_tx`. On failure, memory rolls back and
/// `next_local` stays at or above every local already handed out.
pub fn edge_commit<S, R>(
    store: &mut S,
    worker: &mut OutboxWorker,
    edge: &mut IdEdge,
    now_ms: u64,
    body: impl FnOnce(&mut IdEdge, &mut dyn EdgeTx) -> Result<R, PersistError>,
) -> Result<R, StorageError>
where
    S: StoragePort,
{
    let result = store.write_tx(|tx| {
        let mut waits = OutboxWaits::new(worker, tx, now_ms);
        body(edge, &mut waits).map_err(yomi_storage::persist_err)
    });
    if result.is_err() {
        let high = store.read_tx(|rx| rx.id_high_water())?;
        edge.abort(high);
    }
    result
}

pub fn abort_edge<S: StoragePort>(store: &S, edge: &mut IdEdge) -> Result<(), StorageError> {
    let high = store.read_tx(|rx| rx.id_high_water())?;
    edge.abort(high);
    Ok(())
}
