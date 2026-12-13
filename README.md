# idmix

A Linux control panel for the Audient iD2 MK3 USB audio interface.

Audio already works on Linux, because the iD2 is class compliant. idmix adds the settings that otherwise need Audient's Windows or macOS software: monitor control, output routing (for example, what the headphones play), loopback source, preamp settings, optical mode and the FN button. It runs alongside your audio without interrupting it, and it needs no kernel module.

> **Status: early.** Every control is decoded, but not every one has been checked on hardware yet.
> idmix is unofficial and not affiliated with or endorsed by Audient. "Audient" and "iD" are trademarks of Audient Ltd.

## Supported devices

| Device | USB ID | Status |
|---|---|---|
| iD2 MK3 | `2708:0015` | in development; only tested with an iD2 MK3 |

Other MK3 models (iD1, iD2 Plus, iD4 Plus, iD8 Plus) use the same protocol but different channel layouts. They aren't supported yet.

## Install

Build dependencies: Rust (stable), GTK 4 and libadwaita development files.

```sh
cargo build --release
sudo install -m644 udev/70-idmix.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules
sudo udevadm trigger --action=change --subsystem-match=usb --attr-match=idVendor=2708
./target/release/idmix
```

To get an app-menu entry and `idmix` in `~/.local/bin`, run `scripts/install-local.sh` (add `--writes` to launch with changes sent to the device).

The udev rule gives the logged-in user access to the iD2's USB device node. Nothing else is needed.

### Try it without an iD2

```sh
./target/release/idmix --demo
```

Demo mode runs against a simulated iD2 in memory: every control works and the meters move, but
nothing is sent to any hardware, PipeWire or ALSA, and nothing is saved. Without a connected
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

- Mixer (cue mixes, pan, sends) and reverb
- Input EQ, compressor, HPF, SmartGain
- RoomTune / monitor correction
- Changing the sample rate or clock source. Your audio server (PipeWire/JACK) controls the sample rate.
- Firmware updates. Use Audient's software for those.

idmix starts **read-only**: it reads the device but sends no changes. Set `IDMIX_ENABLE_WRITES=1` to allow changes once you trust it.

## How it works

See [docs/PROTOCOL.md](docs/PROTOCOL.md).

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

## Credits

idmix ships the Onest typeface (Copyright 2021 The Onest Project Authors), licensed under the
SIL Open Font License 1.1; see `crates/idmix/fonts/OFL.txt`.
