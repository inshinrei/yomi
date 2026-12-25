use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_LINES: usize = 500;

struct Exclude {
    prefix: &'static str,
    reason: &'static str,
}

const EXCLUDES: &[Exclude] = &[Exclude {
    prefix: "target/",
    reason: "build output",
}];

fn line_count(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    let newlines = bytes.iter().filter(|byte| **byte == b'\n').count();
    if bytes.last() == Some(&b'\n') {
        newlines
    } else {
        newlines + 1
    }
}

fn excluded(path: &str) -> bool {
    EXCLUDES.iter().any(|item| path.starts_with(item.prefix))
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

fn rust_source(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && !ext.contains('/') && ext.eq_ignore_ascii_case("rs")
    })
}

#[allow(clippy::disallowed_methods)]
fn offenders(root: &Path) -> Result<Vec<String>, String> {
    let mut paths = git_paths(root, &["ls-files", "-z"])?;
    paths.extend(git_paths(
        root,
        &["ls-files", "-z", "-o", "--exclude-standard"],
    )?);
    paths.retain(|path| rust_source(path));
    paths.sort();
    paths.dedup();
    let mut hits = Vec::new();
    for rel in paths {
        if excluded(&rel) {
            continue;
        }
        let bytes = fs::read(root.join(&rel)).map_err(|err| format!("{rel}: {err}"))?;
        let count = line_count(&bytes);
        if count > MAX_LINES {
            hits.push(format!("{rel}: {count}"));
        }
    }
    hits.sort();
    Ok(hits)
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[allow(clippy::disallowed_methods)]
fn write_lines(path: &Path, count: usize) -> Result<(), String> {
    let mut text = String::new();
    for index in 0..count {
        text.push_str(&format!("let _line_{index} = {index};\n"));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    fs::write(path, text).map_err(|err| err.to_string())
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

#[test]
fn exclude_prefixes_carry_a_reason() {
    for item in EXCLUDES {
        assert!(!item.reason.is_empty(), "{}", item.prefix);
    }
}

#[test]
fn line_count_cases() {
    assert_eq!(line_count(b""), 0);
    assert_eq!(line_count(b"a\n"), 1);
    assert_eq!(line_count(b"a\nb\n"), 2);
    assert_eq!(line_count(b"a\nb"), 2);
    assert_eq!(line_count(b"a"), 1);
}

#[test]
fn this_repo_has_no_long_rust_files() -> Result<(), String> {
    let hits = offenders(&repo_root())?;
    if hits.is_empty() {
        Ok(())
    } else {
        Err(hits.join("\n"))
    }
}

#[test]
#[allow(clippy::disallowed_methods)]
fn planted_files_follow_the_cap() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!("yomi-lines-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).map_err(|err| err.to_string())?;
    git(&root, &["init"])?;

    write_lines(&root.join("ok.rs"), 500)?;
    git(&root, &["add", "ok.rs"])?;
    let hits = offenders(&root)?;
    if !hits.is_empty() {
        return Err(format!("500 lines should pass: {hits:?}"));
    }

    write_lines(&root.join("tracked.rs"), 501)?;
    git(&root, &["add", "tracked.rs"])?;
    write_lines(&root.join("upper.RS"), 501)?;
    git(&root, &["add", "upper.RS"])?;
    let hits = offenders(&root)?;
    if !hits.iter().any(|hit| hit == "tracked.rs: 501") {
        return Err(format!("tracked 501 should fail: {hits:?}"));
    }
    if !hits.iter().any(|hit| hit == "upper.RS: 501") {
        return Err(format!("uppercase 501 should fail: {hits:?}"));
    }

    fs::remove_file(root.join("tracked.rs")).map_err(|err| err.to_string())?;
    fs::remove_file(root.join("upper.RS")).map_err(|err| err.to_string())?;
    git(&root, &["add", "-u"])?;
    write_lines(&root.join("loose.rs"), 501)?;
    let hits = offenders(&root)?;
    if !hits.iter().any(|hit| hit == "loose.rs: 501") {
        return Err(format!("untracked 501 should fail: {hits:?}"));
    }

    let _ = fs::remove_dir_all(root.join("target"));
    write_lines(&root.join("target/generated.rs"), 501)?;
    git(&root, &["add", "-f", "target/generated.rs"])?;
    fs::remove_file(root.join("loose.rs")).map_err(|err| err.to_string())?;
    let hits = offenders(&root)?;
    if hits.iter().any(|hit| hit.contains("target/")) {
        return Err(format!("target output should be excluded: {hits:?}"));
    }
    if !hits.is_empty() {
        return Err(format!(
            "excluded target file should leave no hits: {hits:?}"
        ));
    }

    let _ = fs::remove_dir_all(&root);
    Ok(())
}
