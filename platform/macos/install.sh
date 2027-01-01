#!/bin/sh
# Build the native macOS app and install it for the current user or package it.
set -eu
package=
case "$#:${1-}" in
    0:|1:--writes) ;;
    2:--package)
        if [ "$(uname -m)" != arm64 ]; then
            printf 'The release package must be built on Apple Silicon.\n' >&2
            exit 1
        fi
        mkdir -p -- "$2"
        package=$(cd -- "$2" && pwd -P)
        ;;
    *) printf 'Usage: %s [--writes | --package <dir>]\n' "$0" >&2; exit 2 ;;
esac

cd "$(dirname "$0")/app"
root=$(cd ../../.. && pwd -P)
if command -v brew >/dev/null 2>&1; then
    export PATH="$PATH:$(brew --prefix)/opt/rustup/bin"
fi
export MACOSX_DEPLOYMENT_TARGET=26.0

if [ -n "$package" ]; then
    stage=$(mktemp -d)
    rust_target="$stage/rust"
else
    apps="$HOME/Applications"
    app="$apps/idmix.app"
    mkdir -p "$apps"
    if [ -e "$app" ] || [ -L "$app" ]; then
        # io.github.idmix was the GTK bundle older versions installed here.
        case "$(plutil -extract CFBundleIdentifier raw -o - "$app/Contents/Info.plist" 2>/dev/null)" in
            io.github.idmix.native|io.github.idmix) [ ! -L "$app" ] ;;
            *) false ;;
        esac || { printf 'Refusing to replace %s: not an idmix app bundle.\n' "$app" >&2; exit 1; }
    fi
    stage=$(mktemp -d "$apps/.idmix.XXXXXX")
    rust_target=../bridge/target
fi
trap 'rm -rf "$stage"' EXIT
if [ -n "$package" ]; then
    export CARGO_ENCODED_RUSTFLAGS
    CARGO_ENCODED_RUSTFLAGS=$(printf '%s\037%s' \
        "--remap-path-prefix=$root=/idmix" \
        "--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo")
fi
cargo build --release --locked --manifest-path ../bridge/Cargo.toml --target-dir "$rust_target"
bundle="$stage/idmix.app"
contents="$bundle/Contents"
mkdir -p "$contents/MacOS"
install -m644 Info.plist "$contents/Info.plist"
if [ "${1-}" = --writes ]; then
    plutil -insert LSEnvironment -dictionary "$contents/Info.plist"
    plutil -insert LSEnvironment.IDMIX_ENABLE_WRITES -string 1 "$contents/Info.plist"
fi
xcrun swiftc -O -whole-module-optimization -warnings-as-errors -parse-as-library \
    -file-prefix-map "$root=/idmix" \
    -target "$(uname -m)-apple-macos26.0" -import-objc-header ../bridge/idmix.h \
    ./*.swift "$rust_target/release/libidmix_native_bridge.a" \
    -framework IOKit -framework CoreAudio -framework AudioToolbox -framework AVFoundation -framework CoreFoundation -framework Security \
    -framework Metal -framework MetalKit \
    -o "$contents/MacOS/idmix"
mkdir -p "$contents/Resources" "$stage/idmix.iconset"
install -m644 "$root/LICENSE" "$contents/Resources/LICENSE"
"$contents/MacOS/idmix" --write-iconset "$stage/idmix.iconset"
iconutil -c icns -o "$contents/Resources/idmix.icns" "$stage/idmix.iconset"
if [ -n "$package" ]; then
    strip -S -x "$contents/MacOS/idmix"
    strings "$contents/MacOS/idmix" > "$stage/strings"
    if grep -Eq '/(Users|home)/' "$stage/strings"; then
        printf 'Refusing to package a binary containing user paths.\n' >&2
        exit 1
    fi
fi
codesign --sign - "$bundle"
codesign --verify --strict "$bundle"

if [ -n "$package" ]; then
    version=$(plutil -extract CFBundleShortVersionString raw -o - "$contents/Info.plist")
    archive="$package/idmix-$version-macos-arm64.zip"
    ditto -c -k --keepParent "$bundle" "$stage/idmix.zip"
    mv "$stage/idmix.zip" "$archive"
    printf 'Packaged %s\n' "$archive"
    exit 0
fi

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
# The app was first installed as idmix-native.app.
old="$apps/idmix-native.app"
if [ ! -L "$old" ] && [ "$(plutil -extract CFBundleIdentifier raw -o - "$old/Contents/Info.plist" 2>/dev/null)" = io.github.idmix.native ]; then
    rm -rf "$old"
fi
printf 'Installed %s\n' "$app"
