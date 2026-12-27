use sqlite_wasm_vfs::sahpool::{OpfsSAHError, OpfsSAHPoolCfgBuilder, install};
use yomi_storage::StorageError;

use crate::choice::{InstallFail, Probe, ProfileId, VFS_NAME, install_probe};

pub(crate) async fn probe_pool(profile: &ProfileId) -> Result<Probe, StorageError> {
    let directory = profile.directory();
    let cfg = OpfsSAHPoolCfgBuilder::new()
        .vfs_name(VFS_NAME)
        .directory(&directory)
        .clear_on_init(false)
        .build();
    match install::<sqlite_wasm_rs::WasmOsCallback>(&cfg, false).await {
        Ok(util) => {
            drop(util);
            Ok(Probe::Ready)
        }
        Err(err) => install_probe(install_fail(err)),
    }
}

fn install_fail(err: OpfsSAHError) -> InstallFail {
    match err {
        OpfsSAHError::OutOfMemory => InstallFail::OutOfMemory,
        OpfsSAHError::NoCapacity => InstallFail::NoCapacity,
        OpfsSAHError::InvalidHeader { .. } => InstallFail::InvalidHeader,
        OpfsSAHError::NeedsRecovery => InstallFail::NeedsRecovery,
        OpfsSAHError::RecoveryRequired(_) => InstallFail::RecoveryRequired,
        OpfsSAHError::Busy => InstallFail::Busy,
        OpfsSAHError::FileInUse(_) => InstallFail::FileInUse,
        OpfsSAHError::FilesInUse => InstallFail::FilesInUse,
        OpfsSAHError::DirectoryInUse(_) => InstallFail::DirectoryInUse,
        OpfsSAHError::Paused => InstallFail::Paused,
        OpfsSAHError::Cleanup { error, .. } => install_fail(*error),
        _ => InstallFail::Other,
    }
}
