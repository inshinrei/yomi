use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn profiles(text: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut tables: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        let line = strip_comment(line);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            current = line
                .strip_prefix("[profile.")
                .and_then(|rest| rest.strip_suffix(']'))
                .map(|name| name.trim().to_string());
            if let Some(name) = &current {
                tables.entry(name.clone()).or_default();
            }
            continue;
        }
        let Some(name) = current.clone() else {
            continue;
        };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        tables
            .entry(name)
            .or_default()
            .insert(key.trim().to_string(), scalar(value));
    }
    tables
}

fn strip_comment(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut quote = 0u8;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if quote != 0 {
            if byte == quote {
                quote = 0;
            }
            index += 1;
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            quote = byte;
            index += 1;
            continue;
        }
        if byte == b'#' {
            return line[..index].to_string();
        }
        index += 1;
    }
    line.to_string()
}

fn scalar(value: &str) -> String {
    let value = value.trim().trim_end_matches(',').trim();
    let bytes = value.as_bytes();
    if bytes.len() >= 2 {
        let (open, close) = (bytes[0], bytes[bytes.len() - 1]);
        if (open == b'"' || open == b'\'') && open == close {
            return value[1..value.len() - 1].to_string();
        }
    }
    value.to_string()
}

fn check(text: &str) -> Vec<String> {
    let tables = profiles(text);
    let mut hits = Vec::new();
    let Some(dev) = tables.get("dev") else {
        hits.push("missing [profile.dev]".to_string());
        return sorted(hits);
    };
    if let Some(panic) = dev.get("panic")
        && panic != "unwind"
    {
        hits.push(format!("profile.dev panic is {panic}"));
    }
    match tables.get("dev.package.\"*\"") {
        Some(table) => {
            if table.get("opt-level").map(String::as_str) != Some("3") {
                hits.push("profile.dev.package.\"*\" opt-level is not 3".to_string());
            }
        }
        None => hits.push("missing [profile.dev.package.\"*\"]".to_string()),
    }
    require(
        &tables,
        "release",
        &[("lto", "fat"), ("codegen-units", "1"), ("panic", "abort")],
        &mut hits,
    );
    require(
        &tables,
        "wasm-release",
        &[
            ("inherits", "release"),
            ("opt-level", "z"),
            ("strip", "symbols"),
        ],
        &mut hits,
    );
    require(
        &tables,
        "bench",
        &[("inherits", "release"), ("debug", "2")],
        &mut hits,
    );
    require(
        &tables,
        "profiling",
        &[("inherits", "release"), ("debug", "2")],
        &mut hits,
    );
    sorted(hits)
}

fn require(
    tables: &BTreeMap<String, BTreeMap<String, String>>,
    name: &str,
    keys: &[(&str, &str)],
    hits: &mut Vec<String>,
) {
    let Some(table) = tables.get(name) else {
        hits.push(format!("missing [profile.{name}]"));
        return;
    };
    for (key, expected) in keys {
        match table.get(*key).map(String::as_str) {
            Some(value) if value == *expected => {}
            Some(value) => hits.push(format!("profile.{name} {key} is {value}")),
            None => hits.push(format!("profile.{name} missing {key}")),
        }
    }
}

fn sorted(mut hits: Vec<String>) -> Vec<String> {
    hits.sort();
    hits
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn thin_fixture() -> String {
    [
        "[profile.dev]",
        "panic = \"unwind\"",
        "",
        "[profile.dev.package.\"*\"]",
        "opt-level = 3",
        "",
        "[profile.release]",
        "lto = \"thin\"",
        "codegen-units = 1",
        "panic = \"abort\"",
        "",
        "[profile.wasm-release]",
        "inherits = \"release\"",
        "opt-level = \"z\"",
        "strip = \"symbols\"",
        "",
        "[profile.bench]",
        "inherits = \"release\"",
        "debug = 2",
        "",
        "[profile.profiling]",
        "inherits = \"release\"",
        "debug = 2",
        "",
    ]
    .join("\n")
}

#[test]
fn thin_lto_fixture_fails() {
    let hits = check(&thin_fixture());
    assert!(hits.iter().any(|hit| hit.contains("lto")), "{hits:?}");
}

#[test]
#[allow(clippy::disallowed_methods)]
fn workspace_profiles_match() -> Result<(), String> {
    let text = fs::read_to_string(repo_root().join("Cargo.toml")).map_err(|err| err.to_string())?;
    let hits = check(&text);
    if hits.is_empty() {
        Ok(())
    } else {
        Err(hits.join("\n"))
    }
}

fn flag_token(line: &str, flag: &str) -> bool {
    let bytes = line.as_bytes();
    let needle = flag.as_bytes();
    if needle.is_empty() || bytes.len() < needle.len() {
        return false;
    }
    bytes
        .windows(needle.len())
        .enumerate()
        .any(|(index, window)| window == needle && token_end(bytes, index + needle.len()))
}

fn token_end(bytes: &[u8], index: usize) -> bool {
    bytes
        .get(index)
        .is_none_or(|byte| !byte.is_ascii_alphanumeric())
}

fn release_flags(line: &str) -> bool {
    flag_token(line, "-C lto=fat")
        && flag_token(line, "-C codegen-units=1")
        && flag_token(line, "-C panic=abort")
}

#[test]
fn codegen_units_token_does_not_prefix_match() {
    assert!(release_flags(
        "rustc -C lto=fat -C codegen-units=1 -C panic=abort"
    ));
    assert!(!release_flags(
        "rustc -C lto=fat -C codegen-units=16 -C panic=abort"
    ));
    assert!(!release_flags(
        "rustc -C lto=fatter -C codegen-units=1 -C panic=abort"
    ));
    assert!(!release_flags(
        "rustc -C lto=fat -C codegen-units=1 -C panic=aborting"
    ));
}

#[test]
fn dev_profile_unwinds() {
    let caught = std::panic::catch_unwind(|| panic!("unwind-probe"));
    assert!(caught.is_err());
}

#[test]
#[allow(clippy::disallowed_methods)]
fn resolved_release_flags_when_asked() -> Result<(), String> {
    if option_env!("YOMI_RESOLVE_PROFILE") != Some("1") {
        return Ok(());
    }
    let dir = std::env::temp_dir().join(format!("yomi-profile-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let output = Command::new("cargo")
        .args(["build", "--locked", "--release", "-v"])
        .current_dir(repo_root())
        .env("CARGO_TARGET_DIR", &dir)
        .env("CARGO_TERM_COLOR", "never")
        .output()
        .map_err(|err| err.to_string())?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        return Err(text);
    }
    let found = text.lines().any(release_flags);
    if !found {
        return Err(
            "release rustc line missing -C lto=fat, -C codegen-units=1, or -C panic=abort; lto=fat is passed when cargo links the yomi-gates bin"
                .to_string(),
        );
    }
    eprintln!("profile-resolve: checked");
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}
