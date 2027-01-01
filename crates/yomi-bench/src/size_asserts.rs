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
