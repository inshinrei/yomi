use yomi_id::EntityKey;
use yomi_prim::SmallVec;
use yomi_storage::StorageError;

use crate::QueryId;
use crate::delta::{Delta, Row};
use crate::paint::Painted;
use crate::rows::QueryRows;
use crate::spec::QuerySpec;

/// One pending write recorded by `note_ops` or `note_applied`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PendingWrite {
    pub(crate) key: EntityKey,
    pub(crate) patch: bool,
}

pub(crate) use crate::spec::PATCH_WRITE_CAP;

/// Stamp updates held until commit. 10 dirty lists × 160 writes = 1600, so
/// 2048 covers the B5 patch-cap cases. A query whose stamps do not fit scans.
pub(crate) const PATCH_STAMP_CAP: usize = 2048;

pub(crate) enum PatchDrain {
    Scan,
    Idle,
    Delta(Delta),
}

pub(crate) struct PatchArgs<'a, R: QueryRows + ?Sized> {
    pub(crate) query_id: QueryId,
    pub(crate) version: u64,
    pub(crate) spec: QuerySpec,
    pub(crate) painted: &'a Painted,
    pub(crate) writes: &'a [PendingWrite],
    pub(crate) rows: &'a R,
    pub(crate) bytes: &'a mut Vec<u8>,
    pub(crate) stamps: &'a mut Vec<(u64, u64)>,
}

/// In-place payload patch for a primed list. `Scan` means the query must
/// re-read membership from storage.
pub(crate) fn patch_list<R: QueryRows + ?Sized>(
    args: PatchArgs<'_, R>,
) -> Result<PatchDrain, StorageError> {
    let QuerySpec::List { kind, .. } = args.spec else {
        return Ok(PatchDrain::Scan);
    };
    let painted = args.painted;
    let writes = args.writes;
    let rows = args.rows;
    let bytes = args.bytes;
    let stamps = args.stamps;
    let query_id = args.query_id;
    let version = args.version;
    if !painted.primed {
        return Ok(PatchDrain::Scan);
    }
    let mut matched = false;
    let mut upserted = Vec::new();
    stamps.clear();
    for write in writes {
        if write.key.kind != kind {
            continue;
        }
        matched = true;
        if !painted.contains(write.key.local_raw) {
            return Ok(PatchDrain::Scan);
        }
        let Some(rev) = rows.entity_row_into(write.key, bytes)? else {
            return Ok(PatchDrain::Scan);
        };
        if painted.stamp(write.key.local_raw) == Some(rev) {
            continue;
        }
        stamps.push((write.key.local_raw, rev));
        upserted.push(Row {
            local: write.key.local_raw,
            value: bytes.clone(),
        });
    }
    if !matched {
        return Ok(PatchDrain::Scan);
    }
    if upserted.is_empty() {
        return Ok(PatchDrain::Idle);
    }
    Ok(PatchDrain::Delta(Delta {
        query_id,
        version,
        order: None,
        upserted,
        removed: SmallVec::new(),
    }))
}
