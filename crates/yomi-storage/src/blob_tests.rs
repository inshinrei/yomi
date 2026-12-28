use core::mem::{align_of, size_of};

use crate::blob::{next_eviction, tracked_bytes};
use crate::{BlobId, BlobMeta, EvictionClass};

fn id(byte: u8) -> BlobId {
    BlobId([byte; 16])
}

fn meta(byte: u8, len: u64, class: EvictionClass, access: u64) -> BlobMeta {
    BlobMeta {
        id: id(byte),
        byte_len: len,
        class,
        last_access_ms: access,
    }
}

fn copy_id(id: BlobId) -> BlobId {
    id
}

#[test]
fn blob_id_is_sixteen_copy_bytes() {
    assert_eq!(size_of::<BlobId>(), 16);
    assert_eq!(align_of::<BlobId>(), 8);
    let id = BlobId([7; 16]);
    assert_eq!(copy_id(id), id);
}

#[test]
fn budget_evicts_lowest_class_then_oldest_then_id() {
    let entries = [
        meta(1, 10, EvictionClass::Avatar, 1),
        meta(2, 10, EvictionClass::MediaPreview, 1),
        meta(3, 10, EvictionClass::FullMedia, 1),
        meta(4, 10, EvictionClass::TempUpload, 9),
        meta(5, 10, EvictionClass::TempUpload, 3),
        meta(6, 10, EvictionClass::TempUpload, 3),
        meta(7, 10, EvictionClass::Pinned, 0),
    ];
    assert_eq!(tracked_bytes(&entries), 70);
    assert_eq!(next_eviction(&entries, 70), None);
    assert_eq!(next_eviction(&entries, 69), Some(id(5)));
}

#[test]
fn pinned_is_never_the_next_eviction() {
    let entries = [
        meta(1, 40, EvictionClass::Pinned, 0),
        meta(2, 10, EvictionClass::Avatar, 1),
    ];
    assert_eq!(next_eviction(&entries, 0), Some(id(2)));
    let pinned_only = [meta(1, 40, EvictionClass::Pinned, 0)];
    assert_eq!(next_eviction(&pinned_only, 0), None);
}

#[test]
fn tracked_bytes_holds_two_max_rows() {
    let entries = [
        meta(1, i64::MAX as u64, EvictionClass::TempUpload, 1),
        meta(2, i64::MAX as u64, EvictionClass::TempUpload, 2),
    ];
    assert_eq!(tracked_bytes(&entries), u128::from(i64::MAX as u64) * 2);
}
