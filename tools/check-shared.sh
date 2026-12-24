#!/usr/bin/env bash
# Check that the files this plugin shares with CAMCarve's Lightbox Frame plugin are the same as on
# that repository's main branch. Lightbox Frame's copy is the one to change first.
set -euo pipefail
cd "$(dirname "$0")/.."

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
git clone --quiet --depth 1 --branch main https://github.com/CAMCarve/lightbox.git "$tmp/lightbox"

differ=0
for file in src/materials.rs; do
  if ! diff -u "$tmp/lightbox/$file" "$file"; then
    echo "$file differs from Lightbox Frame's" >&2
    differ=1
  fi
done
[ "$differ" = 0 ] && echo "The shared files match Lightbox Frame's."
exit "$differ"
