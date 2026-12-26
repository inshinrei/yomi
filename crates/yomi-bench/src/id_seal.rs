use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

const STRUCT_LITERAL: &str = r#"
pub fn probe() {
    let _id = yomi_id::RemoteId::<()> {
        raw: loop {},
        _marker: core::marker::PhantomData,
    };
}
"#;

const FROM_RAW: &str = r#"
pub fn probe() {
    let _id = yomi_id::RemoteId::<()>::from_raw(1u64);
}
"#;

const DISPLAY: &str = r#"
pub fn probe() {
    let cap = yomi_id::CodecCap::new();
    let id = cap.remote_i64::<()>(1);
    let _shown = format!("{}", id);
}
"#;

const DEBUG: &str = r#"
pub fn probe() {
    let cap = yomi_id::CodecCap::new();
    let id = cap.remote_i64::<()>(1);
    let _shown = format!("{:?}", id);
}
"#;

const BRAND: &str = r#"
struct A;
struct B;

pub fn probe() -> bool {
    yomi_id::LocalId::<A>::from_raw(1) == yomi_id::LocalId::<B>::from_raw(1)
}
"#;

const ROUND_TRIP: &str = r#"
pub fn probe() {
    let cap = yomi_id::CodecCap::new();
    let id = cap.remote_i64::<()>(i64::MAX);
    assert_eq!(cap.i64(&id), Some(i64::MAX));
}
"#;

struct Scratch(PathBuf);

static SCRATCH_SEQ: AtomicU64 = AtomicU64::new(0);

impl Scratch {
    fn new() -> Self {
        let n = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("yomi-id-seal-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn id_crate() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../yomi-id");
    fs::canonicalize(&manifest).unwrap()
}

fn write_package(dir: &Path, source: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    let path = id_crate();
    let shown = path.display().to_string().replace('\\', "/");
    let manifest = format!(
        "[package]\nname = \"yomi-id-seal\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[dependencies]\nyomi-id = {{ path = \"{shown}\" }}\n"
    );
    fs::write(dir.join("Cargo.toml"), manifest).unwrap();
    fs::write(dir.join("src/lib.rs"), source).unwrap();
}

fn check(dir: &Path) -> Output {
    let cargo = env!("CARGO");
    Command::new(cargo)
        .arg("check")
        .arg("--offline")
        .arg("--manifest-path")
        .arg(dir.join("Cargo.toml"))
        .arg("--color")
        .arg("never")
        .env("CARGO_TARGET_DIR", dir.join("target"))
        .output()
        .unwrap_or_else(|err| panic!("cargo did not start: {err}"))
}

fn output_text(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

fn reject(root: &Path, name: &str, source: &str, needle: &str) {
    let dir = root.join(name);
    write_package(&dir, source);
    let output = check(&dir);
    let text = output_text(&output);
    assert!(
        !output.status.success(),
        "{name} compiled, so the seal did not fail\n{text}"
    );
    assert!(
        text.contains(needle),
        "{name} failed without `{needle}`\n{text}"
    );
}

fn accept(root: &Path, name: &str, source: &str) {
    let dir = root.join(name);
    write_package(&dir, source);
    let output = check(&dir);
    let text = output_text(&output);
    assert!(output.status.success(), "{name} did not compile\n{text}");
}

#[test]
fn remote_id_cannot_be_built_or_shown_outside_the_cap() {
    let scratch = Scratch::new();
    reject(&scratch.0, "struct-literal", STRUCT_LITERAL, "private");
    reject(&scratch.0, "from-raw", FROM_RAW, "from_raw");
    reject(&scratch.0, "display", DISPLAY, "Display");
    reject(&scratch.0, "debug", DEBUG, "Debug");
    reject(&scratch.0, "brand", BRAND, "PartialEq");
    accept(&scratch.0, "round-trip", ROUND_TRIP);
}
