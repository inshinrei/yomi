#![forbid(unsafe_code)]
#![no_std]

extern crate alloc;

mod alias;
mod codec;
mod hash;
mod local;
mod map;
mod outcome;
mod remote;
mod route;

pub use codec::{CodecBoundary, EncodeWait};
pub use local::{EntityKey, EntityKind, LocalId};
pub use map::{ALIAS_CAP, BindOutcome, IdMap, PAIR_CAP};
pub use remote::{CodecCap, REMOTE_TEXT_MAX_BYTES, RemoteId, RemoteTextError};
pub use route::RouteParamProjection;

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod map_tests;

#[cfg(test)]
mod route_tests;
