#!/usr/bin/env bash
set -euo pipefail

# GitHub's macOS image ships an Apple clang with no wasm32 backend. sqlite-wasm-rs
# compiles C with --target=wasm32-unknown-unknown. Apple ar then drops those objects.
# Homebrew llvm is keg-only, so the paths are written for the wasm target only.

if [[ "$(uname -s)" != Darwin ]]; then
  exit 0
fi

obj=$(mktemp)
trap 'rm -f "$obj"' EXIT

if echo 'int yomi_wasm_cc_probe(void) { return 0; }' | clang --target=wasm32-unknown-unknown -c -x c -o "$obj" -; then
  exit 0
fi

if ! command -v brew >/dev/null 2>&1; then
  echo "clang cannot target wasm32-unknown-unknown and brew is missing" >&2
  exit 1
fi

HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK=1 brew install llvm
prefix=$(brew --prefix llvm)
clang=$prefix/bin/clang
ar=$prefix/bin/llvm-ar
ranlib=$prefix/bin/llvm-ranlib
echo 'int yomi_wasm_cc_probe(void) { return 0; }' | "$clang" --target=wasm32-unknown-unknown -c -x c -o "$obj" -
echo "wasm cc $clang"

if [[ -z ${GITHUB_ENV:-} ]]; then
  printf 'CC_wasm32_unknown_unknown=%s\n' "$clang"
  printf 'AR_wasm32_unknown_unknown=%s\n' "$ar"
  printf 'RANLIB_wasm32_unknown_unknown=%s\n' "$ranlib"
  exit 0
fi

{
  printf 'CC_wasm32-unknown-unknown=%s\n' "$clang"
  printf 'CC_wasm32_unknown_unknown=%s\n' "$clang"
  printf 'AR_wasm32-unknown-unknown=%s\n' "$ar"
  printf 'AR_wasm32_unknown_unknown=%s\n' "$ar"
  printf 'RANLIB_wasm32-unknown-unknown=%s\n' "$ranlib"
  printf 'RANLIB_wasm32_unknown_unknown=%s\n' "$ranlib"
} >> "$GITHUB_ENV"
