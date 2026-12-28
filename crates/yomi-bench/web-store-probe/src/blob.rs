use crate::{open_profile, prepare, read_remote, write_remote};
use yomi_storage::{
    BlobHostHook, BlobId, BlobMeta, BlobPort, EvictionClass, StorageError, StoragePort,
};

struct RecHook {
    deleted: Vec<BlobId>,
}

impl BlobHostHook for RecHook {
    fn delete_blob(&mut self, id: BlobId) -> Result<(), StorageError> {
        self.deleted.push(id);
        Ok(())
    }
}

pub(crate) async fn run() -> String {
    let mut store = match open_profile("blob").await {
        Ok(store) => store,
        Err(err) => return format!("fail blob open {err:?}"),
    };
    if let Err(err) = prepare(&mut store) {
        return format!("fail blob migrate {err:?}");
    }
    if let Err(err) = write_remote(&mut store, 1, 42) {
        return format!("fail blob id write {err:?}");
    }
    let kept = BlobMeta {
        id: BlobId([3; 16]),
        byte_len: 12,
        class: EvictionClass::Avatar,
        last_access_ms: 4,
    };
    let temp = BlobMeta {
        id: BlobId([9; 16]),
        byte_len: 8,
        class: EvictionClass::TempUpload,
        last_access_ms: 1,
    };
    let mut hook = RecHook {
        deleted: Vec::new(),
    };
    {
        let mut blobs = match store.blobs(&mut hook) {
            Ok(blobs) => blobs,
            Err(err) => return format!("fail blob attach {err:?}"),
        };
        if let Err(err) = blobs.put_stream_handle(kept) {
            return format!("fail blob put {err:?}");
        }
        if let Err(err) = blobs.put_stream_handle(temp) {
            return format!("fail blob temp {err:?}");
        }
        match blobs.stat(kept.id) {
            Ok(Some(found)) if found == kept => {}
            other => return format!("fail blob stat {other:?}"),
        }
        match blobs.evict_to_budget(12) {
            Ok(1) => {}
            other => return format!("fail blob evict {other:?}"),
        }
        match blobs.stat(temp.id) {
            Ok(None) => {}
            other => return format!("fail blob temp gone {other:?}"),
        }
    }
    match read_remote(&store, 1) {
        Ok(Some(42)) => {}
        other => return format!("fail blob id read {other:?}"),
    }
    if hook.deleted != [temp.id] {
        return format!("fail blob hook {:?}", hook.deleted);
    }
    if let Err(err) = store.quiesce(5_000) {
        return format!("fail blob quiesce {err:?}");
    }
    let mut hook = RecHook {
        deleted: Vec::new(),
    };
    match store.blobs(&mut hook) {
        Err(StorageError::Closed) => "ok blob".to_string(),
        Ok(_) => "fail blob closed open".to_string(),
        Err(err) => format!("fail blob closed {err:?}"),
    }
}
