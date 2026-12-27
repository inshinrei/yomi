use alloc::string::String;

use crate::error::StorageError;
use crate::schema::ID_TEXT_MAX_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RemoteShape {
    Int64 = 1,
    Text = 2,
    Scoped = 3,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdRow {
    pub kind: u16,
    pub local: u64,
    pub shape: RemoteShape,
    pub parent_kind: u16,
    pub parent_local: u64,
    pub remote_int: i64,
    pub remote_text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteKey {
    pub kind: u16,
    pub shape: RemoteShape,
    pub parent_kind: u16,
    pub parent_local: u64,
    pub remote_int: i64,
    pub remote_text: String,
}

impl IdRow {
    pub fn canonical(&self) -> Result<(), StorageError> {
        canonical(
            self.shape,
            self.parent_kind,
            self.parent_local,
            self.remote_int,
            &self.remote_text,
        )
    }
}

impl RemoteKey {
    pub fn canonical(&self) -> Result<(), StorageError> {
        canonical(
            self.shape,
            self.parent_kind,
            self.parent_local,
            self.remote_int,
            &self.remote_text,
        )
    }
}

fn canonical(
    shape: RemoteShape,
    parent_kind: u16,
    parent_local: u64,
    remote_int: i64,
    remote_text: &str,
) -> Result<(), StorageError> {
    let ok = match shape {
        RemoteShape::Int64 => parent_kind == 0 && parent_local == 0 && remote_text.is_empty(),
        RemoteShape::Text => {
            parent_kind == 0
                && parent_local == 0
                && remote_int == 0
                && remote_text.len() <= ID_TEXT_MAX_BYTES
        }
        RemoteShape::Scoped => remote_text.is_empty(),
    };
    if ok {
        Ok(())
    } else {
        Err(StorageError::Constraint)
    }
}
