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

# LOOM_ARCH (arm64 or x86_64) picks the CPU the app is built for; the default is this Mac's.
host_arch="$(uname -m)"
arch="${LOOM_ARCH:-$host_arch}"
case "$arch" in
    arm64) rust_target=aarch64-apple-darwin ;;
    x86_64) rust_target=x86_64-apple-darwin ;;
    *) echo "build.sh: LOOM_ARCH must be arm64 or x86_64, not $arch" >&2; exit 1 ;;
esac

# The bindings generator runs here, so it is always built for this Mac.
(
    cd "$root/loom"
    cargo build --locked --release -p loom-ffi --features bindgen
)
rust_out="$CARGO_TARGET_DIR/release"
if [[ "$arch" != "$host_arch" ]]; then
    if command -v rustup >/dev/null; then rustup target add "$rust_target"; fi
    (cd "$root/loom" && cargo build --locked --release -p loom-ffi --lib --target "$rust_target")
    rust_out="$CARGO_TARGET_DIR/$rust_target/release"
fi
(cd "$root/loom" && "$CARGO_TARGET_DIR/release/loom-bindgen" generate --no-format \
    --library "$CARGO_TARGET_DIR/release/libloom_ffi.dylib" \
    --crate loom_ffi \
    --language swift --out-dir "$generated")
# Git keeps no empty folders: a fresh checkout has neither.
mkdir -p "$here/Sources/LoomCore" "$here/Sources/LoomCoreFFI/include"
cp "$generated/LoomCore.swift" "$here/Sources/LoomCore/"
cp "$generated/LoomCoreFFI.h" "$here/Sources/LoomCoreFFI/include/"
export LOOM_RUST_ARCHIVE="$rust_out/libloom_ffi.a"
cd "$here"
swift_target=()
[[ "$arch" == "$host_arch" ]] || swift_target=(--triple "$arch-apple-macosx$MACOSX_DEPLOYMENT_TARGET")
swift build -c release --product Loom ${swift_target[@]+"${swift_target[@]}"}
bin="$(swift build -c release --show-bin-path ${swift_target[@]+"${swift_target[@]}"})"
built_arch="$(lipo -archs "$bin/Loom")"
[[ "$built_arch" == "$arch" ]] || { echo "build.sh: the app was built for $built_arch, not $arch" >&2; exit 1; }
# macOS draws an app by the SDK its binary names, so a wrong stamp means last year's controls.
built="$(xcrun vtool -show-build "$bin/Loom" | awk '$1 == "sdk" { print $2 }')"
wanted="$(xcrun --sdk macosx --show-sdk-version)"
[[ "$built" == "$wanted" ]] || { echo "build.sh: the app is stamped for SDK $built, but it was built with $wanted" >&2; exit 1; }
app="$here/.build/Loom.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin/Loom" "$app/Contents/MacOS/Loom"
cp Info.plist "$app/Contents/Info.plist"
cp Loom.icns "$app/Contents/Resources/Loom.icns"
# The Room page's town (desktop/town), served from the app's resources.
(cd "$root/desktop/town" && pnpm install --frozen-lockfile && pnpm build)
rm -rf "$app/Contents/Resources/Room"
cp -R "$root/desktop/town/dist" "$app/Contents/Resources/Room"
/usr/bin/codesign --force --sign - "$app"
printf '%s\n' "$app"
