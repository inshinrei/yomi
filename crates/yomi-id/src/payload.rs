use alloc::vec::Vec;

use serde::de::{Deserialize, Deserializer, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeTuple, Serializer};

use crate::{CodecError, EntityKey, EntityKind};

pub const PAYLOAD_CAP: usize = 1_024;

/// Postcard bytes whose only identifiers are [`EntityKey`] values.
///
/// Construction goes through [`LocalPayload::encode`]. There is no
/// constructor from arbitrary bytes, so a `RemoteId` cannot enter the
/// outbox payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalPayload {
    bytes: Vec<u8>,
    target: EntityKey,
    op_kind: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PayloadBody {
    op_kind: u16,
    target: EntityKey,
    keys: Vec<EntityKey>,
}

struct PayloadRef<'a> {
    op_kind: u16,
    target: EntityKey,
    keys: &'a [EntityKey],
}

impl LocalPayload {
    pub fn encode(op_kind: u16, target: EntityKey, keys: &[EntityKey]) -> Result<Self, CodecError> {
        let body = PayloadRef {
            op_kind,
            target,
            keys,
        };
        let mut buf = [0u8; PAYLOAD_CAP];
        let used = postcard::to_slice(&body, &mut buf).map_err(|_| CodecError::Decode)?;
        Ok(Self {
            bytes: used.to_vec(),
            target,
            op_kind,
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub const fn op_kind(&self) -> u16 {
        self.op_kind
    }

    pub const fn target(&self) -> EntityKey {
        self.target
    }

    pub fn decode(bytes: &[u8]) -> Result<(u16, EntityKey, Vec<EntityKey>), CodecError> {
        if bytes.len() > PAYLOAD_CAP {
            return Err(CodecError::Decode);
        }
        let body: PayloadBody = postcard::from_bytes(bytes).map_err(|_| CodecError::Decode)?;
        Ok((body.op_kind, body.target, body.keys))
    }

    /// Walk payload keys without building a key vector.
    pub fn walk(
        bytes: &[u8],
        mut visit: impl FnMut(EntityKey),
    ) -> Result<(u16, EntityKey), CodecError> {
        if bytes.len() > PAYLOAD_CAP {
            return Err(CodecError::Decode);
        }
        let mut at = 0usize;
        let op_kind =
            u16::try_from(read_varint(bytes, &mut at)?).map_err(|_| CodecError::Decode)?;
        let target = read_key(bytes, &mut at)?;
        let count = read_varint(bytes, &mut at)?;
        let mut seen = 0u64;
        while seen < count {
            visit(read_key(bytes, &mut at)?);
            seen += 1;
        }
        if at != bytes.len() {
            return Err(CodecError::Decode);
        }
        Ok((op_kind, target))
    }
}

fn read_key(bytes: &[u8], at: &mut usize) -> Result<EntityKey, CodecError> {
    let kind = u16::try_from(read_varint(bytes, at)?).map_err(|_| CodecError::Decode)?;
    let local_raw = read_varint(bytes, at)?;
    Ok(EntityKey {
        kind: EntityKind(kind),
        local_raw,
    })
}

fn read_varint(bytes: &[u8], at: &mut usize) -> Result<u64, CodecError> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let Some(&byte) = bytes.get(*at) else {
            return Err(CodecError::Decode);
        };
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift = shift.saturating_add(7);
        if shift >= 64 {
            return Err(CodecError::Decode);
        }
    }
}

impl Serialize for EntityKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for EntityKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        u16::deserialize(deserializer).map(EntityKind)
    }
}

impl Serialize for EntityKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(2)?;
        tuple.serialize_element(&self.kind.0)?;
        tuple.serialize_element(&self.local_raw)?;
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for EntityKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeyVisitor;

        impl<'de> Visitor<'de> for KeyVisitor {
            type Value = EntityKey;

            fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str("EntityKey")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let kind = seq
                    .next_element()?
                    .ok_or_else(|| serde::de::Error::invalid_length(0, &self))?;
                let local_raw = seq
                    .next_element()?
                    .ok_or_else(|| serde::de::Error::invalid_length(1, &self))?;
                Ok(EntityKey {
                    kind: EntityKind(kind),
                    local_raw,
                })
            }
        }

        deserializer.deserialize_tuple(2, KeyVisitor)
    }
}

impl Serialize for PayloadBody {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(3)?;
        tuple.serialize_element(&self.op_kind)?;
        tuple.serialize_element(&self.target)?;
        tuple.serialize_element(&self.keys)?;
        tuple.end()
    }
}

impl Serialize for PayloadRef<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(3)?;
        tuple.serialize_element(&self.op_kind)?;
        tuple.serialize_element(&self.target)?;
        tuple.serialize_element(&self.keys)?;
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for PayloadBody {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BodyVisitor;

        impl<'de> Visitor<'de> for BodyVisitor {
            type Value = PayloadBody;

            fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str("LocalPayload")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let op_kind = seq
                    .next_element()?
                    .ok_or_else(|| serde::de::Error::invalid_length(0, &self))?;
                let target = seq
                    .next_element()?
                    .ok_or_else(|| serde::de::Error::invalid_length(1, &self))?;
                let keys = seq
                    .next_element()?
                    .ok_or_else(|| serde::de::Error::invalid_length(2, &self))?;
                Ok(PayloadBody {
                    op_kind,
                    target,
                    keys,
                })
            }
        }

        deserializer.deserialize_tuple(3, BodyVisitor)
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::size_of::<LocalPayload>() == 48);
    assert!(core::mem::align_of::<LocalPayload>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(core::mem::size_of::<LocalPayload>() == 32);
    assert!(core::mem::align_of::<LocalPayload>() == 8);
};

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::LocalPayload;
    use crate::{EntityKey, EntityKind};

    fn key(kind: u16, local: u64) -> EntityKey {
        EntityKey {
            kind: EntityKind(kind),
            local_raw: local,
        }
    }

    #[test]
    fn local_payload_round_trips_entity_keys() {
        let target = key(1, 9);
        let related = [key(2, 3), key(2, 4)];
        let payload = LocalPayload::encode(7, target, &related).unwrap();
        let (op, got_target, keys) = LocalPayload::decode(payload.as_bytes()).unwrap();
        assert_eq!(op, 7);
        assert_eq!(got_target, target);
        assert_eq!(keys, related);
    }

    #[test]
    fn truncated_payload_is_decode_error() {
        let payload = LocalPayload::encode(1, key(1, 1), &[]).unwrap();
        let bytes = payload.as_bytes();
        assert!(LocalPayload::decode(&bytes[..bytes.len() - 1]).is_err());
    }

    #[test]
    fn decode_rejects_bytes_over_the_cap() {
        let over = [0u8; 2_005];
        assert!(LocalPayload::decode(&over).is_err());
        let keys: Vec<EntityKey> = (0..1_000).map(|i| key(1, i)).collect();
        assert!(LocalPayload::encode(1, key(1, 1), &keys).is_err());
    }
}
