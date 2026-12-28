use crate::bytes::CommandBytes;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingWork {
    Command { cmd_id: u32, payload: CommandBytes },
    Inbound(Vec<u8>),
    Timer { timer_id: u32 },
    Idle,
}
