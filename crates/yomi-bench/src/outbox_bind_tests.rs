#![cfg(not(target_arch = "wasm32"))]

use std::path::{Path, PathBuf};

use yomi_apple::NativeStore;
use yomi_id::{BindAsk, BindOutcome, EntityKind, IdEdge, LocalId};
use yomi_outbox::{OutboxWaits, OutboxWorker};
use yomi_storage::{ID_MIGRATIONS, SCHEMA_VERSION, StoragePort};

const CHAT: EntityKind = EntityKind(1);

fn bind(
    store: &mut NativeStore,
    worker: &mut OutboxWorker,
    edge: &mut IdEdge,
    optimistic: LocalId<()>,
    remote: i64,
) -> Result<BindOutcome<()>, yomi_storage::StorageError> {
    let remote = edge.remote_i64(remote);
    yomi_outbox::edge_commit(store, worker, edge, 12, |edge, tx| {
        edge.bind_in_tx(
            tx,
            BindAsk {
                kind: CHAT,
                optimistic,
                remote,
                prefer_visible: |_, holder| holder,
            },
        )
    })
}

#[test]
fn crash_before_commit_leaves_bind_and_map_unapplied() {
    let path = scratch("codec-crash");
    let mut store = migrated(&path);
    let mut edge = IdEdge::new();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = yomi_id::LocalPayload::encode(
        1,
        yomi_id::EntityKey {
            kind: CHAT,
            local_raw: chat.raw(),
        },
        &[],
    )
    .unwrap();
    store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(
                tx,
                yomi_id::EntityKey {
                    kind: CHAT,
                    local_raw: chat.raw(),
                },
                1,
                &payload,
                10,
            )
        })
        .unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let remote = edge.remote_i64::<()>(70);
    store
        .crash_before_commit(|tx| {
            let mut waits = OutboxWaits::new(&mut worker, tx, 12);
            edge.bind_in_tx(
                &mut waits,
                BindAsk {
                    kind: CHAT,
                    optimistic: chat,
                    remote,
                    prefer_visible: |id, _| id,
                },
            )
            .map_err(yomi_storage::persist_err)?;
            Ok(())
        })
        .unwrap();
    edge.abort(0);
    let next = edge.mint_local::<()>(CHAT);
    assert!(next.raw() > chat.raw());
    drop(store);
    let store = migrated(&path);
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, chat.raw()))
            .unwrap()
            .is_none()
    );
}

#[test]
fn persist_rollback_leaves_memory_and_storage_unbound() {
    let path = scratch("codec-rollback");
    let mut store = migrated(&path);
    let mut edge = IdEdge::new();
    let chat = edge.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    let remote = edge.remote_i64::<()>(70);
    let err: Result<(), yomi_storage::StorageError> =
        yomi_outbox::edge_commit(&mut store, &mut worker, &mut edge, 10, |edge, tx| {
            edge.bind_in_tx(
                tx,
                BindAsk {
                    kind: CHAT,
                    optimistic: chat,
                    remote,
                    prefer_visible: |id, _| id,
                },
            )?;
            Err(yomi_id::PersistError::Constraint)
        });
    assert!(err.is_err());
    let next = edge.mint_local::<()>(CHAT);
    assert!(next.raw() > chat.raw());
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, chat.raw()))
            .unwrap()
            .is_none()
    );
}

#[test]
fn cold_bind_collapses_when_remote_is_only_on_disk() {
    let path = scratch("codec-cold-bind");
    let mut store = migrated(&path);
    let mut warm = IdEdge::new();
    let holder = warm.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut warm, holder, 5).unwrap();
    let mut cold = IdEdge::new();
    store
        .write_tx(|tx| {
            let mut waits = OutboxWaits::new(&mut worker, tx, 11);
            cold.restore(&mut waits).map_err(yomi_storage::persist_err)
        })
        .unwrap();
    let optimistic = cold.mint_local::<()>(CHAT);
    let outcome = bind(&mut store, &mut worker, &mut cold, optimistic, 5).unwrap();
    assert_eq!(
        outcome,
        BindOutcome::Collapsed {
            winner: holder,
            dropped: optimistic
        }
    );
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, optimistic.raw()))
            .unwrap()
            .is_none()
    );
}

