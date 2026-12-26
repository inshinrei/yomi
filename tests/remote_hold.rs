use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const TYPE_BAN: &[&str] = &[
    "crates/yomi-apple/",
    "crates/yomi-auth/",
    "crates/yomi-config/",
    "crates/yomi-core/",
    "crates/yomi-outbox/",
    "crates/yomi-prim/",
    "crates/yomi-query/",
    "crates/yomi-storage/",
    "crates/yomi-web/",
];

const MINT_ALLOW: &[&str] = &["crates/yomi-bench/", "crates/yomi-id/", "crates/yomi-net/"];

fn ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn boundary_before(bytes: &[u8], index: usize) -> bool {
    index == 0 || !ident_byte(bytes[index - 1])
}

fn boundary_after(bytes: &[u8], index: usize) -> bool {
    index >= bytes.len() || !ident_byte(bytes[index])
}

fn skip_ws(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    index
}

fn names_type(bytes: &[u8], name: &[u8]) -> bool {
    bytes
        .windows(name.len())
        .enumerate()
        .any(|(index, window)| {
            window == name
                && boundary_before(bytes, index)
                && boundary_after(bytes, index + name.len())
        })
}

fn mints_cap(bytes: &[u8]) -> bool {
    let name = b"CodecCap";
    bytes
        .windows(name.len())
        .enumerate()
        .any(|(index, window)| {
            if window != name || !boundary_before(bytes, index) {
                return false;
            }
            let mut cursor = skip_ws(bytes, index + name.len());
            if !bytes[cursor..].starts_with(b"::") {
                return false;
            }
            cursor = skip_ws(bytes, cursor + 2);
            let new = bytes[cursor..].starts_with(b"new") && boundary_after(bytes, cursor + 3);
            let default =
                bytes[cursor..].starts_with(b"default") && boundary_after(bytes, cursor + 7);
            new || default
        })
}

fn rust_source(path: &str) -> bool {
    path.starts_with("crates/")
        && path.rsplit_once('.').is_some_and(|(stem, ext)| {
            !stem.is_empty() && !ext.contains('/') && ext.eq_ignore_ascii_case("rs")
        })
}

fn type_hit(path: &str, bytes: &[u8]) -> Option<&'static str> {
    if !TYPE_BAN.iter().any(|prefix| path.starts_with(prefix)) {
        return None;
    }
    if names_type(bytes, b"RemoteId") {
        return Some("RemoteId");
    }
    if names_type(bytes, b"CodecCap") {
        return Some("CodecCap");
    }
    None
}

fn mint_hit(path: &str, bytes: &[u8]) -> bool {
    rust_source(path)
        && !MINT_ALLOW.iter().any(|prefix| path.starts_with(prefix))
        && mints_cap(bytes)
}

fn git_paths(root: &Path) -> Result<Vec<String>, String> {
    let output = Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(root)
        .output()
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect())
}

#[allow(clippy::disallowed_methods)]
fn repo_hits(root: &Path) -> Result<Vec<String>, String> {
    let mut hits = Vec::new();
    for rel in git_paths(root)? {
        if !rust_source(&rel) {
            continue;
        }
        let bytes = fs::read(root.join(&rel)).map_err(|err| format!("{rel}: {err}"))?;
        if let Some(name) = type_hit(&rel, &bytes) {
            hits.push(format!("{rel}: {name}"));
        }
        if mint_hit(&rel, &bytes) {
            hits.push(format!("{rel}: CodecCap::new"));
        }
    }
    hits.sort();
    hits.dedup();
    Ok(hits)
}

#[test]
fn type_name_respects_the_identifier_boundary() {
    assert!(names_type(b"RemoteId<T>", b"RemoteId"));
    assert!(names_type(b"let cap: CodecCap", b"CodecCap"));
    assert!(!names_type(b"RemoteIdentifier", b"RemoteId"));
    assert!(!names_type(b"MyCodecCap", b"CodecCap"));
}

#[test]
fn mint_sees_new_and_default_with_optional_space() {
    assert!(mints_cap(b"CodecCap::new()"));
    assert!(mints_cap(b"CodecCap :: default()"));
    assert!(!mints_cap(b"CodecCap::newer()"));
    assert!(!mints_cap(b"CodecCap::default_cap()"));
    assert!(!mints_cap(b"Self::new()"));
}

#[test]
fn upper_crate_cannot_name_the_sealed_types() {
    let path = "crates/yomi-core/src/lib.rs";
    assert_eq!(
        type_hit(path, b"fn f(id: RemoteId<()>) {}"),
        Some("RemoteId")
    );
    assert_eq!(
        type_hit(path, b"let cap = CodecCap::new();"),
        Some("CodecCap")
    );
    assert_eq!(
        type_hit(path, b"let id = LocalId::<()>::from_raw(1);"),
        None
    );
    assert_eq!(type_hit("crates/yomi-id/src/remote.rs", b"RemoteId"), None);
    assert_eq!(type_hit("crates/yomi-net/src/lib.rs", b"CodecCap"), None);
}

#[test]
fn only_id_net_and_bench_may_mint_a_cap() {
    assert!(mint_hit(
        "crates/yomi-core/src/lib.rs",
        b"let cap = CodecCap::new();"
    ));
    assert!(mint_hit(
        "crates/yomi-sim/src/lib.rs",
        b"CodecCap::default()"
    ));
    assert!(!mint_hit(
        "crates/yomi-id/src/remote.rs",
        b"CodecCap::new()"
    ));
    assert!(!mint_hit("crates/yomi-net/src/lib.rs", b"CodecCap::new()"));
    assert!(!mint_hit(
        "crates/yomi-bench/seal/round-trip/src/lib.rs",
        b"CodecCap::new()"
    ));
    assert!(!mint_hit("README.md", b"CodecCap::new()"));
}

#[test]
fn this_repo_holds_remote_id_at_the_wire_crates() -> Result<(), String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let hits = repo_hits(&root)?;
    if hits.is_empty() {
        Ok(())
    } else {
        Err(hits.join("\n"))
    }
}
