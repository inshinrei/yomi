mod scan;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn type_mention(path: &str, bytes: &[u8]) -> Option<&'static str> {
    scan::type_mention(path, bytes)
}

fn hits_in(files: &[(&str, &[u8])]) -> Vec<String> {
    scan::hits(files)
}

fn mints_cap(bytes: &[u8]) -> bool {
    scan::mints(bytes)
}

fn git_paths(root: &Path, args: &[&str]) -> Result<Vec<String>, String> {
    let output = Command::new("git")
        .args(args)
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

fn source_paths(root: &Path) -> Result<Vec<String>, String> {
    let mut paths = git_paths(root, &["ls-files", "-z"])?;
    paths.extend(git_paths(
        root,
        &["ls-files", "-z", "-o", "--exclude-standard"],
    )?);
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn rust_source(path: &str) -> bool {
    path.starts_with("crates/")
        && path.rsplit_once('.').is_some_and(|(stem, ext)| {
            !stem.is_empty() && !ext.contains('/') && ext.eq_ignore_ascii_case("rs")
        })
}

fn cargo_manifest(path: &str) -> bool {
    path == "Cargo.toml" || path.ends_with("/Cargo.toml")
}

#[allow(clippy::disallowed_methods)]
fn repo_hits(root: &Path) -> Result<Vec<String>, String> {
    let paths = source_paths(root)?;
    let mut files = Vec::with_capacity(paths.len());
    for rel in paths {
        if !rust_source(&rel) {
            continue;
        }
        let bytes = fs::read(root.join(&rel)).map_err(|err| format!("{rel}: {err}"))?;
        files.push((rel, bytes));
    }
    let view: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(rel, bytes)| (rel.as_str(), bytes.as_slice()))
        .collect();
    Ok(hits_in(&view))
}

#[allow(clippy::disallowed_methods)]
fn repo_manifest_hits(root: &Path) -> Result<Vec<String>, String> {
    let paths = source_paths(root)?;
    let mut hits = Vec::new();
    for rel in paths {
        if !cargo_manifest(&rel) {
            continue;
        }
        let bytes = fs::read(root.join(&rel)).map_err(|err| format!("{rel}: {err}"))?;
        let text = String::from_utf8(bytes).map_err(|err| format!("{rel}: {err}"))?;
        hits.extend(scan::harness_hits(&rel, &text));
    }
    Ok(hits)
}

#[test]
fn type_name_respects_the_identifier_boundary() {
    assert!(scan::mentions(b"RemoteId<T>", b"RemoteId"));
    assert!(scan::mentions(b"let cap: CodecCap", b"CodecCap"));
    assert!(!scan::mentions(b"RemoteIdentifier", b"RemoteId"));
    assert!(!scan::mentions(b"MyCodecCap", b"CodecCap"));
}

#[test]
fn mint_sees_new_default_alias_and_qualified_default() {
    assert!(mints_cap(b"CodecCap::new()"));
    assert!(mints_cap(b"CodecCap :: default()"));
    assert!(!mints_cap(b"CodecCap::newer()"));
    assert!(!mints_cap(b"CodecCap::default_cap()"));
    assert!(!mints_cap(b"Self::new()"));
    assert!(!mints_cap(b"let _ = Cap::new();\n"));
    assert!(!mints_cap(b"let _ = Default::default();\n"));
    assert!(mints_cap(
        b"use yomi_id::CodecCap as Cap;\nlet _ = Cap::new();\n"
    ));
    assert!(mints_cap(
        b"use yomi_id::CodecCap as Cap;\nlet _ = <Cap as Default>::default();\n"
    ));
    assert!(mints_cap(
        b"< yomi_id::CodecCap as Default > :: default()\n"
    ));
    assert!(!mints_cap(b"CodecCap as Defaulted>::default()\n"));
}

#[test]
fn upper_crate_cannot_name_the_sealed_types() {
    let path = "crates/yomi-core/src/lib.rs";
    assert_eq!(
        type_mention(path, b"fn f(id: RemoteId<()>) {}"),
        Some("RemoteId")
    );
    assert_eq!(
        type_mention(path, b"let cap = CodecCap::new();"),
        Some("CodecCap")
    );
    assert_eq!(
        type_mention(path, b"let id = LocalId::<()>::from_raw(1);"),
        None
    );
    assert_eq!(
        type_mention("crates/yomi-sim/src/lib.rs", b"fn f(id: RemoteId<()>) {}"),
        Some("RemoteId")
    );
    assert_eq!(
        type_mention("crates/yomi-id/src/remote.rs", b"RemoteId"),
        None
    );
    assert_eq!(
        type_mention("crates/yomi-net/src/lib.rs", b"CodecCap"),
        None
    );
    assert_eq!(
        type_mention("crates/yomi-outbox/src/lib.rs", b"CodecCap"),
        Some("CodecCap")
    );
    assert_eq!(
        type_mention(
            "crates/yomi-outbox/src/lib.rs",
            b"fn f(id: RemoteId<()>) {}"
        ),
        Some("RemoteId")
    );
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

fn mint_hit(path: &str, bytes: &[u8]) -> bool {
    hits_in(&[(path, bytes)])
        .iter()
        .any(|hit| hit.ends_with("CodecCap::new"))
}

#[test]
fn an_alias_mint_in_another_file_is_a_hit() {
    let files = [
        (
            "crates/yomi-sim/src/a.rs",
            b"use yomi_id::CodecCap as Cap;\n" as &[u8],
        ),
        ("crates/yomi-sim/src/b.rs", b"let _ = Cap::new();\n"),
    ];
    let hits = hits_in(&files);
    assert!(
        hits.iter()
            .any(|hit| hit == "crates/yomi-sim/src/a.rs: CodecCap"),
        "{hits:?}"
    );
    assert!(
        hits.iter()
            .any(|hit| hit == "crates/yomi-sim/src/b.rs: CodecCap::new"),
        "{hits:?}"
    );
}

#[test]
fn a_reexported_alias_mints_across_crates() {
    let net = b"pub type Cap2 = yomi_id::CodecCap;\npub use yomi_id::CodecCap as Cap3;\npub type Cap4 = Cap2;\n";
    let sim = b"let _ = yomi_net::Cap2::new();\nlet _ = yomi_net::Cap3::default();\nlet _ = <yomi_net::Cap4 as Default>::default();\nlet _ = <yomi_net::Cap2>::new();\n";
    let files = [
        ("crates/yomi-net/src/lib.rs", net.as_slice()),
        ("crates/yomi-sim/src/lib.rs", sim.as_slice()),
        (
            "crates/yomi-core/src/lib.rs",
            b"let _ = Default::default();\n" as &[u8],
        ),
    ];
    assert_eq!(
        hits_in(&files),
        ["crates/yomi-sim/src/lib.rs: CodecCap::new"]
    );
    assert!(mints_cap(
        b"type Cap2 = yomi_id::CodecCap;\ntype Cap4 = Cap2;\nlet _ = Cap4::new();\n"
    ));
    assert!(!mints_cap(b"type Cap2 = u32;\nlet _ = Cap2::new();\n"));
}

#[test]
fn edge_spellings_mint_a_cap() {
    assert!(mints_cap(
        b"type Cap2 = yomi_id::CodecCap;\nlet _ = <Cap2>::new();\n"
    ));
    assert!(mints_cap(
        b"type Cap2 = yomi_id::CodecCap;\nlet _cap: Cap2 = Default::default();\n"
    ));
    assert!(mints_cap(
        b"fn make() -> Cap2 {\nDefault::default()\n}\ntype Cap2 = yomi_id::CodecCap;\n"
    ));
    assert!(mints_cap(
        b"type r#Cap2 = yomi_id::CodecCap;\nlet _ = r#Cap2::new();\n"
    ));
    assert!(mints_cap(
        b"use yomi_id::CodecCap as r#Cap2;\nlet _ = <r#Cap2 as Default>::default();\n"
    ));
    assert!(mints_cap(
        b"type Cap2 /* note */ = yomi_id::CodecCap;\nlet _ = Cap2::new();\n"
    ));
    assert!(mints_cap(
        b"type Cap2\n// note\n= yomi_id::CodecCap;\nlet _ = Cap2::default();\n"
    ));
    assert!(mints_cap(
        b"macro_rules! cap_ty {\n($n:ident) => { type $n = yomi_id::CodecCap; };\n}\ncap_ty!(Cap2);\nlet _ = Cap2::new();\n"
    ));
}

#[test]
fn an_alias_does_not_flag_the_same_name_in_another_crate() {
    let net = b"pub type Cap2 = yomi_id::CodecCap;\n";
    let files = [
        ("crates/yomi-net/src/lib.rs", net.as_slice()),
        (
            "crates/yomi-core/src/lib.rs",
            b"let _ = Cap2::new();\n" as &[u8],
        ),
    ];
    assert!(hits_in(&files).is_empty(), "{:?}", hits_in(&files));
    let imported = [
        ("crates/yomi-net/src/lib.rs", net.as_slice()),
        (
            "crates/yomi-sim/src/lib.rs",
            b"use yomi_net::Cap2;\nlet _ = Cap2::new();\n" as &[u8],
        ),
    ];
    assert_eq!(
        hits_in(&imported),
        ["crates/yomi-sim/src/lib.rs: CodecCap::new"]
    );
    let hidden = [
        (
            "crates/yomi-net/src/lib.rs",
            b"pub(crate) type Cap2 = yomi_id::CodecCap;\n" as &[u8],
        ),
        (
            "crates/yomi-sim/src/lib.rs",
            b"let _ = yomi_net::Cap2::new();\n" as &[u8],
        ),
    ];
    assert!(hits_in(&hidden).is_empty(), "{:?}", hits_in(&hidden));
}

#[test]
fn value_and_macro_reexports_mint_across_crates() {
    let net = b"\
pub const CAP: yomi_id::CodecCap = yomi_id::CodecCap::new();\n\
pub static S: yomi_id::CodecCap = yomi_id::CodecCap::new();\n\
pub fn mint() -> yomi_id::CodecCap { yomi_id::CodecCap::new() }\n\
pub use yomi_id::CodecCap::new as make;\n\
macro_rules! cap_ty {\n\
    ($n:ident) => { pub type $n = yomi_id::CodecCap; };\n\
}\n\
cap_ty!(Made);\n\
";
    let sim = b"\
let _ = yomi_net::CAP;\n\
let _ = yomi_net::S;\n\
yomi_net::mint();\n\
yomi_net::make();\n\
let _ = yomi_net::Made::new();\n\
";
    let core = b"\
let _ = CAP;\n\
let _ = Made::new();\n\
";
    let files = [
        ("crates/yomi-net/src/lib.rs", net.as_slice()),
        ("crates/yomi-sim/src/lib.rs", sim.as_slice()),
        ("crates/yomi-core/src/lib.rs", core.as_slice()),
    ];
    assert_eq!(
        hits_in(&files),
        ["crates/yomi-sim/src/lib.rs: CodecCap::new"]
    );
}

fn git(root: &Path, args: &[&str]) -> Result<(), String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|err| err.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

struct Wipe<'a>(&'a Path);

impl Drop for Wipe<'_> {
    #[allow(clippy::disallowed_methods)]
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.0);
    }
}

