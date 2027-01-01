# Maintainer guide (for humans and AI coding assistants)

idmix is a desktop control app for Audient iD interfaces on Linux and macOS (Rust core + GTK4/libadwaita, GPL-3.0-or-later). It is maintained mainly by AI coding sessions for a non-developer owner. Read this file, then `docs/ROADMAP.md`; read `PRODUCT.md` (users, design principles) and `docs/PROTOCOL.md` (wire protocol) only when a task needs them. Keep this file and the roadmap up to date: they are the project's memory.

## Hard rules

1. **Never risk bricking the device.** Never send request 5 commands (save/load boot state, reset, erase, reboot) or anything DFU/firmware. Reads are always fine.
2. **Writes only through idmix or `examples/probe`**, and the app is read-only unless `IDMIX_ENABLE_WRITES=1`. `--demo` runs a simulated device and must never reach the hardware, the system audio stack or the user's saved files.
3. **No Audient material in the repo:** no binaries, decompiled code or icons. The name must not imply official status. Reverse-engineering notes stay private, outside the repo.
4. **No personal data in the repo**, files or commit messages: no device serial, firmware version, email or details of the owner's desk setup. Commits use author `Hans Tammiste <20820802+hanstammiste@users.noreply.github.com>` (set in the repo's local git config). Contributors are named by GitHub username (owner `hanstammiste`).
5. **Only the iD2 MK3 is tested.** Other models (iD1, iD2+, iD4, iD8) are untested; say so wherever they are mentioned.
6. **Ask before anything goes public** beyond this repo: crates.io, AUR, announcements. Pushing to this repo is fine.
7. Start the app (`--demo` is enough) before every commit that changes UI code; a startup crash once slipped through. Checks: `cargo build`, `cargo clippy`, `cargo test`.
8. The owner's real device is in use for music: ask before anything audible (tones, mutes, sample-rate changes, effects on/off). Read-only checks need no asking.

## Layout

- `crates/idmix-core`: USB transport (`usb.rs`), control table (`controls.rs`), device worker (`session.rs`), saved state (`state.rs`), filter maths (`dsp.rs`), `examples/probe.rs` (`get` / `set` / `meters` / `changes`).
- `crates/idmix`: GTK app (`main.rs`, pages, `mixer.rs`, `prefs.rs`), stylesheet, bundled font.
- `platform/linux/`: Linux audio backend, `platform/linux/udev/70-idmix.rules`, installer and desktop entry.
- `platform/macos/`: CoreAudio backend, app bundle installer and plist. No udev rule is needed.
- `platform/macos/app/` (native SwiftUI app, build with `sh platform/macos/app/build.sh [--writes]`, installs `~/Applications/idmix-native.app`) and `platform/macos/bridge/` (Rust static library with a C ABI, own cargo workspace; run `cargo test` there too). It replaces the GTK app on macOS once the owner confirms it.
- Keep shared code in `crates/`; either OS must build without the other OS's platform directory.

On macOS, install the Homebrew packages from `README.md`. If `cargo` isn't on PATH, run
`export PATH="$(brew --prefix rustup)/bin:$PATH"`. Build with `cargo build`, or install the
read-only app bundle with `sh platform/macos/install.sh`.

## Testing the UI

Run `./target/debug/idmix --demo` and look at it. Screenshots of the real window: grab with the compositor's screenshot tool. The owner is on a 4K display; check layouts at fractional scaling too.

## State

Read-and-write control of the iD2 MK3 is complete for monitor, outputs, mixer (Main/A/B, solo, pan, names), reverb, inputs (gain, 48V with hold-to-enable, SmartGain, compressor, 4-band EQ, phase), optical inputs, FN button and clock source. The UI follows the "Transit Line" design direction (black band, Onest font, red accent, vertical faders). Tabs: Console (mix-selectable input strips, outputs, monitor rows; it replaced the Mixer tab), Signal map, Device; the EQ is a Pro-Q-style panel. The repo is public (`hanstammiste/idmix`, one clean commit history; the owner's full dev history is on the local-only branch `history-private`). Next steps and open questions are in `docs/ROADMAP.md` under "Next session".
