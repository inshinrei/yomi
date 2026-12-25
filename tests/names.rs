use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn needles() -> Vec<String> {
    let parts: &[&[&str]] = &[
        &["/", "work", "space"],
        &["/", "home", "/", "box"],
        &["/", "Users", "/"],
        &["l", "f", "core"],
    ];
    parts.iter().map(|part| part.concat()).collect()
}

fn contains_ci(haystack: &[u8], needle: &str) -> bool {
    let needle = needle.as_bytes();
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|window| {
        window
            .iter()
            .zip(needle)
            .all(|(left, right)| left.eq_ignore_ascii_case(right))
    })
}

fn hits_in(path: &str, contents: &[u8]) -> Vec<String> {
    let mut hits = Vec::new();
    for needle in needles() {
        if contains_ci(path.as_bytes(), &needle) || contains_ci(contents, &needle) {
            hits.push(format!("{path}: {needle}"));
        }
    }
    hits.sort();
    hits
}

fn space_mid(text: &str) -> String {
    let mid = text.len() / 2;
    let mut spaced = String::new();
    spaced.push_str(&text[..mid]);
    spaced.push(' ');
    spaced.push_str(&text[mid..]);
    spaced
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

fn repo_hits(root: &Path) -> Result<Vec<String>, String> {
    let mut hits = Vec::new();
    for rel in git_paths(root)? {
        let bytes = fs::read(root.join(&rel)).map_err(|err| format!("{rel}: {err}"))?;
        hits.extend(hits_in(&rel, &bytes));
    }
    hits.sort();
    Ok(hits)
}

#[test]
fn needle_matches_itself_not_a_spaced_midpoint() {
    for needle in needles() {
        assert!(contains_ci(needle.as_bytes(), &needle), "{needle}");
        let spaced = space_mid(&needle);
        assert!(!contains_ci(spaced.as_bytes(), &needle), "{spaced}");
    }
}

#[test]
fn fixture_text_reports_the_needle() {
    for needle in needles() {
        let mut haystack = String::from("pre ");
        haystack.push_str(&needle);
        haystack.push_str(" post");
        let hits = hits_in("fixture", haystack.as_bytes());
        assert_eq!(hits, vec![format!("fixture: {needle}")]);
        let path = format!("dir{needle}file");
        let path_hits = hits_in(&path, b"");
        assert_eq!(path_hits, vec![format!("{path}: {needle}")]);
    }
}

#[test]
fn this_repo_has_no_banned_names() -> Result<(), String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let hits = repo_hits(&root)?;
    if hits.is_empty() {
        Ok(())
    } else {
        Err(hits.join("\n"))
    }
}
