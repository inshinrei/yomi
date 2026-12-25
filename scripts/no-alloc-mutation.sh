#!/usr/bin/env bash
set -euo pipefail

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

file="crates/yomi-bench/src/alloc/mod.rs"
tests="crates/yomi-bench/src/alloc/tests.rs"
marker="mutation_site();"
backup=$(mktemp)
tests_backup=$(mktemp)
mutated=$(mktemp)
log=$(mktemp)
cp "$file" "$backup"
cp "$tests" "$tests_backup"

restore() {
  cp "$backup" "$file"
  cp "$tests_backup" "$tests"
  rm -f "$backup" "$tests_backup" "$mutated" "$log"
}
trap restore EXIT

matches=$(grep -c -F "$marker" "$tests" || true)
if [[ "$matches" -ne 1 ]]; then
  echo "expected 1 mutation_site() call, found $matches" >&2
  exit 1
fi

fail_log() {
  echo "$1" >&2
  cat "$log" >&2
  exit 1
}

require_mutated() {
  if cmp -s "$file" "$backup"; then
    echo "$1: source pattern did not match" >&2
    exit 1
  fi
}

expect_running_failure() {
  local test="$1"
  local label="$2"
  set +e
  cargo test --locked -p yomi-bench --lib -- "$test" --exact >"$log" 2>&1
  local status=$?
  set -e
  if [[ "$status" -eq 0 ]]; then
    fail_log "$label: $test passed"
  fi
  if grep -F "could not compile" "$log" >/dev/null; then
    fail_log "$label: mutated crate did not compile"
  fi
  if ! grep -F "$test" "$log" >/dev/null; then
    fail_log "$label: $test did not run"
  fi
}

reset() {
  cp "$backup" "$file"
  cp "$tests_backup" "$tests"
}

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
' "$tests" > "$mutated"
mv "$mutated" "$tests"
mutated=$(mktemp)

set +e
cargo test --locked -p yomi-bench --lib -- alloc::tests::guarded_path_stays_quiet --exact >"$log" 2>&1
status=$?
set -e
if [[ "$status" -eq 0 ]]; then
  fail_log "NoAllocGuard did not fail after inserting Box::new(1)"
fi
if grep -F "could not compile" "$log" >/dev/null; then
  fail_log "mutated guard test did not compile"
fi
if ! grep -F "alloc::tests::guarded_path_stays_quiet ... FAILED" "$log" >/dev/null; then
  fail_log "mutated guard test did not fail"
fi
if ! grep -F "NoAllocGuard saw an AllocTag::Ours allocation" "$log" >/dev/null; then
  fail_log "mutated guard test failed without the guard panic"
fi

reset
awk '{ gsub(/fetch_sub\(size as u64, Ordering::Relaxed\)/, "fetch_add(0, Ordering::Relaxed)"); print }' "$file" > "$mutated"
mv "$mutated" "$file"
mutated=$(mktemp)
require_mutated "live bytes"
expect_running_failure "alloc::tests::grown_vec_returns_its_live_bytes" "live bytes"

reset
awk '
  $0 == "fn prefix_tag(tag: u8) -> u8 {" {
    print
    print "    AllocTag::Host as u8"
    skip = 1
    next
  }
  skip && $0 == "}" { skip = 0; print; next }
  skip { next }
  { print }
' "$file" > "$mutated"
mv "$mutated" "$file"
mutated=$(mktemp)
require_mutated "host prefix"
expect_running_failure "alloc::tests::other_tags_do_not_trip_guard" "host prefix"

reset
awk '{ gsub(/counting_grow\(self, ptr, layout, new_size\)/, "System.realloc(ptr, layout, new_size)"); print }' "$file" > "$mutated"
mv "$mutated" "$file"
mutated=$(mktemp)
require_mutated "realloc"
expect_running_failure "alloc::tests::grown_vec_returns_its_live_bytes" "realloc"

echo "no-alloc mutation: guard failed as expected"
echo "no-alloc mutation: live bytes, host prefix, and realloc failed as expected"
