#!/usr/bin/env bash
set -euo pipefail

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

cargo run --locked -p yomi-bench --bin yomi-bench-honesty --features count-alloc -- prove
