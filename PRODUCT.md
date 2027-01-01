# Product

<!-- impeccable:product-schema 1 -->

## Platform

The primary app is native SwiftUI on macOS. Linux has a GTK 4/libadwaita app that gets fixes but may lag on features. Both use a shared Rust core.

## Users

People with an Audient iD2 MK3 who open idmix to change a setting. Monitor or headphone level, mute and dim should be quick to reach. Keep the Console useful during a session without making those everyday tasks harder.

## Purpose and positioning

A control panel for the iD2 MK3: monitoring, routing, mixing and reverb, input processing, SmartGain and device settings. The class-compliant interface already streams audio through the system driver; idmix adds control without a kernel module. It is built independently and is not affiliated with Audient.

## Capabilities and constraints

- The Console, Signal map, Settings and separate output meters are the main views. See [README.md](README.md) for platform-specific features and [PARITY.md](docs/PARITY.md) for gaps.
- Read-only by default; changing the interface is opt-in. The 48V control supports a hold-to-enable safeguard. No firmware operations or standalone flash changes.
- Only iD2 MK3 is supported and tested. Not all controls are hardware-verified. Keep vendor artwork, code and copied material out of the project.

## Product principles

1. **Quick changes stay quick.** Common controls are one glance and one action away.
2. **Never surprise the hardware.** Guard changes that can affect gear or ears, and distinguish real device readback from settings stored by the app.
3. **Be complete and honest.** Make supported controls easy to find and state what remains untested or unavailable.
4. **Fit each desktop.** Work alongside the system audio stack, never against it.
