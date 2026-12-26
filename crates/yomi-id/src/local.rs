use core::marker::PhantomData;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EntityKind(pub u16);

#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LocalId<T> {
    raw: u64,
    _marker: PhantomData<fn() -> T>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
}
