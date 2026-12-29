#![cfg(target_arch = "wasm32")]

mod blob;
#[cfg(feature = "encryption-sqlite3mc")]
mod cipher;

use std::cell::RefCell;

use wasm_bindgen::prelude::*;
use yomi_storage::{
    DurabilityMode, ID_MIGRATIONS, IdRow, RemoteShape, SCHEMA_VERSION, StorageError, StoragePort,
};
use yomi_web::{Intent, OpenRequest, ProfileId, WebStore};

const P99_LIMIT_MS: f64 = 12.0;
// Sahpool's first slot flushes sit outside the timed window. The 12 ms
// gate still applies to the following 100 commits.
const BENCH_WARMUP: u64 = 16;

thread_local! {
    static HELD: RefCell<Option<WebStore>> = const { RefCell::new(None) };
}

#[wasm_bindgen]
pub fn start(cmd: &str, profile: &str, done: JsValue) {
    let cmd = cmd.to_string();
    let profile = profile.to_string();
    js_sys::futures::spawn_local(async move {
        let report = dispatch(&cmd, &profile).await;
        let Ok(fun) = done.dyn_into::<js_sys::Function>() else {
            return;
        };
        let _ = fun.call1(&JsValue::UNDEFINED, &JsValue::from_str(&report));
    });
}

async fn dispatch(cmd: &str, profile: &str) -> String {
    match cmd {
        "scenario" => scenario().await,
        "private" => private_mode().await,
        "hold" => hold(profile).await,
        "release" => release(),
        "contend" => contend(profile).await,
        "contend-only" => contend_only(profile).await,
        "read" => read_back(profile).await,
        "restart" => restart().await,
        "cipher" => cipher_cmd().await,
        "blob" => blob::run().await,
        _ => format!("fail command {cmd}"),
    }
}

async fn scenario() -> String {
    let mut accta = match open_profile("accta").await {
        Ok(store) => store,
        Err(err) => return format!("fail open accta {err:?}"),
    };
    if accta.durability_mode() != DurabilityMode::Persistent {
        return format!("fail accta dur {:?}", accta.durability_mode());
    }
    if let Err(err) = prepare(&mut accta) {
        return format!("fail migrate accta {err:?}");
    }
    if let Err(err) = write_remote(&mut accta, 1, 111) {
        return format!("fail write accta {err:?}");
    }
    match open_profile("accta").await {
        Err(StorageError::BusyTimeout) => {}
        Ok(mut store) => {
            let mode = store.durability_mode();
            let _ = store.quiesce(1_000);
            return format!("fail second open {mode:?}");
        }
        Err(err) => return format!("fail second open {err:?}"),
    }
    if let Err(err) = accta.quiesce(5_000) {
        return format!("fail quiesce accta {err:?}");
    }
    if let Err(err) = accta.quiesce(0) {
        return format!("fail second quiesce {err:?}");
    }

    let mut acctb = match open_profile("acctb").await {
        Ok(store) => store,
        Err(err) => return format!("fail open acctb {err:?}"),
    };
    if acctb.durability_mode() != DurabilityMode::Persistent {
        return format!("fail acctb dur {:?}", acctb.durability_mode());
    }
    if let Err(err) = prepare(&mut acctb) {
        return format!("fail migrate acctb {err:?}");
    }
    if let Err(err) = write_remote(&mut acctb, 1, 222) {
        return format!("fail write acctb {err:?}");
    }
    if let Err(err) = acctb.quiesce(5_000) {
        return format!("fail quiesce acctb {err:?}");
    }

    let mut again_a = match open_profile("accta").await {
        Ok(store) => store,
        Err(err) => return format!("fail reopen accta {err:?}"),
    };
    if again_a.durability_mode() != DurabilityMode::Persistent {
        return format!("fail reopen accta dur {:?}", again_a.durability_mode());
    }
    match read_remote(&again_a, 1) {
        Ok(Some(111)) => {}
        other => return format!("fail read accta {other:?}"),
    }
    let _ = again_a.quiesce(5_000);

    let mut again_b = match open_profile("acctb").await {
        Ok(store) => store,
        Err(err) => return format!("fail reopen acctb {err:?}"),
    };
    if again_b.durability_mode() != DurabilityMode::Persistent {
        return format!("fail reopen acctb dur {:?}", again_b.durability_mode());
    }
    match read_remote(&again_b, 1) {
        Ok(Some(222)) => {}
        other => return format!("fail read acctb {other:?}"),
    }
    let _ = again_b.quiesce(5_000);

    match outbox_line().await {
        Ok(()) => {}
        Err(line) => return line,
    }

    match bench_line().await {
        Ok(line) | Err(line) => line,
    }
}

