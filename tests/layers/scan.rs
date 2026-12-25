mod manifest;
mod source;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

type StdNames = Vec<Vec<u8>>;
type StdPaths = Vec<Vec<Vec<u8>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rank {
    L0a,
    L0b,
    L1,
    L2,
    L3,
    L4,
    Harness,
}

fn rank_of(name: &str) -> Option<Rank> {
    use Rank::*;
    Some(match name.trim().replace('_', "-").as_str() {
        "yomi-prim" => L0a,
        "yomi-id" => L0b,
        "yomi-storage" | "yomi-core" | "yomi-config" => L1,
        "yomi-outbox" | "yomi-net" | "yomi-auth" => L2,
        "yomi-query" => L3,
        "yomi-web" | "yomi-apple" => L4,
        "yomi-bench" | "yomi-sim" | "yomi-gates" => Harness,
        _ => return None,
    })
}

fn norm(name: &str) -> String {
    name.trim().replace('_', "-")
}

fn ord(rank: Rank) -> u8 {
    match rank {
        Rank::L0a => 0,
        Rank::L0b => 1,
        Rank::L1 => 2,
        Rank::L2 => 3,
        Rank::L3 => 4,
        Rank::L4 => 5,
        Rank::Harness => 6,
    }
}

fn forbidden(name: &str) -> bool {
    matches!(
        name,
        "tokio"
            | "wasm-bindgen"
            | "js-sys"
            | "web-sys"
            | "reqwest"
            | "rusqlite"
            | "sqlite-wasm-rs"
            | "uniffi"
            | "rtrb"
            | "crossfire"
            | "rayon"
            | "talc"
    )
}

fn dep_hit(source: &str, dep: &str) -> Option<String> {
    let dep_name = norm(dep);
    let source_name = norm(source);
    let Some(source_rank) = rank_of(&source_name) else {
        if source_name.starts_with("yomi-") && dep_name.starts_with("yomi-") {
            return Some(format!("unknown crate {source_name}"));
        }
        return None;
    };
    if dep_name.starts_with("yomi-") {
        let Some(dep_rank) = rank_of(&dep_name) else {
            return Some(format!("unknown crate {dep_name}"));
        };
        let legal = if source_rank == Rank::Harness {
            true
        } else {
            dep_rank != Rank::Harness && ord(source_rank) > ord(dep_rank)
        };
        if !legal {
            return Some(format!("{source_name} -> {dep_name}"));
        }
    } else if ord(source_rank) <= ord(Rank::L3) && forbidden(&dep_name) {
        return Some(format!("{source_name} -> {dep_name}"));
    }
    None
}

fn sorted(mut hits: Vec<String>) -> Vec<String> {
    hits.sort();
    hits.dedup();
    hits
}

fn note_unknown(crate_name: &str, place: &str, hits: &mut Vec<String>) {
    let name = norm(crate_name);
    if name.starts_with("yomi-") && rank_of(&name).is_none() {
        hits.push(format!("{place}: unknown crate {name}"));
    }
}

pub(crate) fn manifest_hits(crate_name: &str, place: &str, manifest: &str) -> Vec<String> {
    manifest_hits_with(crate_name, place, manifest, &BTreeMap::new())
}

pub(crate) fn manifest_hits_with(
    crate_name: &str,
    place: &str,
    manifest: &str,
    workspace: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut hits = Vec::new();
    note_unknown(crate_name, place, &mut hits);
    for dep in manifest::dependency_names_with(manifest, workspace) {
        if let Some(hit) = dep_hit(crate_name, &dep) {
            hits.push(format!("{place}: {hit}"));
        }
    }
    sorted(hits)
}

pub(crate) fn workspace_packages(manifest: &str) -> BTreeMap<String, String> {
    manifest::workspace_packages(manifest)
}

pub(crate) fn source_hits(crate_name: &str, place: &str, source: &str) -> Vec<String> {
    source_hits_rooted(crate_name, place, source, None)
}

pub(crate) fn source_hits_rooted(
    crate_name: &str,
    place: &str,
    source: &str,
    root: Option<&Path>,
) -> Vec<String> {
    sorted(source_hits_std(crate_name, place, source, root, None))
}

