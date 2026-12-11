# Product

<!-- impeccable:product-schema 1 -->

## Platform

desktop (Linux, native GTK 4 + libadwaita app; not web)

## Users

Primary user: the author, with an Audient iD2 MK3 on a Linux desktop. He opens idmix now and
then, changes something, and closes it.

Undecided: how other iD2 owners on Linux will use it once published (e.g. engineers who keep it
open during recording sessions). Don't design only for that case without evidence.

## Product Purpose

A Linux control panel for the iD2 MK3: the settings that otherwise need Audient's Windows/macOS
software (monitor control, routing, the internal mixer and reverb, input processing, SmartGain,
device settings). Audio itself already works because the iD2 is class compliant. Success: every
documented iD2 feature is reachable on Linux, and quick changes are quick.

## Positioning

Native Linux app that talks to the iD2 alongside the running audio (no kernel module, no audio
interruption), built clean-room: no vendor code, binaries, icons, images or doc text. Unofficial
and not affiliated with Audient.

## Operating Context

- Open–change–close. The most frequent jobs: monitor/headphone level, mute and dim.
- Runs next to PipeWire; sample rate is set through PipeWire, clock source through ALSA.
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
4. A good Linux citizen: fits the desktop and works alongside the audio stack, never against it.
