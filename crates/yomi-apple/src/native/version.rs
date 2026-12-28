#![allow(clippy::disallowed_types)]

use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use yomi_storage::StorageError;

const MAGIC: &[u8] = b"SQLite format 3\0";
const JOURNAL_MAGIC: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];
const WAL_MAGIC_LE: u32 = 0x377f_0682;
const WAL_MAGIC_BE: u32 = 0x377f_0683;

pub(crate) enum DiskState {
    Missing,
    Empty,
    Plain(i64),
    Opaque,
}

pub(crate) fn disk_state(path: &Path) -> Result<DiskState, StorageError> {
    let mut file = match open_read(path) {
        ReadOpen::Missing => return Ok(DiskState::Missing),
        ReadOpen::File(file) => file,
        ReadOpen::Failed => return Err(StorageError::Io),
    };
    let mut header = match read_db_header(&mut file)? {
        HeaderRead::Empty => return Ok(DiskState::Empty),
        HeaderRead::Opaque => return Ok(DiskState::Opaque),
        HeaderRead::Plain(header) => header,
    };
    match header[18] {
        1 => overlay_journal(path, &mut header)?,
        2 => overlay_wal(path, &mut header)?,
        _ => return Err(StorageError::Corrupt),
    }
    Ok(DiskState::Plain(user_version(&header)))
}

enum HeaderRead {
    Empty,
    Opaque,
    Plain([u8; 100]),
}

enum ReadOpen {
    Missing,
    File(File),
    Failed,
}

#[allow(clippy::disallowed_types, clippy::disallowed_methods)]
fn open_read(path: &Path) -> ReadOpen {
    match File::open(path) {
        Ok(file) => ReadOpen::File(file),
        Err(err) if err.kind() == ErrorKind::NotFound => ReadOpen::Missing,
        Err(_) => ReadOpen::Failed,
    }
}

fn read_db_header(file: &mut File) -> Result<HeaderRead, StorageError> {
    let mut header = [0u8; 100];
    let filled = read_some(file, &mut header)?;
    if filled == 0 {
        return Ok(HeaderRead::Empty);
    }
    if filled < header.len() {
        return Err(StorageError::Corrupt);
    }
    if header[..MAGIC.len()] != *MAGIC {
        if cfg!(feature = "encryption-sqlite3mc") {
            return Ok(HeaderRead::Opaque);
        }
        return Err(StorageError::Corrupt);
    }
    Ok(HeaderRead::Plain(header))
}

fn user_version(header: &[u8; 100]) -> i64 {
    i64::from(i32::from_be_bytes([
        header[60], header[61], header[62], header[63],
    ]))
}

fn page_size_of(header: &[u8]) -> Result<usize, StorageError> {
    let raw = u16::from_be_bytes([header[16], header[17]]);
    let size = if raw == 1 { 65536 } else { usize::from(raw) };
    if (512..=65536).contains(&size) && size.is_power_of_two() {
        Ok(size)
    } else {
        Err(StorageError::Corrupt)
    }
}

