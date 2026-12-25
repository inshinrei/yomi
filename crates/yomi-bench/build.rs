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
        let struct_name = format!("struct {name}");
        let sized = format!("size_of::<{name}>");
        if !code_has(&size, &struct_name) || !code_has(&lib, &sized) {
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

fn code_has(src: &str, needle: &str) -> bool {
    src.lines().any(|line| {
        let code = match line.split_once("//") {
            Some((code, _)) => code,
            None => line,
        };
        code.contains(needle)
    })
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
    let body = format!("include!(\"{shown}\");\nconst _: () = layout::exact(4, 8);\n");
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
    true
}

// Cargo sets RUSTC and OUT_DIR for this build script. The test calls that rustc.
#[allow(clippy::disallowed_methods)]
fn env_var(key: &str) -> Option<String> {
    env::var(key).ok()
}
