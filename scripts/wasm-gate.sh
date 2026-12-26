#!/usr/bin/env bash
set -euo pipefail

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

for tool in wasm-opt twiggy node gzip cargo; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "missing $tool" >&2
    exit 2
  fi
done
opt_version=$(wasm-opt --version 2>&1)
opt_line=${opt_version%%$'\n'*}
case $opt_line in
  "wasm-opt version 134" | "wasm-opt version 134 "*) ;;
  *)
    echo "wasm-opt 134 required, got: $opt_line" >&2
    exit 2
    ;;
esac

host=target/debug/yomi-bench-wasm
plateau_dir=target/wasm-gate/plateau
leak_dir=target/wasm-gate/leak
events=10000
scrolls=50000

cargo build --locked -p yomi-bench --bin yomi-bench-wasm
cargo build --locked -p wasm-stub --profile wasm-release --target wasm32-unknown-unknown --target-dir "$plateau_dir"
cargo build --locked -p wasm-stub --profile wasm-release --target wasm32-unknown-unknown --features leak --target-dir "$leak_dir"

opt() {
  local src=$1
  local dst=$2
  wasm-opt -Oz --enable-bulk-memory --enable-wide-arithmetic -o "$dst" "$src"
}

plateau_wasm=$plateau_dir/wasm32-unknown-unknown/wasm-release/wasm_stub.wasm
leak_wasm=$leak_dir/wasm32-unknown-unknown/wasm-release/wasm_stub.wasm
plateau_opt=target/wasm-gate/plateau-opt.wasm
leak_opt=target/wasm-gate/leak-opt.wasm
opt "$plateau_wasm" "$plateau_opt"
opt "$leak_wasm" "$leak_opt"

gate_out=
gate_code=0
gate() {
  set +e
  gate_out=$("$host" "$@")
  gate_code=$?
  set -e
}

bytes=$(gzip -cn "$plateau_opt" | wc -c | tr -d '[:space:]')
for budget in core total; do
  gate size "$budget" "$bytes"
  echo "size $budget $gate_out $bytes"
  if [[ "$gate_out" != hold || "$gate_code" -ne 0 ]]; then
    exit 1
  fi
done

top=target/wasm-gate/twiggy-top.txt
twiggy top -n 20 "$plateau_opt" >"$top"
base=crates/yomi-bench/wasm-gate/twiggy-top.txt
if [[ ! -f $base ]]; then
  cp "$top" "$base"
  echo "wrote $base" >&2
  exit 1
fi
gate twiggy "$base" "$top"
echo "twiggy $gate_out"
if [[ "$gate_out" != hold || "$gate_code" -ne 0 ]]; then
  exit 1
fi

soak() {
  local label=$1
  local wasm=$2
  local expect=$3
  local expect_code=$4
  local line
  line=$(node "$root/scripts/wasm-soak.mjs" "$wasm" "$events" "$scrolls")
  local watermark after
  read -r watermark after <<<"$line"
  gate soak "$events" "$scrolls" "$watermark" "$after"
  echo "$label $gate_out watermark=$watermark after=$after"
  if [[ "$gate_out" != "$expect" || "$gate_code" -ne "$expect_code" ]]; then
    exit 1
  fi
}

soak plateau "$plateau_opt" hold 0
soak leak "$leak_opt" memory 1

list=crates/yomi-bench/wasm-gate/bindings.list
if [[ -f $list ]]; then
  diff_file=target/wasm-gate/bindings.diff
  : >"$diff_file"
  saw=0
  while IFS= read -r line || [[ -n $line ]]; do
    if [[ -z $line || $line == \#* ]]; then
      continue
    fi
    saw=1
    if [[ ! -e $line ]]; then
      printf 'missing %s\n' "$line" >>"$diff_file"
      continue
    fi
    set +e
    git ls-files --error-unmatch -- "$line" >/dev/null 2>&1
    listed=$?
    set -e
    if [[ "$listed" -gt 1 ]]; then
      exit "$listed"
    fi
    if [[ "$listed" -ne 0 ]]; then
      printf 'untracked %s\n' "$line" >>"$diff_file"
      continue
    fi
    set +e
    git diff --exit-code HEAD -- "$line" >>"$diff_file"
    diff_code=$?
    set -e
    if [[ "$diff_code" -gt 1 ]]; then
      exit "$diff_code"
    fi
  done <"$list"
  if [[ "$saw" -eq 0 ]]; then
    printf 'empty bindings.list\n' >>"$diff_file"
  fi
  gate drift "$diff_file"
  echo "drift $gate_out"
  if [[ "$gate_out" != hold || "$gate_code" -ne 0 ]]; then
    exit 1
  fi
fi
