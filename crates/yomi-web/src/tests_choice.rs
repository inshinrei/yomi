use yomi_storage::{DurabilityMode, StorageError, USER_VERSION_LIMIT};

use super::choice::{
    Backend, InstallFail, Intent, OpenRequest, Probe, ProbeFail, ProfileId, Refusal, classify_opfs,
    install_probe, map_sqlite_code, reject_disabled_key, select,
};

fn request(intent: Intent) -> OpenRequest {
    let profile = ProfileId::new("local").unwrap();
    OpenRequest::try_new(profile, 1, intent).unwrap()
}

fn boot(intent: Intent, fail: InstallFail) -> Result<Backend, StorageError> {
    let probe = install_probe(fail)?;
    select(&request(intent), probe).map_err(Refusal::storage_error)
}

#[test]
fn select_follows_intent_and_probe() {
    let cases = [
        (
            Intent::SahpoolOrEphemeral,
            Probe::Ready,
            Ok(Backend::Sahpool),
        ),
        (
            Intent::SahpoolOrEphemeral,
            Probe::Failed(ProbeFail::Private),
            Ok(Backend::Memory),
        ),
        (
            Intent::SahpoolOrEphemeral,
            Probe::Failed(ProbeFail::Unavailable),
            Ok(Backend::Memory),
        ),
        (
            Intent::SahpoolOrEphemeral,
            Probe::Failed(ProbeFail::Busy),
            Err(Refusal::Busy),
        ),
        (
            Intent::SahpoolOrEphemeral,
            Probe::NotRequired,
            Err(Refusal::MissingProbe),
        ),
        (Intent::SahpoolOnly, Probe::Ready, Ok(Backend::Sahpool)),
        (
            Intent::SahpoolOnly,
            Probe::Failed(ProbeFail::Private),
            Err(Refusal::EphemeralForbidden),
        ),
        (
            Intent::SahpoolOnly,
            Probe::Failed(ProbeFail::Unavailable),
            Err(Refusal::EphemeralForbidden),
        ),
        (
            Intent::SahpoolOnly,
            Probe::Failed(ProbeFail::Busy),
            Err(Refusal::Busy),
        ),
        (
            Intent::SahpoolOnly,
            Probe::NotRequired,
            Err(Refusal::MissingProbe),
        ),
        (Intent::Ephemeral, Probe::Ready, Ok(Backend::Memory)),
        (
            Intent::Ephemeral,
            Probe::Failed(ProbeFail::Busy),
            Ok(Backend::Memory),
        ),
        (Intent::Ephemeral, Probe::NotRequired, Ok(Backend::Memory)),
        (Intent::OpfsWl, Probe::Ready, Err(Refusal::WlNotPublished)),
        (
            Intent::OpfsWl,
            Probe::Failed(ProbeFail::Private),
            Err(Refusal::WlNotPublished),
        ),
        (
            Intent::OpfsWl,
            Probe::Failed(ProbeFail::Busy),
            Err(Refusal::WlNotPublished),
        ),
        (
            Intent::OpfsWl,
            Probe::NotRequired,
            Err(Refusal::WlNotPublished),
        ),
    ];
    for (intent, probe, want) in cases {
        assert_eq!(
            select(&request(intent), probe),
            want,
            "{intent:?} {probe:?}"
        );
    }
}

#[test]
fn backend_owns_durability_and_journal() {
    assert_eq!(Backend::Sahpool.durability(), DurabilityMode::Persistent);
    assert_eq!(
        Backend::Memory.durability(),
        DurabilityMode::EphemeralFallback,
        "ephemeral fallback is the sqlite memory vfs"
    );
    assert_eq!(Backend::Sahpool.journal_mode(), "DELETE");
    assert_eq!(Backend::Sahpool.synchronous(), "NORMAL");
    assert_eq!(
        Backend::Sahpool.journal_sql(),
        "PRAGMA journal_mode = DELETE"
    );
    assert_eq!(
        Backend::Sahpool.synchronous_sql(),
        "PRAGMA synchronous = NORMAL"
    );
    assert_eq!(Backend::Memory.journal_mode(), "MEMORY");
    assert_eq!(Backend::Memory.synchronous(), "OFF");
    assert_eq!(
        Backend::Memory.journal_sql(),
        "PRAGMA journal_mode = MEMORY"
    );
    assert_eq!(
        Backend::Memory.synchronous_sql(),
        "PRAGMA synchronous = OFF"
    );
    assert_eq!(
        select(&request(Intent::SahpoolOrEphemeral), Probe::Ready)
            .unwrap()
            .durability(),
        DurabilityMode::Persistent
    );
    assert_eq!(
        select(
            &request(Intent::SahpoolOrEphemeral),
            Probe::Failed(ProbeFail::Private)
        )
        .unwrap()
        .durability(),
        DurabilityMode::EphemeralFallback
    );
}

