//! Sim race harness. Absent from the default identity API.
use crate::{BindOutcome, CodecCap, EntityKind, IdMap, LocalId};

pub fn poll_i64<T>(map: &mut IdMap, kind: EntityKind, remote: i64) -> BindOutcome<T> {
    let cap = CodecCap::new();
    map.resolve_or_mint(&cap, kind, cap.remote_i64(remote))
}

pub fn ack_i64<T>(
    map: &mut IdMap,
    kind: EntityKind,
    optimistic: LocalId<T>,
    remote: i64,
    prefer_holder: bool,
) -> BindOutcome<T> {
    let cap = CodecCap::new();
    let remote = cap.remote_i64(remote);
    map.bind_or_collapse(&cap, kind, optimistic, remote, |optimistic, holder| {
        if prefer_holder { holder } else { optimistic }
    })
}

pub fn read_i64<T>(map: &IdMap, kind: EntityKind, local: LocalId<T>) -> Option<i64> {
    let cap = CodecCap::new();
    let remote = map.require_remote(&cap, kind, local).ok()?;
    cap.i64(&remote)
}
