#!/bin/sh
# Build and install a local app that uses the Homebrew libraries in place.
set -eu
case "$#:${1-}" in
    0:|1:--writes) ;;
    *) printf 'Usage: %s [--writes]\n' "$0" >&2; exit 2 ;;
esac

cd "$(dirname "$0")/../.."
brew_prefix=$(brew --prefix)
export PATH="$PATH:$brew_prefix/opt/rustup/bin:$brew_prefix/bin"
cargo build --release

apps="$HOME/Applications"
app="$apps/idmix.app"
mkdir -p "$apps"
if [ -e "$app" ] || [ -L "$app" ]; then
    if [ -L "$app" ] || [ "$(plutil -extract CFBundleIdentifier raw -o - "$app/Contents/Info.plist" 2>/dev/null)" != io.github.idmix ]; then
        printf 'Refusing to replace %s: not an idmix app bundle.\n' "$app" >&2
        exit 1
    fi
fi

stage=$(mktemp -d "$apps/.idmix.XXXXXX")
trap 'rm -rf "$stage"' EXIT
bundle="$stage/idmix.app"
contents="$bundle/Contents"
icons="$stage/idmix.iconset"
mkdir -p "$contents/MacOS" "$contents/Resources" "$icons"
install -m755 target/release/idmix "$contents/MacOS/idmix"
plist="$contents/Info.plist"
install -m644 platform/macos/Info.plist "$plist"
# Finder doesn't inherit Homebrew's GTK data and schema search path.
plutil -insert LSEnvironment -dictionary "$plist"
plutil -insert LSEnvironment.XDG_DATA_DIRS -string "$brew_prefix/share:/usr/local/share:/usr/share" "$plist"
if [ "${1-}" = --writes ]; then
    plutil -insert LSEnvironment.IDMIX_ENABLE_WRITES -string 1 "$plist"
fi

svg=data/io.github.idmix.svg
for size in 16 32 128 256 512; do
    rsvg-convert -w "$size" -o "$icons/icon_${size}x${size}.png" "$svg"
    rsvg-convert -w "$((size * 2))" -o "$icons/icon_${size}x${size}@2x.png" "$svg"
done
iconutil --convert icns --output "$contents/Resources/idmix.icns" "$icons"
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
