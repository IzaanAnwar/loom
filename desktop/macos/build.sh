#!/bin/bash
# Adapted from OpenBoard's build script (MIT). See THIRD_PARTY_NOTICES.md.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=15.0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$here/.build/rust}"
mkdir -p "$CARGO_TARGET_DIR"
CARGO_TARGET_DIR="$(cd "$CARGO_TARGET_DIR" && pwd)"
generated="$(mktemp -d)"
trap 'rm -rf "$generated"' EXIT

(
    cd "$root/loom"
    cargo build --locked --release -p loom-ffi --features bindgen
)
(cd "$root/loom" && "$CARGO_TARGET_DIR/release/loom-bindgen" generate \
    --library "$CARGO_TARGET_DIR/release/libloom_ffi.dylib" \
    --crate loom_ffi \
    --language swift --out-dir "$generated")
# Git keeps no empty folders: a fresh checkout has neither.
mkdir -p "$here/Sources/LoomCore" "$here/Sources/LoomCoreFFI/include"
cp "$generated/LoomCore.swift" "$here/Sources/LoomCore/"
cp "$generated/LoomCoreFFI.h" "$here/Sources/LoomCoreFFI/include/"
export LOOM_RUST_ARCHIVE="$CARGO_TARGET_DIR/release/libloom_ffi.a"
cd "$here"
swift build -c release --product Loom
bin="$(swift build -c release --show-bin-path)"
app="$here/.build/Loom.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin/Loom" "$app/Contents/MacOS/Loom"
cp Info.plist "$app/Contents/Info.plist"
cp Loom.icns "$app/Contents/Resources/Loom.icns"
/usr/bin/codesign --force --sign - "$app"
printf '%s\n' "$app"
