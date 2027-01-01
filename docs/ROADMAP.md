# Roadmap

## Done
- Vendor control transport (no kernel module, no audio interruption), change queue, meters.
- GTK4 panel: monitor, output routing (incl. headphone source), loopback, mic preamps, device info.
- Read-only by default (`IDMIX_ENABLE_WRITES=1` enables writes).
- Linux and macOS install scripts. On macOS, USB reads work with Apple's audio driver;
  sample rate and clock source are set through CoreAudio.
- Hardware-verified on an iD2 MK3: reads of all panel controls; writes + restore of
  meter source, monitor mute, dim amount (dB encoding), headphone routing; mixer coefficient
  and master readback.

## Next
1. ~~Mixer page~~ done for Main / Mix A / Mix B: fader, pan, mute, solo (Main), stereo link,
   pair names, Mix A/B masters; mute/solo/link/names saved per device (`<serial>.mixer`) and
   adopted on connect where they match the device. Solos are cleared on quit.
   ~~Reverb~~ done: per-pair reverb sends (post-pan, follow Main) and decay/damping/blend,
   verified on hardware via meters (send bus level, tail length vs decay).
   Design pass (later, with the design skills): the rename pencil doesn't need its own spot on
   every row; meter bars are squeezed narrow.
   Smartgain overlay: functional now; style it in the design pass.
2. ~~Sync dialog on connect~~ done: settings saved per serial in `~/.config/idmix/`; on
   connect a differing state asks Restore / Keep iD2 / Don't sync. Levels and 48V never sync.
   Mute, solo and channel names join the saved state once the mixer is editable.
3. **Recall after power-up**: without Audient's software the iD2 boots from its stored
   standalone state (docs: Hardware Controls → Standalone Mode), so live changes are lost on
   power-off. idmix restores its saved state on connect through the sync dialog (2).
   Saving to the device's standalone state (flash, request 5) stays out.
5. **Verify writes through the app itself** with `IDMIX_ENABLE_WRITES=1` (same encodings as the probe).
6. ~~Talkback, compressor, Record FX, trim, processing order~~ done (mic inputs 1–2; verified with a mic).
   ~~Smartgain~~ done and tested in the app (run, "Undo last run", remembered selection, live
   progress, result message). Undo returns to the gain before the *last* run, not to 0.
   ~~Input high-pass filter~~ done (fixed 100 Hz as in iD Control; verified by humming via probe).
