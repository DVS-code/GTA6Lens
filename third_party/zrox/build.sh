#!/bin/sh
# Builds the built-in mods, then Z-ROX.exe (with the trainer and menu inside) and zrox-patch.exe.
set -eu
cd "$(dirname "$0")"
for m in mods/examples/trainer mods/hotload mods/examples/kbm; do
  (cd "$m" && cargo build --release)
done
cargo build --release -p zrox-patch -p zrox-inject
echo "built: target/release/Z-ROX.exe target/release/zrox-patch.exe"
