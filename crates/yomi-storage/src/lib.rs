#![forbid(unsafe_code)]
#![no_std]

extern crate alloc;

mod error;
mod plan;
mod port;
mod row;
mod schema;

pub use error::{DurabilityMode, StorageError};
pub use plan::{Migration, MigrationPlan, PlanError, USER_VERSION_LIMIT, plan};
pub use port::{IdRead, IdWrite, StoragePort};
pub use row::{IdRow, RemoteKey, RemoteShape};
pub use schema::{ID_MIGRATIONS, ID_TEXT_MAX_BYTES, SCHEMA_VERSION};

#[cfg(test)]
mod plan_tests;
