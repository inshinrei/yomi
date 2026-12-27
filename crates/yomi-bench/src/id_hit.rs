use yomi_id::{BindOutcome, CodecCap, EntityKind, IdMap};

use crate::alloc::NoAllocGuard;

#[test]
fn resident_i64_hit_allocates_nothing() {
    let codec = CodecCap::new();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let local = map.mint_local::<()>(kind);
    let remote = codec.remote_i64::<()>(7);
    assert!(matches!(
        map.bind_or_collapse(&codec, kind, local, remote.clone(), |id, _| id),
        BindOutcome::Existing(id) if id == local
    ));
    let guard = NoAllocGuard::new();
    let got = map.require_remote(&codec, kind, local).unwrap();
    assert_eq!(codec.i64(&got), Some(7));
    assert!(matches!(
        map.resolve_or_mint(&codec, kind, remote),
        BindOutcome::Existing(id) if id == local
    ));
    drop(guard);
}

#[test]
fn resident_text_hit_allocates_nothing() {
    let codec = CodecCap::new();
    let mut map = IdMap::new();
    let kind = EntityKind(1);
    let local = map.mint_local::<()>(kind);
    let bytes = [b'q'; 64];
    let text = core::str::from_utf8(&bytes).unwrap();
    let remote = codec.remote_text::<()>(text).unwrap();
    assert!(matches!(
        map.bind_or_collapse(&codec, kind, local, remote, |id, _| id),
        BindOutcome::Existing(id) if id == local
    ));
    let guard = NoAllocGuard::new();
    let got = map.require_remote(&codec, kind, local).unwrap();
    assert_eq!(codec.text(&got), Some(text));
    drop(guard);
}