#[test]
fn refusal_maps_once() {
    assert_eq!(Refusal::MissingProbe.storage_error(), StorageError::Io);
    assert_eq!(Refusal::Busy.storage_error(), StorageError::BusyTimeout);
    assert_eq!(
        Refusal::EphemeralForbidden.storage_error(),
        StorageError::EphemeralFallbackRequired
    );
    assert_eq!(Refusal::WlNotPublished.storage_error(), StorageError::Io);
}

#[test]
fn quota_and_corrupt_stop_before_a_memory_database() {
    for fail in [InstallFail::OutOfMemory, InstallFail::NoCapacity] {
        assert_eq!(
            boot(Intent::SahpoolOrEphemeral, fail),
            Err(StorageError::QuotaExceeded),
            "{fail:?}"
        );
    }
    for fail in [
        InstallFail::InvalidHeader,
        InstallFail::NeedsRecovery,
        InstallFail::RecoveryRequired,
    ] {
        assert_eq!(
            boot(Intent::SahpoolOrEphemeral, fail),
            Err(StorageError::Corrupt),
            "{fail:?}"
        );
    }
}

#[test]
fn busy_install_does_not_degrade() {
    for fail in [
        InstallFail::Busy,
        InstallFail::FileInUse,
        InstallFail::FilesInUse,
        InstallFail::DirectoryInUse,
        InstallFail::Paused,
    ] {
        assert_eq!(
            boot(Intent::SahpoolOrEphemeral, fail),
            Err(StorageError::BusyTimeout),
            "{fail:?}"
        );
        assert_eq!(
            boot(Intent::SahpoolOnly, fail),
            Err(StorageError::BusyTimeout),
            "{fail:?}"
        );
    }
}

#[test]
fn other_install_failures_degrade_only_when_the_intent_allows_it() {
    assert_eq!(
        boot(Intent::SahpoolOrEphemeral, InstallFail::Other),
        Ok(Backend::Memory)
    );
    assert_eq!(
        boot(Intent::SahpoolOnly, InstallFail::Other),
        Err(StorageError::EphemeralFallbackRequired)
    );
    assert_eq!(
        boot(Intent::Ephemeral, InstallFail::Other),
        Ok(Backend::Memory)
    );
    assert_eq!(
        boot(Intent::OpfsWl, InstallFail::Other),
        Err(StorageError::Io)
    );
}

#[test]
fn open_request_rejects_a_version_past_the_limit() {
    let profile = ProfileId::new("local").unwrap();
    assert!(OpenRequest::try_new(profile.clone(), USER_VERSION_LIMIT, Intent::Ephemeral).is_ok());
    assert_eq!(
        OpenRequest::try_new(profile, USER_VERSION_LIMIT + 1, Intent::Ephemeral),
        Err(StorageError::Io)
    );
}

#[test]
fn profile_id_is_one_path_segment() {
    assert_eq!(ProfileId::new("A_b-1").unwrap().as_str(), "A_b-1");
    assert_eq!(ProfileId::new("abc").unwrap().directory(), "yomi-abc");
    assert!(ProfileId::new(&"a".repeat(64)).is_ok());
    let rejected = ["", ".", "..", "/", "\\", "a/b", "a\\b", "a\0b", "a.b", " "];
    for value in rejected {
        assert_eq!(ProfileId::new(value), Err(StorageError::Io), "{value:?}");
    }
    assert_eq!(ProfileId::new(&"a".repeat(65)), Err(StorageError::Io));
}

#[test]
fn sqlite_primary_codes_map_without_the_extension() {
    assert_eq!(map_sqlite_code(5), StorageError::BusyTimeout);
    assert_eq!(map_sqlite_code(6), StorageError::BusyTimeout);
    assert_eq!(map_sqlite_code(5 | (2 << 8)), StorageError::BusyTimeout);
    assert_eq!(map_sqlite_code(13), StorageError::QuotaExceeded);
    assert_eq!(map_sqlite_code(19), StorageError::Constraint);
    assert_eq!(map_sqlite_code(11), StorageError::Corrupt);
    assert_eq!(map_sqlite_code(11 | (1 << 8)), StorageError::Corrupt);
    assert_eq!(map_sqlite_code(26), StorageError::Corrupt);
    assert_eq!(map_sqlite_code(1), StorageError::Io);
}

