use yomi_storage::{SCHEMA_VERSION, StorageError, StoragePort};
use yomi_web::{Intent, OpenRequest, ProfileId, WebStore};

use crate::{prepare, read_remote, write_remote};

const KEY: [u8; 32] = [
    0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
    0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
];
const WRONG: [u8; 32] = [0xff; 32];

pub(crate) async fn run() -> String {
    if !cfg!(feature = "encryption-sqlite3mc") {
        return "fail cipher feature".to_string();
    }
    let mut store = match open_key(Some(&KEY)).await {
        Ok(store) => store,
        Err(err) => return format!("fail cipher open {err:?}"),
    };
    if let Err(err) = prepare(&mut store) {
        let _ = store.quiesce(1_000);
        return format!("fail cipher migrate {err:?}");
    }
    if let Err(err) = write_remote(&mut store, 1, 42) {
        let _ = store.quiesce(1_000);
        return format!("fail cipher write {err:?}");
    }
    if let Err(err) = store.quiesce(5_000) {
        return format!("fail cipher quiesce {err:?}");
    }

    let right = match open_key(Some(&KEY)).await {
        Ok(store) => store,
        Err(err) => return format!("fail cipher right {err:?}"),
    };
    match read_remote(&right, 1) {
        Ok(Some(42)) => {}
        other => {
            let mut right = right;
            let _ = right.quiesce(1_000);
            return format!("fail cipher right read {other:?}");
        }
    }
    let mut right = right;
    if let Err(err) = right.quiesce(5_000) {
        return format!("fail cipher right quiesce {err:?}");
    }

    match open_key(Some(&WRONG)).await {
        Err(StorageError::Corrupt) => {}
        Ok(mut store) => {
            let _ = store.quiesce(1_000);
            return "fail cipher wrong opened".to_string();
        }
        Err(err) => return format!("fail cipher wrong {err:?}"),
    }
    match open_key(None).await {
        Err(StorageError::Corrupt) => {}
        Ok(mut store) => {
            let _ = store.quiesce(1_000);
            return "fail cipher missing opened".to_string();
        }
        Err(err) => return format!("fail cipher missing {err:?}"),
    }
    "ok cipher right wrong missing".to_string()
}

async fn open_key(key: Option<&[u8]>) -> Result<WebStore, StorageError> {
    let profile = ProfileId::new("cipher")?;
    let request = OpenRequest::try_new(profile, SCHEMA_VERSION, Intent::SahpoolOnly)?;
    WebStore::open_with_key(&request, key).await
}
