#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageError {
    SchemaTooNew { disk: u32, supported: u32 },
    BusyTimeout,
    QuotaExceeded,
    EphemeralFallbackRequired,
    Corrupt,
    Io,
    Constraint,
    Closed,
    Unsupported,
}

/// What an open database keeps after the process exits.
///
/// `EphemeralFallback` is the sqlite memory VFS. The web adapter does not
/// put that fallback in IndexedDB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DurabilityMode {
    Persistent,
    EphemeralFallback,
}
