# Product

<!-- impeccable:product-schema 1 -->

## Platform

desktop (Linux and macOS; GTK 4 + libadwaita, not web)

## Users

Primary user: an Audient iD2 MK3 owner who opens idmix, changes something, and closes it.

Undecided: how other iD2 owners will use it (e.g. engineers who keep it open during recording
sessions). Don't design only for that case without evidence.

## Product Purpose

A control panel for the iD2 MK3 on Linux and macOS: monitor control, routing, the internal mixer
and reverb, input processing, SmartGain and device settings. Audio itself already works because
the iD2 is class compliant. Success: every documented iD2 feature is reachable, and quick changes
are quick.

## Positioning

Desktop app that talks to the iD2 alongside the system audio driver without a kernel module.
Built clean-room: no vendor code, binaries, icons, images or doc text. Unofficial and not
affiliated with Audient.

## Operating Context

- Open–change–close. The most frequent jobs: monitor/headphone level, mute and dim.
- Sample rate and clock source are set through CoreAudio on macOS, and through PipeWire and ALSA
  respectively on Linux.
- The iD2 can't report some settings (EQ, phase, polarity); idmix keeps them and re-sends them on
  connect. Writes are opt-in (`IDMIX_ENABLE_WRITES=1`) while in development.
- Safety matters: 48V needs a hold to turn on (user-set time); request-5 device commands and
  firmware operations are never used.

## Capabilities and Constraints

- Pages today: Monitor, Mixer (Main/Mix A/Mix B, reverb), Outputs/routing, Inputs (mic 1–2:
  gain, 48V, ORBIT, HMX, LIFT, HPF, trim, compressor, EQ with draggable graph, phase/polarity,
  SmartGain with a full-window overlay), Optical (Dig 1–8 processing), Device (sample rate,
  clock, FN button, preferences). Output meters can open in a separate window.
- Stack: Rust, GTK 4, libadwaita (crates `idmix-core`, `idmix`). GPL-3.0-or-later.
- Only tested with an iD2 MK3. Other MK3 models are not supported yet.
- On macOS, USB reads and a same-value write are verified. Audible controls, sample rate changes and clock switching are untested. The Linux app has not been rebuilt since the port.
- Parked: manual monitor correction and RoomTune (needs a calibrated measurement mic).

## Brand Commitments

- Name: idmix. Must not imply official status; "Audient" and "iD" are trademarks of Audient Ltd.
- No vendor icons, images, artwork or copied text anywhere.
- No personal data in the repository (name only; GitHub noreply email; no device serials).

## Evidence on Hand

- The working app and its docs (`README.md`, `docs/PROTOCOL.md`, `docs/ROADMAP.md`).
- No screenshots, logo, users, reviews or testimonials yet; don't invent any.

## Product Principles

1. Quick changes stay quick: the common controls are one glance and one action away.
2. Never surprise the hardware: no risky writes, safety interlocks where a mistake can hurt
   gear or ears, and the UI shows what the device actually does.
3. Complete but honest: every documented feature is reachable, and limits (what can't be read
   back, what's untested) are stated plainly.
4. Fits each desktop and works alongside the audio stack, never against it.
