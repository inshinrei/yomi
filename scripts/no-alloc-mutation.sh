#!/usr/bin/env bash
set -euo pipefail

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

file="crates/yomi-bench/src/alloc/mod.rs"
tests="crates/yomi-bench/src/alloc/tests.rs"
etag_tests="crates/yomi-bench/src/etag_tests.rs"
flight_tests="crates/yomi-bench/src/flight_tests.rs"
query_tests="crates/yomi-bench/src/query_tests.rs"
marker="mutation_site();"
etag_marker="etag_304_mutation_site();"
flight_marker="flight_join_mutation_site();"
query_marker="query_mark_dirty_mutation_site();"
backup=$(mktemp)
tests_backup=$(mktemp)
etag_backup=$(mktemp)
flight_backup=$(mktemp)
query_backup=$(mktemp)
mutated=$(mktemp)
log=$(mktemp)
cp "$file" "$backup"
cp "$tests" "$tests_backup"
cp "$etag_tests" "$etag_backup"
cp "$flight_tests" "$flight_backup"
cp "$query_tests" "$query_backup"

restore() {
  cp "$backup" "$file"
  cp "$tests_backup" "$tests"
  cp "$etag_backup" "$etag_tests"
  cp "$flight_backup" "$flight_tests"
  cp "$query_backup" "$query_tests"
  rm -f "$backup" "$tests_backup" "$etag_backup" "$flight_backup" "$query_backup" "$mutated" "$log"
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
  cp "$etag_backup" "$etag_tests"
  cp "$flight_backup" "$flight_tests"
  cp "$query_backup" "$query_tests"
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
etag_matches=$(grep -c -F "$etag_marker" "$etag_tests" || true)
if [[ "$etag_matches" -ne 1 ]]; then
  echo "expected 1 etag_304_mutation_site() call, found $etag_matches" >&2
  exit 1
fi
awk -v marker="$etag_marker" '
  index($0, marker) {
    found = 1
    print
    match($0, /^[[:space:]]*/)
    print substr($0, 1, RLENGTH) "let _injected = Box::new(1u32);"
    next
  }
  { print }
  END { if (!found) exit 2 }
' "$etag_tests" > "$mutated"
mv "$mutated" "$etag_tests"
mutated=$(mktemp)

expect_running_failure "etag_tests::http_304_path_from_host_outcome_to_reschedule_allocates_nothing" "304 path"
if ! grep -F "NoAllocGuard saw an AllocTag::Ours allocation" "$log" >/dev/null; then
  fail_log "mutated 304 guard test failed without the guard panic"
fi

reset
flight_matches=$(grep -c -F "$flight_marker" "$flight_tests" || true)
if [[ "$flight_matches" -ne 1 ]]; then
  echo "expected 1 flight_join_mutation_site() call, found $flight_matches" >&2
  exit 1
fi
awk -v marker="$flight_marker" '
  index($0, marker) {
    found = 1
    print
    match($0, /^[[:space:]]*/)
    print substr($0, 1, RLENGTH) "let _injected = Box::new(1u32);"
    next
  }
  { print }
  END { if (!found) exit 2 }
' "$flight_tests" > "$mutated"
mv "$mutated" "$flight_tests"
mutated=$(mktemp)

expect_running_failure "flight_tests::follower_join_up_to_four_waiters_allocates_nothing" "flight join"
if ! grep -F "NoAllocGuard saw an AllocTag::Ours allocation" "$log" >/dev/null; then
  fail_log "mutated flight join guard test failed without the guard panic"
fi

reset
query_matches=$(grep -c -F "$query_marker" "$query_tests" || true)
if [[ "$query_matches" -ne 1 ]]; then
  echo "expected 1 query_mark_dirty_mutation_site() call, found $query_matches" >&2
  exit 1
fi
awk -v marker="$query_marker" '
  index($0, marker) {
    found = 1
    print
    match($0, /^[[:space:]]*/)
    print substr($0, 1, RLENGTH) "let _injected = Box::new(1u32);"
    next
  }
  { print }
  END { if (!found) exit 2 }
' "$query_tests" > "$mutated"
mv "$mutated" "$query_tests"
mutated=$(mktemp)

expect_running_failure "query_tests::mark_dirty_allocates_nothing" "query mark_dirty"
if ! grep -F "NoAllocGuard saw an AllocTag::Ours allocation" "$log" >/dev/null; then
  fail_log "mutated query mark_dirty guard test failed without the guard panic"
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
echo "no-alloc mutation: 304 path failed as expected"
echo "no-alloc mutation: flight join failed as expected"
echo "no-alloc mutation: query mark_dirty failed as expected"
echo "no-alloc mutation: live bytes, host prefix, and realloc failed as expected"
