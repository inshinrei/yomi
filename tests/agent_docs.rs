use std::fs;
use std::path::{Path, PathBuf};

const MAX_BYTES: usize = 2048;

fn check(
    agents: &str,
    claude: &str,
    rule: Option<&str>,
    members: &[&str],
    crates: &[&str],
) -> Vec<String> {
    let mut hits = Vec::new();
    if agents.len() > MAX_BYTES {
        hits.push(format!("AGENTS.md: {} bytes", agents.len()));
    }
    if !claude.contains("AGENTS.md") {
        hits.push("CLAUDE.md: missing AGENTS.md".to_string());
    }
    match rule {
        None => hits.push(".cursor/rules/yomi.mdc: missing".to_string()),
        Some(text) if !text.contains("AGENTS.md") => {
            hits.push(".cursor/rules/yomi.mdc: missing AGENTS.md".to_string());
        }
        Some(_) => {}
    }
    for name in members {
        if !has_token(agents, name) {
            hits.push(format!("AGENTS.md: missing member {name}"));
        }
    }
    for name in backtick_yomi(agents) {
        if !crates.contains(&name.as_str()) {
            hits.push(format!("AGENTS.md: unknown crate {name}"));
        }
    }
    hits.sort();
    hits
}

fn has_token(text: &str, name: &str) -> bool {
    let bytes = text.as_bytes();
    let needle = name.as_bytes();
    if needle.is_empty() || bytes.len() < needle.len() {
        return false;
    }
    let mut index = 0;
    while index + needle.len() <= bytes.len() {
        if bytes[index..].starts_with(needle) {
            let before = index == 0 || !name_byte(bytes[index - 1]);
            let after = index + needle.len();
            let after_ok = after == bytes.len() || !name_byte(bytes[after]);
            if before && after_ok {
                return true;
            }
        }
        index += 1;
    }
    false
}

fn name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

fn backtick_yomi(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut names = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'`' {
            index += 1;
            continue;
        }
        let start = index + 1;
        let Some(end) = text[start..].find('`') else {
            break;
        };
        let token = &text[start..start + end];
        if yomi_name(token) {
            names.push(token.to_string());
        }
        index = start + end + 1;
    }
    names.sort();
    names.dedup();
    names
}

fn yomi_name(token: &str) -> bool {
    let Some(rest) = token.strip_prefix("yomi-") else {
        return false;
    };
    !rest.is_empty()
        && rest
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[allow(clippy::disallowed_methods)]
fn read_text(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))
}

fn package_name(text: &str) -> Result<String, String> {
    let mut in_package = false;
    for line in text.lines() {
        let line = strip_comment(line).trim().to_string();
        if line.starts_with('[') {
            in_package = line == "[package]";
            continue;
        }
        if !in_package {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() == "name" {
            return scalar(value).ok_or_else(|| "package name missing".to_string());
        }
    }
    Err("package name missing".to_string())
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

fn scalar(value: &str) -> Option<String> {
    let value = value.trim().trim_end_matches(',').trim();
    let bytes = value.as_bytes();
    if bytes.len() >= 2
        && (bytes[0] == b'"' || bytes[0] == b'\'')
        && bytes[0] == bytes[bytes.len() - 1]
    {
        return Some(value[1..value.len() - 1].to_string());
    }
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

#[allow(clippy::disallowed_methods)]
fn workspace_members(root: &Path) -> Result<Vec<String>, String> {
    let mut names = vec![package_name(&read_text(&root.join("Cargo.toml"))?)?];
    let crates = root.join("crates");
    let entries = fs::read_dir(&crates).map_err(|err| err.to_string())?;
    for entry in entries {
        let path = entry.map_err(|err| err.to_string())?.path();
        let manifest = path.join("Cargo.toml");
        if manifest.is_file() {
            names.push(package_name(&read_text(&manifest)?)?);
        }
    }
    names.sort();
    names.dedup();
    Ok(names)
}

#[allow(clippy::disallowed_methods)]
fn present_crates(root: &Path, root_package: &str) -> Result<Vec<String>, String> {
    let mut names = vec![root_package.to_string()];
    let crates = root.join("crates");
    let entries = fs::read_dir(&crates).map_err(|err| err.to_string())?;
    for entry in entries {
        let path = entry.map_err(|err| err.to_string())?.path();
        if !path.join("Cargo.toml").is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        names.push(name.to_string());
    }
    names.sort();
    names.dedup();
    Ok(names)
}

fn live(root: &Path) -> Result<Vec<String>, String> {
    let agents = read_text(&root.join("AGENTS.md"))?;
    let claude = read_text(&root.join("CLAUDE.md"))?;
    let rule_path = root.join(".cursor/rules/yomi.mdc");
    let rule = if rule_path.is_file() {
        Some(read_text(&rule_path)?)
    } else {
        None
    };
    let members = workspace_members(root)?;
    let root_package = package_name(&read_text(&root.join("Cargo.toml"))?)?;
    let crates = present_crates(root, &root_package)?;
    let member_refs: Vec<&str> = members.iter().map(String::as_str).collect();
    let crate_refs: Vec<&str> = crates.iter().map(String::as_str).collect();
    Ok(check(
        &agents,
        &claude,
        rule.as_deref(),
        &member_refs,
        &crate_refs,
    ))
}

#[test]
fn oversized_agents_fails() {
    let agents = "x".repeat(2049);
    let hits = check(&agents, "AGENTS.md", Some("AGENTS.md"), &[], &[]);
    assert_eq!(hits, vec!["AGENTS.md: 2049 bytes".to_string()]);
}

#[test]
fn cap_allows_2048_bytes() {
    let agents = "x".repeat(2048);
    let hits = check(&agents, "AGENTS.md", Some("AGENTS.md"), &[], &[]);
    assert!(hits.is_empty());
}

#[test]
fn missing_crate_fails() {
    let agents = "See `yomi-missing` in the map.\n";
    let hits = check(agents, "AGENTS.md", Some("AGENTS.md"), &[], &["yomi-gates"]);
    assert_eq!(
        hits,
        vec!["AGENTS.md: unknown crate yomi-missing".to_string()]
    );
}

#[test]
fn missing_member_fails() {
    let agents = "`yomi-prim` stays.\n";
    let hits = check(
        agents,
        "AGENTS.md",
        Some("AGENTS.md"),
        &["yomi-gone", "yomi-prim"],
        &["yomi-prim"],
    );
    assert_eq!(
        hits,
        vec!["AGENTS.md: missing member yomi-gone".to_string()]
    );
}

#[test]
fn this_repo_agent_docs_match() -> Result<(), String> {
    let hits = live(&repo_root())?;
    if hits.is_empty() {
        Ok(())
    } else {
        Err(hits.join("\n"))
    }
}
