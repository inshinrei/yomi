# yomi

Offline-first Rust framework for application logic and local data. Web is the primary target. Apple is the other target.

`AGENTS.md` holds the crate map, the dependency allowlist, and the commands.

Decisions D0 to D21 stay proposed. This repo uses the recommended options. The Rust core comes first. Crates live under `crates/*`. The toolchain is Rust 1.101.0. Release builds set `lto = "fat"`.

JavaScript packages and the Swift package are later tasks.
