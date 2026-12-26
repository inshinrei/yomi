#![forbid(unsafe_code)]
#![no_std]

mod codec;
mod local;
mod remote;

pub use codec::{CodecBoundary, EncodeWait};
pub use local::{EntityKey, EntityKind, LocalId};
pub use remote::{CodecCap, REMOTE_TEXT_MAX_BYTES, RemoteId, RemoteTextError};

#[cfg(test)]
extern crate std;
