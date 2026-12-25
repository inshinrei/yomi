#!/usr/bin/env bash
set -euo pipefail

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

file="crates/yomi-bench/src/alloc.rs"
marker="mutation_site();"
backup=$(mktemp)
mutated=$(mktemp)
log=$(mktemp)
cp "$file" "$backup"

restore() {
  cp "$backup" "$file"
  rm -f "$backup" "$mutated" "$log"
}
trap restore EXIT

matches=$(grep -c -F "$marker" "$file" || true)
if [[ "$matches" -ne 1 ]]; then
  echo "expected 1 mutation_site() call in $file, found $matches" >&2
  exit 1
fi

awk -v marker="$marker" '
  index($0, marker) {
    found = 1
    print
    match($0, /^[[:space:]]*/)
    print substr($0, 1, RLENGTH) "let _injected = Box::new(1u32);"
    next
  }
  { print }
  END { if (!found) exit 2 }
' "$file" > "$mutated"
mv "$mutated" "$file"

set +e
cargo test --locked -p yomi-bench --lib -- alloc::tests::guarded_path_stays_quiet --exact >"$log" 2>&1
status=$?
set -e

if [[ "$status" -eq 0 ]]; then
  echo "NoAllocGuard did not fail after inserting Box::new(1)" >&2
  cat "$log" >&2
  exit 1
fi
if grep -F "could not compile" "$log" >/dev/null; then
  echo "mutated guard test did not compile" >&2
  cat "$log" >&2
  exit 1
fi
if ! grep -F "alloc::tests::guarded_path_stays_quiet ... FAILED" "$log" >/dev/null; then
  echo "mutated guard test did not fail" >&2
  cat "$log" >&2
  exit 1
fi
if ! grep -F "NoAllocGuard saw an AllocTag::Ours allocation" "$log" >/dev/null; then
  echo "mutated guard test failed without the guard panic" >&2
  cat "$log" >&2
  exit 1
fi
echo "no-alloc mutation: guard failed as expected"
