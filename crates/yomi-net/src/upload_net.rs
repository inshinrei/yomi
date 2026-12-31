use yomi_storage::StorageTx;

use crate::machine::NetMachine;
use crate::types::{NetOut, RecoverResult};
use crate::upload::UploadError;
use crate::upload_queue::{Live, Step, UploadQueue};
use yomi_id::{EntityKey, EntityKind};
use yomi_storage::UploadRow;

impl UploadQueue {
    pub fn set_online(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &mut NetMachine,
        online: bool,
        now_ms: u64,
        out: &mut NetOut,
    ) -> Result<(), UploadError> {
        machine.set_online(online, now_ms, out);
        self.settle(tx, machine, now_ms, out)
    }

    pub fn set_paused(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &mut NetMachine,
        paused: bool,
        now_ms: u64,
        out: &mut NetOut,
    ) -> Result<(), UploadError> {
        machine.set_paused(paused, now_ms, out);
        self.settle(tx, machine, now_ms, out)
    }

    pub fn reset_session(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &mut NetMachine,
        now_ms: u64,
        out: &mut NetOut,
    ) -> Result<(), UploadError> {
        machine.reset_session(out);
        self.settle(tx, machine, now_ms, out)
    }

    pub fn on_recover(
        &mut self,
        tx: &mut dyn StorageTx,
        machine: &mut NetMachine,
        result: RecoverResult,
        now_ms: u64,
        out: &mut NetOut,
    ) -> Result<(), UploadError> {
        machine.on_recover(result, now_ms, out);
        self.settle(tx, machine, now_ms, out)
    }
}

pub(crate) fn live_from_row(row: &UploadRow) -> Live {
    Live {
        upload_id: row.upload_id,
        parent: EntityKey {
            kind: EntityKind(row.parent_kind),
            local_raw: row.parent_local,
        },
        step: if row.upload_url.is_some() {
            Step::Query
        } else {
            Step::Create
        },
        cancel: false,
        req_id: None,
        ack: None,
        stall: 0,
        due_ms: 0,
    }
}
