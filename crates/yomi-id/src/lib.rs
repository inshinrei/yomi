#![forbid(unsafe_code)]
#![no_std]

extern crate alloc;

mod alias;
mod codec;
mod edge;
mod edge_bind;
mod edge_live;
mod evict;
mod hash;
mod hydrate;
mod local;
mod map;
mod outcome;
mod payload;
mod persist;
#[cfg(feature = "race-harness")]
mod race;
mod remote;
mod route;
mod scope;
mod session;

#[cfg(feature = "test-harness")]
pub use codec::IntAckCodec;
pub use codec::{CodecBoundary, CodecError, EncodeWait};
pub use edge::{EncodeLease, IdEdge};
pub use local::{EntityKey, EntityKind, LocalId};
pub use map::{ALIAS_CAP, BindOutcome, COLD_CAP, IdMap, PAIR_CAP, TEXT_BYTE_CAP};
pub use payload::{LocalPayload, PAYLOAD_CAP};
pub use persist::{
    EdgeTx, HighWater, IdDecode, IdPersist, ParkWrite, PersistError, RemoteCols, SendPrep, WaitPort,
};
#[cfg(feature = "race-harness")]
pub use race::{ack_i64, poll_i64, read_i64};
pub use remote::{BorrowedRemote, CodecCap, REMOTE_TEXT_MAX_BYTES, RemoteId, RemoteTextError};
pub use route::RouteParamProjection;
pub use session::{EdgeSession, abort_edge, drive_edge};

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
