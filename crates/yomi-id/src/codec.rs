use crate::{CodecCap, EntityKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeWait {
    PendingRemote(EntityKey),
}

/// L2 wire encode and decode.
///
/// These methods take `CodecCap` only. F-010 adds `&IdMap` / `&mut IdMap` and replaces `Error` with `CodecError`.
pub trait CodecBoundary {
    type DomainPayload;
    type WireBytes;
    type Error;

    fn encode_outbound(
        cap: &CodecCap,
        payload: &Self::DomainPayload,
    ) -> Result<Self::WireBytes, EncodeWait>;

    fn decode_inbound(cap: &CodecCap, raw: &[u8]) -> Result<Self::DomainPayload, Self::Error>;
}

#[cfg(test)]
mod tests {
    use super::{CodecBoundary, EncodeWait};
    use crate::{CodecCap, EntityKey, EntityKind};

    struct Wait;

    impl CodecBoundary for Wait {
        type DomainPayload = ();
        type WireBytes = ();
        type Error = ();

        fn encode_outbound(
            _cap: &CodecCap,
            _payload: &Self::DomainPayload,
        ) -> Result<Self::WireBytes, EncodeWait> {
            Err(EncodeWait::PendingRemote(EntityKey {
                kind: EntityKind(1),
                local_raw: 9,
            }))
        }

        fn decode_inbound(
            _cap: &CodecCap,
            _raw: &[u8],
        ) -> Result<Self::DomainPayload, Self::Error> {
            Ok(())
        }
    }

    #[test]
    fn encode_reports_the_pending_key() {
        let cap = CodecCap::new();
        let wait = Wait::encode_outbound(&cap, &());
        assert_eq!(
            wait,
            Err(EncodeWait::PendingRemote(EntityKey {
                kind: EntityKind(1),
                local_raw: 9,
            }))
        );
        assert_eq!(Wait::decode_inbound(&cap, b""), Ok(()));
    }
}
