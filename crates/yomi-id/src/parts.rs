use compact_str::CompactString;

use crate::remote::RemoteRaw;
use crate::{CodecCap, EntityKind, RemoteId};

/// Storage-facing remote fields. Built only through [`CodecCap`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteParts {
    pub shape: u8,
    pub parent_kind: u16,
    pub parent_local: u64,
    pub remote_int: i64,
    pub remote_text: CompactString,
}

impl CodecCap {
    pub fn parts<T>(&self, remote: &RemoteId<T>) -> RemoteParts {
        parts_of(remote.raw())
    }

    pub fn remote_from_parts<T>(&self, parts: &RemoteParts) -> Option<RemoteId<T>> {
        match parts.shape {
            1 if parts.parent_kind == 0
                && parts.parent_local == 0
                && parts.remote_text.is_empty() =>
            {
                Some(self.remote_i64(parts.remote_int))
            }
            2 if parts.parent_kind == 0 && parts.parent_local == 0 && parts.remote_int == 0 => {
                self.remote_text(parts.remote_text.as_str()).ok()
            }
            3 if parts.remote_text.is_empty() => Some(self.remote_scoped(
                EntityKind(parts.parent_kind),
                parts.parent_local,
                parts.remote_int,
            )),
            _ => None,
        }
    }
}

pub(crate) fn parts_of(remote: &RemoteRaw) -> RemoteParts {
    match remote {
        RemoteRaw::Int64(id) => RemoteParts {
            shape: 1,
            parent_kind: 0,
            parent_local: 0,
            remote_int: *id,
            remote_text: CompactString::default(),
        },
        RemoteRaw::Text(text) => RemoteParts {
            shape: 2,
            parent_kind: 0,
            parent_local: 0,
            remote_int: 0,
            remote_text: text.clone(),
        },
        RemoteRaw::ScopedInt64 {
            parent_kind,
            parent_local,
            id,
        } => RemoteParts {
            shape: 3,
            parent_kind: *parent_kind,
            parent_local: *parent_local,
            remote_int: *id,
            remote_text: CompactString::default(),
        },
    }
}