pub(crate) fn crate_source_hits(crate_name: &str, files: &[(&str, &str)]) -> Vec<String> {
    let blanked: Vec<String> = files
        .iter()
        .map(|(_, src)| source::blank_non_code(src))
        .collect();
    let places: Vec<&str> = files.iter().map(|(place, _)| *place).collect();
    let (locals, exports, invoked) = shared_std(&blanked, &places);
    let mut hits = Vec::new();
    for (index, (place, src)) in files.iter().enumerate() {
        hits.extend(source_hits_std(
            crate_name,
            place,
            src,
            None,
            Some((&locals[index], &exports, invoked)),
        ));
    }
    sorted(hits)
}

fn source_hits_std(
    crate_name: &str,
    place: &str,
    source: &str,
    root: Option<&Path>,
    shared: Option<(&StdNames, &StdPaths, bool)>,
) -> Vec<String> {
    let mut hits = Vec::new();
    note_unknown(crate_name, place, &mut hits);
    let blanked = source::blank_non_code(source);
    for (line, dep) in source::yomi_paths(&blanked) {
        if let Some(hit) = dep_hit(crate_name, &dep) {
            hits.push(format!("{place}:{line}: {hit}"));
        }
    }
    if rank_of(&norm(crate_name)).is_some_and(|rank| ord(rank) <= ord(Rank::L3)) {
        let name = norm(crate_name);
        let paths = match shared {
            Some((aliases, exports, invoked)) => source::std_paths_using(
                &blanked,
                aliases,
                exports,
                invoked,
                &source::module_prefix(place),
            ),
            None => source::std_paths(&blanked, place),
        };
        for (line, path) in paths {
            hits.push(format!("{place}:{line}: {name} -> {path}"));
        }
    }
    let crate_dir = crate_dir_of(crate_name, place);
    for (line, msg) in source::escape_hits(source, place, &crate_dir, root) {
        hits.push(format!("{place}:{line}: {msg}"));
    }
    hits
}

fn shared_std(blanked: &[String], places: &[&str]) -> (Vec<StdNames>, StdPaths, bool) {
    let mut known = Vec::new();
    loop {
        let before = known.len();
        for text in blanked {
            let (found, _) = source::std_state(text, &known);
            for name in found {
                if !known.iter().any(|have| have == &name) {
                    known.push(name);
                }
            }
        }
        if known.len() == before {
            break;
        }
    }
    let mut pastes = Vec::new();
    for text in blanked {
        for name in source::paste_macros(text) {
            if !pastes.iter().any(|have| have == &name) {
                pastes.push(name);
            }
        }
    }
    let invoked = blanked
        .iter()
        .any(|text| source::std_invoked(text, &pastes));
    let locals = blanked
        .iter()
        .map(|text| source::local_aliases(text, &known))
        .collect();
    let mut exports = Vec::new();
    for (text, place) in blanked.iter().zip(places) {
        for path in source::export_paths(text, &source::module_prefix(place)) {
            if !exports.contains(&path) {
                exports.push(path);
            }
        }
    }
    (locals, exports, invoked)
}

pub(crate) fn tree_hits(crate_name: &str, place: &str, tree: &str) -> Vec<String> {
    let mut names = package_names(tree);
    if let Some(index) = names.iter().position(|name| norm(name) == norm(crate_name)) {
        names.remove(index);
    }
    let mut hits = Vec::new();
    for dep in names {
        if let Some(hit) = dep_hit(crate_name, &dep) {
            hits.push(format!("{place}: {hit}"));
        }
    }
    sorted(hits)
}

