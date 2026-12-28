use yomi_storage::{DurabilityMode, StorageError, USER_VERSION_LIMIT};

pub const PROFILE_MAX_BYTES: usize = 64;
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) const DB_NAME: &str = "yomi.db";

#[cfg(any(test, target_arch = "wasm32"))]
const SQLITE_BUSY: i32 = 5;
#[cfg(any(test, target_arch = "wasm32"))]
const SQLITE_LOCKED: i32 = 6;
#[cfg(any(test, target_arch = "wasm32"))]
const SQLITE_CORRUPT: i32 = 11;
#[cfg(any(test, target_arch = "wasm32"))]
const SQLITE_FULL: i32 = 13;
#[cfg(any(test, target_arch = "wasm32"))]
const SQLITE_CONSTRAINT: i32 = 19;
#[cfg(any(test, target_arch = "wasm32"))]
const SQLITE_NOTADB: i32 = 26;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    SahpoolOrEphemeral,
    SahpoolOnly,
    Ephemeral,
    OpfsWl,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    NotRequired,
    Ready,
    Failed(ProbeFail),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeFail {
    Private,
    Unavailable,
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Sahpool,
    Memory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    MissingProbe,
    Busy,
    EphemeralForbidden,
    WlNotPublished,
}

#[cfg(any(test, target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InstallFail {
    OutOfMemory,
    NoCapacity,
    InvalidHeader,
    NeedsRecovery,
    RecoveryRequired,
    Busy,
    FileInUse,
    FilesInUse,
    DirectoryInUse,
    Paused,
    ConfigurationMismatch,
    NotSupported,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileId {
    value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRequest {
    profile: ProfileId,
    current: u32,
    intent: Intent,
}

struct Journal {
    mode: &'static str,
    synchronous: &'static str,
    #[cfg(any(test, target_arch = "wasm32"))]
    journal_sql: &'static str,
    #[cfg(any(test, target_arch = "wasm32"))]
    synchronous_sql: &'static str,
}

impl ProfileId {
    pub fn new(value: &str) -> Result<Self, StorageError> {
        let bytes = value.as_bytes();
        if bytes.is_empty() || bytes.len() > PROFILE_MAX_BYTES {
            return Err(StorageError::Io);
        }
        if !bytes.iter().copied().all(profile_byte) {
            return Err(StorageError::Io);
        }
        Ok(Self {
            value: value.to_string(),
        })
    }

    pub fn as_str(&self) -> &str {
        &self.value
    }

    pub fn directory(&self) -> String {
        let mut out = String::from("yomi-");
        out.push_str(&self.value);
        out
    }

    pub fn vfs_name(&self) -> String {
        self.directory()
    }
}

impl OpenRequest {
    pub fn try_new(profile: ProfileId, current: u32, intent: Intent) -> Result<Self, StorageError> {
        if current > USER_VERSION_LIMIT {
            return Err(StorageError::Io);
        }
        Ok(Self {
            profile,
            current,
            intent,
        })
    }

    pub fn profile(&self) -> &ProfileId {
        &self.profile
    }

    pub fn current(&self) -> u32 {
        self.current
    }

    pub fn intent(&self) -> Intent {
        self.intent
    }
}

impl Backend {
    pub fn durability(self) -> DurabilityMode {
        match self {
            Backend::Sahpool => DurabilityMode::Persistent,
            Backend::Memory => DurabilityMode::EphemeralFallback,
        }
    }

    pub fn journal_mode(self) -> &'static str {
        self.journal().mode
    }

    pub fn synchronous(self) -> &'static str {
        self.journal().synchronous
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn journal_sql(self) -> &'static str {
        self.journal().journal_sql
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn synchronous_sql(self) -> &'static str {
        self.journal().synchronous_sql
    }

    fn journal(self) -> Journal {
        match self {
            Backend::Sahpool => Journal {
                mode: "DELETE",
                synchronous: "NORMAL",
                #[cfg(any(test, target_arch = "wasm32"))]
                journal_sql: "PRAGMA journal_mode = DELETE",
                #[cfg(any(test, target_arch = "wasm32"))]
                synchronous_sql: "PRAGMA synchronous = NORMAL",
            },
            Backend::Memory => Journal {
                mode: "MEMORY",
                synchronous: "OFF",
                #[cfg(any(test, target_arch = "wasm32"))]
                journal_sql: "PRAGMA journal_mode = MEMORY",
                #[cfg(any(test, target_arch = "wasm32"))]
                synchronous_sql: "PRAGMA synchronous = OFF",
            },
        }
    }
}

