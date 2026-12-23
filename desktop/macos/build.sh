#!/bin/bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=26.0
# The command line tools have no SwiftUI macros, so Xcode builds the app even when it isn't the selected one.
if [[ -z "${DEVELOPER_DIR:-}" && "$(xcode-select -p 2>/dev/null)" == */CommandLineTools ]]; then
    export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
    [[ -d "$DEVELOPER_DIR" ]] || { echo "build.sh: install Xcode first; the command line tools can't build the app" >&2; exit 1; }
fi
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
# macOS draws an app by the SDK its binary names, so a wrong stamp means last year's controls.
built="$(xcrun vtool -show-build "$bin/Loom" | awk '$1 == "sdk" { print $2 }')"
wanted="$(xcrun --sdk macosx --show-sdk-version)"
[[ "$built" == "$wanted" ]] || { echo "build.sh: the app is stamped for SDK $built, but it was built with $wanted" >&2; exit 1; }
app="$here/.build/Loom.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin/Loom" "$app/Contents/MacOS/Loom"
cp Info.plist "$app/Contents/Info.plist"
cp Loom.icns "$app/Contents/Resources/Loom.icns"
# The Room page's office: the board's web bundle, served from the app's resources.
if [[ -f "$root/web/vite.room.config.ts" ]]; then
    (cd "$root/web" && pnpm install --frozen-lockfile && pnpm build:room)
    rm -rf "$app/Contents/Resources/Room"
    cp -R "$root/web/dist-room" "$app/Contents/Resources/Room"
fi
/usr/bin/codesign --force --sign - "$app"
printf '%s\n' "$app"
