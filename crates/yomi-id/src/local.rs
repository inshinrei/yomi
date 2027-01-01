use core::marker::PhantomData;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntityKind(pub u16);

#[repr(transparent)]
pub struct LocalId<T> {
    raw: u64,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Copy for LocalId<T> {}

impl<T> Clone for LocalId<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> PartialEq for LocalId<T> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl<T> Eq for LocalId<T> {}

impl<T> core::hash::Hash for LocalId<T> {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.raw.hash(state);
    }
}

impl<T> core::fmt::Debug for LocalId<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LocalId")
            .field("raw", &self.raw)
            .field("_marker", &self._marker)
            .finish()
    }
}

impl<T> LocalId<T> {
    #[inline]
    pub const fn from_raw(raw: u64) -> Self {
        Self {
            raw,
            _marker: PhantomData,
        }
    }

    #[inline]
    pub const fn raw(self) -> u64 {
        self.raw
    }

    /// Decimal idempotency key.
    ///
    /// `CompactString` inlines 24 bytes on 64-bit and 12 on wasm32, so 13 or more digits allocate on wasm32.
    pub fn to_req_id(self) -> compact_str::CompactString {
        let mut digits = [0u8; 20];
        let mut value = self.raw;
        let mut index = digits.len();
        loop {
            index -= 1;
            digits[index] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        let mut text = compact_str::CompactString::default();
        while index < digits.len() {
            text.push(char::from(digits[index]));
            index += 1;
        }
        text
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntityKey {
    pub kind: EntityKind,
    pub local_raw: u64,
}

const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<LocalId<()>>() == 8);
    assert!(align_of::<LocalId<()>>() == 8);
    assert!(size_of::<EntityKind>() == 2);
    assert!(align_of::<EntityKind>() == 2);
    assert!(size_of::<EntityKey>() == 16);
    assert!(align_of::<EntityKey>() == 8);
};

#[cfg(test)]
mod tests {
    use super::{EntityKey, EntityKind, LocalId};

    struct A;

    #[test]
    fn raw_round_trips() {
        let id = LocalId::<A>::from_raw(42);
        assert_eq!(id.raw(), 42);
        const ID: LocalId<()> = LocalId::from_raw(7);
        const RAW: u64 = ID.raw();
        assert_eq!(RAW, 7);
    }

    #[test]
    fn req_id_is_decimal_and_stable() {
        let zero = LocalId::<()>::from_raw(0);
        assert_eq!(zero.to_req_id(), "0");
        assert_eq!(zero.to_req_id(), zero.to_req_id());
        let ten = LocalId::<()>::from_raw(10);
        assert_eq!(ten.to_req_id(), "10");
        assert_eq!(ten.to_req_id(), ten.to_req_id());
        let max = LocalId::<()>::from_raw(u64::MAX);
        assert_eq!(max.to_req_id(), "18446744073709551615");
        assert_eq!(max.to_req_id(), max.to_req_id());
    }

    #[test]
    fn req_id_allocates_only_past_the_inline_cap() {
        let dozen = LocalId::<()>::from_raw(999_999_999_999).to_req_id();
        let thirteen = LocalId::<()>::from_raw(1_000_000_000_000).to_req_id();
        let max = LocalId::<()>::from_raw(u64::MAX).to_req_id();
        assert_eq!(dozen.len(), 12);
        assert!(!dozen.is_heap_allocated());
        assert_eq!(thirteen.len(), 13);
        let wide = cfg!(target_pointer_width = "64");
        assert_eq!(!thirteen.is_heap_allocated(), wide);
        assert_eq!(!max.is_heap_allocated(), wide);
    }

    #[test]
    fn entity_key_holds_kind_and_local_raw() {
        let key = EntityKey {
            kind: EntityKind(1),
            local_raw: 9,
        };
        assert_eq!(key.kind, EntityKind(1));
        assert_eq!(key.local_raw, 9);
    }

    #[test]
    fn local_id_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<LocalId<std::rc::Rc<()>>>();
    }

    #[test]
    fn brand_keeps_copy_eq_and_debug_without_trait_bounds() {
        struct NoTraits;
        fn assert_bounds<T: Copy + Eq + core::fmt::Debug + core::hash::Hash>() {}
        assert_bounds::<LocalId<NoTraits>>();
    }
}
