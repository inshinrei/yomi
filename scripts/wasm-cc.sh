#!/usr/bin/env bash
set -euo pipefail

# GitHub's macOS image ships an Apple clang with no wasm32 backend. sqlite-wasm-rs
# compiles C with --target=wasm32-unknown-unknown. Apple ar then drops those objects.
# The fallback formula is llvm@21, and the installed clang must be 21.1.8.
# A later 21.x bottle fails this step instead of moving the wasm32 toolchain.

if [[ "$(uname -s)" != Darwin ]]; then
  exit 0
fi

formula=llvm@21
obj=$(mktemp)
trap 'rm -f "$obj"' EXIT

record() {
  echo "wasm cc $1"
  "$1" --version
}

if echo 'int yomi_wasm_cc_probe(void) { return 0; }' | clang --target=wasm32-unknown-unknown -c -x c -o "$obj" -; then
  record "$(command -v clang)"
  exit 0
fi

if ! command -v brew >/dev/null 2>&1; then
  echo "clang cannot target wasm32-unknown-unknown and brew is missing" >&2
  exit 1
fi

echo "wasm llvm $formula"
HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK=1 brew install "$formula"
prefix=$(brew --prefix "$formula")
clang=$prefix/bin/clang
ar=$prefix/bin/llvm-ar
ranlib=$prefix/bin/llvm-ranlib
echo 'int yomi_wasm_cc_probe(void) { return 0; }' | "$clang" --target=wasm32-unknown-unknown -c -x c -o "$obj" -
version=$("$clang" --version 2>&1)
case $version in
  *"clang version 21.1.8"*) ;;
  *)
    echo "llvm clang 21.1.8 required, got:" >&2
    printf '%s\n' "$version" >&2
    exit 1
    ;;
esac
record "$clang"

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
