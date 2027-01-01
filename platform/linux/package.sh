#!/bin/sh
# Build a release tarball on x86_64 Linux without installing it.
set -eu
if [ "$#" -ne 1 ]; then
    printf 'Usage: %s <dir>\n' "$0" >&2
    exit 2
fi
if [ "$(uname -s):$(uname -m)" != Linux:x86_64 ]; then
    printf 'The release package must be built on x86_64 Linux.\n' >&2
    exit 1
fi
mkdir -p -- "$1"
output=$(cd -- "$1" && pwd -P)
cd "$(dirname "$0")/../.."
root=$(pwd -P)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

export CARGO_ENCODED_RUSTFLAGS
CARGO_ENCODED_RUSTFLAGS=$(printf '%s\037%s' \
    "--remap-path-prefix=$root=/idmix" \
    "--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo")
target=x86_64-unknown-linux-gnu
cargo build --release --locked -p idmix --target "$target" --target-dir "$stage/rust"
package_id=$(cargo pkgid --locked -p idmix)
name="idmix-${package_id##*#}-linux-x86_64"

bundle="$stage/$name"
mkdir "$bundle"
install -m755 "$stage/rust/$target/release/idmix" "$bundle/idmix"
strip --strip-all "$bundle/idmix"
strings "$bundle/idmix" > "$stage/strings"
if grep -Eq '/(Users|home)/' "$stage/strings"; then
    printf 'Refusing to package a binary containing user paths.\n' >&2
    exit 1
fi
install -m644 platform/linux/io.github.idmix.desktop data/io.github.idmix.svg \
    platform/linux/udev/70-idmix.rules LICENSE crates/idmix/fonts/OFL.txt "$bundle"
install -m755 platform/linux/install-package.sh "$bundle/install.sh"
tar -czf "$stage/$name.tar.gz" -C "$stage" "$name"
mv "$stage/$name.tar.gz" "$output/"
printf 'Packaged %s/%s.tar.gz\n' "$output" "$name"
