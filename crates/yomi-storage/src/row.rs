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

pub fn remote_shape(shape: i64) -> Result<RemoteShape, StorageError> {
    match shape {
        1 => Ok(RemoteShape::Int64),
        2 => Ok(RemoteShape::Text),
        3 => Ok(RemoteShape::Scoped),
        _ => Err(StorageError::Corrupt),
    }
}

pub fn put_u64(value: u64) -> i64 {
    value as i64
}

pub fn take_u64(value: i64) -> u64 {
    value as u64
}

/// Order-preserving `u64` encoding for SQLite INTEGER sort keys.
/// `value ^ (1 << 63)` keeps unsigned order under signed `ORDER BY`.
pub fn put_order_u64(value: u64) -> i64 {
    (value ^ (1 << 63)) as i64
}

pub fn take_order_u64(value: i64) -> u64 {
    (value as u64) ^ (1 << 63)
}

pub fn take_u16(value: i64) -> Result<u16, crate::StorageError> {
    u16::try_from(value).map_err(|_| crate::StorageError::Corrupt)
}

pub fn take_u8(value: i64) -> Result<u8, crate::StorageError> {
    u8::try_from(value).map_err(|_| crate::StorageError::Corrupt)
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
