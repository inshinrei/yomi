use std::collections::BTreeMap;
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
    "crates/yomi-sim/",
    "crates/yomi-storage/",
    "crates/yomi-web/",
];

const MINT_ALLOW: &[&str] = &["crates/yomi-bench/", "crates/yomi-id/", "crates/yomi-net/"];

fn ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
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

fn at_word(bytes: &[u8], index: usize, word: &[u8]) -> bool {
    bytes[index..].starts_with(word) && boundary_after(bytes, index + word.len())
}

fn read_ident(bytes: &[u8], index: usize) -> Option<&[u8]> {
    if index >= bytes.len() || !ident_start(bytes[index]) {
        return None;
    }
    let mut end = index + 1;
    while end < bytes.len() && ident_byte(bytes[end]) {
        end += 1;
    }
    Some(&bytes[index..end])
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

fn calls_ctor(bytes: &[u8], name: &[u8]) -> bool {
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
            at_word(bytes, cursor, b"new") || at_word(bytes, cursor, b"default")
        })
}

fn qualified_default(bytes: &[u8], name: &[u8]) -> bool {
    bytes
        .windows(name.len())
        .enumerate()
        .any(|(index, window)| {
            if window != name || !boundary_before(bytes, index) {
                return false;
            }
            let mut cursor = skip_ws(bytes, index + name.len());
            if !at_word(bytes, cursor, b"as") {
                return false;
            }
            cursor = skip_ws(bytes, cursor + 2);
            if !at_word(bytes, cursor, b"Default") {
                return false;
            }
            cursor = skip_ws(bytes, cursor + b"Default".len());
            if !bytes[cursor..].starts_with(b">") {
                return false;
            }
            cursor = skip_ws(bytes, cursor + 1);
            if !bytes[cursor..].starts_with(b"::") {
                return false;
            }
            cursor = skip_ws(bytes, cursor + 2);
            at_word(bytes, cursor, b"default")
        })
}

fn mints_named(bytes: &[u8], name: &[u8]) -> bool {
    calls_ctor(bytes, name) || qualified_default(bytes, name)
}

fn rewind_ws(bytes: &[u8], mut index: usize) -> usize {
    while index > 0 && bytes[index - 1].is_ascii_whitespace() {
        index -= 1;
    }
    index
}

fn ident_ending_at(bytes: &[u8], end: usize) -> Option<&[u8]> {
    let mut start = end;
    while start > 0 && ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    if start == end || !ident_start(bytes[start]) || !boundary_before(bytes, start) {
        None
    } else {
        Some(&bytes[start..end])
    }
}

fn path_tail(bytes: &[u8], mut index: usize) -> Option<&[u8]> {
    let mut tail = read_ident(bytes, index)?;
    index += tail.len();
    loop {
        let sep = skip_ws(bytes, index);
        if !bytes[sep..].starts_with(b"::") {
            return Some(tail);
        }
        let next = skip_ws(bytes, sep + 2);
        let Some(seg) = read_ident(bytes, next) else {
            return Some(tail);
        };
        tail = seg;
        index = next + seg.len();
    }
}

fn alias_defs(bytes: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut found = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if boundary_before(bytes, index) && at_word(bytes, index, b"as") {
            let cursor = skip_ws(bytes, index + 2);
            if let (Some(tail), Some(name)) = (
                ident_ending_at(bytes, rewind_ws(bytes, index)),
                read_ident(bytes, cursor),
            ) {
                // `<CodecCap as Default>` is UFCS. The trait name is not a cap.
                if bytes.get(skip_ws(bytes, cursor + name.len())) != Some(&b'>') {
                    found.push((name.to_vec(), tail.to_vec()));
                }
            }
        } else if boundary_before(bytes, index) && at_word(bytes, index, b"type") {
            let mut cursor = skip_ws(bytes, index + 4);
            if let Some(name) = read_ident(bytes, cursor) {
                cursor = skip_ws(bytes, cursor + name.len());
                if bytes.get(cursor) == Some(&b'=')
                    && let Some(tail) = path_tail(bytes, skip_ws(bytes, cursor + 1))
                {
                    found.push((name.to_vec(), tail.to_vec()));
                }
            }
        }
        index += 1;
    }
    found
}

fn cap_names(defs: &[(Vec<u8>, Vec<u8>)]) -> Vec<Vec<u8>> {
    let mut known = vec![b"CodecCap".to_vec()];
    loop {
        let start = known.len();
        for (name, tail) in defs {
            if known.iter().any(|item| item == tail) && known.iter().all(|item| item != name) {
                known.push(name.clone());
            }
        }
        if known.len() == start {
            break;
        }
    }
    known
}

fn mints_cap(bytes: &[u8]) -> bool {
    cap_names(&alias_defs(bytes))
        .iter()
        .any(|name| mints_named(bytes, name))
}

fn rust_source(path: &str) -> bool {
    path.starts_with("crates/")
        && path.rsplit_once('.').is_some_and(|(stem, ext)| {
            !stem.is_empty() && !ext.contains('/') && ext.eq_ignore_ascii_case("rs")
        })
}

fn crate_prefix(path: &str) -> Option<String> {
    let rest = path.strip_prefix("crates/")?;
    let name = rest.split('/').next()?;
    if name.is_empty() {
        None
    } else {
        Some(format!("crates/{name}/"))
    }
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

fn hits_in(files: &[(&str, &[u8])]) -> Vec<String> {
    let mut crates: BTreeMap<String, Vec<(&str, &[u8])>> = BTreeMap::new();
    let mut defs = Vec::new();
    for (rel, bytes) in files {
        if !rust_source(rel) {
            continue;
        }
        let Some(prefix) = crate_prefix(rel) else {
            continue;
        };
        defs.extend(alias_defs(bytes));
        crates.entry(prefix).or_default().push((*rel, *bytes));
    }
    let names = cap_names(&defs);
    let mut hits = Vec::new();
    for (prefix, group) in crates {
        let allow_mint = MINT_ALLOW.iter().any(|item| prefix == *item);
        for (rel, bytes) in group {
            if let Some(name) = type_hit(rel, bytes) {
                hits.push(format!("{rel}: {name}"));
            }
            if !allow_mint && names.iter().any(|name| mints_named(bytes, name)) {
                hits.push(format!("{rel}: CodecCap::new"));
            }
        }
    }
    hits.sort();
    hits.dedup();
    hits
}

fn mint_hit(path: &str, bytes: &[u8]) -> bool {
    hits_in(&[(path, bytes)])
        .iter()
        .any(|hit| hit.ends_with("CodecCap::new"))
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

#[test]
fn type_name_respects_the_identifier_boundary() {
    assert!(names_type(b"RemoteId<T>", b"RemoteId"));
    assert!(names_type(b"let cap: CodecCap", b"CodecCap"));
    assert!(!names_type(b"RemoteIdentifier", b"RemoteId"));
    assert!(!names_type(b"MyCodecCap", b"CodecCap"));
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
    assert_eq!(
        type_hit("crates/yomi-sim/src/lib.rs", b"fn f(id: RemoteId<()>) {}"),
        Some("RemoteId")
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
    let sim = b"let _ = yomi_net::Cap2::new();\nlet _ = yomi_net::Cap3::default();\nlet _ = <yomi_net::Cap4 as Default>::default();\n";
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
