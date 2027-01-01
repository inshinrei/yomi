#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use yomi_apple::NativeStore;
use yomi_id::IntAckCodec;
use yomi_net::{LongPollMachine, PollConfig, PollOut, PollSplit};
use yomi_outbox::OutboxWorker;
use yomi_storage::{
    DurabilityMode, ID_MIGRATIONS, Migration, SCHEMA_VERSION, StorageError, StoragePort, StorageTx,
    StoreRead,
};

const POLL_REQ: u64 = 9;
const CURSOR1: &str = "https://poll.example/fetch?cursor=1";
const CURSOR2: &str = "https://poll.example/fetch?cursor=2";
const CURSOR7: &str = "https://poll.example/fetch?cursor=7";

struct CountStore<'a> {
    store: &'a mut NativeStore,
    commits: Rc<Cell<u32>>,
}

impl StoragePort for CountStore<'_> {
    fn durability_mode(&self) -> DurabilityMode {
        self.store.durability_mode()
    }

    fn run_migrations(&mut self, current: u32, steps: &[Migration]) -> Result<(), StorageError> {
        self.store.run_migrations(current, steps)
    }

    fn write_tx<R>(
        &mut self,
        body: impl FnOnce(&mut dyn StorageTx) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        let result = self.store.write_tx(body);
        if result.is_ok() {
            self.commits.set(self.commits.get().saturating_add(1));
        }
        result
    }

    fn read_tx<R>(
        &self,
        body: impl FnOnce(&dyn StoreRead) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        self.store.read_tx(body)
    }

    fn quiesce(&mut self, deadline_ms: u64) -> Result<(), StorageError> {
        self.store.quiesce(deadline_ms)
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
    path.push(format!("yomi-f022-{tag}-{}", std::process::id()));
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

fn burst(count: usize, url: &str) -> PollSplit {
    PollSplit {
        next_url: Some(url.into()),
        events: (0..count)
            .map(|index| (index as i64 + 1).to_le_bytes().to_vec())
            .collect(),
        fetch_timeout_ms: 30_000,
        next_delay_ms: 0,
    }
}

fn start_from_store(store: &NativeStore) -> (LongPollMachine, PollOut) {
    let mut machine = LongPollMachine::new(POLL_REQ, PollConfig::DEFAULT, &[]).unwrap();
    let mut out = PollOut::new();
    let url = store
        .read_tx(|rx| rx.poll_url())
        .unwrap()
        .unwrap_or_else(|| CURSOR1.to_string());
    machine.set_session_live(true, 0, &mut out);
    machine.set_online(true, 0, &mut out);
    machine.restore_url(&url, 0, &mut out).unwrap();
    (machine, out)
}

fn deliver(machine: &mut LongPollMachine, out: &mut PollOut, split: PollSplit, now_ms: u64) {
    let send = out.send.last().unwrap().clone();
    machine.on_outcome(
        yomi_net::HostOutcome {
            req_id: send.req_id,
            cancel_gen: send.cancel_gen,
            retry_after_ms: None,
            auth: yomi_net::AuthClass::NotAuth,
            result: yomi_net::HostResult::Http {
                status: 200,
                body: Vec::new(),
                etag: None,
            },
            upload: None,
        },
        now_ms,
        out,
        |_| Ok(split),
    );
}

fn commit_edge(
    store: &mut CountStore<'_>,
    worker: &mut OutboxWorker,
    edge: &mut yomi_id::IdEdge,
    machine: &mut LongPollMachine,
    now_ms: u64,
    out: &mut PollOut,
) -> Result<(), StorageError> {
    machine.flush(now_ms, out, |batch| {
        yomi_outbox::edge_commit(store, worker, edge, now_ms, |cx| {
            for event in batch.events() {
                cx.decode::<IntAckCodec>(event)?;
            }
            batch.write_cursor(cx.tx()).map_err(yomi_storage::map_err)
        })
    })
}

fn remote_bound(store: &NativeStore, remote: i64) -> bool {
    store
        .read_tx(|rx| {
            rx.id_by_remote(&yomi_storage::RemoteKey {
                kind: 1,
                shape: yomi_storage::RemoteShape::Int64,
                parent_kind: 0,
                parent_local: 0,
                remote_int: remote,
                remote_text: String::new(),
            })
        })
        .unwrap()
        .is_some()
}

#[test]
fn sqlite_five_hundred_event_burst_is_one_commit() {
    let path = scratch("burst");
    let mut native = open_migrated(&path);
    native.write_tx(|tx| tx.put_poll_url(CURSOR1)).unwrap();
    let commits = Rc::new(Cell::new(0));
    let (mut machine, mut out) = start_from_store(&native);
    let mut store = CountStore {
        store: &mut native,
        commits: Rc::clone(&commits),
    };
    deliver(&mut machine, &mut out, burst(500, CURSOR2), 1);
    let mut worker = OutboxWorker::with_defaults();
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    commit_edge(
        &mut store,
        &mut worker,
        &mut edge,
        &mut machine,
        1,
        &mut out,
    )
    .unwrap();
    assert_eq!(commits.get(), 1);
    assert_eq!(
        store.read_tx(|rx| rx.poll_url()).unwrap().as_deref(),
        Some(CURSOR2)
    );
    for remote in 1..=500 {
        assert!(remote_bound(store.store, remote), "{remote}");
    }
}

#[test]
fn sqlite_restart_resumes_from_the_persisted_url() {
    let path = scratch("restart");
    {
        let mut native = open_migrated(&path);
        native.write_tx(|tx| tx.put_poll_url(CURSOR1)).unwrap();
        let (mut machine, mut out) = start_from_store(&native);
        let commits = Rc::new(Cell::new(0));
        let mut store = CountStore {
            store: &mut native,
            commits,
        };
        deliver(&mut machine, &mut out, burst(1, CURSOR7), 1);
        let due = machine.next_due_ms().unwrap();
        let mut worker = OutboxWorker::with_defaults();
        let mut edge = yomi_outbox::open_edge(&store).unwrap();
        commit_edge(
            &mut store,
            &mut worker,
            &mut edge,
            &mut machine,
            due,
            &mut out,
        )
        .unwrap();
    }
    let store = open_migrated(&path);
    let (machine, out) = start_from_store(&store);
    assert_eq!(machine.fetch_base_url(), CURSOR7);
    assert_eq!(out.send[0].url, CURSOR7);
}

#[test]
fn sqlite_crash_before_commit_keeps_the_previous_url() {
    let path = scratch("crash");
    let mut native = open_migrated(&path);
    native.write_tx(|tx| tx.put_poll_url(CURSOR1)).unwrap();
    let (mut machine, mut out) = start_from_store(&native);
    deliver(&mut machine, &mut out, burst(1, CURSOR2), 1);
    let due = machine.next_due_ms().unwrap();
    machine
        .flush(due, &mut out, |batch| {
            native.crash_before_commit(|tx| {
                for event in batch.events() {
                    tx.put_entity(
                        1,
                        1,
                        event,
                        yomi_storage::EntityParentWrite::Keep,
                        yomi_storage::EntityRankWrite::Keep,
                    )?;
                }
                batch.write_cursor(tx)
            })
        })
        .unwrap();
    let store = open_migrated(&path);
    assert_eq!(
        store.read_tx(|rx| rx.poll_url()).unwrap().as_deref(),
        Some(CURSOR1)
    );
    assert_eq!(store.read_tx(|rx| rx.entity_count()).unwrap(), 0);
    let (machine, out) = start_from_store(&store);
    assert_eq!(machine.fetch_base_url(), CURSOR1);
    assert_eq!(out.send[0].url, CURSOR1);
}

#[test]
fn sqlite_failed_flush_retries_without_losing_events() {
    let path = scratch("retry");
    let mut native = open_migrated(&path);
    native.write_tx(|tx| tx.put_poll_url(CURSOR1)).unwrap();
    let commits = Rc::new(Cell::new(0));
    let (mut machine, mut out) = start_from_store(&native);
    let mut store = CountStore {
        store: &mut native,
        commits: Rc::clone(&commits),
    };
    deliver(&mut machine, &mut out, burst(1, CURSOR2), 1);
    let due = machine.next_due_ms().unwrap();
    let err = machine.flush(due, &mut out, |batch| {
        store.write_tx(|tx| {
            batch.write_cursor(tx)?;
            Err(StorageError::Io)
        })
    });
    assert_eq!(err, Err(StorageError::Io));
    assert_eq!(
        store.read_tx(|rx| rx.poll_url()).unwrap().as_deref(),
        Some(CURSOR1)
    );
    let mut worker = OutboxWorker::with_defaults();
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    let retry = machine.next_due_ms().unwrap();
    assert!(retry > due);
    commit_edge(
        &mut store,
        &mut worker,
        &mut edge,
        &mut machine,
        retry,
        &mut out,
    )
    .unwrap();
    assert_eq!(commits.get(), 1);
    assert!(remote_bound(store.store, 1));
    assert_eq!(
        store.read_tx(|rx| rx.poll_url()).unwrap().as_deref(),
        Some(CURSOR2)
    );
}

#[test]
fn sqlite_hidden_flush_commits_after_visible() {
    let path = scratch("hidden");
    let mut native = open_migrated(&path);
    native.write_tx(|tx| tx.put_poll_url(CURSOR1)).unwrap();
    let commits = Rc::new(Cell::new(0));
    let (mut machine, mut out) = start_from_store(&native);
    let mut store = CountStore {
        store: &mut native,
        commits: Rc::clone(&commits),
    };
    deliver(&mut machine, &mut out, burst(1, CURSOR2), 1);
    machine.set_visible(false, 2, &mut out);
    let mut ran = false;
    machine
        .flush(20, &mut out, |_| {
            ran = true;
            Ok::<(), StorageError>(())
        })
        .unwrap();
    assert!(!ran);
    assert_eq!(commits.get(), 0);
    assert_eq!(
        store.read_tx(|rx| rx.poll_url()).unwrap().as_deref(),
        Some(CURSOR1)
    );
    machine.set_visible(true, 21, &mut out);
    let mut worker = OutboxWorker::with_defaults();
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    commit_edge(
        &mut store,
        &mut worker,
        &mut edge,
        &mut machine,
        21,
        &mut out,
    )
    .unwrap();
    assert_eq!(commits.get(), 1);
    assert!(remote_bound(store.store, 1));
    assert_eq!(
        store.read_tx(|rx| rx.poll_url()).unwrap().as_deref(),
        Some(CURSOR2)
    );
    assert_eq!(machine.fetch_base_url(), CURSOR2);
}

#[test]
fn sqlite_stripped_credential_never_reaches_poll_cursor() {
    let path = scratch("cred");
    let mut native = open_migrated(&path);
    let mut machine = LongPollMachine::new(POLL_REQ, PollConfig::DEFAULT, &["sid"]).unwrap();
    let mut out = PollOut::new();
    machine.set_session_live(true, 0, &mut out);
    machine.set_online(true, 0, &mut out);
    machine
        .restore_url(
            "https://poll.example/fetch?sid=secret&cursor=1",
            0,
            &mut out,
        )
        .unwrap();
    assert!(!out.send[0].url.contains("sid="));
    let commits = Rc::new(Cell::new(0));
    let mut store = CountStore {
        store: &mut native,
        commits: Rc::clone(&commits),
    };
    deliver(
        &mut machine,
        &mut out,
        burst(1, "https://poll.example/fetch?cursor=2&sid=next"),
        1,
    );
    let due = machine.next_due_ms().unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    commit_edge(
        &mut store,
        &mut worker,
        &mut edge,
        &mut machine,
        due,
        &mut out,
    )
    .unwrap();
    let stored = store.read_tx(|rx| rx.poll_url()).unwrap().unwrap();
    assert_eq!(stored, "https://poll.example/fetch?cursor=2");
    assert!(!stored.contains("sid"));
}

#[test]
fn sqlite_unstored_restore_commits_without_rotation() {
    let path = scratch("unstored");
    let mut native = open_migrated(&path);
    native.write_tx(|tx| tx.put_poll_url(CURSOR1)).unwrap();
    let commits = Rc::new(Cell::new(0));
    let mut machine = LongPollMachine::new(POLL_REQ, PollConfig::DEFAULT, &[]).unwrap();
    let mut out = PollOut::new();
    machine.set_session_live(true, 0, &mut out);
    machine.set_online(true, 0, &mut out);
    machine.restore_url(CURSOR2, 0, &mut out).unwrap();
    let mut store = CountStore {
        store: &mut native,
        commits: Rc::clone(&commits),
    };
    deliver(
        &mut machine,
        &mut out,
        PollSplit {
            next_url: None,
            events: vec![1i64.to_le_bytes().to_vec()],
            fetch_timeout_ms: 30_000,
            next_delay_ms: 0,
        },
        1,
    );
    let due = machine.next_due_ms().unwrap();
    let mut worker = OutboxWorker::with_defaults();
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    commit_edge(
        &mut store,
        &mut worker,
        &mut edge,
        &mut machine,
        due,
        &mut out,
    )
    .unwrap();
    assert_eq!(
        store.read_tx(|rx| rx.poll_url()).unwrap().as_deref(),
        Some(CURSOR2)
    );
}

#[test]
fn sqlite_reset_session_clears_the_stored_cursor() {
    let path = scratch("clear");
    let mut native = open_migrated(&path);
    native.write_tx(|tx| tx.put_poll_url(CURSOR1)).unwrap();
    let (mut machine, mut out) = start_from_store(&native);
    machine.reset_session(&mut out);
    native.write_tx(|tx| tx.clear_poll_url()).unwrap();
    assert_eq!(native.read_tx(|rx| rx.poll_url()).unwrap(), None);
}

#[test]
fn sqlite_v6_upgrades_to_poll_cursor() {
    let path = scratch("v6");
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store.run_migrations(6, &ID_MIGRATIONS[..6]).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store.write_tx(|tx| tx.put_poll_url(CURSOR1)).unwrap();
    assert_eq!(
        store.read_tx(|rx| rx.poll_url()).unwrap().as_deref(),
        Some(CURSOR1)
    );
}
