use yomi_id::{BorrowedRemote, CodecCap, RemoteId};
use yomi_storage::{IdRow, RemoteKey, RemoteShape, StorageError};

pub fn remote_from_row<T>(cap: &CodecCap, row: &IdRow) -> Result<RemoteId<T>, StorageError> {
    match row.shape {
        RemoteShape::Int64 => Ok(cap.remote_i64(row.remote_int)),
        RemoteShape::Text => cap
            .remote_text(row.remote_text.as_str())
            .map_err(|_| StorageError::Corrupt),
        RemoteShape::Scoped => Ok(cap.remote_scoped(
            yomi_id::EntityKind(row.parent_kind),
            row.parent_local,
            row.remote_int,
        )),
    }
}

pub fn row_from_remote<T>(
    cap: &CodecCap,
    kind: u16,
    local: u64,
    remote: &RemoteId<T>,
) -> Result<IdRow, StorageError> {
    finish_row(
        kind,
        local,
        cap.i64(remote),
        cap.text(remote),
        cap.scoped(remote),
    )
}

pub fn row_from_borrowed<T>(
    cap: &CodecCap,
    kind: u16,
    local: u64,
    remote: BorrowedRemote<'_, T>,
) -> Result<IdRow, StorageError> {
    finish_row(
        kind,
        local,
        cap.i64(&remote),
        cap.text(&remote),
        cap.scoped(&remote),
    )
}

fn finish_row(
    kind: u16,
    local: u64,
    int: Option<i64>,
    text: Option<&str>,
    scoped: Option<(yomi_id::EntityKind, u64, i64)>,
) -> Result<IdRow, StorageError> {
    let row = if let Some(id) = int {
        IdRow {
            kind,
            local,
            shape: RemoteShape::Int64,
            parent_kind: 0,
            parent_local: 0,
            remote_int: id,
            remote_text: alloc::string::String::new(),
        }
    } else if let Some(text) = text {
        IdRow {
            kind,
            local,
            shape: RemoteShape::Text,
            parent_kind: 0,
            parent_local: 0,
            remote_int: 0,
            remote_text: text.into(),
        }
    } else if let Some((parent_kind, parent_local, id)) = scoped {
        IdRow {
            kind,
            local,
            shape: RemoteShape::Scoped,
            parent_kind: parent_kind.0,
            parent_local,
            remote_int: id,
            remote_text: alloc::string::String::new(),
        }
    } else {
        return Err(StorageError::Corrupt);
    };
    row.canonical()?;
    Ok(row)
}

pub fn key_from_row(row: &IdRow) -> RemoteKey {
    RemoteKey {
        kind: row.kind,
        shape: row.shape,
        parent_kind: row.parent_kind,
        parent_local: row.parent_local,
        remote_int: row.remote_int,
        remote_text: row.remote_text.clone(),
    }
}

pub fn key_from_remote<T>(
    cap: &CodecCap,
    kind: u16,
    remote: &RemoteId<T>,
) -> Result<RemoteKey, StorageError> {
    let row = row_from_remote(cap, kind, 1, remote)?;
    Ok(key_from_row(&row))
}
