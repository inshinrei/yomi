#![forbid(unsafe_code)]
#![no_std]

extern crate alloc;

mod alias;
mod codec;
mod evict;
mod hash;
mod hydrate;
mod local;
mod map;
mod outcome;
mod parts;
mod payload;
#[cfg(feature = "race-harness")]
mod race;
mod remote;
mod route;
mod scope;

pub use codec::{CodecBoundary, CodecError, EncodeWait};
pub use local::{EntityKey, EntityKind, LocalId};
pub use map::{ALIAS_CAP, BindOutcome, COLD_CAP, IdMap, PAIR_CAP, TEXT_BYTE_CAP};
pub use parts::RemoteParts;
pub use payload::{LocalPayload, PAYLOAD_CAP};
#[cfg(feature = "race-harness")]
pub use race::{ack_i64, poll_i64, read_i64};
pub use remote::{BorrowedRemote, CodecCap, REMOTE_TEXT_MAX_BYTES, RemoteId, RemoteTextError};
pub use route::RouteParamProjection;

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod hydrate_tests;

#[cfg(test)]
mod map_tests;

#[cfg(test)]
mod review_tests;

#[cfg(test)]
mod route_tests;