fn overlay_journal(path: &Path, header: &mut [u8; 100]) -> Result<(), StorageError> {
    let mut file = match open_read(&with_suffix(path, "-journal")) {
        ReadOpen::File(file) => file,
        ReadOpen::Missing => return Ok(()),
        ReadOpen::Failed => return Err(StorageError::Io),
    };
    let len = file_len(&mut file)?;
    if len < 28 {
        return Ok(());
    }
    let mut magic = [0u8; 8];
    if !read_exact_at(&mut file, 0, &mut magic)? || magic != JOURNAL_MAGIC {
        return Ok(());
    }
    let page_count = be_i32_at(&mut file, 8)?;
    let nonce = be_u32_at(&mut file, 12)?;
    let sector = be_u32_at(&mut file, 20)? as u64;
    let page_size = be_u32_at(&mut file, 24)? as usize;
    if !valid_sector(sector) || !valid_page(page_size) {
        return Err(StorageError::Corrupt);
    }
    let mut offset = sector;
    let mut remaining = if page_count == 0 { -1 } else { page_count };
    let record = 4 + page_size + 4;
    let mut saw_page_one = false;
    while remaining != 0 && offset + record as u64 <= len {
        let mut page_no_bytes = [0u8; 4];
        if !read_exact_at(&mut file, offset, &mut page_no_bytes)? {
            break;
        }
        let page_no = u32::from_be_bytes(page_no_bytes);
        let mut page = vec![0u8; page_size];
        if !read_exact_at(&mut file, offset + 4, &mut page)? {
            break;
        }
        let mut sum_bytes = [0u8; 4];
        if !read_exact_at(&mut file, offset + 4 + page_size as u64, &mut sum_bytes)? {
            break;
        }
        if u32::from_be_bytes(sum_bytes) != journal_checksum(nonce, &page) {
            break;
        }
        if page_no == 1 && !saw_page_one && page.len() >= header.len() {
            let header_len = header.len();
            header.copy_from_slice(&page[..header_len]);
            saw_page_one = true;
        }
        offset += record as u64;
        if remaining > 0 {
            remaining -= 1;
            if remaining == 0 {
                offset = align_up(offset, sector);
                if offset + 28 > len {
                    break;
                }
                let mut next = [0u8; 8];
                if !read_exact_at(&mut file, offset, &mut next)? || next != JOURNAL_MAGIC {
                    break;
                }
                remaining = be_i32_at(&mut file, offset + 8)?;
                if remaining == 0 {
                    remaining = -1;
                }
                offset += sector;
            }
        }
    }
    Ok(())
}

fn journal_checksum(nonce: u32, page: &[u8]) -> u32 {
    let mut sum = nonce;
    let mut index = page.len() as i32 - 200;
    while index >= 0 {
        sum = sum.wrapping_add(u32::from(page[index as usize]));
        index -= 200;
    }
    sum
}

fn overlay_wal(path: &Path, header: &mut [u8; 100]) -> Result<(), StorageError> {
    let mut file = match open_read(&with_suffix(path, "-wal")) {
        ReadOpen::File(file) => file,
        ReadOpen::Missing => return Ok(()),
        ReadOpen::Failed => return Err(StorageError::Io),
    };
    let len = file_len(&mut file)?;
    if len < 32 {
        return Ok(());
    }
    let mut wal_header = [0u8; 32];
    if !read_exact_at(&mut file, 0, &mut wal_header)? {
        return Err(StorageError::Corrupt);
    }
    let magic = u32::from_be_bytes([wal_header[0], wal_header[1], wal_header[2], wal_header[3]]);
    let little = match magic {
        WAL_MAGIC_LE => true,
        WAL_MAGIC_BE => false,
        _ => return Err(StorageError::Corrupt),
    };
    let page_size =
        u32::from_be_bytes([wal_header[8], wal_header[9], wal_header[10], wal_header[11]]) as usize;
    if !valid_page(page_size) || page_size != page_size_of(header)? {
        return Err(StorageError::Corrupt);
    }
    let salt1 = u32::from_be_bytes([
        wal_header[16],
        wal_header[17],
        wal_header[18],
        wal_header[19],
    ]);
    let salt2 = u32::from_be_bytes([
        wal_header[20],
        wal_header[21],
        wal_header[22],
        wal_header[23],
    ]);
    let (mut s0, mut s1) = mix(0, 0, &wal_header[..24], little);
    if (s0, s1) != be_pair(&wal_header[24..32])? {
        return Err(StorageError::Corrupt);
    }
    let frame = 24 + page_size;
    let mut offset = 32u64;
    let mut pending: Option<[u8; 100]> = None;
    let mut committed: Option<[u8; 100]> = None;
    let mut page = vec![0u8; page_size];
    while offset + frame as u64 <= len {
        let mut frame_header = [0u8; 24];
        if !read_exact_at(&mut file, offset, &mut frame_header)? {
            break;
        }
        let frame_salt1 = u32::from_be_bytes([
            frame_header[8],
            frame_header[9],
            frame_header[10],
            frame_header[11],
        ]);
        let frame_salt2 = u32::from_be_bytes([
            frame_header[12],
            frame_header[13],
            frame_header[14],
            frame_header[15],
        ]);
        if frame_salt1 != salt1 || frame_salt2 != salt2 {
            break;
        }
        if !read_exact_at(&mut file, offset + 24, &mut page)? {
            break;
        }
        let (next0, next1) = mix(s0, s1, &frame_header[..8], little);
        let (next0, next1) = mix(next0, next1, &page, little);
        if (next0, next1) != be_pair(&frame_header[16..24])? {
            break;
        }
        s0 = next0;
        s1 = next1;
        let page_no = u32::from_be_bytes([
            frame_header[0],
            frame_header[1],
            frame_header[2],
            frame_header[3],
        ]);
        let db_size = u32::from_be_bytes([
            frame_header[4],
            frame_header[5],
            frame_header[6],
            frame_header[7],
        ]);
        if page_no == 1 && page.len() >= header.len() {
            let mut recovered = [0u8; 100];
            recovered.copy_from_slice(&page[..header.len()]);
            pending = Some(recovered);
        }
        if db_size != 0 {
            committed = pending;
        }
        offset += frame as u64;
    }
    if let Some(recovered) = committed {
        *header = recovered;
    }
    Ok(())
}

