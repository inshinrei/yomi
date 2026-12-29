pub(crate) struct ProbeCodec;

impl yomi_id::CodecBoundary for ProbeCodec {
    type DomainPayload = ();
    type WireBytes = ();

    fn encode_outbound(
        _cap: &yomi_id::CodecCap,
        _ids: &yomi_id::IdMap,
        _payload: &Self::DomainPayload,
        _target: yomi_id::LocalId<()>,
    ) -> Result<Self::WireBytes, yomi_id::EncodeWait> {
        Ok(())
    }

    fn decode_inbound<D: yomi_id::IdDecode>(
        _cap: &yomi_id::CodecCap,
        _ids: &mut D,
        _raw: &[u8],
    ) -> Result<Self::DomainPayload, yomi_id::CodecError> {
        Ok(())
    }

    fn remote_from_ack<T>(
        cap: &yomi_id::CodecCap,
        ack: &[u8],
    ) -> Result<yomi_id::RemoteId<T>, yomi_id::CodecError> {
        let id = i64::from_le_bytes(ack.try_into().map_err(|_| yomi_id::CodecError::Decode)?);
        Ok(cap.remote_i64(id))
    }

    fn is_create_op(op_kind: u16) -> bool {
        op_kind == 1
    }
}
