use std::collections::{BTreeMap, BTreeSet};

mod parse;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn denies_multiple_versions(text: &str) -> bool {
    text.lines()
        .any(|line| line.trim() == "multiple-versions = \"deny\"")
}

fn policy_hits(text: &str) -> Vec<String> {
    let required = [
        "multiple-versions = \"deny\"",
        "yanked = \"deny\"",
        "\"MIT\"",
        "\"Apache-2.0\"",
        "\"BSD-2-Clause\"",
        "\"BSD-3-Clause\"",
        "\"ISC\"",
        "\"Unicode-3.0\"",
        "\"Zlib\"",
        "https://github.com/rust-lang/crates.io-index",
        "unknown-git = \"deny\"",
        "unknown-registry = \"deny\"",
    ];
    let mut hits = Vec::new();
    for needle in required {
        if !text.contains(needle) {
            hits.push(format!("deny.toml: missing {needle}"));
        }
    }
    if text.contains("vulnerability") {
        hits.push("deny.toml: vulnerability key is rejected by cargo-deny".to_string());
    }
    hits.sort();
    hits
}

fn duplicate_hits(lock: &str) -> Vec<String> {
    let mut versions: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (name, version) in parse::packages(lock) {
        versions.entry(name).or_default().insert(version);
    }
    let mut hits = Vec::new();
    for (name, set) in versions {
        if set.len() > 1 {
            let list = set.into_iter().collect::<Vec<_>>().join(", ");
            hits.push(format!("{name}: {list}"));
        }
    }
    hits
}

fn wasm_versions(lock: &str) -> Vec<String> {
    parse::packages(lock)
        .into_iter()
        .filter(|(name, _)| name == "wasm-bindgen")
        .map(|(_, version)| version)
        .collect()
}

fn cli_version(text: &str) -> Option<&str> {
    text.split_whitespace()
        .find(|token| token.starts_with(|ch: char| ch.is_ascii_digit()))
}

fn bindgen_mismatch(lock_version: &str, cli_text: &str) -> Vec<String> {
    let reported = cli_version(cli_text).unwrap_or("");
    if reported == lock_version {
        Vec::new()
    } else {
        vec![format!("wasm-bindgen: lock {lock_version} cli {reported}")]
    }
}

fn live_bindgen(lock: &str) -> Vec<String> {
    let versions = wasm_versions(lock);
    if versions.is_empty() {
        return Vec::new();
    }
    let output = Command::new("wasm-bindgen").arg("--version").output();
    let Ok(output) = output else {
        return versions
            .iter()
            .map(|version| format!("wasm-bindgen: lock {version} cli missing"))
            .collect();
    };
    if !output.status.success() {
        return versions
            .iter()
            .map(|version| format!("wasm-bindgen: lock {version} cli missing"))
            .collect();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut hits = Vec::new();
    for version in &versions {
        hits.extend(bindgen_mismatch(version, &text));
    }
    hits.sort();
    hits
}

fn norm_crate(name: &str) -> String {
    name.replace('_', "-")
}

fn package_name(text: &str) -> Option<String> {
    let mut in_package = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
            continue;
        }
        if !in_package {
            continue;
        }
        let Some(rest) = line.strip_prefix("name") else {
            continue;
        };
        let Some(rest) = rest.trim().strip_prefix('=') else {
            continue;
        };
        let name = rest.trim().trim_matches('"');
        if !name.is_empty() {
            return Some(norm_crate(name));
        }
    }
    None
}

fn workspace_names(root: &Path) -> Result<BTreeSet<String>, String> {
    let mut names = BTreeSet::new();
    for path in manifest_paths(root)? {
        if let Some(name) = package_name(&read_text(&path)?) {
            names.insert(name);
        }
    }
    Ok(names)
}

fn allow_hits(agents: &str, manifest: &str, workspace: &BTreeSet<String>) -> Vec<String> {
    let table = parse::allowlist(agents);
    let mut hits = Vec::new();
    for dep in parse::direct_deps(manifest) {
        let name = norm_crate(&dep.name);
        if workspace.contains(&name) {
            continue;
        }
        let Some(allowed) = table.get(&name) else {
            hits.push(format!("allowlist: {name}"));
            continue;
        };
        for token in &dep.features {
            if !allowed.iter().any(|item| item == token) {
                hits.push(format!("allowlist: {name} feature {token}"));
            }
        }
        if allowed.iter().any(|item| item == "no_std") && dep.defaults != Some(false) {
            hits.push(format!("allowlist: {name} default-features = false"));
        }
    }
    hits.sort();
    hits
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read_text(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))
}

fn manifest_paths(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = vec![root.join("Cargo.toml")];
    let entries = fs::read_dir(root.join("crates")).map_err(|err| err.to_string())?;
    for entry in entries {
        let manifest = entry
            .map_err(|err| err.to_string())?
            .path()
            .join("Cargo.toml");
        if manifest.is_file() {
            paths.push(manifest);
        }
    }
    paths.sort();
    Ok(paths)
}

