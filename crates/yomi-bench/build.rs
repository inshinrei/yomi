use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, exit};

#[allow(clippy::disallowed_methods)]
fn main() {
    let rustc = match env_var("RUSTC") {
        Some(value) => value,
        None => {
            eprintln!("RUSTC is unset");
            exit(1);
        }
    };
    let out = match env_var("OUT_DIR") {
        Some(value) => PathBuf::from(value),
        None => {
            eprintln!("OUT_DIR is unset");
            exit(1);
        }
    };
    if fs::write(out.join("rustc-bin"), &rustc).is_err() {
        eprintln!("failed to record the rustc path");
        exit(1);
    }
    println!("cargo::rerun-if-env-changed=RUSTC");
    println!("cargo::rerun-if-changed=src/size_asserts.rs");
    println!("cargo::rerun-if-changed=src/lib.rs");
    if !witnesses_present() || !under_ceiling_fails(&rustc, &out) {
        exit(1);
    }
}

const DECOY: &str = r##"
/* struct BudgetAuthState */
/* size_of::<BudgetAuthState>() */
/* const ROWS: usize = 10; */
// struct BudgetLine
"struct BudgetStr"
let _ = "http://struct BudgetCut"; struct BudgetReal
/* outer /* struct BudgetNest */ still */
b"struct BudgetByte"
br#"struct BudgetRaw"#
"##;

const WITNESSES: [&str; 10] = [
    "BudgetLocalId",
    "BudgetEntityKey",
    "BudgetRemoteId",
    "BudgetBlobId",
    "BudgetCancelGen",
    "BudgetDirtyBitset4",
    "BudgetFrameHeader",
    "BudgetOutboxEntryMeta",
    "BudgetDeltaHeader",
    "BudgetAuthState",
];

#[allow(clippy::disallowed_methods)]
fn witnesses_present() -> bool {
    if !scan_rejects_decoys() {
        return false;
    }
    let manifest = match env_var("CARGO_MANIFEST_DIR") {
        Some(value) => value,
        None => {
            eprintln!("CARGO_MANIFEST_DIR is unset");
            return false;
        }
    };
    let root = Path::new(&manifest);
    let size = match fs::read_to_string(root.join("src/size_asserts.rs")) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("failed to read size asserts: {err}");
            return false;
        }
    };
    let lib = match fs::read_to_string(root.join("src/lib.rs")) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("failed to read bench lib: {err}");
            return false;
        }
    };
    for name in WITNESSES {
        let sized = format!("size_of::<{name}>");
        let present = if *name == "BudgetDeltaHeader" {
            code_has(&size, "DeltaHeader as BudgetDeltaHeader")
        } else {
            code_has(&size, &format!("struct {name}"))
        };
        if !present || !code_has(&lib, &sized) {
            eprintln!("missing layout witness {name}");
            return false;
        }
    }
    if !code_has(&size, "const ROWS: usize = 10;") {
        eprintln!("layout row count drifted");
        return false;
    }
    true
}

fn scan_rejects_decoys() -> bool {
    let absent = [
        "struct BudgetAuthState",
        "size_of::<BudgetAuthState>",
        "const ROWS: usize = 10;",
        "struct BudgetLine",
        "struct BudgetStr",
        "struct BudgetCut",
        "struct BudgetNest",
        "struct BudgetByte",
        "struct BudgetRaw",
    ];
    for needle in absent {
        if code_has(DECOY, needle) {
            eprintln!("witness scan reads comments or strings");
            return false;
        }
    }
    if !code_has(DECOY, "struct BudgetReal") {
        eprintln!("witness scan reads comments or strings");
        return false;
    }
    true
}

fn code_has(src: &str, needle: &str) -> bool {
    blank_non_code(src).contains(needle)
}

fn blank_non_code(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = vec![b' '; bytes.len()];
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            out[i] = b'\n';
            i += 1;
            continue;
        }
        if let Some(end) = noise_end(bytes, i)
            && end > i
        {
            i = end;
            continue;
        }
        out[i] = bytes[i];
        i += 1;
    }
    String::from_utf8(out)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

#[allow(clippy::disallowed_methods)]
fn under_ceiling_fails(rustc: &str, out: &Path) -> bool {
    let manifest = match env_var("CARGO_MANIFEST_DIR") {
        Some(value) => value,
        None => {
            eprintln!("CARGO_MANIFEST_DIR is unset");
            return false;
        }
    };
    let source = PathBuf::from(&manifest).join("src/size_asserts.rs");
    let shown = source
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let probe = out.join("exact_under.rs");
    let body = format!(
        "include!(\"{shown}\");\nconst _: () = layout::exact(4, 8);\nconst _: [usize; {count}] = [{sizes}];\n",
        count = WITNESSES.len(),
        sizes = witness_sizes(),
    );
    if fs::write(&probe, body).is_err() {
        eprintln!("failed to write the equality probe");
        return false;
    }
    let output = match Command::new(rustc)
        .current_dir(&manifest)
        .arg(&probe)
        .args([
            "--edition",
            "2024",
            "--crate-type",
            "lib",
            "--emit",
            "metadata",
            "--out-dir",
        ])
        .arg(out)
        .output()
    {
        Ok(output) => output,
        Err(err) => {
            eprintln!("failed to run rustc: {err}");
            return false;
        }
    };
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.success() || !stderr.contains("evaluation panicked") {
        eprintln!("layout::exact(4, 8) must fail const eval\n{stderr}");
        return false;
    }
    if extra_compile_error(&stderr) {
        eprintln!("layout witness missing from the equality probe\n{stderr}");
        return false;
    }
    true
}