#[allow(clippy::disallowed_methods)]
pub(crate) fn live_hits(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    walk(root, &mut files);
    let mut hits = Vec::new();
    let workspace = match fs::read_to_string(root.join("Cargo.toml")) {
        Ok(text) => manifest::workspace_packages(&text),
        Err(err) => {
            hits.push(format!("Cargo.toml: {err}"));
            BTreeMap::new()
        }
    };
    let mut rust_files = Vec::new();
    for path in files {
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let Some(crate_name) = owner_of(&rel) else {
            continue;
        };
        let Ok(bytes) = fs::read(&path) else {
            hits.push(format!("{rel}: unreadable"));
            continue;
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if rust_file(&rel) {
            rust_files.push((crate_name, rel, text));
        } else if rel == "Cargo.toml" || rel.ends_with("/Cargo.toml") {
            hits.extend(manifest_hits_with(&crate_name, &rel, &text, &workspace));
        }
    }
    let mut by_crate: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, (crate_name, _, _)) in rust_files.iter().enumerate() {
        by_crate.entry(crate_name.clone()).or_default().push(index);
    }
    for indexes in by_crate.values() {
        let blanked: Vec<String> = indexes
            .iter()
            .map(|index| source::blank_non_code(&rust_files[*index].2))
            .collect();
        let places: Vec<&str> = indexes
            .iter()
            .map(|index| rust_files[*index].1.as_str())
            .collect();
        let (locals, exports, invoked) = shared_std(&blanked, &places);
        for (slot, index) in indexes.iter().enumerate() {
            let (crate_name, rel, text) = &rust_files[*index];
            hits.extend(source_hits_std(
                crate_name,
                rel,
                text,
                Some(root),
                Some((&locals[slot], &exports, invoked)),
            ));
        }
    }
    for name in [
        "yomi-prim",
        "yomi-id",
        "yomi-storage",
        "yomi-core",
        "yomi-config",
        "yomi-outbox",
        "yomi-net",
        "yomi-auth",
        "yomi-query",
    ] {
        match cargo_tree(root, name) {
            Ok(tree) => hits.extend(tree_hits(name, &format!("cargo-tree {name}"), &tree)),
            Err(err) => hits.push(format!("cargo-tree {name}: {err}")),
        }
    }
    sorted(hits)
}

fn owner_of(rel: &str) -> Option<String> {
    if rel == "Cargo.toml" || rel.starts_with("src/") || rel.starts_with("tests/") {
        return Some("yomi-gates".to_string());
    }
    let rest = rel.strip_prefix("crates/")?;
    let name = rest.split('/').next().filter(|name| !name.is_empty())?;
    (rust_file(rest) || rest == format!("{name}/Cargo.toml")).then(|| name.to_string())
}

fn rust_file(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("rs"))
}

fn crate_dir_of(crate_name: &str, rel: &str) -> String {
    if norm(crate_name) == "yomi-gates" {
        return String::new();
    }
    if let Some(rest) = rel.strip_prefix("crates/") {
        let mut parts = rest.split('/');
        if let Some(dir) = parts.next()
            && parts.next().is_some()
            && !dir.is_empty()
        {
            return format!("crates/{dir}");
        }
    }
    format!("crates/{}", norm(crate_name))
}

#[allow(clippy::disallowed_methods)]
fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if name == "target" || name == ".git" {
            continue;
        }
        if path.is_dir() {
            walk(&path, files);
        } else {
            files.push(path);
        }
    }
}

#[allow(clippy::disallowed_methods)]
fn cargo_tree(root: &Path, pkg: &str) -> Result<String, String> {
    let dir = std::env::temp_dir().join(format!("yomi-tree-{}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let output = Command::new("cargo")
        .args(["tree", "-e", "normal,dev,build", "-p", pkg, "--offline"])
        .current_dir(root)
        .env("CARGO_TARGET_DIR", &dir)
        .env("CARGO_TERM_COLOR", "never")
        .output()
        .map_err(|err| err.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn package_names(tree: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in tree.lines() {
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if !byte_name_start(bytes[i]) {
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            while i < bytes.len() && byte_name(bytes[i]) {
                i += 1;
            }
            if bytes.get(i) == Some(&b' ')
                && bytes.get(i + 1) == Some(&b'v')
                && bytes.get(i + 2).is_some_and(|byte| byte.is_ascii_digit())
            {
                names.push(line[start..i].to_string());
                break;
            }
        }
    }
    names
}

fn byte_name_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn byte_name(byte: u8) -> bool {
    byte_name_start(byte) || byte.is_ascii_digit() || byte == b'-'
}
