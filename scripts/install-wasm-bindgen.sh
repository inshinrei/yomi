#!/usr/bin/env bash
set -euo pipefail

version=0.2.131
dest=${1:?dest dir}

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64)
    triple=x86_64-unknown-linux-musl
    sha=98086fb6ceb07d67906c476c7d1ea86fa1a0c6b8ccf5d1023acdaf7088fec862
    ;;
  Darwin-arm64)
    triple=aarch64-apple-darwin
    sha=b3aa94863df5fda275ba85dd57b3efbe594adf3112d2c21b869d6621da964c0a
    ;;
  Darwin-x86_64)
    triple=x86_64-apple-darwin
    sha=562673e35c0bb5932bcf1ee24596156ad6a4e061f6e8661aea9ad93751626dcf
    ;;
  *)
    echo "unsupported host $(uname -s)-$(uname -m)" >&2
    exit 1
    ;;
esac

asset=wasm-bindgen-$version-$triple.tar.gz
url=https://github.com/rustwasm/wasm-bindgen/releases/download/$version/$asset
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL -o "$tmp/$asset" "$url"
if command -v sha256sum >/dev/null 2>&1; then
  echo "$sha  $tmp/$asset" | sha256sum -c -
else
  echo "$sha  $tmp/$asset" | shasum -a 256 -c -
fi
mkdir -p "$dest"
tar -xzf "$tmp/$asset" -C "$tmp"
install -m 755 "$tmp/wasm-bindgen-$version-$triple/wasm-bindgen" "$dest/wasm-bindgen"
"$dest/wasm-bindgen" --version