#[test]
fn opfs_wl_feature_does_not_publish_a_backend() {
    let request = request(Intent::OpfsWl);
    assert_eq!(
        select(&request, Probe::Ready),
        Err(Refusal::WlNotPublished),
        "feature={}",
        cfg!(feature = "opfs-wl")
    );
}

#[test]
fn each_profile_names_its_own_pool() {
    let profile = ProfileId::new("accta").unwrap();
    assert_eq!(profile.directory(), "yomi-accta");
    assert_eq!(profile.vfs_name(), profile.directory());
    assert_eq!(super::choice::DB_NAME, "yomi.db");
}

#[test]
fn configuration_and_unsupported_stop_before_memory() {
    for fail in [
        InstallFail::ConfigurationMismatch,
        InstallFail::NotSupported,
    ] {
        assert_eq!(
            boot(Intent::SahpoolOrEphemeral, fail),
            Err(StorageError::Io),
            "{fail:?}"
        );
        assert_eq!(
            boot(Intent::SahpoolOnly, fail),
            Err(StorageError::Io),
            "{fail:?}"
        );
    }
}

#[test]
fn access_handle_contention_is_busy_and_quota_is_not() {
    let held = "NoModificationAllowedError: Access Handles cannot be created if there is another open Access Handle";
    assert_eq!(classify_opfs(held), InstallFail::Busy);
    assert_eq!(
        boot(Intent::SahpoolOrEphemeral, classify_opfs(held)),
        Err(StorageError::BusyTimeout)
    );
    assert_eq!(
        boot(Intent::SahpoolOnly, classify_opfs(held)),
        Err(StorageError::BusyTimeout)
    );
    assert_eq!(
        classify_opfs("Access Handles cannot be created"),
        InstallFail::Busy
    );
    assert_eq!(
        classify_opfs("NotAllowedError: Access Handle blocked"),
        InstallFail::Other
    );
    assert_eq!(
        classify_opfs("SecurityError: The operation is insecure"),
        InstallFail::Other
    );
    assert_eq!(
        classify_opfs("QuotaExceededError: quota"),
        InstallFail::OutOfMemory
    );
    assert_eq!(
        boot(
            Intent::SahpoolOrEphemeral,
            classify_opfs("QuotaExceededError: quota")
        ),
        Err(StorageError::QuotaExceeded)
    );
    assert_eq!(
        boot(Intent::SahpoolOrEphemeral, InstallFail::Other),
        Ok(Backend::Memory)
    );
}

#[test]
fn private_browsing_degrades_only_when_ephemeral_is_allowed() {
    let denied = "NotAllowedError: The request is not allowed by the user agent or the platform in the current context.";
    assert_eq!(classify_opfs(denied), InstallFail::Other);
    assert_eq!(
        boot(Intent::SahpoolOrEphemeral, classify_opfs(denied)),
        Ok(Backend::Memory)
    );
    assert_eq!(
        boot(Intent::SahpoolOnly, classify_opfs(denied)),
        Err(StorageError::EphemeralFallbackRequired)
    );
    let insecure = "SecurityError: The operation is insecure.";
    assert_eq!(classify_opfs(insecure), InstallFail::Other);
    assert_eq!(
        boot(Intent::SahpoolOrEphemeral, classify_opfs(insecure)),
        Ok(Backend::Memory)
    );
    assert_eq!(
        boot(Intent::SahpoolOnly, classify_opfs(insecure)),
        Err(StorageError::EphemeralFallbackRequired)
    );
    let unknown =
        "UnknownError: The operation failed for an unknown transient reason (e.g. out of memory).";
    assert_eq!(classify_opfs(unknown), InstallFail::Other);
    assert_eq!(
        boot(Intent::SahpoolOrEphemeral, classify_opfs(unknown)),
        Ok(Backend::Memory)
    );
    assert_eq!(
        boot(Intent::SahpoolOnly, classify_opfs(unknown)),
        Err(StorageError::EphemeralFallbackRequired)
    );
}

#[test]
fn nonempty_key_fails_closed_when_encryption_is_off() {
    if cfg!(feature = "encryption-sqlite3mc") {
        assert!(reject_disabled_key(Some(&[1u8; 32])).is_ok());
        return;
    }
    assert_eq!(reject_disabled_key(Some(&[1u8; 32])), Err(StorageError::Io));
    assert!(reject_disabled_key(None).is_ok());
    assert!(reject_disabled_key(Some(&[])).is_ok());
}
