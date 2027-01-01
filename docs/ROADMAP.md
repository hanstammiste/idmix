# Roadmap

## Next

- **macOS (primary):** Verify native menus, appearance, fader gestures and keyboard controls in demo. With permission, verify preset recall, Mix A/B audition, Reference Level, direct output routing, sample rate and clock switching on hardware.
- **Linux (maintenance):** Build and run the GTK app on Linux; fix build and runtime regressions. Check fractional scaling and pointer interactions using demo. No new GTK design pass is planned.
- **Shared device work:** Find a safe readback for the initial SMART arming state. Verify adjustable HPF and visual EQ changes on hardware. Check whether analogue mixer mute should also update the hardware input mute.

## Protocol questions

- Confirm direct playback routing codes for HP1 before changing mappings (audible test, with permission).
- EQ band records, HPF and phase can be read back; the whole-EQ switch, per-band enable and polarity still rely on host state.

## Parked

- Manual monitor correction and RoomTune. Measurement would require a calibrated mic, permission to emit test signals, and safeguards for restoring levels and muting.
- Support for devices other than the iD2 MK3. Other models are untested.

See [PARITY.md](PARITY.md) for current differences from iD Control. Request-5 standalone flash operations and DFU/firmware updates are explicitly out of scope.
