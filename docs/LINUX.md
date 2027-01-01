# idmix for Linux

The GTK 4 version of idmix. For workflows that differ from the [macOS app](../README.md), see [feature parity](PARITY.md).

## Download

The x86_64 download on [GitHub Releases](https://github.com/hanstammiste/idmix/releases/latest) is built for Arch-based distributions (Arch, CachyOS, EndeavourOS, Manjaro) and needs `gtk4` and `libadwaita`. It also starts on Ubuntu 26.04 (`libadwaita-1-0`, tried in demo mode only). On Ubuntu 24.04 it runs but some controls are drawn wrong. Extract the tarball and run `sh install.sh` inside it. Install the included udev rule so idmix can access the interface:

```sh
sudo install -m644 70-idmix.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules
```

Unplug and reconnect the interface when it is safe to interrupt audio.

## Build from source

Install stable Rust, `pkg-config`, and the GTK 4 (4.12+), libadwaita (1.6+) and Fontconfig development packages for your distribution. Sample-rate and clock-source changes use PipeWire (`pw-metadata`) and ALSA (`amixer`), respectively. From the repository root:

```sh
sudo install -m644 platform/linux/udev/70-idmix.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules
sudo udevadm trigger --action=change --subsystem-match=usb --attr-match=idVendor=2708
sh platform/linux/install.sh
```

The udev rule allows access to the iD2. The installer adds an app-menu entry and installs `~/.local/bin/idmix`. To update a source install, run `git pull` and rerun the installer.

Read-only and demo behaviour match the Mac app; `~/.local/bin/idmix --demo` opens the demo directly.

## Features

- Main, Mix A and Mix B with faders, pan, stereo linking and Comfort Reverb sends. Hold **Solo A** or **Solo B** in **Outputs** to audition that mix on the monitors; release to restore the previous source.
- **Save Mixer Preset** and **Open Mixer Preset** in the application menu (**Ctrl+S** and **Ctrl+O**). Demo presets are temporary and do not touch your saved files.
- Monitor and headphone levels, adjustable reference level, talkback, and ALT speakers. Route the left and right sides of each physical output separately or together, including direct Host 1+2 playback to headphones. Loopback routes as a pair.
- Detachable output meters, monitor peak readout, 12-second level history and an interactive Signal map. The three macOS analysis tools are not yet available.
- Mic gain, hold-to-enable 48V, tone controls and SmartGain; compressor and visual four-band EQ for analogue and optical inputs.
- Optical mode, FN assignment, sample rate and clock source. Settings also has light, dark and system appearance and a navigation-label option.
- Hold **Alt** while scrolling, or use the arrow keys on a focused fader, for fine steps. Click-to-jump and regular wheel behaviour remain configurable.

## Screenshots

Dark mode with the simulated device.

![Console with input strips, outputs and monitor controls](screenshots/console.png)

![Console with the inline EQ and compressor panel open](screenshots/processing.png)

![Settings page](screenshots/device.png)