7. ~~Input EQ~~ done (`crates/idmix/src/eq.rs`): 4 bands per mic input, saved in `<serial>.eq`
   (verified after restart), uploaded only while the EQ switch is on (starts off each session;
   the iD2 can't report its EQ). Verified by spectrum: a +6 dB bell at 105 Hz (Q 2) raised a
   113 Hz hum by +5.0…+5.9 dB (theory +5.8 dB) across three on/off pairs.
   User feedback: the EQ should be visual (a response curve with draggable band points, like
   iD Control) rather than sliders. Do this before or with the design pass.
8. **Next: variable phase and polarity** (slot 1 all-pass; `dsp::apf_payloads` ready, untested
   on hardware). Then processing for the optical inputs.
9. **Packaging**: README screenshots, AUR package, then Flathub. (Published: github.com/hanstammiste/idmix; the full dev history stays on the local branch `history-private`.)

## Next session
- The native macOS app has a SwiftUI Console with Pre and FX panels, a Signal map, Settings and a separate Output Meters window. It shares the Rust mixer and EQ model with GTK. `sh platform/macos/app/build.sh` installs `~/Applications/idmix-native.app` (read-only by default); Linux keeps GTK.
- The native app has mixer preset Save/Open, Reference Level, Mix A/B audition, mono L/R routing and direct computer playback to headphones. Configurable fader click and scroll behaviour has not been ported; monitor correction and RoomTune are parked. See `docs/PARITY.md`.
- Verify native pointer, menu and appearance behaviour, then verify Mix A/B audition, Reference Level, preset restore, sample rate and clock switching on hardware with permission.
- After the native app is confirmed in use: switch `platform/macos/install.sh` and README to the native app and drop the GTK macOS glue. README still describes GTK on macOS.
- Build and start the app on Linux: the GUI has not been compiled there since the macOS port (only idmix-core was cross-checked).
- Parity quick win 6 is complete: Trim is always shown in Pre and a tooltip explains Gain, Trim and headroom. Pan and knobs reset with Alt+double-click on release; Alt-drag changes nothing and desktop bindings take priority. All faders (sends, masters, outputs, monitor) have no reset because they have no established safe default.
- SmartGain's initial hardware SMART arming state still needs a safe readback mapping; named selection, bulk selection and result counts are implemented.
- Parity with the vendor app is tracked in `docs/PARITY.md` (feature table, quick wins, what needs device writes).
- Console page is the Mixer too: the input row follows the selected mix (Main / A / B / Reverb
  sends, selector at the right), outputs and monitor rows below. First version for Stelf's
  feedback.  Rows grow with the window; the fader taper is console-like (0 dB at 80 % of the travel).
  Pointer gestures (drag, click-to-jump setting, reverb knob, pan bar) were never exercised by a
  human or tool; check them on the real window first. Loopback has routing only (no fader/mute).
- Inputs row: fixed-width strips, horizontal scroll; Pre N and FX open as inline panels (FX ~924 px
  wide, one panel for a stereo-linked Dig pair, copy L→R on link). Device page: wheel on faders
  (always / hold a key, Large-Medium-Fine steps on an exact dB grid). Not yet tried with a real mouse.
- HPF cutoff is adjustable (20-250 Hz, per mic input, popover next to the HPF chip); stored in
  the `.state` file (`255 <input> 0 <i16 hex>`), untested on the device.
- EQ redesigned in the FabFilter Pro-Q 4 style (dark graph, range selector, per-band enable,
  right-click menu, type-in band editor, phase panel with response curve); gain is now ±12 dB
  (GitHub issue 1), untested on the device. Maybe later: piano strip under the graph.
- Other MK3 models (iD1, iD2+, iD4, iD8…): a per-model device table (USB IDs, channel counts,
  features) from the research; label them untested.
- Design review (impeccable finish reviewer) after Stelf's feedback. README has demo screenshots
  (`docs/screenshots/`); retake them after big layout changes.
- Real-mouse checklist (code-reviewed and driven by synthetic signals only): click on a fader cap edge
  with click-to-jump on/off; double-click vs drag on knobs and EQ nodes; Shift pressed mid-drag;
  right-click menu on an EQ node; wheel gating with the key held/not held (the row should scroll
  instead); releasing the 48V hold outside its button.
- Check layouts at fractional display scaling.

## Goal: parity with iD Control, clean-room
Everything iD Control does for the iD2, implemented from scratch: no Audient code, binaries,
icons, images or doc text in the repo. Decompiled research stays private (`~/audient-re/`) and is
used only to learn the protocol. Checklist against the documentation sections:
- [x] Monitor control & mixes (monitor, dim, mono/MS, reference level, talkback, outputs, routing)
- [x] Mixer (Main / Mix A / Mix B, pan, mute, solo, link, names, masters, Comfort Reverb)
- [x] Audio loopback
- [x] Smartgain, with a full-window overlay: countdown, measuring, results, Keep / Undo /
  Retry failed / Retry all (also for runs started with the SMART button)
- [x] Inputs: gain, 48V, ORBIT, HMX, LIFT, trim, HPF, compressor, EQ (4 bands), Record FX, order
- [x] Inputs: variable phase and polarity (slot 1 all-pass). Verified by humming: polarity flips
  the 2nd-harmonic phase by ~180°, phase 90° shifts it +27…36° (predicted +34°), level unchanged.
  Note: the decompiled coefficient formula, taken literally, tunes the filter 2π too high and
  was unstable at phase 180 on hardware; idmix uses the displayed RC corner frequency instead.
- [x] Inputs: processing for the optical inputs (Console, per Dig strip: compressor, order, Record FX, 4-band
  EQ for Dig 1–8; writes verified on the device, untested with an optical signal)
- [x] Settings: FN assignment, global mute, optical mode, front meters, clock source, sample rate
- [x] Settings: Volume Recall (switch; on connect idmix restores its saved monitor level, up or
  down, as the vendor app does; it also re-enables the flag if the iD2 booted with it off)
- [x] Metering: output meters (Main, ALT, phones) also in a separate window (header button)
- [ ] Parked: manual monitor correction and RoomTune. Plan if resumed: (1) output correction
  upload (unit 8: 24 bands per speaker, trim, delay, bypass; profiles kept host-side) = manual
  correction with the EQ graph; (2) import filters exported by REW; (3) only then our own
  sweep measurement + filter fitting. Needs a measurement mic with a calibration file; the
  vendor's RM1 calibration comes from their server and isn't usable.
- [x] Visual EQ: response curve, draggable band points (frequency/gain). To do: change Q by
  Shift + vertical drag and by the mouse wheel over a point.

## Open questions
- EQ band records (unit 7, ch = input, cs 6 = HPF, 7 = phase filter, 10-13 = user bands; 8 bytes:
  type u16, freq u16, gain i16 /256, Q u16 /256) read back with GET, and all four user bands and the
  HPF cutoff matched idmix's saved files exactly (read-only probe, MK3 only). Phase filter off reads
  as type 11. Still unknown: whether the whole-EQ switch changes the records (it lives in the
  coefficients), and where polarity is stored. idmix now reads bands, HPF cutoff and phase from the
  device on connect; differences from its saved copy go through the sync-on-connect dialog.
  Host-only still: whole-EQ switch, per-band enable, polarity, mixer names/link choice, compressor
  last mix.
- HP1 "Virtual Thru": idmix uses router codes 12/14/16 for Virtual Thru 1+2/3+4/5+6; another
  open-source MK3 app maps Virtual Thru to codes 0x0A-0x0F (10-15). Needs an audible test with the
  owner before changing anything. Main = 0x2B for HP1 and 0x27 for Main out agree.
- `ENT_SYSTEM` (unit 0): cs 0 reads 1 (boot finished) and cs 12 reads 1 (host online) on an iD2 MK3.
  Another app writes cs 12 = 1 on connect and waits for cs 0 != 0. idmix does neither.
- Docs: muting an analogue input in iD Control pulses its hardware button, so mixer mute for
  inputs 1–2 may be the input mute (1, a, 1) rather than a −128 dB send. Verify.
- Docs give Dim Amount −12…0 dB (default −10); the tested unit reads −15 dB.
- A control-channel failure (EPROTO on every request) once required reconnecting the iD2. Cause unknown.

## Never
- Request 5 commands (save/load boot state, reset, erase, reboot) and anything DFU/firmware.

## Testing notes
- Writes only with `IDMIX_ENABLE_WRITES=1`; every write is logged to stderr with a timestamp.
- From the repository root, run `target/debug/idmix 2>/tmp/idmix.log`; only one copy runs at a time
  (GTK single instance), so close the desktop window before starting a test copy.
- Hardware tests: `target/debug/examples/probe` (`get`, `set`, `meters`, `changes`, `hpf`, `bell`).
- Always start the app after a change before committing (a startup panic once slipped through).
