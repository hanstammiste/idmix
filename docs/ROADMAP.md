# Roadmap

## Where things stand

The native Mac app is published. Linux keeps its GTK design and aims for feature parity with macOS. Both have Check for Updates.

The Output Meters window on both platforms includes idlyser, Vector Scope and Spectroscope. idlyser measures momentary, short-term and integrated loudness in LUFS, plus true peak per channel in dBTP. Reset clears integrated loudness and the true-peak maxima.

## Next

- **Monitor knob lights (macOS):** make the lit slits behave like the real iD2's.
- **macOS (primary):** Verify native menus, appearance, fader gestures and keyboard controls in demo. With permission, verify preset recall, Mix A/B audition, Reference Level, direct output routing, sample rate and clock switching on hardware.
- **Linux live analysis:** Verify the iD2's Pro Audio channel mapping for both input pairs, the native rate and Loopback monitor-level compensation on hardware. Check both USB reconnect and sample-rate changes in a session where interrupting audio is safe.
- **Shared device work:** Find a safe readback for the initial SMART arming state. Verify adjustable HPF and visual EQ changes on hardware. Check whether analogue mixer mute should also update the hardware input mute.

## Protocol questions

- Confirm direct playback routing codes for HP1 before changing mappings (audible test, with permission).
- EQ band records, HPF and phase can be read back; the whole-EQ switch, per-band enable and polarity still rely on host state.

## Parked

- **Linux redesign to match the Mac app:** The GTK app should share features, not the SwiftUI layout, knobs or desktop glass.
- Check for Updates reports any newer commit, including docs-only ones. Compare app paths or releases if that becomes annoying.
- Manual monitor correction and RoomTune. Measurement would require a calibrated mic, permission to emit test signals, and safeguards for restoring levels and muting.
- Support for devices other than the iD2 MK3. Other models are untested.

See [PARITY.md](PARITY.md) for current differences from iD Control. Request-5 standalone flash operations and DFU/firmware updates are explicitly out of scope.
