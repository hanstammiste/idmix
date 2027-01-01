# idmix

A control panel for the Audient iD2 MK3 USB audio interface on Linux and macOS.

Audio already works on both platforms because the iD2 is class compliant. idmix adds controls for monitoring, output routing (for example, what the headphones play), loopback, preamps, optical mode and the FN button. It works alongside the system audio driver and needs no kernel module.

> **Status: early.** Every control is decoded, but not every one has been checked on hardware yet.
> idmix is unofficial and not affiliated with or endorsed by Audient. "Audient" and "iD" are trademarks of Audient Ltd.

## Supported devices

| Device | USB ID | Status |
|---|---|---|
| iD2 MK3 | `2708:0015` | in development; only tested with an iD2 MK3 |

Other MK3 models (iD1, iD2 Plus, iD4 Plus, iD8 Plus) use the same protocol but different channel layouts. They aren't supported yet.

## Install

Run the commands below from the idmix folder. You can delete `platform/linux/` on macOS, or `platform/macos/` on Linux, and still build.

### macOS

```sh
brew install rustup gtk4 libadwaita pkgconf librsvg
"$(brew --prefix rustup)/bin/rustup" default stable
sh platform/macos/install.sh
```

Open **idmix** from Spotlight or your home folder's `Applications` folder. No USB permission rule is needed.
This is a local install: keep the Homebrew libraries installed. USB reads work with Apple's audio
driver. Most controls, and sample rate and clock source changes, haven't been tried on macOS yet.

### Linux

Install Rust (stable) and the GTK 4 and libadwaita development packages, then run:

```sh
sudo install -m644 platform/linux/udev/70-idmix.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules
sudo udevadm trigger --action=change --subsystem-match=usb --attr-match=idVendor=2708
sh platform/linux/install.sh
```

The rule lets your user access the iD2. The script installs an app-menu entry and `~/.local/bin/idmix`.

Both installers launch idmix **read-only** by default. To allow changes, rerun your installer with
`--writes`. Quit any running copy before relaunching. On macOS, idmix sets the sample rate and
clock source through CoreAudio. On Linux, it uses PipeWire for the sample rate and ALSA for the
clock source.

### Try it without an iD2

```sh
./target/release/idmix --demo
```

Demo mode runs against a simulated iD2 in memory: every control works and the meters move, but
nothing is sent to the device or the system audio stack, and nothing is saved. Without a connected
iD2, idmix also offers a "Try the demo" button.

## Screenshots

The simulated demo device, in the dark theme. No real device or personal settings are shown.

**Console — Main mix**

![Console with input strips, outputs and monitor controls](docs/screenshots/console.png)

**Input processing — EQ and compressor**

![Console with the inline EQ and compressor panel open](docs/screenshots/processing.png)

**Settings**

![Settings page showing the simulated device and its settings](docs/screenshots/device.png)

## What it does not do (yet)

- RoomTune / monitor correction
- Firmware updates. Use Audient's software for those.

## How it works

See [docs/PROTOCOL.md](docs/PROTOCOL.md).

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

## Credits

idmix ships the Onest typeface (Copyright 2021 The Onest Project Authors), licensed under the
SIL Open Font License 1.1; see `crates/idmix/fonts/OFL.txt`.
