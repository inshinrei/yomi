#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_id::{EntityKey, EntityKind, LocalPayload};
use yomi_net::{
    HostOutcome, HostResult, HttpMethod, NetMachine, NetOut, RequestBody, UploadAck, UploadQueue,
    UploadSpec,
};
use yomi_outbox::OutboxWorker;
use yomi_storage::{BlobId, ID_MIGRATIONS, SCHEMA_VERSION, StoragePort};

const CHAT_A: u64 = 11;
const CHAT_B: u64 = 22;
const MSG_A: u64 = 101;
const MSG_B: u64 = 102;

fn key(local: u64) -> EntityKey {
    EntityKey {
        kind: EntityKind(1),
        local_raw: local,
    }
}

fn spec() -> UploadSpec {
    UploadSpec {
        parent: key(CHAT_A),
        blob: BlobId([4; 16]),
        total_bytes: 16,
        chunk_bytes: 8,
        create_url: "/v1/uploads".into(),
    }
}

fn open_migrated(path: &Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

#[allow(clippy::disallowed_methods)]
fn scratch(tag: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f026-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(sidecar(&path, "-wal"));
    let _ = std::fs::remove_file(sidecar(&path, "-shm"));
    path
}

fn sidecar(path: &Path, tail: &str) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(tail);
    PathBuf::from(raw)
}

fn ready_machine() -> (NetMachine, NetOut) {
    let mut machine = NetMachine::default();
    let mut out = NetOut::new();
    machine.set_online(true, 0, &mut out);
    machine.set_api_base(Some("https://api.example".into()), 0, &mut out);
    machine.set_session_live(true, 0, &mut out);
    (machine, out)
}

fn reply(
    store: &mut NativeStore,
    queue: &mut UploadQueue,
    machine: &mut NetMachine,
    out: &mut NetOut,
    status: u16,
    offset: Option<u64>,
    url: Option<&str>,
) {
    let send = out.send.last().expect("send").clone();
    let mut outcome = HostOutcome::plain(
        send.req_id,
        send.cancel_gen,
        HostResult::Http {
            status,
            body: Vec::new(),
            etag: None,
        },
    );
    outcome.upload = Some(UploadAck {
        offset,
        url: url.map(Into::into),
    });
    out.clear();
    store
        .write_tx(|tx| {
            queue
                .on_outcome(tx, machine, outcome, 1, 0, out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
}

#[test]
fn sqlite_v7_upgrades_to_upload_jobs_and_barriers() {
    let path = scratch("v7");
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store.run_migrations(7, &ID_MIGRATIONS[..7]).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
        .write_tx(|tx| {
            tx.insert_upload(&yomi_storage::UploadInsert {
                parent_kind: 1,
                parent_local: CHAT_A,
                blob: BlobId([4; 16]),
                total_bytes: 16,
                chunk_bytes: 8,
                create_url: "/v1/uploads",
                now_ms: 1,
            })?;
            Ok(())
        })
        .unwrap();
    assert!(
        store
            .read_tx(|rx| rx.upload_parent_held(1, CHAT_A))
            .unwrap()
    );
}

#[test]
fn sqlite_crash_resume_uses_acked_offset_and_holds_barrier() {
    let path = scratch("resume");
    let mut store = open_migrated(&path);
    let mut queue = UploadQueue::default();
    let (mut machine, mut out) = ready_machine();
    store
        .write_tx(|tx| {
            queue
                .enqueue(tx, &spec(), 1)
                .map_err(|_| yomi_storage::StorageError::Constraint)?;
            let payload = LocalPayload::encode(1, key(MSG_A), &[]).unwrap();
            OutboxWorker::enqueue_in_tx_for_parent(tx, key(MSG_A), key(CHAT_A), 1, &payload, 2)?;
            let payload = LocalPayload::encode(1, key(MSG_B), &[]).unwrap();
            OutboxWorker::enqueue_in_tx_for_parent(tx, key(MSG_B), key(CHAT_B), 1, &payload, 3)?;
            Ok(())
        })
        .unwrap();
    store
        .write_tx(|tx| {
            queue
                .drive(tx, &mut machine, 1, &mut out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    reply(
        &mut store,
        &mut queue,
        &mut machine,
        &mut out,
        201,
        Some(0),
        Some("/v1/uploads/1"),
    );
    out.clear();
    store
        .write_tx(|tx| {
            queue
                .drive(tx, &mut machine, 1, &mut out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    reply(
        &mut store,
        &mut queue,
        &mut machine,
        &mut out,
        200,
        Some(0),
        None,
    );
    out.clear();
    store
        .write_tx(|tx| {
            queue
                .drive(tx, &mut machine, 1, &mut out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    assert!(matches!(
        out.send[0].body,
        RequestBody::BlobSlice { offset: 0, .. }
    ));
    reply(
        &mut store,
        &mut queue,
        &mut machine,
        &mut out,
        204,
        Some(8),
        None,
    );
    store.quiesce(1_000).unwrap();

    let mut store = open_migrated(&path);
    let mut queue = UploadQueue::default();
    store.read_tx(|rx| queue.restore(rx)).unwrap();
    let (mut machine, mut out) = ready_machine();
    let mut worker = OutboxWorker::with_defaults();
    let claimed = store
        .write_tx(|tx| {
            Ok(worker
                .claim_next(tx, 4, true)?
                .map(|(meta, _, _)| meta.target().local_raw))
        })
        .unwrap();
    assert_eq!(claimed, Some(MSG_B));
    store
        .write_tx(|tx| {
            queue
                .drive(tx, &mut machine, 1, &mut out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    assert_eq!(out.send[0].method, HttpMethod::Head);
    reply(
        &mut store,
        &mut queue,
        &mut machine,
        &mut out,
        200,
        Some(8),
        None,
    );
    out.clear();
    store
        .write_tx(|tx| {
            queue
                .drive(tx, &mut machine, 1, &mut out)
                .map_err(|_| yomi_storage::StorageError::Constraint)
        })
        .unwrap();
    assert!(matches!(
        out.send[0].body,
        RequestBody::BlobSlice {
            offset: 8,
            len: 8,
            ..
        }
    ));
}