#[test]
fn cold_resolve_or_mint_reuses_the_persisted_holder() {
    let path = scratch("codec-cold-resolve");
    let mut store = migrated(&path);
    let mut warm = IdEdge::new();
    let holder = warm.mint_local::<()>(CHAT);
    let mut worker = OutboxWorker::with_defaults();
    bind(&mut store, &mut worker, &mut warm, holder, 9).unwrap();
    let mut cold = IdEdge::new();
    let remote = cold.remote_i64::<()>(9);
    let outcome = store
        .write_tx(|tx| {
            let mut waits = OutboxWaits::new(&mut worker, tx, 11);
            cold.resolve_in_tx(&mut waits, CHAT, remote)
                .map_err(yomi_storage::persist_err)
        })
        .unwrap();
    assert_eq!(outcome, BindOutcome::Existing(holder));
}

#[test]
fn restart_does_not_reissue_persisted_locals() {
    let path = scratch("codec-high-water");
    let mut store = migrated(&path);
    let mut edge = IdEdge::new();
    let chat = edge.mint_local::<()>(CHAT);
    let payload = yomi_id::LocalPayload::encode(
        1,
        yomi_id::EntityKey {
            kind: CHAT,
            local_raw: chat.raw(),
        },
        &[],
    )
    .unwrap();
    store
        .write_tx(|tx| {
            OutboxWorker::enqueue_in_tx(
                tx,
                yomi_id::EntityKey {
                    kind: CHAT,
                    local_raw: chat.raw(),
                },
                1,
                &payload,
                10,
            )
        })
        .unwrap();
    store.quiesce(1_000).unwrap();
    let mut store = migrated(&path);
    let high = store.read_tx(|rx| rx.id_high_water()).unwrap();
    assert!(high >= chat.raw());
    let mut cold = IdEdge::new();
    let mut worker = OutboxWorker::with_defaults();
    store
        .write_tx(|tx| {
            let mut waits = OutboxWaits::new(&mut worker, tx, 11);
            cold.restore(&mut waits).map_err(yomi_storage::persist_err)
        })
        .unwrap();
    let next = cold.mint_local::<()>(CHAT);
    assert!(next.raw() > chat.raw());
}

#[test]
fn unissued_bind_is_an_error() {
    let path = scratch("codec-unissued");
    let mut store = migrated(&path);
    let mut edge = IdEdge::new();
    let ghost = LocalId::<()>::from_raw(9);
    let mut worker = OutboxWorker::with_defaults();
    let err = bind(&mut store, &mut worker, &mut edge, ghost, 1);
    assert!(err.is_err());
    assert!(
        store
            .read_tx(|rx| rx.id_by_local(CHAT.0, 9))
            .unwrap()
            .is_none()
    );
}

#[test]
fn v4_rows_survive_the_alias_migration() {
    let path = scratch("v4-alias");
    let mut store = NativeStore::open(&path, 4).unwrap();
    store.run_migrations(4, &ID_MIGRATIONS[..4]).unwrap();
    store
        .write_tx(|tx| {
            tx.insert_outbox(&yomi_storage::OutboxInsert {
                target_kind: 1,
                target_local: 1,
                op_kind: 1,
                payload: yomi_id::LocalPayload::encode(
                    1,
                    yomi_id::EntityKey {
                        kind: yomi_id::EntityKind(1),
                        local_raw: 1,
                    },
                    &[],
                )
                .unwrap()
                .as_bytes(),
                now_ms: 11,
            })?;
            Ok(())
        })
        .unwrap();
    store.quiesce(1_000).unwrap();
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    assert_eq!(store.read_tx(|rx| rx.outbox_count()).unwrap(), 1);
    assert_eq!(store.read_tx(|rx| rx.alias_winner(1, 1)).unwrap(), None);
    assert!(store.read_tx(|rx| rx.id_high_water()).unwrap() >= 1);
}

fn migrated(path: &Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

#[allow(clippy::disallowed_methods)]
fn scratch(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("yomi-f019-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}
