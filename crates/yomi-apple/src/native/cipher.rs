use rusqlite::Connection;
use yomi_storage::StorageError;

use super::sql::{map_err, read_user_version};

pub(crate) fn reject_disabled_key(key: Option<&[u8]>) -> Result<(), StorageError> {
    match key {
        Some(bytes) if !bytes.is_empty() && !cfg!(feature = "encryption-sqlite3mc") => {
            Err(StorageError::Io)
        }
        _ => Ok(()),
    }
}

pub(crate) fn apply_key(conn: &Connection, key: Option<&[u8]>) -> Result<(), StorageError> {
    reject_disabled_key(key)?;
    let Some(bytes) = key.filter(|item| !item.is_empty()) else {
        return Ok(());
    };
    if !cfg!(feature = "encryption-sqlite3mc") {
        return Err(StorageError::Io);
    }
    let mut sql = hexkey_sql(bytes)?;
    let applied = conn.execute_batch(&sql).map_err(map_err);
    wipe_sql(&mut sql);
    applied?;
    let _ = read_user_version(conn)?;
    Ok(())
}

fn hexkey_sql(bytes: &[u8]) -> Result<String, StorageError> {
    let prefix = "PRAGMA hexkey='";
    let cap = prefix.len() + bytes.len() * 2 + 1;
    let mut sql = String::with_capacity(cap);
    let reserved = sql.capacity();
    sql.push_str(prefix);
    for byte in bytes {
        sql.push(hex_digit(byte >> 4));
        sql.push(hex_digit(byte & 0x0f));
    }
    sql.push('\'');
    if sql.capacity() != reserved {
        wipe_sql(&mut sql);
        return Err(StorageError::Io);
    }
    Ok(sql)
}

fn wipe_sql(sql: &mut String) {
    let mut bytes = core::mem::take(sql).into_bytes();
    wipe_bytes(&mut bytes);
}

fn wipe_bytes(bytes: &mut [u8]) {
    use core::sync::atomic::{AtomicU8, Ordering};
    for slot in AtomicU8::from_mut_slice(bytes) {
        slot.store(0, Ordering::SeqCst);
    }
}

fn hex_digit(nibble: u8) -> char {
    match nibble {
        0..=9 => char::from(b'0' + nibble),
        _ => char::from(b'a' + (nibble - 10)),
    }
}
