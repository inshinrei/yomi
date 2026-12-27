#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;

use wasm_bindgen::prelude::*;
use yomi_storage::{
    DurabilityMode, ID_MIGRATIONS, IdRow, RemoteShape, SCHEMA_VERSION, StorageError, StoragePort,
};
use yomi_web::{Intent, OpenRequest, ProfileId, WebStore};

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
        "hold" => hold(profile).await,
        "release" => release(),
        "contend" => contend(profile).await,
        "read" => read_back(profile).await,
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

    let mut bench = match open_profile("bench").await {
        Ok(store) => store,
        Err(err) => return format!("fail open bench {err:?}"),
    };
    if let Err(err) = prepare(&mut bench) {
        return format!("fail migrate bench {err:?}");
    }
    let mut max_ms = 0.0;
    for batch in 0..7u64 {
        let start = js_sys::Date::now();
        let wrote = bench.write_tx(|tx| {
            for offset in 1..=500u64 {
                let local = batch * 500 + offset;
                tx.insert_id(&row(local, local as i64))?;
            }
            Ok(())
        });
        let elapsed = js_sys::Date::now() - start;
        if let Err(err) = wrote {
            return format!("fail bench write {err:?}");
        }
        if elapsed > max_ms {
            max_ms = elapsed;
        }
    }
    let _ = bench.quiesce(5_000);
    format!("ok persistent max_ms {max_ms:.3}")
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

async fn open_profile(profile: &str) -> Result<WebStore, StorageError> {
    let profile = ProfileId::new(profile)?;
    let request = OpenRequest::try_new(profile, SCHEMA_VERSION, Intent::SahpoolOrEphemeral)?;
    WebStore::open(&request).await
}

fn prepare(store: &mut WebStore) -> Result<(), StorageError> {
    store.run_migrations(SCHEMA_VERSION, &ID_MIGRATIONS)
}

fn write_remote(store: &mut WebStore, local: u64, remote: i64) -> Result<(), StorageError> {
    store.write_tx(|tx| tx.insert_id(&row(local, remote)))
}

fn read_remote(store: &WebStore, local: u64) -> Result<Option<i64>, StorageError> {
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
