#[macro_export]
macro_rules! assert_max_layout {
    ($ty:ty, native: $ns:expr, align $na:expr, wasm: $ws:expr, align $wa:expr) => {
        const _: () = assert!(usize::is_power_of_two($na));
        const _: () = assert!(usize::is_power_of_two($wa));
        const _: () = assert!(($ns) % ($na) == 0);
        const _: () = assert!(($ws) % ($wa) == 0);
        const _: () = assert!(($ws) <= ($ns));
        #[cfg(not(target_arch = "wasm32"))]
        const _: () = assert!(core::mem::size_of::<$ty>() <= $ns);
        #[cfg(not(target_arch = "wasm32"))]
        const _: () = assert!(core::mem::align_of::<$ty>() == $na);
        #[cfg(target_arch = "wasm32")]
        const _: () = assert!(core::mem::size_of::<$ty>() <= $ws);
        #[cfg(target_arch = "wasm32")]
        const _: () = assert!(core::mem::align_of::<$ty>() == $wa);
    };
}

macro_rules! layout_budget {
    ($name:ident, native: $ns:expr, align $na:expr, wasm: $ws:expr, align $wa:expr) => {
        #[cfg(not(target_arch = "wasm32"))]
        #[repr(C, align($na))]
        struct $name([u8; $ns]);
        #[cfg(target_arch = "wasm32")]
        #[repr(C, align($wa))]
        struct $name([u8; $ws]);
        assert_max_layout!($name, native: $ns, align $na, wasm: $ws, align $wa);
    };
}

layout_budget!(BudgetLocalId, native: 8, align 8, wasm: 8, align 8);
layout_budget!(BudgetEntityKey, native: 16, align 8, wasm: 16, align 8);
layout_budget!(BudgetRemoteId, native: 32, align 8, wasm: 24, align 8);
layout_budget!(BudgetBlobId, native: 16, align 8, wasm: 16, align 8);
layout_budget!(BudgetCancelGen, native: 4, align 4, wasm: 4, align 4);
layout_budget!(BudgetDirtyBitset4, native: 32, align 8, wasm: 32, align 8);
layout_budget!(BudgetFrameHeader, native: 16, align 4, wasm: 16, align 4);
layout_budget!(BudgetOutboxEntryMeta, native: 64, align 8, wasm: 56, align 8);
layout_budget!(BudgetDeltaHeader, native: 24, align 8, wasm: 24, align 8);

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    const OVER_NATIVE: &str = "#[repr(C, align(8))]
struct OverNative([u8; 16]);
assert_max_layout!(OverNative, native: 8, align 8, wasm: 8, align 8);
";

    const HIGH_ALIGN: &str = "#[repr(C, align(16))]
struct HighAlign([u8; 16]);
assert_max_layout!(HighAlign, native: 16, align 8, wasm: 16, align 8);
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

    struct Case {
        stem: &'static str,
        wasm: bool,
        pass: bool,
        body: &'static str,
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("yomi-layout-{}", std::process::id()));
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

    fn compile(input: &Path, out_dir: &Path, wasm: bool) -> Output {
        let mut cmd = Command::new("rustc");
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

    #[test]
    fn fit_layout_compiles_and_broken_budget_does_not() {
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
        ];
        for case in cases {
            let input = write_probe(&scratch.0, case.stem, &source, case.body);
            let output = compile(&input, &out_dir, case.wasm);
            let ok = output.status.success();
            if case.pass {
                assert!(
                    ok,
                    "{}\n{}",
                    case.stem,
                    String::from_utf8_lossy(&output.stderr)
                );
            } else {
                assert!(!ok, "{}", case.stem);
            }
        }
    }
}
