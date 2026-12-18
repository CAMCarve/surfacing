#!/usr/bin/env bash
# Build the CAMCarve Surfacing plugin as a WebAssembly component and package it as an
# installable .zip in dist/.
#
# Needs: a Rust toolchain with the wasm32-unknown-unknown target
# (`rustup target add wasm32-unknown-unknown`) and wasm-tools (`cargo install wasm-tools`).
# Without the installed target it falls back to building std from source, which needs
# the rust-src component.
set -euo pipefail
cd "$(dirname "$0")/.."

# Library source paths are built into the component for panic messages: write the builder's home
# folder as ~ so a package built by hand carries no user name.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=~"

target=wasm32-unknown-unknown
build=(cargo build --release --target "$target")
if rustup target list --installed 2>/dev/null | grep -qx "$target"; then
  "${build[@]}"
else
  RUSTC_BOOTSTRAP=1 "${build[@]}" -Zbuild-std=std,panic_abort
fi

out=target/$target/release
rm -rf dist && mkdir -p dist/surfacing
wasm-tools component new "$out/surfacing_plugin.wasm" -o dist/surfacing/surfacing.wasm
# The packaged manifest is minified: SolidCraft takes at most 128 KiB.
python3 -c "import json,sys; json.dump(json.load(open(sys.argv[1])), open(sys.argv[2], 'w'), separators=(',', ':'), ensure_ascii=False)" plugin.json dist/surfacing/plugin.json
test "$(wc -c < dist/surfacing/plugin.json)" -le 131072 || { echo "plugin.json is over 128 KiB" >&2; exit 1; }
echo "dist/surfacing/plugin.json: $(wc -c < dist/surfacing/plugin.json | tr -d ' ') of 131072 bytes"

# The manifest names its component; refuse to package a mismatch.
module=$(python3 -c "import json,sys; print(json.load(open(sys.argv[1]))['runtime']['module'])" dist/surfacing/plugin.json)
test -f "dist/surfacing/$module" || { echo "dist/surfacing/$module was not built" >&2; exit 1; }
# The test cases ship with the package: `solidcraft-cli plugin test dist/surfacing.zip`
# runs them on the real host. A zip without them skips every entry.
rm -rf dist/surfacing/tests && cp -r tests dist/surfacing/tests
# The icons: named in the manifest.
cp -r icons dist/surfacing/icons
cp LICENSE NOTICE dist/surfacing/
(cd dist/surfacing && zip -qXr "../surfacing.zip" plugin.json "$module" LICENSE NOTICE icons tests)
ls -l dist/*.zip