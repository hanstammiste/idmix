# idmix

idmix is an unofficial control panel for the Audient iD2 MK3 USB audio interface. **The native macOS app is the primary app.** Linux has a GTK app that receives fixes but may lag on features.

The iD2 MK3 is class compliant: audio already works through your system driver. idmix adds control of the interface alongside that driver, without a kernel module. The iD2 MK3 (`2708:0015`) is the only supported and tested model. Not every control has been verified on hardware.

**Goals.** The macOS app is built for performance and optimisation. The Linux app shares much of that aim, but puts working functionality first.

## Download

Get the latest release from [GitHub Releases](https://github.com/hanstammiste/idmix/releases/latest).

- **macOS:** Requires macOS 26 or later on Apple Silicon. Unzip the download and move `idmix.app` to Applications. The app is not signed with an Apple Developer ID. On first launch, try to open it, then go to **System Settings → Privacy & Security → Open Anyway**.
- **Linux:** The x86_64 download is built for Arch-based distributions (Arch, CachyOS, EndeavourOS, Manjaro) and needs `gtk4` and `libadwaita`. It also starts on Ubuntu 26.04 (`libadwaita-1-0`, tried in demo mode only). On Ubuntu 24.04 it runs but some controls are drawn wrong. Extract the tarball and run `sh install.sh` inside it. Install the included udev rule so idmix can access the interface:

  ```sh
  sudo install -m644 70-idmix.rules /etc/udev/rules.d/
  sudo udevadm control --reload-rules
  ```

  Unplug and reconnect the interface when it is safe to interrupt audio.

Choose **Check for Updates…** from the app menu to check for a newer release (Linux uses `curl`). This is the only time idmix goes online.

## Build from source

Run these commands from the repository root.

### macOS (native)

Requires macOS 26 or later, the Command Line Tools for Xcode with a macOS 26 SDK or newer, and stable Rust installed through [rustup](https://rustup.rs/). No GTK libraries or USB permission rule are needed.

```sh
xcode-select --install  # if the command line tools are not already installed
sh platform/macos/install.sh
```

Open `idmix.app` from your home folder's `Applications` folder. The installer only replaces its own native bundle.

### Linux (GTK)

Install stable Rust, `pkg-config`, and the GTK 4 (4.12+), libadwaita (1.6+) and Fontconfig development packages for your distribution. Sample-rate and clock-source changes use PipeWire (`pw-metadata`) and ALSA (`amixer`), respectively.

```sh
sudo install -m644 platform/linux/udev/70-idmix.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules
sudo udevadm trigger --action=change --subsystem-match=usb --attr-match=idVendor=2708
sh platform/linux/install.sh
```

The udev rule allows access to the iD2. The installer adds an app-menu entry and installs `~/.local/bin/idmix`.

To update a source install, run `git pull` and rerun the installer.

## Enable changes or try the demo

Both apps start **read-only** by default. On first launch, you can choose **Allow changes** or **Keep read-only**. Allowing changes lets idmix change loudness, switch 48V phantom power, and reroute audio. You can change your choice later under **Settings → Allow changes**; reopen idmix to apply a Settings change. Launching with `IDMIX_ENABLE_WRITES=1` (including through an installer run with `--writes`) forces changes on and locks the switch.

Without the interface connected, choose **Try Demo** in the app. On Linux you can also run `~/.local/bin/idmix --demo`. The demo simulates the device and meters without touching hardware, system audio or your saved settings.

## Features

**Both apps:**

- Main, Mix A and Mix B, with channel faders, pan, stereo linking and Comfort Reverb sends.
- Monitor and headphone control, speaker and loopback routing, talkback and a separate output meters window.
- Mic gain, hold-to-enable 48V, tone controls and SmartGain; compressor and visual four-band EQ for analogue and optical inputs.
- Optical mode, FN assignment, sample rate and clock source (via CoreAudio on macOS).

**Native macOS app:** mixer preset Save/Open, hold-to-audition for Mix A/B, adjustable monitor reference level, separate left/right output routing and direct computer playback to headphones.

The macOS **Output Meters** window also has **idlyser** (⅓-octave spectrum, sample peak and RMS levels, true peak in dBTP, stereo correlation, and momentary, short-term, and integrated loudness in LUFS), **Vector Scope**, and **Spectroscope** (scrolling time–frequency plot with a note cursor). The **Reset** button clears integrated loudness and the left and right true-peak maxima. Select the iD2’s Loopback inputs 11–12 or Mic inputs 1–2. The analysis tabs report dropped input samples and count consecutive full-scale runs separately for left and right (OVR). These tabs require macOS microphone permission; they read audio at the interface’s native rate only while visible and never record, store, or send it. Demo uses an internal test signal without opening an audio input or playing sound.

**Linux GTK app:** configurable fader click and mouse-wheel behaviour (including modifier keys and step sizes). The macOS-only features listed above are not available in GTK.

**Safety:** Enabling writes allows changes that can be audible or affect connected gear. idmix does not update firmware, reset the interface or save to its standalone flash memory. RoomTune and manual monitor correction are not implemented.

## Linux screenshots

The GTK app in dark mode with the simulated device. These screenshots do not show the native macOS app.

**Console — Main mix**

![Linux Console with input strips, outputs and monitor controls](docs/screenshots/console.png)

**Input processing — EQ and compressor**

![Linux Console with the inline EQ and compressor panel open](docs/screenshots/processing.png)

**Settings**

![Linux Settings page showing the simulated device and its settings](docs/screenshots/device.png)

## License and credits

GPL-3.0-or-later; see [LICENSE](LICENSE). The Linux app ships Onest (Copyright 2021 The Onest Project Authors) under the [SIL Open Font License 1.1](crates/idmix/fonts/OFL.txt). See the [protocol notes](docs/PROTOCOL.md) for how device access works.

idmix is not affiliated with or endorsed by Audient. “Audient” and “iD” are trademarks of Audient Ltd.
