#!/usr/bin/env bash
set -euo pipefail

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

for tool in wasm-opt twiggy gzip cargo rustc; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "missing $tool" >&2
    exit 2
  fi
done

# Apple ar runs ranlib, and ranlib drops wasm objects that are not Mach-O.
# The sqlite staticlib then has an empty index and rust-lld misses sqlite3_*.
sysroot=$(rustc --print sysroot)
host_triple=$(rustc -vV | awk '/^host: / { print $2 }')
llvm_bin=$sysroot/lib/rustlib/$host_triple/bin
if [[ ! -x $llvm_bin/llvm-ar ]]; then
  echo "missing llvm-ar (rustup component add llvm-tools)" >&2
  exit 2
fi
export AR=$llvm_bin/llvm-ar
if [[ -x $llvm_bin/llvm-ranlib ]]; then
  export RANLIB=$llvm_bin/llvm-ranlib
fi

opt_version=$(wasm-opt --version 2>&1)
opt_line=${opt_version%%$'\n'*}
case $opt_line in
  "wasm-opt version 134" | "wasm-opt version 134 "*) ;;
  *)
    echo "wasm-opt 134 required, got: $opt_line" >&2
    exit 2
    ;;
esac

if [[ -x $HOME/.local/bin/wasm-bindgen ]]; then
  bindgen=$HOME/.local/bin/wasm-bindgen
elif command -v wasm-bindgen >/dev/null 2>&1; then
  bindgen=$(command -v wasm-bindgen)
else
  echo "missing wasm-bindgen" >&2
  exit 2
fi
bindgen_version=$("$bindgen" --version 2>&1)
bindgen_line=${bindgen_version%%$'\n'*}
case $bindgen_line in
  "wasm-bindgen 0.2.131" | "wasm-bindgen 0.2.131 "*) ;;
  *)
    echo "wasm-bindgen 0.2.131 required, got: $bindgen_line" >&2
    exit 2
    ;;
esac

host=target/debug/yomi-bench-wasm
build=target/wasm-gate/sqlite
src=$build/wasm32-unknown-unknown/wasm-release/wasm_sqlite.wasm
bg=target/wasm-gate/sqlite-bindgen
bg_wasm=$bg/sqlite_bg.wasm
dst=target/wasm-gate/sqlite-opt.wasm
floor=$((140 * 1024))

cargo build --locked -p yomi-bench --bin yomi-bench-wasm
cargo build --locked -p wasm-sqlite --profile wasm-release --target wasm32-unknown-unknown --target-dir "$build"

if [[ ! -f $src ]]; then
  echo "missing $src" >&2
  exit 1
fi
rm -rf "$bg"
"$bindgen" --target web --out-dir "$bg" --out-name sqlite "$src"
if [[ ! -f $bg_wasm ]]; then
  echo "missing $bg_wasm" >&2
  exit 1
fi
wasm-opt -Oz --enable-bulk-memory --enable-wide-arithmetic --enable-nontrapping-float-to-int -o "$dst" "$bg_wasm"

bytes=$(gzip -cn "$dst" | wc -c | tr -d '[:space:]')
if [[ "$bytes" -le "$floor" ]]; then
  echo "gzip $bytes is not above $floor" >&2
  exit 1
fi

set +e
gate_out=$("$host" size total "$bytes")
gate_code=$?
set -e
echo "size total $gate_out $bytes"
if [[ "$gate_out" != hold || "$gate_code" -ne 0 ]]; then
  exit 1
fi

twiggy top -n 20 "$dst"
