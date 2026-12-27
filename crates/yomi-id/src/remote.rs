use core::marker::PhantomData;

use crate::EntityKind;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum RemoteRaw {
    Int64(i64),
    Text(compact_str::CompactString),
    ScopedInt64 {
        parent_kind: u16,
        parent_local: u64,
        id: i64,
    },
}

pub struct RemoteId<T> {
    raw: RemoteRaw,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Clone for RemoteId<T> {
    fn clone(&self) -> Self {
        Self {
            raw: self.raw.clone(),
            _marker: PhantomData,
        }
    }
}

impl<T> PartialEq for RemoteId<T> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl<T> Eq for RemoteId<T> {}

impl<T> core::hash::Hash for RemoteId<T> {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.raw.hash(state);
    }
}

impl<T> RemoteId<T> {
    pub(crate) fn raw(&self) -> &RemoteRaw {
        &self.raw
    }
}

pub struct BorrowedRemote<'a, T> {
    raw: &'a RemoteRaw,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Copy for BorrowedRemote<'_, T> {}

impl<T> Clone for BorrowedRemote<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'a, T> BorrowedRemote<'a, T> {
    pub(crate) fn from_raw(raw: &'a RemoteRaw) -> Self {
        Self {
            raw,
            _marker: PhantomData,
        }
    }
}

mod seal {
    pub trait Sealed {}
}

pub trait RemoteRead: seal::Sealed {
    fn read_i64(&self) -> Option<i64>;
    fn read_text(&self) -> Option<&str>;
    fn read_scoped(&self) -> Option<(EntityKind, u64, i64)>;
}

impl<T> seal::Sealed for RemoteId<T> {}

impl<T> RemoteRead for RemoteId<T> {
    fn read_i64(&self) -> Option<i64> {
        match &self.raw {
            RemoteRaw::Int64(value) => Some(*value),
            RemoteRaw::Text(_) | RemoteRaw::ScopedInt64 { .. } => None,
        }
    }

    fn read_text(&self) -> Option<&str> {
        match &self.raw {
            RemoteRaw::Text(text) => Some(text.as_str()),
            RemoteRaw::Int64(_) | RemoteRaw::ScopedInt64 { .. } => None,
        }
    }

    fn read_scoped(&self) -> Option<(EntityKind, u64, i64)> {
        match &self.raw {
            RemoteRaw::ScopedInt64 {
                parent_kind,
                parent_local,
                id,
            } => Some((EntityKind(*parent_kind), *parent_local, *id)),
            RemoteRaw::Int64(_) | RemoteRaw::Text(_) => None,
        }
    }
}

impl<T> seal::Sealed for BorrowedRemote<'_, T> {}

