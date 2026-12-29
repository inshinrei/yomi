use crate::{CodecCap, EntityKey, IdMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeWait {
    PendingRemote(EntityKey),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecError {
    Decode,
}

/// L2 wire encode and decode.
pub trait CodecBoundary {
    type DomainPayload;
    type WireBytes;

    fn encode_outbound(
        cap: &CodecCap,
        ids: &IdMap,
        payload: &Self::DomainPayload,
    ) -> Result<Self::WireBytes, EncodeWait>;

    fn decode_inbound<D: crate::IdDecode>(
        cap: &CodecCap,
        ids: &mut D,
        raw: &[u8],
    ) -> Result<Self::DomainPayload, CodecError>;

    /// Ack bytes to a remote. Only a codec holding [`CodecCap`] builds `RemoteId`.
    fn remote_from_ack<T>(cap: &CodecCap, ack: &[u8]) -> Result<crate::RemoteId<T>, CodecError>;

    /// True when this op creates the target's remote. Default: no op is a create.
    fn is_create_op(_op_kind: u16) -> bool {
        false
    }

    /// Encode a claimed send. `req_local` is the stored target local.
    fn encode_claimed_wire(
        cap: &CodecCap,
        ids: &IdMap,
        payload: &Self::DomainPayload,
        req_local: u64,
    ) -> Result<Self::WireBytes, EncodeWait> {
        let _ = req_local;
        Self::encode_outbound(cap, ids, payload)
    }
}

/// Codec whose ack is a little-endian `i64` remote.
#[cfg(feature = "test-harness")]
pub struct IntAckCodec;

#[cfg(feature = "test-harness")]
impl CodecBoundary for IntAckCodec {
    type DomainPayload = ();
    type WireBytes = ();

    fn encode_outbound(
        _cap: &CodecCap,
        _ids: &IdMap,
        _payload: &Self::DomainPayload,
    ) -> Result<Self::WireBytes, EncodeWait> {
        Ok(())
    }

    fn decode_inbound<D: crate::IdDecode>(
        cap: &CodecCap,
        ids: &mut D,
        raw: &[u8],
    ) -> Result<Self::DomainPayload, CodecError> {
        let id = i64::from_le_bytes(raw.try_into().map_err(|_| CodecError::Decode)?);
        let _ = ids
            .resolve_or_mint(cap, crate::EntityKind(1), cap.remote_i64::<()>(id))
            .map_err(|_| CodecError::Decode)?;
        Ok(())
    }

    fn remote_from_ack<T>(cap: &CodecCap, ack: &[u8]) -> Result<crate::RemoteId<T>, CodecError> {
        let id = i64::from_le_bytes(ack.try_into().map_err(|_| CodecError::Decode)?);
        Ok(cap.remote_i64(id))
    }

    fn is_create_op(op_kind: u16) -> bool {
        op_kind == 1
    }
}

#[cfg(test)]
mod tests {
    use super::{CodecBoundary, CodecError, EncodeWait};
    use crate::{CodecCap, EntityKey, EntityKind, IdMap};

    struct Wait;

    impl CodecBoundary for Wait {
        type DomainPayload = ();
        type WireBytes = ();

        fn encode_outbound(
            _cap: &CodecCap,
            _ids: &IdMap,
            _payload: &Self::DomainPayload,
        ) -> Result<Self::WireBytes, EncodeWait> {
            Err(EncodeWait::PendingRemote(EntityKey {
                kind: EntityKind(1),
                local_raw: 9,
            }))
        }

        fn decode_inbound<D: crate::IdDecode>(
            _cap: &CodecCap,
            _ids: &mut D,
            _raw: &[u8],
        ) -> Result<Self::DomainPayload, CodecError> {
            Ok(())
        }

        fn remote_from_ack<T>(
            cap: &CodecCap,
            ack: &[u8],
        ) -> Result<crate::RemoteId<T>, CodecError> {
            let id = i64::from_le_bytes(ack.try_into().map_err(|_| CodecError::Decode)?);
            Ok(cap.remote_i64(id))
        }
    }

    #[test]
    fn encode_reports_the_pending_key() {
        let cap = CodecCap::new();
        let mut ids = IdMap::new();
        let wait = Wait::encode_outbound(&cap, &ids, &());
        assert_eq!(
            wait,
            Err(EncodeWait::PendingRemote(EntityKey {
                kind: EntityKind(1),
                local_raw: 9,
            }))
        );
        assert_eq!(Wait::decode_inbound(&cap, &mut ids, b""), Ok(()));
    }
}