fn witness_sizes() -> String {
    let mut sizes = String::new();
    for (index, name) in WITNESSES.iter().enumerate() {
        if index > 0 {
            sizes.push_str(", ");
        }
        sizes.push_str("core::mem::size_of::<layout::");
        sizes.push_str(name);
        sizes.push_str(">()");
    }
    sizes
}

fn extra_compile_error(stderr: &str) -> bool {
    stderr.lines().any(|line| {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("error[E") {
            return !rest.starts_with("0080]");
        }
        if let Some(rest) = trimmed.strip_prefix("error:") {
            return !rest.trim_start().starts_with("aborting due to");
        }
        false
    })
}

fn noise_end(bytes: &[u8], i: usize) -> Option<usize> {
    if at_boundary(bytes, i) {
        for prefix in [b"br".as_slice(), b"cr".as_slice(), b"r".as_slice()] {
            if let Some(end) = raw_end(bytes, i, prefix) {
                return Some(end);
            }
        }
        if bytes[i..].starts_with(b"b\"") || bytes[i..].starts_with(b"c\"") {
            return cooked_end(bytes, i + 1);
        }
        if bytes[i..].starts_with(b"b'") {
            return char_end(bytes, i + 1);
        }
    }
    match bytes.get(i) {
        Some(b'"') => cooked_end(bytes, i),
        Some(b'\'') => char_end(bytes, i),
        Some(b'/') => comment_end(bytes, i),
        _ => None,
    }
}

fn raw_end(bytes: &[u8], i: usize, prefix: &[u8]) -> Option<usize> {
    if !bytes[i..].starts_with(prefix) {
        return None;
    }
    let mut j = i + prefix.len();
    let mut hashes = 0usize;
    while bytes.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    while j < bytes.len() {
        if bytes[j] == b'"' && (0..hashes).all(|n| bytes.get(j + 1 + n) == Some(&b'#')) {
            return Some(j + 1 + hashes);
        }
        j += 1;
    }
    Some(bytes.len())
}

fn cooked_end(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    let mut j = i + 1;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j += 2;
            continue;
        }
        if bytes[j] == b'"' {
            return Some(j + 1);
        }
        j += 1;
    }
    Some(bytes.len())
}

fn char_end(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes.get(i) != Some(&b'\'') {
        return None;
    }
    let mut j = i + 1;
    if bytes.get(j) == Some(&b'\\') {
        j += 1;
        if bytes.get(j) == Some(&b'x') {
            j += 3;
        } else if bytes.get(j) == Some(&b'u') && bytes.get(j + 1) == Some(&b'{') {
            j += 2;
            while j < bytes.len() && bytes[j] != b'}' {
                j += 1;
            }
            j += 1;
        } else {
            j += 1;
        }
        return (bytes.get(j) == Some(&b'\'')).then_some(j + 1);
    }
    let len = match bytes.get(j)? {
        0x00..=0x7F => 1,
        byte if byte & 0xE0 == 0xC0 => 2,
        byte if byte & 0xF0 == 0xE0 => 3,
        byte if byte & 0xF8 == 0xF0 => 4,
        _ => 1,
    };
    (bytes
        .get(j)
        .is_some_and(|byte| *byte != b'\'' && *byte != b'\n')
        && bytes.get(j + len) == Some(&b'\''))
    .then_some(j + len + 1)
}

fn comment_end(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes.get(i + 1) == Some(&b'/') {
        return Some(
            bytes
                .iter()
                .skip(i + 2)
                .position(|byte| *byte == b'\n')
                .map_or(bytes.len(), |n| i + 2 + n),
        );
    }
    if bytes.get(i + 1) != Some(&b'*') {
        return None;
    }
    let mut j = i + 2;
    let mut depth = 1i32;
    while j + 1 < bytes.len() {
        if bytes[j] == b'/' && bytes[j + 1] == b'*' {
            depth += 1;
            j += 2;
            continue;
        }
        if bytes[j] == b'*' && bytes[j + 1] == b'/' {
            depth -= 1;
            j += 2;
            if depth == 0 {
                return Some(j);
            }
            continue;
        }
        j += 1;
    }
    Some(bytes.len())
}

fn at_boundary(bytes: &[u8], i: usize) -> bool {
    i == 0 || !ident(bytes[i - 1])
}

fn ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

// Cargo sets RUSTC and OUT_DIR for this build script. The test calls that rustc.
#[allow(clippy::disallowed_methods)]
fn env_var(key: &str) -> Option<String> {
    env::var(key).ok()
}
