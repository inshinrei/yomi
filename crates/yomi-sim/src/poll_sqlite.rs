#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use yomi_apple::NativeStore;
use yomi_id::IntAckCodec;
use yomi_net::{LongPollMachine, PollEvent, PollOut, PollSplit};
use yomi_outbox::OutboxWorker;
use yomi_storage::{
    DurabilityMode, ID_MIGRATIONS, Migration, SCHEMA_VERSION, StorageError, StoragePort, StorageTx,
    StoreRead,
};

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

fn open_migrated(path: &Path) -> NativeStore {
    let mut store = NativeStore::open(path, SCHEMA_VERSION).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
}

fn burst(count: usize) -> PollSplit {
    PollSplit {
        next_url: "https://poll.example/fetch?cursor=2".into(),
        events: (0..count)
            .map(|index| PollEvent {
                wire: (index as i64 + 1).to_le_bytes().to_vec(),
            })
            .collect(),
        fetch_timeout_ms: 30_000,
        next_delay_ms: 0,
    }
}

fn commit_flush(
    store: &mut CountStore<'_>,
    worker: &mut OutboxWorker,
    edge: &mut yomi_id::IdEdge,
    machine: &mut LongPollMachine,
    now_ms: u64,
    out: &mut PollOut,
) {
    let flush = machine.begin_flush(now_ms);
    let result = yomi_outbox::edge_commit(store, worker, edge, now_ms, |cx| {
        for event in &flush.events {
            cx.decode::<IntAckCodec>(&event.wire)?;
        }
        if let Some(url) = flush.url.as_deref() {
            cx.tx().put_poll_url(url).map_err(yomi_storage::map_err)?;
        }
        Ok(())
    });
    match result {
        Ok(()) => machine.finish_flush(now_ms, out),
        Err(_) => machine.abort_flush(),
    }
}

#[test]
fn sqlite_five_hundred_event_burst_is_one_commit() {
    let path = scratch("burst");
    let mut native = open_migrated(&path);
    let commits = Rc::new(Cell::new(0));
    let mut store = CountStore {
        store: &mut native,
        commits: Rc::clone(&commits),
    };
    store
        .write_tx(|tx| tx.put_poll_url("https://poll.example/fetch?cursor=1"))
        .unwrap();
    commits.set(0);

    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    let url = store.read_tx(|rx| rx.poll_url()).unwrap().unwrap();
    machine.restore_url(&url).unwrap();
    machine.set_session_live(true, 0, &mut out);
    machine.set_online(true, 0, &mut out);
    machine.start(0, &mut out);
    let send = out.send[0].clone();
    machine.on_outcome(
        yomi_net::HostOutcome {
            req_id: send.req_id,
            cancel_gen: send.cancel_gen,
            result: yomi_net::HostResult::Http {
                status: 200,
                body: Vec::new(),
            },
        },
        1,
        &mut out,
    );
    machine.take_body();
    let ingest = machine.accept_split(burst(500), 1).unwrap();
    assert!(ingest.flush);
    assert!(ingest.leftover.is_empty());

    let mut worker = OutboxWorker::with_defaults();
    let mut edge = yomi_outbox::open_edge(&store).unwrap();
    commit_flush(
        &mut store,
        &mut worker,
        &mut edge,
        &mut machine,
        1,
        &mut out,
    );
    assert_eq!(commits.get(), 1);
    assert_eq!(
        store.read_tx(|rx| rx.poll_url()).unwrap().as_deref(),
        Some("https://poll.example/fetch?cursor=2")
    );
    assert_eq!(store.read_tx(|rx| rx.entity_count()).unwrap(), 0);
    let bound = store
        .read_tx(|rx| {
            rx.id_by_remote(&yomi_storage::RemoteKey {
                kind: 1,
                shape: yomi_storage::RemoteShape::Int64,
                parent_kind: 0,
                parent_local: 0,
                remote_int: 1,
                remote_text: String::new(),
            })
        })
        .unwrap();
    assert!(bound.is_some());
}

#[test]
fn sqlite_restart_resumes_from_the_persisted_url() {
    let path = scratch("restart");
    {
        let mut store = open_migrated(&path);
        store
            .write_tx(|tx| tx.put_poll_url("https://poll.example/fetch?cursor=7"))
            .unwrap();
    }
    let store = open_migrated(&path);
    let url = store.read_tx(|rx| rx.poll_url()).unwrap().unwrap();
    let mut machine = LongPollMachine::default();
    let mut out = PollOut::new();
    machine.restore_url(&url).unwrap();
    machine.set_session_live(true, 0, &mut out);
    machine.set_online(true, 0, &mut out);
    machine.start(0, &mut out);
    assert_eq!(out.send[0].url, "https://poll.example/fetch?cursor=7");
}

#[test]
fn sqlite_crash_before_commit_keeps_the_previous_url() {
    let path = scratch("crash");
    let mut store = open_migrated(&path);
    store
        .write_tx(|tx| tx.put_poll_url("https://poll.example/fetch?cursor=1"))
        .unwrap();
    store
        .crash_before_commit(|tx| {
            tx.put_poll_url("https://poll.example/fetch?cursor=2")?;
            tx.put_entity(1, 1, b"event")?;
            Ok(())
        })
        .unwrap();
    let store = open_migrated(&path);
    assert_eq!(
        store.read_tx(|rx| rx.poll_url()).unwrap().as_deref(),
        Some("https://poll.example/fetch?cursor=1")
    );
    assert_eq!(store.read_tx(|rx| rx.entity_count()).unwrap(), 0);
}

#[test]
fn sqlite_v6_upgrades_to_poll_cursor() {
    let path = scratch("v6");
    let mut store = NativeStore::open(&path, SCHEMA_VERSION).unwrap();
    store.run_migrations(6, &ID_MIGRATIONS[..6]).unwrap();
    store
        .run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
        .unwrap();
    store
        .write_tx(|tx| tx.put_poll_url("https://poll.example/fetch?cursor=1"))
        .unwrap();
    assert_eq!(
        store.read_tx(|rx| rx.poll_url()).unwrap().as_deref(),
        Some("https://poll.example/fetch?cursor=1")
    );
}
