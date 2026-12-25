use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::exit;

#[allow(clippy::disallowed_methods)]
fn main() {
    let rustc = match env_var("RUSTC") {
        Some(value) => value,
        None => {
            eprintln!("RUSTC is unset");
            exit(1);
        }
    };
    let out = match env_var("OUT_DIR") {
        Some(value) => PathBuf::from(value),
        None => {
            eprintln!("OUT_DIR is unset");
            exit(1);
        }
    };
    if fs::write(out.join("rustc-bin"), &rustc).is_err() {
        eprintln!("failed to record the rustc path");
        exit(1);
    }
    println!("cargo::rerun-if-env-changed=RUSTC");
}

// Cargo sets RUSTC and OUT_DIR for this build script. The test calls that rustc.
#[allow(clippy::disallowed_methods)]
fn env_var(key: &str) -> Option<String> {
    env::var(key).ok()
}
