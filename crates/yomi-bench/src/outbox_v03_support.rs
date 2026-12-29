#![cfg(not(target_arch = "wasm32"))]

use yomi_apple::NativeStore;
use yomi_id::{
    CodecBoundary, CodecCap, CodecError, EncodeWait, EntityKey, EntityKind, IdEdge, IdMap, LocalId,
    LocalPayload,
};
use yomi_outbox::OutboxWorker;
use yomi_storage::{ID_MIGRATIONS, SCHEMA_VERSION, StoragePort};

pub(crate) const CHAT: EntityKind = EntityKind(1);
pub(crate) const MSG: EntityKind = EntityKind(2);

pub(crate) fn key(kind: EntityKind, local: u64) -> EntityKey {
    EntityKey {
        kind,
        local_raw: local,
    }
}

pub(crate) struct ChatCodec;

impl CodecBoundary for ChatCodec {
    type DomainPayload = LocalPayload;
    type WireBytes = Vec<u8>;

    fn encode_outbound(
        cap: &CodecCap,
        ids: &IdMap,
        payload: &Self::DomainPayload,
    ) -> Result<Self::WireBytes, EncodeWait> {
        let (_, _, keys) = LocalPayload::decode(payload.as_bytes()).unwrap();
        for dep in keys {
            ids.require_remote(cap, dep.kind, LocalId::<()>::from_raw(dep.local_raw))?;
        }
        Ok(payload.as_bytes().to_vec())
    }

    fn is_create_op(op_kind: u16) -> bool {
        op_kind == 1
    }

    fn encode_claimed_wire(
        cap: &CodecCap,
        ids: &IdMap,
        payload: &Self::DomainPayload,
        req_local: u64,
    ) -> Result<Self::WireBytes, EncodeWait> {
        let mut wire = LocalId::<()>::from_raw(req_local)
            .to_req_id()
            .as_bytes()
            .to_vec();
        wire.extend_from_slice(&Self::encode_outbound(cap, ids, payload)?);
        Ok(wire)
    }

    fn decode_inbound<D: yomi_id::IdDecode>(
        cap: &CodecCap,
        ids: &mut D,
        raw: &[u8],
    ) -> Result<Self::DomainPayload, CodecError> {
        let (kind, remote) = if raw.len() == 8 {
            (
                CHAT,
                cap.remote_i64::<()>(i64::from_le_bytes(
                    raw.try_into().map_err(|_| CodecError::Decode)?,
                )),
            )
        } else if raw.len() == 19 && raw[0] == 3 {
            let parent_kind = EntityKind(u16::from_le_bytes(raw[1..3].try_into().unwrap()));
            let parent_local = u64::from_le_bytes(raw[3..11].try_into().unwrap());
            let id = i64::from_le_bytes(raw[11..19].try_into().unwrap());
            (
                EntityKind(3),
                cap.remote_scoped::<()>(parent_kind, parent_local, id),
            )
        } else {
            return Err(CodecError::Decode);
        };
        let local = match ids
            .resolve_or_mint(cap, kind, remote)
            .map_err(|_| CodecError::Decode)?
        {
            yomi_id::BindOutcome::Existing(local) | yomi_id::BindOutcome::Minted(local) => local,
            yomi_id::BindOutcome::Collapsed { winner, .. } => winner,
        };
        LocalPayload::encode(1, key(kind, local.raw()), &[])
    }

    fn remote_from_ack<T>(cap: &CodecCap, ack: &[u8]) -> Result<yomi_id::RemoteId<T>, CodecError> {
        if ack.len() == 8 {
            let id = i64::from_le_bytes(ack.try_into().map_err(|_| CodecError::Decode)?);
            return Ok(cap.remote_i64(id));
        }
        if ack.len() == 19 && ack[0] == 3 {
            let parent_kind = EntityKind(u16::from_le_bytes(ack[1..3].try_into().unwrap()));
            let parent_local = u64::from_le_bytes(ack[3..11].try_into().unwrap());
            let id = i64::from_le_bytes(ack[11..19].try_into().unwrap());
            return Ok(cap.remote_scoped(parent_kind, parent_local, id));
        }
        Err(CodecError::Decode)
    }
}

pub(crate) fn ack_i64(id: i64) -> [u8; 8] {
    id.to_le_bytes()
}

pub(crate) fn ack_scoped(parent_kind: EntityKind, parent_local: u64, id: i64) -> [u8; 19] {
    let mut ack = [0u8; 19];
    ack[0] = 3;
    ack[1..3].copy_from_slice(&parent_kind.0.to_le_bytes());
    ack[3..11].copy_from_slice(&parent_local.to_le_bytes());
    ack[11..19].copy_from_slice(&id.to_le_bytes());
    ack
}

pub(crate) fn bind(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    edge: &mut IdEdge,
    kind: EntityKind,
    optimistic: LocalId<()>,
    remote: i64,
    prefer_holder: bool,
) -> Result<yomi_id::BindOutcome<()>, yomi_storage::StorageError> {
    yomi_outbox::edge_commit(store, worker, edge, 12, |body| {
        if prefer_holder {
            body.bind_ack::<ChatCodec>(kind, optimistic, &ack_i64(remote), |_, holder| holder)
        } else {
            body.bind_ack::<ChatCodec>(kind, optimistic, &ack_i64(remote), |id, _| id)
        }
    })
}

pub(crate) fn bind_scoped(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    edge: &mut IdEdge,
    ask: (EntityKind, LocalId<()>, EntityKind, u64, i64),
) {
    let (kind, optimistic, parent_kind, parent_local, remote) = ask;
    yomi_outbox::edge_commit(store, worker, edge, 11, |body| {
        body.bind_ack::<ChatCodec>(
            kind,
            optimistic,
            &ack_scoped(parent_kind, parent_local, remote),
            |id, _| id,
        )?;
        Ok(())
    })
    .unwrap();
}

pub(crate) fn migrated(path: &std::path::Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

#[allow(clippy::disallowed_methods)]
pub(crate) fn scratch(name: &str) -> std::path::PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f019-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}
