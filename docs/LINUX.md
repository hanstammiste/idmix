# idmix for Linux

The GTK 4 version of idmix. For workflows that differ from the [macOS app](../README.md), see [feature parity](PARITY.md).

## Download

> The 0.2.1 download predates the analysis tools and the other newer features below. Until the next release, build from source to get them.

The x86_64 download on [GitHub Releases](https://github.com/hanstammiste/idmix/releases/latest) is built for Arch-based distributions (Arch, CachyOS, EndeavourOS, Manjaro) and needs `gtk4` and `libadwaita`. Builds with the analysis tools also need PipeWire 1.0 or later. Extract the tarball and run `sh install.sh` inside it. Install the included udev rule so idmix can access the interface:

```sh
sudo install -m644 70-idmix.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules
```

Unplug and reconnect the interface when it is safe to interrupt audio.

## Build from source

Install stable Rust, a C toolchain, `pkg-config`, and the GTK 4 (4.12+), libadwaita (1.6+), Fontconfig and PipeWire (1.0+) development packages for your distribution. On Arch, the PipeWire headers are in `libpipewire`. Sample-rate and clock-source changes use PipeWire (`pw-metadata`) and ALSA (`amixer`), respectively. From the repository root:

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
- Detachable output meters, monitor peak readout, 12-second level history and an interactive Signal map.
- Mic gain, hold-to-enable 48V, tone controls and SmartGain; compressor and visual four-band EQ for analogue and optical inputs.
- Optical mode, FN assignment, sample rate and clock source. Settings also has light, dark and system appearance and a navigation-label option.
- Hold **Alt** while scrolling, or use the arrow keys on a focused fader, for fine steps. Click-to-jump and regular wheel behaviour remain configurable.

## Analysis

Open **Output meters** from the Console. **idlyser** shows a ⅓-octave spectrum with peak holds, sample peak and RMS bars, a vector scope and stereo correlation, true peak, and momentary, short-term and integrated loudness. **Reset** clears integrated loudness and the true-peak maxima. **Vector Scope** adds persistence, auto gain, M/S decoding and X/Y display controls. **Spectroscope** shows a scrolling spectrogram with a note cursor.

For live analysis, select the iD2's **Pro Audio** profile in your sound settings so PipeWire exposes its numbered input ports. Choose **Loopback (in 11+12)** or **Mic 1+2**. Capture runs only while an analysis tab is visible and uses the interface's sample rate; idmix does not switch profiles, change rates, record audio or open an output. If Loopback follows Main Mix, **Undo monitor level** adds back monitor attenuation and Dim. It cannot recover muted audio. The toolbar distinguishes counted dropped samples from gaps whose size PipeWire could not report.

**Analysis Settings** can load and save JSON presets compatible with the Mac app. In Vector Scope settings, drag a time slider or type a value in seconds. Changes preview live; **Cancel** restores the settings from when the dialog opened. In `--demo`, the tools use a built-in signal and Load/Save use session memory only.

## Screenshots

Dark mode with the simulated device.

![Console with input strips, outputs and monitor controls](screenshots/console.png)

![Console with the inline EQ and compressor panel open](screenshots/processing.png)

![Settings page](screenshots/device.png)

![idlyser: spectrum, vector scope, correlation, levels and loudness](screenshots/linux-idlyser.png)

![Vector Scope](screenshots/linux-vector-scope.png)

![Spectroscope](screenshots/linux-spectroscope.png)