impl<T> RemoteRead for BorrowedRemote<'_, T> {
    fn read_i64(&self) -> Option<i64> {
        match self.raw {
            RemoteRaw::Int64(value) => Some(*value),
            RemoteRaw::Text(_) | RemoteRaw::ScopedInt64 { .. } => None,
        }
    }

    fn read_text(&self) -> Option<&str> {
        match self.raw {
            RemoteRaw::Text(text) => Some(text.as_str()),
            RemoteRaw::Int64(_) | RemoteRaw::ScopedInt64 { .. } => None,
        }
    }

    fn read_scoped(&self) -> Option<(EntityKind, u64, i64)> {
        match self.raw {
            RemoteRaw::ScopedInt64 {
                parent_kind,
                parent_local,
                id,
            } => Some((EntityKind(*parent_kind), *parent_local, *id)),
            RemoteRaw::Int64(_) | RemoteRaw::Text(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteTextError {
    TooLong,
    Reserve,
}

impl From<compact_str::ReserveError> for RemoteTextError {
    fn from(_error: compact_str::ReserveError) -> Self {
        Self::Reserve
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CodecCap {
    _private: (),
}

/// One text remote id cannot exceed the host frame cap.
pub const REMOTE_TEXT_MAX_BYTES: usize = 1024 * 1024;

impl CodecCap {
    pub const fn new() -> Self {
        Self { _private: () }
    }

    pub fn remote_i64<T>(&self, id: i64) -> RemoteId<T> {
        RemoteId {
            raw: RemoteRaw::Int64(id),
            _marker: PhantomData,
        }
    }

    pub fn remote_text<T>(&self, text: &str) -> Result<RemoteId<T>, RemoteTextError> {
        if text.len() > REMOTE_TEXT_MAX_BYTES {
            return Err(RemoteTextError::TooLong);
        }
        let text = compact_str::CompactString::try_new(text)?;
        Ok(RemoteId {
            raw: RemoteRaw::Text(text),
            _marker: PhantomData,
        })
    }

    /// `parent_kind` selects which alias chain the parent local follows.
    pub fn remote_scoped<T>(
        &self,
        parent_kind: EntityKind,
        parent_local: u64,
        id: i64,
    ) -> RemoteId<T> {
        RemoteId {
            raw: RemoteRaw::ScopedInt64 {
                parent_kind: parent_kind.0,
                parent_local,
                id,
            },
            _marker: PhantomData,
        }
    }

    pub fn i64<R: RemoteRead + ?Sized>(&self, id: &R) -> Option<i64> {
        id.read_i64()
    }

    pub fn text<'a, R: RemoteRead + ?Sized>(&self, id: &'a R) -> Option<&'a str> {
        id.read_text()
    }

    pub fn scoped<R: RemoteRead + ?Sized>(&self, id: &R) -> Option<(EntityKind, u64, i64)> {
        id.read_scoped()
    }
}

#[cfg(not(target_arch = "wasm32"))]
const _: () = {
    assert!(core::mem::size_of::<RemoteId<()>>() == 32);
    assert!(core::mem::align_of::<RemoteId<()>>() == 8);
};

#[cfg(target_arch = "wasm32")]
const _: () = {
    assert!(core::mem::size_of::<RemoteId<()>>() == 24);
    assert!(core::mem::align_of::<RemoteId<()>>() == 8);
};

#[cfg(test)]
mod tests {
    use super::{CodecCap, REMOTE_TEXT_MAX_BYTES, RemoteId, RemoteTextError};
    use crate::EntityKind;

    #[test]
    fn i64_extremes_round_trip_without_f64() {
        let cap = CodecCap::new();
        let max = cap.remote_i64::<()>(i64::MAX);
        let min = cap.remote_i64::<()>(i64::MIN);
        assert_eq!(cap.i64(&max), Some(i64::MAX));
        assert_eq!(cap.i64(&min), Some(i64::MIN));
        // `as i64` saturates, so this cast hides the loss. The u64 cast does not.
        assert_eq!((i64::MAX as f64) as i64, i64::MAX);
        assert_ne!((i64::MAX as f64) as u64, i64::MAX as u64);
    }

    #[test]
    fn text_round_trips_inline_and_heap() {
        let cap = CodecCap::new();
        let empty = cap.remote_text::<()>("").unwrap();
        let short = cap.remote_text::<()>("a").unwrap();
        let bytes = [b'x'; 64];
        let long_text = core::str::from_utf8(&bytes).unwrap();
        let long = cap.remote_text::<()>(long_text).unwrap();
        assert_eq!(cap.text(&empty), Some(""));
        assert_eq!(cap.text(&short), Some("a"));
        assert_eq!(cap.text(&long), Some(long_text));
        assert_eq!(long_text.len(), 64);
    }

    #[test]
    fn shapes_are_pairwise_unequal() {
        let cap = CodecCap::new();
        let int = cap.remote_i64::<()>(1);
        let text = cap.remote_text::<()>("1").unwrap();
        let scoped = cap.remote_scoped::<()>(EntityKind(7), 7, 1);
        assert!(int != text);
        assert!(int != scoped);
        assert!(text != scoped);
    }

    #[test]
    fn scoped_eq_needs_both_fields() {
        let cap = CodecCap::new();
        let kind = EntityKind(1);
        let id = cap.remote_scoped::<()>(kind, 7, 1);
        assert!(id == cap.remote_scoped::<()>(kind, 7, 1));
        assert!(id != cap.remote_scoped::<()>(EntityKind(2), 7, 1));
        assert!(id != cap.remote_scoped::<()>(kind, 8, 1));
        assert!(id != cap.remote_scoped::<()>(kind, 7, 2));
    }

    #[test]
    fn readers_reject_the_other_shapes() {
        let cap = CodecCap::new();
        let int = cap.remote_i64::<()>(1);
        let text = cap.remote_text::<()>("1").unwrap();
        assert_eq!(cap.i64(&text), None);
        assert_eq!(cap.text(&int), None);
        assert_eq!(cap.scoped(&int), None);
    }

    #[test]
    fn remote_id_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<RemoteId<std::rc::Rc<()>>>();
    }

    #[test]
    fn brand_keeps_clone_and_eq_without_trait_bounds() {
        struct NoTraits;
        fn assert_bounds<T: Clone + Eq + core::hash::Hash>() {}
        assert_bounds::<RemoteId<NoTraits>>();
    }

    #[cfg(not(miri))]
    #[test]
    fn remote_text_stops_at_the_frame_cap() {
        let cap = CodecCap::new();
        let ok = std::vec![b'a'; REMOTE_TEXT_MAX_BYTES];
        let ok_text = core::str::from_utf8(&ok).unwrap();
        let id = cap.remote_text::<()>(ok_text).unwrap();
        assert_eq!(cap.text(&id), Some(ok_text));
        let mut over = ok;
        over.push(b'a');
        let over_text = core::str::from_utf8(&over).unwrap();
        assert!(matches!(
            cap.remote_text::<()>(over_text),
            Err(RemoteTextError::TooLong)
        ));
    }
}