async fn outbox_line() -> Result<(), String> {
    let mut store = open_profile("outbox")
        .await
        .map_err(|err| format!("fail open outbox {err:?}"))?;
    prepare(&mut store).map_err(|err| format!("fail migrate outbox {err:?}"))?;
    let target = yomi_id::EntityKey {
        kind: yomi_id::EntityKind(1),
        local_raw: 9,
    };
    let dep = yomi_id::EntityKey {
        kind: yomi_id::EntityKind(1),
        local_raw: 8,
    };
    let payload = yomi_id::LocalPayload::encode(1, target, &[dep])
        .map_err(|_| "fail outbox payload".to_string())?;
    let seq = store
        .write_tx(|tx| {
            tx.put_entity(1, 9, b"optimistic")?;
            yomi_outbox::OutboxWorker::enqueue_in_tx(tx, target, 1, &payload, 11)
        })
        .map_err(|err| format!("fail outbox write {err:?}"))?;
    let entity = store
        .read_tx(|rx| rx.entity_bytes(1, 9))
        .map_err(|err| format!("fail outbox read {err:?}"))?;
    let row = store
        .read_tx(|rx| rx.outbox_row(seq))
        .map_err(|err| format!("fail outbox row {err:?}"))?;
    if entity.as_deref() != Some(&b"optimistic"[..]) {
        return Err("fail outbox entity".to_string());
    }
    match row {
        Some(found) if found.payload == payload.as_bytes() => {}
        _ => return Err("fail outbox row missing".to_string()),
    }
    let mut worker = yomi_outbox::OutboxWorker::with_defaults();
    let mut edge = yomi_id::IdEdge::new();
    store
        .write_tx(|tx| {
            let claimed = worker
                .claim_next(tx, 11, true)?
                .ok_or(yomi_storage::StorageError::Constraint)?;
            worker.park_waiting_remote(tx, seq, claimed.2, dep, 11)?;
            Ok(())
        })
        .map_err(|err| format!("fail outbox wait {err:?}"))?;
    let parked = store
        .read_tx(|rx| rx.outbox_state(seq))
        .map_err(|err| format!("fail outbox parked {err:?}"))?
        .ok_or_else(|| "fail outbox parked missing".to_string())?;
    if parked.status != 2 || parked.waiting_local != Some(8) || parked.attempts != 0 {
        return Err("fail outbox not waiting".to_string());
    }
    store
        .write_tx(|tx| {
            tx.note_local(8)?;
            let mut waits = yomi_outbox::OutboxWaits::new(&mut worker, tx, 12);
            edge.restore(&mut waits)
                .map_err(yomi_storage::persist_err)?;
            let remote = edge.remote_i64::<()>(80);
            let (_outcome, ticket) = edge
                .bind_in_tx(
                    &mut waits,
                    yomi_id::BindAsk {
                        kind: dep.kind,
                        optimistic: yomi_id::LocalId::<()>::from_raw(8),
                        remote,
                        prefer_visible: |id, _| id,
                    },
                )
                .map_err(yomi_storage::persist_err)?;
            edge.commit(ticket);
            Ok(())
        })
        .map_err(|err| format!("fail outbox bind {err:?}"))?;
    let woken = store
        .read_tx(|rx| rx.outbox_state(seq))
        .map_err(|err| format!("fail outbox woken {err:?}"))?
        .ok_or_else(|| "fail outbox woken missing".to_string())?;
    if woken.status != 0 || !woken.claimable || woken.attempts != 0 {
        return Err("fail outbox wake".to_string());
    }
    let _ = store.quiesce(5_000);
    Ok(())
}