impl Refusal {
    pub fn storage_error(self) -> StorageError {
        match self {
            Refusal::MissingProbe | Refusal::WlNotPublished => StorageError::Io,
            Refusal::Busy => StorageError::BusyTimeout,
            Refusal::EphemeralForbidden => StorageError::EphemeralFallbackRequired,
        }
    }
}

pub fn reject_disabled_key(key: Option<&[u8]>) -> Result<(), StorageError> {
    match key {
        Some(bytes) if !bytes.is_empty() && !cfg!(feature = "encryption-sqlite3mc") => {
            Err(StorageError::Io)
        }
        _ => Ok(()),
    }
}

pub fn select(request: &OpenRequest, probe: Probe) -> Result<Backend, Refusal> {
    match request.intent {
        Intent::OpfsWl => Err(Refusal::WlNotPublished),
        Intent::Ephemeral => Ok(Backend::Memory),
        Intent::SahpoolOrEphemeral => sahpool(probe, true),
        Intent::SahpoolOnly => sahpool(probe, false),
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn install_probe(fail: InstallFail) -> Result<Probe, StorageError> {
    match fail {
        InstallFail::OutOfMemory | InstallFail::NoCapacity => Err(StorageError::QuotaExceeded),
        InstallFail::InvalidHeader | InstallFail::NeedsRecovery | InstallFail::RecoveryRequired => {
            Err(StorageError::Corrupt)
        }
        InstallFail::Busy
        | InstallFail::FileInUse
        | InstallFail::FilesInUse
        | InstallFail::DirectoryInUse
        | InstallFail::Paused => Ok(Probe::Failed(ProbeFail::Busy)),
        // NotSupported means the caller is not a dedicated worker, or the
        // sync access handle API is missing. Safari Private is a different
        // error: NotAllowedError, SecurityError, or UnknownError. The
        // UnknownError text mentions out of memory, and it is not a quota
        // failure. All three stay Other.
        InstallFail::ConfigurationMismatch | InstallFail::NotSupported => Err(StorageError::Io),
        InstallFail::Other => Ok(Probe::Failed(ProbeFail::Unavailable)),
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn classify_opfs(message: &str) -> InstallFail {
    let name = match message.split_once(':') {
        Some((name, _)) => name.trim(),
        None => message.trim(),
    };
    match name {
        "NoModificationAllowedError" => InstallFail::Busy,
        "QuotaExceededError" => InstallFail::OutOfMemory,
        "NotAllowedError" | "SecurityError" | "UnknownError" => InstallFail::Other,
        _ if message.contains("Access Handle") => InstallFail::Busy,
        _ => InstallFail::Other,
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn map_sqlite_code(extended: i32) -> StorageError {
    match extended & 0xff {
        SQLITE_BUSY | SQLITE_LOCKED => StorageError::BusyTimeout,
        SQLITE_FULL => StorageError::QuotaExceeded,
        SQLITE_CONSTRAINT => StorageError::Constraint,
        SQLITE_CORRUPT | SQLITE_NOTADB => StorageError::Corrupt,
        _ => StorageError::Io,
    }
}

fn sahpool(probe: Probe, allow_memory: bool) -> Result<Backend, Refusal> {
    match probe {
        Probe::Ready => Ok(Backend::Sahpool),
        Probe::NotRequired => Err(Refusal::MissingProbe),
        Probe::Failed(ProbeFail::Busy) => Err(Refusal::Busy),
        Probe::Failed(ProbeFail::Private | ProbeFail::Unavailable) => {
            if allow_memory {
                Ok(Backend::Memory)
            } else {
                Err(Refusal::EphemeralForbidden)
            }
        }
    }
}

fn profile_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}
