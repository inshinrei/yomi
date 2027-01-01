#![cfg(all(test, not(target_arch = "wasm32"), not(miri)))]

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use yomi_apple::NativeStore;
use yomi_net::{
    EtagPollConfig, EtagPoller, FinishKind, HostOutcome, HostResult, NetMachine, NetOut, PollSpec,
    Target,
};
use yomi_prim::DirtyBitset;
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
    path.push(format!("yomi-f024-{tag}-{}", std::process::id()));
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

fn ready() -> (NetMachine, EtagPoller, NetOut) {
    let mut net = NetMachine::default();
    let mut out = NetOut::new();
    net.set_online(true, 0, &mut out);
    net.set_api_base(Some("https://api.example".into()), 0, &mut out);
    net.set_session_live(true, 0, &mut out);
    let mut poller = EtagPoller::new(EtagPollConfig::DEFAULT, 20);
    poller.set_session_live(true, 0, &mut net, &mut out);
    poller.set_online(true, 0, &mut net, &mut out);
    poller
        .add(
            PollSpec {
                key: 1,
                interval_ms: 1_000,
                pause_when_hidden: true,
                last_etag: None,
            },
            Target::Session("/v1/state".into()),
            0,
        )
        .unwrap();
    poller.drive(&mut net, 0, &mut out);
    (net, poller, out)
}

struct Drive<'a> {
    net: NetMachine,
    poller: EtagPoller,
    store: CountStore<'a>,
    dirty: DirtyBitset,
    out: NetOut,
}

impl Drive<'_> {
    fn reply(&mut self, status: u16, etag: Option<&str>, now: u64) {
        let send = self.out.send.last().unwrap().clone();
        self.out.clear();
        self.net.on_outcome(
            HostOutcome {
                req_id: send.req_id,
                cancel_gen: send.cancel_gen,
                retry_after_ms: None,
                auth: yomi_net::AuthClass::NotAuth,
                result: HostResult::Http {
                    status,
                    body: if status == 304 {
                        Vec::new()
                    } else {
                        b"row".to_vec()
                    },
                    etag: etag.map(Into::into),
                },
                upload: None,
            },
            now,
            0,
            &mut self.out,
        );
        let finish = self.out.finish.last().unwrap().clone();
        assert_eq!(finish.kind, FinishKind::Ok);
        let store = &mut self.store;
        let dirty = &mut self.dirty;
        self.poller
            .on_finish(&finish, now, |_, _, body| {
                store.write_tx(|tx| {
                    tx.put_entity(
                        1,
                        1,
                        body,
                        yomi_storage::EntityParentWrite::Keep,
                        yomi_storage::EntityRankWrite::Keep,
                    )
                })?;
                dirty.mark(1);
                Ok::<(), StorageError>(())
            })
            .unwrap();
    }
}

#[test]
fn sqlite_http_304_writes_nothing_and_200_writes_once() {
    let path = scratch("etag");
    let mut native = open_migrated(&path);
    let commits = Rc::new(Cell::new(0));
    let store = CountStore {
        store: &mut native,
        commits: Rc::clone(&commits),
    };
    let (net, poller, out) = ready();
    let mut drive = Drive {
        net,
        poller,
        store,
        dirty: DirtyBitset::<4>::default(),
        out,
    };
    drive.reply(200, Some("\"v1\""), 1);
    assert_eq!(commits.get(), 1);
    assert_eq!(drive.store.read_tx(|rx| rx.entity_count()).unwrap(), 1);
    let mut marked = DirtyBitset::default();
    marked.mark(1);
    assert!(drive.dirty.intersects(&marked));

    drive.dirty.clear_all();
    let due = drive.poller.next_due_ms().unwrap();
    drive.out.clear();
    drive.poller.drive(&mut drive.net, due, &mut drive.out);
    drive.reply(304, None, due);
    assert_eq!(commits.get(), 1);
    assert_eq!(drive.store.read_tx(|rx| rx.entity_count()).unwrap(), 1);
    assert!(!drive.dirty.intersects(&marked));
}