async fn bench_line() -> Result<String, String> {
    let mut bench = open_profile("bench")
        .await
        .map_err(|err| format!("fail open bench {err:?}"))?;
    if bench.durability_mode() != DurabilityMode::Persistent {
        let mode = bench.durability_mode();
        let _ = bench.quiesce(1_000);
        return Err(format!("fail bench dur {mode:?}"));
    }
    prepare(&mut bench).map_err(|err| format!("fail migrate bench {err:?}"))?;
    let mut next = 1u64;
    for _ in 0..BENCH_WARMUP {
        write_batch(&mut bench, next).map_err(|err| format!("fail bench warmup {err:?}"))?;
        next += 500;
    }
    let mut samples = Vec::with_capacity(100);
    for _ in 0..100u64 {
        let start = now_ms();
        write_batch(&mut bench, next).map_err(|err| format!("fail bench write {err:?}"))?;
        samples.push(now_ms() - start);
        next += 500;
    }
    let _ = bench.quiesce(5_000);
    let Some(p99) = percentile_ms(&samples, 99) else {
        return Err("fail bench p99".to_string());
    };
    let Some(p50) = percentile_ms(&samples, 50) else {
        return Err("fail bench p50".to_string());
    };
    if p99 > P99_LIMIT_MS {
        return Err(format!(
            "fail bench p99_ms {p99:.3} p50_ms {p50:.3} over {P99_LIMIT_MS:.0}"
        ));
    }
    Ok(format!(
        "ok persistent p99_ms {p99:.3} p50_ms {p50:.3} n {}",
        samples.len()
    ))
}

async fn private_mode() -> String {
    let mut store = match open_profile("private").await {
        Ok(store) => store,
        Err(err) => return format!("fail private open {err:?}"),
    };
    let mode = store.durability_mode();
    if mode != DurabilityMode::EphemeralFallback {
        let _ = store.quiesce(1_000);
        return format!("fail private dur {mode:?}");
    }
    if let Err(err) = prepare(&mut store) {
        return format!("fail private migrate {err:?}");
    }
    if let Err(err) = write_remote(&mut store, 1, 7) {
        return format!("fail private write {err:?}");
    }
    match read_remote(&store, 1) {
        Ok(Some(7)) => {}
        other => return format!("fail private read {other:?}"),
    }
    let _ = store.quiesce(1_000);
    match open_intent("privateonly", Intent::SahpoolOnly).await {
        Err(StorageError::EphemeralFallbackRequired) => {}
        Ok(mut opened) => {
            let opened_mode = opened.durability_mode();
            let _ = opened.quiesce(1_000);
            return format!("fail private only opened {opened_mode:?}");
        }
        Err(err) => return format!("fail private only {err:?}"),
    }
    format!("ephemeral {mode:?}")
}

async fn hold(profile: &str) -> String {
    let mut store = match open_profile(profile).await {
        Ok(store) => store,
        Err(err) => return format!("fail hold {err:?}"),
    };
    let mode = store.durability_mode();
    if mode != DurabilityMode::Persistent {
        return format!("fail hold dur {mode:?}");
    }
    if let Err(err) = prepare(&mut store) {
        return format!("fail hold migrate {err:?}");
    }
    if let Err(err) = write_remote(&mut store, 1, 111) {
        return format!("fail hold write {err:?}");
    }
    HELD.with(|slot| *slot.borrow_mut() = Some(store));
    format!("holding {mode:?}")
}

fn release() -> String {
    let Some(mut store) = HELD.with(|slot| slot.borrow_mut().take()) else {
        return "fail release empty".to_string();
    };
    match store.quiesce(5_000) {
        Ok(()) => "released".to_string(),
        Err(err) => format!("fail release {err:?}"),
    }
}

async fn contend(profile: &str) -> String {
    match open_profile(profile).await {
        Err(StorageError::BusyTimeout) => "busy".to_string(),
        Ok(mut store) => {
            let mode = store.durability_mode();
            let _ = store.quiesce(1_000);
            format!("fail contend opened {mode:?}")
        }
        Err(err) => format!("fail contend {err:?}"),
    }
}

async fn contend_only(profile: &str) -> String {
    match open_intent(profile, Intent::SahpoolOnly).await {
        Err(StorageError::BusyTimeout) => "busy only".to_string(),
        Ok(mut store) => {
            let mode = store.durability_mode();
            let _ = store.quiesce(1_000);
            format!("fail contend only opened {mode:?}")
        }
        Err(err) => format!("fail contend only {err:?}"),
    }
}

async fn restart() -> String {
    let first = match persisted("accta", 111).await {
        Ok(mode) => mode,
        Err(err) => return format!("fail restart accta {err}"),
    };
    let second = match persisted("acctb", 222).await {
        Ok(mode) => mode,
        Err(err) => return format!("fail restart acctb {err}"),
    };
    format!("restart 111 {first:?} 222 {second:?}")
}

