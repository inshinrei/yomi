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

#[allow(dead_code)]
pub(crate) mod layout {
    use core::marker::PhantomData;
    use core::mem::{align_of, size_of};

    #[repr(C, align(8))]
    pub(crate) struct BudgetLocalId {
        raw: u64,
        _marker: PhantomData<fn() -> ()>,
    }

    #[repr(C, align(8))]
    pub(crate) struct BudgetEntityKey {
        kind: u16,
        flags: u16,
        id: u64,
    }

    #[repr(C, align(8))]
    pub(crate) struct BudgetRemoteId {
        lo: u64,
        hi: u64,
        len: usize,
        cap: usize,
    }

    #[repr(C, align(8))]
    pub(crate) struct BudgetBlobId(u64, u64);

    pub(crate) struct BudgetCancelGen(u32);

    #[repr(C, align(8))]
    pub(crate) struct BudgetDirtyBitset4([u64; 4]);

    #[repr(C)]
    pub(crate) struct BudgetFrameHeader {
        magic: u16,
        version: u8,
        kind: u8,
        seq: u32,
        payload_len: u32,
        crc32: u32,
    }

    #[repr(C, align(8))]
    pub(crate) struct BudgetOutboxEntryMeta {
        seq_id: u64,
        target: BudgetEntityKey,
        lease_until_ms: u64,
        next_retry_at_ms: u64,
        attempts: u8,
        status: u8,
        waiting_kind: u16,
        created_at_ms: u32,
        waiting_hi: usize,
        waiting_lo: usize,
    }

    #[repr(C, align(8))]
    pub(crate) struct BudgetDeltaHeader {
        query_id: u32,
        cancel_gen: u32,
        version: u64,
        upserted_len: u32,
        removed_len: u32,
    }

    #[repr(C, align(8))]
    pub(crate) struct BudgetAuthState {
        account_hi: u64,
        account_lo: u64,
        scopes: u64,
        expires_at_ms: u64,
    }

    #[derive(Clone, Copy)]
    struct Spec {
        native_size: usize,
        native_align: usize,
        wasm_size: usize,
        wasm_align: usize,
    }

    const ROWS: usize = 10;

    const BUDGETS: [Spec; ROWS] = [
        Spec {
            native_size: 8,
            native_align: 8,
            wasm_size: 8,
            wasm_align: 8,
        },
        Spec {
            native_size: 16,
            native_align: 8,
            wasm_size: 16,
            wasm_align: 8,
        },
        Spec {
            native_size: 32,
            native_align: 8,
            wasm_size: 24,
            wasm_align: 8,
        },
        Spec {
            native_size: 16,
            native_align: 8,
            wasm_size: 16,
            wasm_align: 8,
        },
        Spec {
            native_size: 4,
            native_align: 4,
            wasm_size: 4,
            wasm_align: 4,
        },
        Spec {
            native_size: 32,
            native_align: 8,
            wasm_size: 32,
            wasm_align: 8,
        },
        Spec {
            native_size: 16,
            native_align: 4,
            wasm_size: 16,
            wasm_align: 4,
        },
        Spec {
            native_size: 64,
            native_align: 8,
            wasm_size: 56,
            wasm_align: 8,
        },
        Spec {
            native_size: 24,
            native_align: 8,
            wasm_size: 24,
            wasm_align: 8,
        },
        Spec {
            native_size: 32,
            native_align: 8,
            wasm_size: 32,
            wasm_align: 8,
        },
    ];

    const fn measured() -> [(usize, usize); ROWS] {
        [
            (size_of::<BudgetLocalId>(), align_of::<BudgetLocalId>()),
            (size_of::<BudgetEntityKey>(), align_of::<BudgetEntityKey>()),
            (size_of::<BudgetRemoteId>(), align_of::<BudgetRemoteId>()),
            (size_of::<BudgetBlobId>(), align_of::<BudgetBlobId>()),
            (size_of::<BudgetCancelGen>(), align_of::<BudgetCancelGen>()),
            (
                size_of::<BudgetDirtyBitset4>(),
                align_of::<BudgetDirtyBitset4>(),
            ),
            (
                size_of::<BudgetFrameHeader>(),
                align_of::<BudgetFrameHeader>(),
            ),
            (
                size_of::<BudgetOutboxEntryMeta>(),
                align_of::<BudgetOutboxEntryMeta>(),
            ),
            (
                size_of::<BudgetDeltaHeader>(),
                align_of::<BudgetDeltaHeader>(),
            ),
            (size_of::<BudgetAuthState>(), align_of::<BudgetAuthState>()),
        ]
    }

    const fn budgets_hold() {
        let got = measured();
        let mut i = 0;
        while i < ROWS {
            let row = BUDGETS[i];
            let (size, align) = got[i];
            assert!(usize::is_power_of_two(row.native_align));
            assert!(usize::is_power_of_two(row.wasm_align));
            assert!(row.native_size.is_multiple_of(row.native_align));
            assert!(row.wasm_size.is_multiple_of(row.wasm_align));
            assert!(row.wasm_size <= row.native_size);
            let (expect_size, expect_align) = if cfg!(target_arch = "wasm32") {
                (row.wasm_size, row.wasm_align)
            } else {
                (row.native_size, row.native_align)
            };
            exact(size, expect_size);
            exact(align, expect_align);
            i += 1;
        }
        lock::<BudgetLocalId>(0);
        lock::<BudgetEntityKey>(1);
        lock::<BudgetRemoteId>(2);
        lock::<BudgetBlobId>(3);
        lock::<BudgetCancelGen>(4);
        lock::<BudgetDirtyBitset4>(5);
        lock::<BudgetFrameHeader>(6);
        lock::<BudgetOutboxEntryMeta>(7);
        lock::<BudgetDeltaHeader>(8);
        lock::<BudgetAuthState>(9);
    }

    const fn lock<T>(index: usize) {
        exact(size_of::<T>(), spec(index).0);
        exact(align_of::<T>(), spec(index).1);
    }
    const fn spec(index: usize) -> (usize, usize) {
        let row = BUDGETS[index];
        if cfg!(target_arch = "wasm32") {
            (row.wasm_size, row.wasm_align)
        } else {
            (row.native_size, row.native_align)
        }
    }
    pub(crate) const fn exact(got: usize, expect: usize) {
        assert!(got == expect);
    }
    const _: () = budgets_hold();
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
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
}
