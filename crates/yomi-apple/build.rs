fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "encryption-sqlite3mc")]
    compile_sqlite3mc();
}

#[cfg(feature = "encryption-sqlite3mc")]
#[allow(clippy::disallowed_methods)]
fn compile_sqlite3mc() {
    if std::env::var("CARGO_CFG_TARGET_ARCH").ok().as_deref() == Some("wasm32") {
        return;
    }
    let src = sqlite3mc_src::source_dir();
    let source = src.join(sqlite3mc_src::SOURCE_FILE);
    let Some(out) = std::env::var_os("OUT_DIR") else {
        std::process::exit(1);
    };
    let out = std::path::PathBuf::from(out);
    let object = out.join("sqlite3mc.o");
    let archive = out.join("libyomi_sqlite3mc.a");
    let compiler = std::env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let compiled = std::process::Command::new(&compiler)
        .arg("-c")
        .arg("-O2")
        .arg("-fPIC")
        .arg("-I")
        .arg(src)
        .arg("-DSQLITE_CORE")
        .arg("-DSQLITE_DEFAULT_FOREIGN_KEYS=1")
        .arg("-DSQLITE_ENABLE_API_ARMOR")
        .arg("-DSQLITE_ENABLE_COLUMN_METADATA")
        .arg("-DSQLITE_ENABLE_FTS5")
        .arg("-DSQLITE_ENABLE_LOAD_EXTENSION=1")
        .arg("-DSQLITE_THREADSAFE=1")
        .arg("-DSQLITE_USE_URI")
        .arg("-DHAVE_USLEEP=1")
        .arg(&source)
        .arg("-o")
        .arg(&object)
        .status();
    if !matches!(compiled, Ok(status) if status.success()) {
        std::process::exit(1);
    }
    let ar = std::env::var("AR").unwrap_or_else(|_| "ar".to_string());
    let archived = std::process::Command::new(ar)
        .arg("rcs")
        .arg(&archive)
        .arg(&object)
        .status();
    if !matches!(archived, Ok(status) if status.success()) {
        std::process::exit(1);
    }
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static:+whole-archive=yomi_sqlite3mc");
    println!("cargo:rustc-link-lib=pthread");
    println!("cargo:rustc-link-lib=dl");
    println!("cargo:rustc-link-lib=m");
}
