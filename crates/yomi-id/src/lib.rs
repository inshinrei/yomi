#![forbid(unsafe_code)]
#![no_std]

#[allow(unused_extern_crates)]
extern crate alloc;

mod local;

pub use local::{EntityKey, EntityKind, LocalId};

#[cfg(test)]
extern crate std;
