use crate::bytes::CommandBytes;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingWork {
    Command { cmd_id: u32, payload: CommandBytes },
    Inbound(Vec<u8>),
    Timer { timer_id: u32 },
    Idle,
}

impl PendingWork {
    pub fn payload_bytes(&self) -> usize {
        match self {
            Self::Command { payload, .. } => payload.as_slice().len(),
            Self::Inbound(bytes) => bytes.len(),
            Self::Timer { .. } | Self::Idle => 0,
        }
    }
}