fn mix(mut s0: u32, mut s1: u32, bytes: &[u8], little: bool) -> (u32, u32) {
    let mut index = 0;
    while index + 8 <= bytes.len() {
        let x0 = word(&bytes[index..index + 4], little);
        let x1 = word(&bytes[index + 4..index + 8], little);
        s0 = s0.wrapping_add(x0).wrapping_add(s1);
        s1 = s1.wrapping_add(x1).wrapping_add(s0);
        index += 8;
    }
    (s0, s1)
}

fn word(bytes: &[u8], little: bool) -> u32 {
    let raw = [bytes[0], bytes[1], bytes[2], bytes[3]];
    if little {
        u32::from_le_bytes(raw)
    } else {
        u32::from_be_bytes(raw)
    }
}

fn be_pair(bytes: &[u8]) -> Result<(u32, u32), StorageError> {
    if bytes.len() != 8 {
        return Err(StorageError::Corrupt);
    }
    Ok((
        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
    ))
}

fn be_u32_at(file: &mut File, offset: u64) -> Result<u32, StorageError> {
    let mut bytes = [0u8; 4];
    if !read_exact_at(file, offset, &mut bytes)? {
        return Err(StorageError::Corrupt);
    }
    Ok(u32::from_be_bytes(bytes))
}

fn be_i32_at(file: &mut File, offset: u64) -> Result<i32, StorageError> {
    Ok(be_u32_at(file, offset)? as i32)
}

fn valid_page(size: usize) -> bool {
    (512..=65536).contains(&size) && size.is_power_of_two()
}

fn valid_sector(size: u64) -> bool {
    (512..=65536).contains(&size) && size.is_power_of_two()
}

fn align_up(value: u64, align: u64) -> u64 {
    let rem = value % align;
    if rem == 0 {
        value
    } else {
        value + (align - rem)
    }
}

fn file_len(file: &mut File) -> Result<u64, StorageError> {
    let len = file.seek(SeekFrom::End(0)).map_err(|_| StorageError::Io)?;
    file.seek(SeekFrom::Start(0))
        .map_err(|_| StorageError::Io)?;
    Ok(len)
}

fn read_some(file: &mut File, buf: &mut [u8]) -> Result<usize, StorageError> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err(StorageError::Io),
        }
    }
    Ok(filled)
}

fn read_exact_at(file: &mut File, offset: u64, buf: &mut [u8]) -> Result<bool, StorageError> {
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| StorageError::Io)?;
    Ok(read_some(file, buf)? == buf.len())
}

pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.extend_from_slice(suffix.as_bytes());
    PathBuf::from(OsStr::from_bytes(&bytes))
}
