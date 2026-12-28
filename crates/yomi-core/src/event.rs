use smallvec::SmallVec;
use yomi_id::EntityKey;

use crate::bytes::{CommandBytes, NetOutcomeBytes};
use crate::lifecycle::LifecycleEvent;

pub type DirtyKeys = SmallVec<[EntityKey; 8]>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    UserCommand {
        cmd_id: u32,
        payload: CommandBytes,
    },
    DbBatchApplied {
        tx_id: u64,
        dirty_keys: DirtyKeys,
    },
    NetResult {
        req_id: u64,
        outcome: NetOutcomeBytes,
    },
    TimerFired {
        timer_id: u32,
        now_ms: u64,
    },
    Lifecycle(LifecycleEvent),
}