fn live(root: &Path) -> Result<Vec<String>, String> {
    let deny = read_text(&root.join("deny.toml"))?;
    let mut hits = policy_hits(&deny);
    let lock = read_text(&root.join("Cargo.lock"))?;
    hits.extend(duplicate_hits(&lock));
    hits.extend(live_bindgen(&lock));
    let agents = read_text(&root.join("AGENTS.md"))?;
    let workspace = workspace_names(root)?;
    for path in manifest_paths(root)? {
        let text = read_text(&path)?;
        let rel = path
            .strip_prefix(root)
            .map_err(|err| err.to_string())?
            .display()
            .to_string();
        for hit in allow_hits(&agents, &text, &workspace) {
            hits.push(format!("{rel}: {hit}"));
        }
    }
    hits.sort();
    Ok(hits)
}

#[test]
fn deny_toml_rejects_duplicate_versions() {
    let text = include_str!("../../deny.toml");
    assert!(denies_multiple_versions(text));
    assert!(policy_hits(text).is_empty());
}

#[test]
fn duplicate_major_fails() {
    let lock = "[[package]]\nname = \"demo\"\nversion = \"1.0.0\"\n\n[[package]]\nname = \"demo\"\nversion = \"2.0.0\"\n";
    assert_eq!(duplicate_hits(lock), vec!["demo: 1.0.0, 2.0.0".to_string()]);
}

#[test]
fn duplicate_minor_fails() {
    let lock = "[[package]]\nname = \"demo\"\nversion = \"1.0.0\"\n\n[[package]]\nname = \"demo\"\nversion = \"1.1.0\"\n";
    assert_eq!(duplicate_hits(lock), vec!["demo: 1.0.0, 1.1.0".to_string()]);
}

#[test]
fn wasm_bindgen_cli_mismatch_fails() {
    let hits = bindgen_mismatch("0.2.100", "wasm-bindgen 0.2.99");
    assert_eq!(
        hits,
        vec!["wasm-bindgen: lock 0.2.100 cli 0.2.99".to_string()]
    );
}

#[test]
fn absent_wasm_bindgen_skips_the_cli() {
    let lock = "[[package]]\nname = \"yomi-prim\"\nversion = \"0.0.0\"\n";
    assert!(wasm_versions(lock).is_empty());
    assert!(live_bindgen(lock).is_empty());
}

#[test]
fn unknown_direct_dep_fails() {
    let agents = "| slotmap | L0+ | no_std | D8 |\n";
    let manifest = "[dependencies]\nnot-a-crate = \"1\"\n";
    assert_eq!(
        allow_hits(agents, manifest, &BTreeSet::new()),
        vec!["allowlist: not-a-crate".to_string()]
    );
}

#[test]
fn widened_feature_fails() {
    let agents = "| serde | L0+ | no_std, alloc | D13 |\n";
    let manifest = "[dependencies]\nserde = { version = \"1\", features = [\"derive\"], default-features = false }\n";
    assert_eq!(
        allow_hits(agents, manifest, &BTreeSet::new()),
        vec!["allowlist: serde feature derive".to_string()]
    );
}

#[test]
fn no_std_row_requires_default_features_off() {
    let agents = "| serde | L0+ | no_std, alloc | D13 |\n";
    let manifest = "[dependencies]\nserde = { version = \"1\", features = [\"alloc\"] }\n";
    assert_eq!(
        allow_hits(agents, manifest, &BTreeSet::new()),
        vec!["allowlist: serde default-features = false".to_string()]
    );
}

#[test]
fn slash_separated_cell_lists_each_crate() {
    let agents = "| `left` / `right` | L1 | no_std | D1 |\n";
    let manifest = "[dependencies]\nright = { version = \"1\", default-features = false }\n";
    assert!(allow_hits(agents, manifest, &BTreeSet::new()).is_empty());
}

#[test]
fn workspace_member_is_not_an_allowlist_miss() {
    let agents = "| serde | L0+ | no_std, alloc | D13 |\n";
    let manifest = "[dependencies]\nyomi_prim = { path = \"../yomi-prim\" }\n";
    let members = BTreeSet::from(["yomi-prim".to_string()]);
    assert!(allow_hits(agents, manifest, &members).is_empty());
    assert_eq!(
        allow_hits(agents, manifest, &BTreeSet::new()),
        vec!["allowlist: yomi-prim".to_string()]
    );
}

#[test]
fn this_repo_supply_matches() -> Result<(), String> {
    let hits = live(&repo_root())?;
    if hits.is_empty() {
        Ok(())
    } else {
        Err(hits.join("\n"))
    }
}
