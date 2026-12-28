use rusqlite::Connection;
use yomi_storage::StorageError;

use crate::sql::{map_err, read_user_version};

pub(crate) fn apply_key(conn: &Connection, key: Option<&[u8]>) -> Result<(), StorageError> {
    crate::choice::reject_disabled_key(key)?;
    let Some(bytes) = key.filter(|item| !item.is_empty()) else {
        return Ok(());
    };
    if !cfg!(feature = "encryption-sqlite3mc") {
        return Err(StorageError::Io);
    }
    let sql = hexkey_sql(bytes);
    conn.execute_batch(&sql).map_err(map_err)?;
    let _ = read_user_version(conn)?;
    Ok(())
}

fn hexkey_sql(bytes: &[u8]) -> String {
    let mut sql = String::from("PRAGMA hexkey='");
    for byte in bytes {
        sql.push(hex_digit(byte >> 4));
        sql.push(hex_digit(byte & 0x0f));
    }
    sql.push('\'');
    sql
}

fn hex_digit(nibble: u8) -> char {
    match nibble {
        0..=9 => char::from(b'0' + nibble),
        _ => char::from(b'a' + (nibble - 10)),
    }
}
