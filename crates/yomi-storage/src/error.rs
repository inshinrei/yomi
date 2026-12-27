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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DurabilityMode {
    Persistent,
    EphemeralFallback,
}
