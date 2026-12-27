use sqlite_wasm_vfs::sahpool::{OpfsSAHError, OpfsSAHPoolCfgBuilder, OpfsSAHPoolUtil, install};
use yomi_storage::StorageError;

use crate::choice::{InstallFail, Probe, ProbeFail, ProfileId, classify_opfs, install_probe};

pub(crate) struct Pool {
    util: OpfsSAHPoolUtil,
}

impl Pool {
    pub(crate) fn pause(&self) -> Result<(), StorageError> {
        self.util.pause().map_err(pool_error)
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        let _ = self.util.pause();
    }
}

pub(crate) enum PoolOpen {
    Ready(Pool),
    Failed(ProbeFail),
}

pub(crate) async fn probe_pool(profile: &ProfileId) -> Result<PoolOpen, StorageError> {
    let directory = profile.vfs_name();
    let cfg = OpfsSAHPoolCfgBuilder::new()
        .vfs_name(&directory)
        .directory(&directory)
        .clear_on_init(false)
        .build();
    match install::<sqlite_wasm_rs::WasmOsCallback>(&cfg, false).await {
        Ok(util) => {
            if util.is_paused()
                && let Err(err) = util.resume().await
            {
                let failed = install_probe(install_fail(err));
                drop(util);
                return match failed {
                    Ok(Probe::Failed(fail)) => Ok(PoolOpen::Failed(fail)),
                    Ok(Probe::Ready | Probe::NotRequired) => Err(StorageError::Io),
                    Err(err) => Err(err),
                };
            }
            Ok(PoolOpen::Ready(Pool { util }))
        }
        Err(err) => match install_probe(install_fail(err))? {
            Probe::Failed(fail) => Ok(PoolOpen::Failed(fail)),
            Probe::Ready | Probe::NotRequired => Err(StorageError::Io),
        },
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
        OpfsSAHError::ConfigurationMismatch => InstallFail::ConfigurationMismatch,
        OpfsSAHError::NotSupported => InstallFail::NotSupported,
        OpfsSAHError::Opfs { message, .. } => classify_opfs(&message),
        OpfsSAHError::Cleanup { error, .. } => install_fail(*error),
        _ => InstallFail::Other,
    }
}

fn pool_error(err: OpfsSAHError) -> StorageError {
    match install_probe(install_fail(err)) {
        Ok(Probe::Failed(ProbeFail::Busy)) => StorageError::BusyTimeout,
        Ok(_) => StorageError::Io,
        Err(err) => err,
    }
}
