#[cfg(target_arch = "wasm32")]
#[inline(never)]
fn keep_sqlite() {
    let cfg = sqlite_wasm_vfs::sahpool::OpfsSAHPoolCfgBuilder::new()
        .vfs_name("opfs-sahpool")
        .clear_on_init(false)
        .build();
    let install = sqlite_wasm_vfs::sahpool::install::<sqlite_wasm_rs::WasmOsCallback>(&cfg, false);
    std::mem::forget(install);
    let conn = rusqlite::Connection::open_in_memory();
    std::mem::forget(conn);
    std::hint::black_box(yomi_web::Backend::Memory.journal_mode());
}

#[cfg(target_arch = "wasm32")]
#[inline(never)]
fn keep_web() {
    let Ok(profile) = yomi_web::ProfileId::new("acct") else {
        return;
    };
    let Ok(request) = yomi_web::OpenRequest::try_new(
        profile,
        yomi_storage::SCHEMA_VERSION,
        yomi_web::Intent::SahpoolOrEphemeral,
    ) else {
        return;
    };
    std::mem::forget(yomi_web::WebStore::open(&request));
    std::hint::black_box(yomi_storage::ID_MIGRATIONS[0].sql);
    std::hint::black_box(yomi_storage::SELECT_BY_LOCAL);
    std::hint::black_box(yomi_storage::INSERT_ID_SQL);
    std::hint::black_box(yomi_storage::BEGIN_IMMEDIATE);
    std::hint::black_box(yomi_storage::BEGIN_DEFERRED);
    std::hint::black_box(yomi_storage::USER_VERSION_PRAGMA);
}

#[cfg(target_arch = "wasm32")]
#[used]
static KEEP_SQLITE: [fn(); 2] = [keep_sqlite, keep_web];
