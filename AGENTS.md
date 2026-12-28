# yomi

Production depends only on a lower rank.

L0a `yomi-prim` and L0b `yomi-id` are `no_std`. `yomi-id` may depend on `yomi-prim`. L1 is `yomi-storage`, `yomi-core`, and `yomi-config`. L2 is `yomi-outbox`, `yomi-net`, and `yomi-auth`. L3 is `yomi-query`. L4 is `yomi-web` and `yomi-apple`. `yomi-bench`, `yomi-sim`, and `yomi-gates` are test-only. No production crate depends on them. They may depend on each other.

L0 to L3 ban `tokio`, `wasm-bindgen`, `js-sys`, `web-sys`, `reqwest`, `rusqlite`, `sqlite-wasm-rs`, `uniffi`, `rtrb`, `crossfire`, `rayon`, `talc`, clocks, ambient RNG, `std::thread::spawn`, `std::env::var`, and `std::fs`.

| Crate | Gate | Features | Decision |
| --- | --- | --- | --- |
| slotmap | L0+ | no_std | D8 |
| smallvec | L0+ | no_std | D8 |
| compact_str | L0+ | no_std | D8 |
| hashbrown | L0+ | no_std | D8 |
| lasso | L1 | no_std | D8 |
| quick_cache | L1 | default | D9 |
| bumpalo | L1 | default | D8 |
| postcard | L0/L4 | no_std | D13 |
| zerocopy | L0/L4 | no_std | D13 |
| serde | L0+ | no_std, alloc | D13 |
| roaring | L0/L3 | optional | D9 |
| uniflight | L4 | optional | D15 |
| rusqlite | native | bundled, cache, ffi-sqlite-wasm-rs, wasm-bindgen | D3 |
| sqlite-wasm-rs | web | wasm-bindgen, sqlite3mc | D3 |
| sqlite-wasm-vfs | web | sahpool | D3 |
| sqlite3mc-src | native | default | D16 |
| talc | web | 5.2.0 | D12 |
| wasm-bindgen | web | pin at F-034 | D4 |
| js-sys | web | pin at F-034 | D4 |
| web-sys | web | pin at F-034 | D4 |
| rtrb | native | bench B3 | D6 |
| yring | native | bench B3 | D6 |
| crossfire | native | default | D6 |
| rayon | native | default | D6 |
| uniffi | apple | default | D14 |

Third-party allowlist only. No extra crates.

Commands. `cargo fmt --check`. `cargo clippy --all-targets -- -D warnings`. `cargo test --workspace`. `cargo check -p yomi-prim --no-default-features`.

Toolchain pin. Rust 1.101.0, edition 2024, `rust-toolchain.toml`. Owner approval required.

PR checklist. performance.md section 8.

No license file unless the repo owner asks.
