# idmix

idmix is an unofficial control panel for the Audient iD2 MK3 USB audio interface: **a full native macOS app**, plus a functional [Linux version](docs/LINUX.md).

![idmix mixer on macOS](docs/screenshots/macos-console.png)

The iD2 MK3 is class compliant: audio already works through your system driver. idmix adds control of the interface alongside that driver, without a kernel module. The iD2 MK3 (`2708:0015`) is the only supported and tested model. Not every control has been verified on hardware.

## Download

Get the latest release from [GitHub Releases](https://github.com/hanstammiste/idmix/releases/latest).

Requires macOS 26 or later on Apple Silicon. Unzip the download and move `idmix.app` to Applications. The app is not signed with an Apple Developer ID. On first launch, try to open it, then go to **System Settings → Privacy & Security → Open Anyway**.

For Linux, see [idmix for Linux](docs/LINUX.md).

**Check for Updates…** in the app menu looks for a newer release. This is the only time idmix goes online.

## Build from source

Requires macOS 26 or later, the Command Line Tools for Xcode with a macOS 26 SDK or newer, and stable Rust installed through [rustup](https://rustup.rs/). No other libraries or USB permission rules are needed. From the repository root:

```sh
xcode-select --install  # if the command line tools are not already installed
sh platform/macos/install.sh
```

Open `idmix.app` from your home folder's `Applications` folder. The installer only replaces its own native bundle.

## Enable changes or try the demo

idmix starts **read-only**. On first launch, you can choose **Allow changes** or **Keep read-only**. Allowing changes lets idmix change loudness, switch 48V phantom power, and reroute audio. You can change your choice later under **Settings → Allow changes**; reopen idmix to apply it. Launching with `IDMIX_ENABLE_WRITES=1` (including through an installer run with `--writes`) forces changes on and locks the switch.

Without the interface connected, choose **Try Demo**. The demo simulates the device and meters without touching hardware, system audio or your saved settings.

## Features

### Mixing and monitoring

- Main, Mix A and Mix B, with channel faders, pan, stereo linking and Comfort Reverb sends.
- Monitor and headphone control, adjustable reference level, talkback, and hold-to-audition for Mix A/B.
- Separate left and right output routing, loopback routing, and direct computer playback to headphones.
- Mixer preset Save and Open.
- Mic gain, hold-to-enable 48V, SmartGain, compressor and visual four-band EQ for analogue and optical inputs.
- Optical mode, FN assignment, sample rate and clock source.
- Light and dark mode.

### Analysis

The **Output Meters** window has detachable output meters and three analysis tools:

- **idlyser:** ⅓-octave spectrum, sample peak and RMS levels, true peak (dBTP), stereo correlation, and momentary, short-term and integrated loudness (LUFS). **Reset** clears integrated loudness and the true-peak maxima.
- **Vector Scope:** stereo image with persistence, auto gain, phase meter and M/S or X/Y modes.
- **Spectroscope:** scrolling time–frequency plot with a note cursor.

The analysis tools read the iD2’s Loopback (inputs 11–12) or Mic (1–2) inputs at the interface’s own sample rate, and report dropped input samples and full-scale overs. They need macOS microphone permission, run only while visible, and never record, store or send audio.

**Safety:** Enabling writes allows changes that can be audible or affect connected gear. idmix does not update firmware, reset the interface or save to its standalone flash memory. RoomTune and manual monitor correction are not implemented.

## Screenshots

The macOS app in demo mode, with a built-in test signal.

![idlyser: spectrum, vector scope, levels and loudness](docs/screenshots/macos-idlyser.png)

![Spectroscope](docs/screenshots/macos-spectroscope.png)

![Vector Scope](docs/screenshots/macos-vector-scope.png)

![Compressor panel on a mic input](docs/screenshots/macos-compressor.png)

There is also a light mode, for those who like to mix in direct sunlight.

![Mixer in light mode](docs/screenshots/macos-console-light.png)

## License and credits

GPL-3.0-or-later; see [LICENSE](LICENSE). The Linux app ships Onest (Copyright 2021 The Onest Project Authors) under the [SIL Open Font License 1.1](crates/idmix/fonts/OFL.txt). See the [protocol notes](docs/PROTOCOL.md) for how device access works.

idmix is not affiliated with or endorsed by Audient. “Audient” and “iD” are trademarks of Audient Ltd.