async fn persisted(profile: &str, remote: i64) -> Result<DurabilityMode, String> {
    let mut store = open_profile(profile)
        .await
        .map_err(|err| format!("{err:?}"))?;
    let mode = store.durability_mode();
    if mode != DurabilityMode::Persistent {
        let _ = store.quiesce(1_000);
        return Err(format!("{mode:?}"));
    }
    if let Err(err) = prepare(&mut store) {
        let _ = store.quiesce(1_000);
        return Err(format!("migrate {err:?}"));
    }
    let row = read_remote(&store, 1);
    let _ = store.quiesce(5_000);
    match row {
        Ok(Some(found)) if found == remote => Ok(mode),
        other => Err(format!("{other:?}")),
    }
}

async fn read_back(profile: &str) -> String {
    let mut store = match open_profile(profile).await {
        Ok(store) => store,
        Err(err) => return format!("fail read {err:?}"),
    };
    let mode = store.durability_mode();
    if let Err(err) = prepare(&mut store) {
        return format!("fail read migrate {err:?}");
    }
    let row = read_remote(&store, 1);
    let _ = store.quiesce(5_000);
    match row {
        Ok(Some(111)) => format!("row 111 {mode:?}"),
        other => format!("fail read {other:?}"),
    }
}

async fn cipher_cmd() -> String {
    #[cfg(feature = "encryption-sqlite3mc")]
    {
        cipher::run().await
    }
    #[cfg(not(feature = "encryption-sqlite3mc"))]
    {
        "fail cipher feature".to_string()
    }
}

pub(crate) async fn open_profile(profile: &str) -> Result<WebStore, StorageError> {
    open_intent(profile, Intent::SahpoolOrEphemeral).await
}

async fn open_intent(profile: &str, intent: Intent) -> Result<WebStore, StorageError> {
    let profile = ProfileId::new(profile)?;
    let request = OpenRequest::try_new(profile, SCHEMA_VERSION, intent)?;
    WebStore::open(&request).await
}

fn percentile_ms(samples: &[f64], pct: u128) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    let mut ordered = samples.to_vec();
    ordered.sort_by(f64::total_cmp);
    let index = order_index(ordered.len(), pct, 100)?;
    ordered.get(index).copied()
}

fn order_index(n: usize, numer: u128, denom: u128) -> Option<usize> {
    if denom == 0 {
        return None;
    }
    let width = u128::try_from(n).ok()?;
    if width == 0 {
        return None;
    }
    let product = numer.checked_mul(width)?;
    let span = denom.checked_sub(1)?;
    let ceil_div = product.checked_add(span)?.checked_div(denom)?;
    let raw = ceil_div.saturating_sub(1);
    let last = width - 1;
    usize::try_from(raw.min(last)).ok()
}

pub(crate) fn prepare(store: &mut WebStore) -> Result<(), StorageError> {
    store.run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
}

pub(crate) fn write_remote(
    store: &mut WebStore,
    local: u64,
    remote: i64,
) -> Result<(), StorageError> {
    store.write_tx(|tx| tx.insert_id(&row(local, remote)))
}

fn write_batch(store: &mut WebStore, start: u64) -> Result<(), StorageError> {
    store.write_tx(|tx| {
        for offset in 0..500u64 {
            let local = start + offset;
            tx.insert_id(&row(local, local as i64))?;
        }
        Ok(())
    })
}

fn now_ms() -> f64 {
    let global = js_sys::global();
    let Ok(performance) = js_sys::Reflect::get(&global, &JsValue::from_str("performance")) else {
        return js_sys::Date::now();
    };
    let Ok(now) = js_sys::Reflect::get(&performance, &JsValue::from_str("now")) else {
        return js_sys::Date::now();
    };
    let Ok(fun) = now.dyn_into::<js_sys::Function>() else {
        return js_sys::Date::now();
    };
    fun.call0(&performance)
        .ok()
        .and_then(|value| value.as_f64())
        .unwrap_or_else(js_sys::Date::now)
}

pub(crate) fn read_remote(store: &WebStore, local: u64) -> Result<Option<i64>, StorageError> {
    store.read_tx(|read| {
        let found = read.id_by_local(1, local)?;
        Ok(found.map(|row| row.remote_int))
    })
}

fn row(local: u64, remote: i64) -> IdRow {
    IdRow {
        kind: 1,
        local,
        shape: RemoteShape::Int64,
        parent_kind: 0,
        parent_local: 0,
        remote_int: remote,
        remote_text: String::new(),
    }
}
