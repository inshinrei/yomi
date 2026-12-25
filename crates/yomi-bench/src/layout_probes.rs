use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

const OVER_NATIVE: &str = "#[repr(C, align(8))]
struct OverNative([u8; 16]);
assert_max_layout!(OverNative, native: 8, align 8, wasm: 8, align 8);
";

const HIGH_ALIGN: &str = "#[repr(C, align(16))]
struct HighAlign([u8; 16]);
assert_max_layout!(HighAlign, native: 16, align 8, wasm: 16, align 8);
";

const LOW_ALIGN: &str = "#[repr(C, align(1))]
struct LowAlign([u8; 8]);
assert_max_layout!(LowAlign, native: 8, align 8, wasm: 8, align 8);
";

const WASM_ABOVE_NATIVE: &str = "#[repr(C, align(4))]
struct SmallFit([u8; 4]);
assert_max_layout!(SmallFit, native: 8, align 4, wasm: 16, align 4);
";

const FITS: &str = "#[repr(C, align(8))]
struct Fits([u8; 8]);
assert_max_layout!(Fits, native: 16, align 8, wasm: 8, align 8);
";

const OVER_WASM: &str = "#[repr(C, align(8))]
struct OverWasm([u8; 16]);
assert_max_layout!(OverWasm, native: 32, align 8, wasm: 8, align 8);
";

const WASM_ALIGN: &str = "#[repr(C, align(4))]
struct WasmAlign([u8; 8]);
assert_max_layout!(WasmAlign, native: 8, align 4, wasm: 8, align 8);
";

const ALIGN_NOT_POW2: &str = "#[repr(C, align(1))]
struct AlignPow([u8; 3]);
assert_max_layout!(AlignPow, native: 3, align 1, wasm: 3, align 3);
";

const NATIVE_NOT_MULTIPLE: &str = "#[repr(C, align(8))]
struct NativeMultiple([u8; 8]);
assert_max_layout!(NativeMultiple, native: 10, align 8, wasm: 8, align 8);
";

const WASM_NOT_MULTIPLE: &str = "#[repr(C, align(8))]
struct WasmMultiple([u8; 8]);
assert_max_layout!(WasmMultiple, native: 16, align 8, wasm: 10, align 8);
";

struct Case {
    stem: &'static str,
    wasm: bool,
    pass: bool,
    body: &'static str,
}

static SCRATCH_SEQ: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let n = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("yomi-layout-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rustc_bin() -> String {
    let text = fs::read_to_string(Path::new(env!("OUT_DIR")).join("rustc-bin")).unwrap();
    text.trim().to_string()
}

fn include_line(source: &Path) -> String {
    let mut line = String::new();
    line.push_str("include");
    line.push('!');
    line.push('(');
    line.push('"');
    line.push_str(source.to_str().unwrap());
    line.push_str("\");\n");
    line
}

fn write_probe(dir: &Path, stem: &str, source: &Path, body: &str) -> PathBuf {
    let mut text = include_line(source);
    text.push_str(body);
    let path = dir.join(format!("{stem}.rs"));
    fs::write(&path, text).unwrap();
    path
}

fn compile(rustc: &str, input: &Path, out_dir: &Path, wasm: bool) -> Output {
    let mut cmd = Command::new(rustc);
    cmd.current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg(input)
        .arg("--edition")
        .arg("2024")
        .arg("--crate-type")
        .arg("lib")
        .arg("--emit")
        .arg("metadata")
        .arg("--out-dir")
        .arg(out_dir);
    if wasm {
        cmd.arg("--target").arg("wasm32-unknown-unknown");
    }
    cmd.output().unwrap()
}

fn require_wasm_std(rustc: &str) {
    let output = Command::new(rustc)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "--print",
            "target-libdir",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .output()
        .unwrap();
    let dir = String::from_utf8_lossy(&output.stdout);
    let dir = dir.trim();
    let present = output.status.success()
        && fs::read_dir(dir)
            .ok()
            .is_some_and(|mut entries| entries.next().is_some());
    assert!(
        present,
        "wasm32-unknown-unknown std is absent for {rustc}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn fit_layout_compiles_and_broken_budget_does_not() {
    let rustc = rustc_bin();
    require_wasm_std(&rustc);
    let scratch = Scratch::new();
    let out_dir = scratch.0.join("out");
    fs::create_dir_all(&out_dir).unwrap();
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/size_asserts.rs");
    let cases = [
        Case {
            stem: "over_native",
            wasm: false,
            pass: false,
            body: OVER_NATIVE,
        },
        Case {
            stem: "high_align",
            wasm: false,
            pass: false,
            body: HIGH_ALIGN,
        },
        Case {
            stem: "low_align",
            wasm: false,
            pass: false,
            body: LOW_ALIGN,
        },
        Case {
            stem: "low_align_wasm",
            wasm: true,
            pass: false,
            body: LOW_ALIGN,
        },
        Case {
            stem: "wasm_above_native",
            wasm: false,
            pass: false,
            body: WASM_ABOVE_NATIVE,
        },
        Case {
            stem: "fits",
            wasm: false,
            pass: true,
            body: FITS,
        },
        Case {
            stem: "over_wasm",
            wasm: true,
            pass: false,
            body: OVER_WASM,
        },
        Case {
            stem: "fits_wasm",
            wasm: true,
            pass: true,
            body: FITS,
        },
        Case {
            stem: "wasm_align",
            wasm: true,
            pass: false,
            body: WASM_ALIGN,
        },
        Case {
            stem: "wasm_align_native",
            wasm: false,
            pass: true,
            body: WASM_ALIGN,
        },
        Case {
            stem: "align_not_pow2",
            wasm: false,
            pass: false,
            body: ALIGN_NOT_POW2,
        },
        Case {
            stem: "native_not_multiple",
            wasm: false,
            pass: false,
            body: NATIVE_NOT_MULTIPLE,
        },
        Case {
            stem: "wasm_not_multiple",
            wasm: false,
            pass: false,
            body: WASM_NOT_MULTIPLE,
        },
    ];
    for case in cases {
        let input = write_probe(&scratch.0, case.stem, &source, case.body);
        let output = compile(&rustc, &input, &out_dir, case.wasm);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let ok = output.status.success();
        if case.pass {
            assert!(ok, "{}\n{stderr}", case.stem);
        } else {
            assert!(
                !ok && stderr.contains("evaluation panicked"),
                "{}\n{stderr}",
                case.stem
            );
        }
    }
}
