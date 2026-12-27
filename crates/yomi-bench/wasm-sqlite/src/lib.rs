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
#[used]
static KEEP_SQLITE: fn() = keep_sqlite;
