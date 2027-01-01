#!/bin/sh
# Build and install the native macOS app for the current user.
set -eu
case "$#:${1-}" in
    0:|1:--writes) ;;
    *) printf 'Usage: %s [--writes]\n' "$0" >&2; exit 2 ;;
esac

cd "$(dirname "$0")/app"
if command -v brew >/dev/null 2>&1; then
    export PATH="$PATH:$(brew --prefix)/opt/rustup/bin"
fi
export MACOSX_DEPLOYMENT_TARGET=26.0
cargo build --release --locked --manifest-path ../bridge/Cargo.toml --target-dir ../bridge/target

apps="$HOME/Applications"
app="$apps/idmix-native.app"
mkdir -p "$apps"
if [ -e "$app" ] || [ -L "$app" ]; then
    if [ -L "$app" ] || [ "$(plutil -extract CFBundleIdentifier raw -o - "$app/Contents/Info.plist" 2>/dev/null)" != io.github.idmix.native ]; then
        printf 'Refusing to replace %s: not an idmix native app bundle.\n' "$app" >&2
        exit 1
    fi
fi

stage=$(mktemp -d "$apps/.idmix-native.XXXXXX")
trap 'rm -rf "$stage"' EXIT
bundle="$stage/idmix-native.app"
contents="$bundle/Contents"
mkdir -p "$contents/MacOS"
install -m644 Info.plist "$contents/Info.plist"
if [ "${1-}" = --writes ]; then
    plutil -insert LSEnvironment -dictionary "$contents/Info.plist"
    plutil -insert LSEnvironment.IDMIX_ENABLE_WRITES -string 1 "$contents/Info.plist"
fi
xcrun swiftc -O -whole-module-optimization -warnings-as-errors -parse-as-library \
    -target "$(uname -m)-apple-macos26.0" -import-objc-header ../bridge/idmix.h \
    ./*.swift ../bridge/target/release/libidmix_native_bridge.a \
    -framework IOKit -framework CoreAudio -framework CoreFoundation -framework Security \
    -o "$contents/MacOS/idmix-native"
# What "Check for Updates" compares with GitHub; empty outside a git checkout.
plutil -insert IDMixCommit -string "$(git rev-parse HEAD 2>/dev/null || true)" "$contents/Info.plist"
mkdir -p "$contents/Resources" "$stage/idmix.iconset"
"$contents/MacOS/idmix-native" --write-iconset "$stage/idmix.iconset"
iconutil -c icns -o "$contents/Resources/idmix.icns" "$stage/idmix.iconset"
codesign --sign - "$bundle"
codesign --verify --strict "$bundle"

if [ -e "$app" ]; then
    mv "$app" "$stage/previous.app"
fi
if ! mv "$bundle" "$app"; then
    if [ -d "$stage/previous.app" ] && ! mv "$stage/previous.app" "$app"; then
        trap - EXIT
        printf 'The previous app is at %s/previous.app\n' "$stage" >&2
    fi
    exit 1
fi
printf 'Installed %s\n' "$app"
