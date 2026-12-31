use compact_str::CompactString;
use yomi_id::{EntityKey, EntityKind};
use yomi_storage::UploadRow;

use crate::types::UploadAck;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Create,
    Query,
    Chunk,
}

pub(crate) struct Live {
    pub(crate) upload_id: u64,
    pub(crate) parent: EntityKey,
    pub(crate) step: Step,
    pub(crate) cancel: bool,
    pub(crate) req_id: Option<u64>,
    pub(crate) ack: Option<UploadAck>,
    pub(crate) stall: u8,
    pub(crate) due_ms: u64,
    pub(crate) url: CompactString,
}

pub(crate) fn target_ready(url: &str, machine: &crate::machine::NetMachine) -> bool {
    match crate::upload_url::upload_target(url, machine.api_base()) {
        Ok(crate::types::Target::Anonymous(_)) => machine.can_send_anonymous(),
        Ok(crate::types::Target::Session(_)) => machine.can_send_session(),
        Err(()) => true,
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
        url: CompactString::from(row.upload_url.as_deref().unwrap_or(row.create_url.as_str())),
    }
}
