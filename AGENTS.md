# Maintainer guide

idmix controls the Audient iD2 MK3. SwiftUI is the primary macOS app; GTK4/libadwaita is the Linux app. Keep Linux working and fix regressions; new Mac features need not be ported to Linux. Both apps use `crates/idmix-core` for device access, session safety, mixer/EQ and state.

- Planning and open issues: `docs/ROADMAP.md`; feature gaps: `docs/PARITY.md`.
- Keep these notes and the roadmap current; they are the project's memory. `scripts/shell/` is sourced by the maintainer's shell setup: do not delete it.
- Product or design changes: read `PRODUCT.md`. Device or transport changes: read `docs/PROTOCOL.md`. Bridge changes: also read `platform/macos/bridge/PROTOCOL.md`.

## Hard rules

1. **Never send request 5** (save/load boot state, reset, erase, reboot) or do anything DFU/firmware. Device reads are fine.
2. **Write only through idmix or `examples/probe`.** idmix starts read-only unless the user opts in via **Allow changes** or the launcher sets `IDMIX_ENABLE_WRITES=1`. Demo mode must never reach hardware, system audio or the user's saved files.
3. **No Audient material in the repo** (code, binaries, icons, images or copied text). Keep reverse-engineering material private; do not imply Audient affiliation.
4. **No personal data** in files or commit messages, including device serials, firmware versions, emails, local paths and desk details. Use the repository's configured Git author identity and GitHub usernames for attribution.
5. **Only iD2 MK3 is tested.** Clearly label other models as untested wherever mentioned.
6. **Ask before publishing outside this repository**, including packages or announcements. Pushing to this repository is fine.
7. **Start the affected app before committing UI changes.** Demo is enough; check the window at fractional scaling on Linux as well.
8. **Ask before anything audible**, including tones, mutes, sample-rate changes or toggling effects. Read-only checks need no permission.

## Build and test

- Root Cargo workspace: shared Rust core and Linux GTK app. With the GTK development dependencies from the README available, run `cargo build`, `cargo clippy --all-targets -- -D warnings` and `cargo test` from the root. GTK stays buildable for workspace checks on macOS, but is not shipped there. For core-only checks without GTK dependencies, select `-p idmix-core`.
- Linux app: `sh platform/linux/install.sh` installs for the current user; `./target/debug/idmix --demo` exercises a dev build without a device.
- macOS Rust bridge: a separate Cargo workspace in `platform/macos/bridge`. Run `cargo clippy --all-targets -- -D warnings` and `cargo test` there too.
- Native macOS app: `sh platform/macos/install.sh` builds and installs `~/Applications/idmix-native.app`; use its **Try Demo** button or pass `--demo` to its executable. See README for the macOS and toolchain requirements. The optional `--writes` belongs to the installer, not the app.

To compile the native app without installing or starting it, run from the repository root on macOS:

```sh
(
    set -e
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    export MACOSX_DEPLOYMENT_TARGET=26.0
    cargo build --release --locked --manifest-path platform/macos/bridge/Cargo.toml --target-dir "$work/rust"
    xcrun swiftc -O -whole-module-optimization -warnings-as-errors -parse-as-library \
        -target "$(uname -m)-apple-macos26.0" -import-objc-header platform/macos/bridge/idmix.h \
        platform/macos/app/*.swift "$work/rust/release/libidmix_native_bridge.a" \
        -framework IOKit -framework CoreAudio -framework CoreFoundation -framework Security \
        -o "$work/idmix-native"
)
```
