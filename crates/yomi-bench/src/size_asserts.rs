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