#[test]
#[allow(clippy::disallowed_methods)]
fn untracked_rust_file_is_scanned() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!("yomi-remote-hold-{}", std::process::id()));
    let _wipe = Wipe(&root);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("crates/yomi-sim/src")).map_err(|err| err.to_string())?;
    git(&root, &["init"])?;
    fs::write(
        root.join("crates/yomi-sim/src/plant.rs"),
        "fn f(id: RemoteId<()>) {}\n",
    )
    .map_err(|err| err.to_string())?;
    let hits = repo_hits(&root)?;
    if hits
        .iter()
        .any(|hit| hit == "crates/yomi-sim/src/plant.rs: RemoteId")
    {
        Ok(())
    } else {
        Err(format!("untracked plant should fail: {hits:?}"))
    }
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

#[test]
#[allow(clippy::disallowed_methods)]
fn untracked_manifest_is_scanned() -> Result<(), String> {
    let root =
        std::env::temp_dir().join(format!("yomi-remote-hold-manifest-{}", std::process::id()));
    let _wipe = Wipe(&root);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("crates/yomi-core")).map_err(|err| err.to_string())?;
    git(&root, &["init"])?;
    fs::write(
        root.join("crates/yomi-core/Cargo.toml"),
        "[dependencies]\nyomi-id = { features = [\"race-harness\"] }\n",
    )
    .map_err(|err| err.to_string())?;
    let hits = repo_manifest_hits(&root)?;
    if hits
        .iter()
        .any(|hit| hit == "crates/yomi-core/Cargo.toml: race-harness on yomi-id")
    {
        Ok(())
    } else {
        Err(format!("untracked manifest should fail: {hits:?}"))
    }
}

#[test]
fn this_repo_keeps_race_harness_on_dev_deps() -> Result<(), String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let hits = repo_manifest_hits(&root)?;
    if hits.is_empty() {
        Ok(())
    } else {
        Err(hits.join("\n"))
    }
}
