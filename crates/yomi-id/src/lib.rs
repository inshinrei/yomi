#![forbid(unsafe_code)]
#![no_std]

#[allow(unused_extern_crates)]
extern crate alloc;

mod local;
mod remote;

pub use local::{EntityKey, EntityKind, LocalId};
pub use remote::{CodecCap, RemoteId, RemoteTextError};

#[cfg(test)]
extern crate std;
