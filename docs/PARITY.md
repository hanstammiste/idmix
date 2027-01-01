# iD2 MK3 feature parity

The macOS and Linux apps aim for feature parity while fitting their own desktops. The [README](../README.md) and [LINUX.md](LINUX.md) list available controls. Implemented does not mean hardware-verified; see the [roadmap](ROADMAP.md) for pending checks.

## macOS and Linux coverage

| Area | Workflows on both platforms |
|---|---|
| Session | Read-only by default, opt-in writes, isolated demo, reconnect comparison with restore/keep/skip choices, device info and update checks. |
| Mixing | Main, Mix A/B and reverb sends; levels, pan, channel mute, Main solo, stereo links, custom names, mix masters and hold-to-audition A/B. |
| Presets | Named mixer Save/Open and overwrite confirmation. Recall preserves listening levels, monitor/output mutes, Dim, 48V and speaker selection and does not newly route a physical output directly from Host playback. |
| Monitoring and routing | Dim amount, mono and mid/side, talkback source, ALT speakers, reference level adjustment and engagement, separate physical output L/R, direct Host 1+2 to headphones, and paired Loopback routing. |
| Meters and signal map | Detachable output meters, monitor peak readout, selectable 12-second level history, meter thresholds and colours, and a signal map that opens the corresponding Console control. |
| Analysis | idlyser, Vector Scope and Spectroscope; Loopback or Mic input, undo monitor level, dropped samples and OVR counters, loudness reset, note cursor, and compatible analysis settings presets. |
| Input processing | Gain and trim, hold-to-enable 48V, HMX/LIFT and impedance, HPF, polarity and variable phase, visual EQ, compressor, FX order and Record FX. |
| SmartGain | Input selection, target and timing, start/stop, run and result display and undo. |
| Device and app settings | Optical mode, sample rate, clock source, FN assignment, front-panel meter and volume recall, light/dark/system appearance and navigation labels. |

## Platform differences

- **Analysis capture:** macOS uses Core Audio with microphone permission. Linux uses PipeWire and requires the iD2's Pro Audio profile to select the numbered input pair. Linux reports gaps of unknown size separately rather than counting them as one missing sample. Neither app records or sends audio. Linux live capture on an iD2 is not yet hardware-verified.
- **Interaction and appearance:** Fine adjustment is Option-scroll on macOS and Alt-scroll on Linux. GTK also has click-to-jump and wheel preferences. Native window chrome, desktop glass and the look of the monitor level control are platform-specific.
- **Sample rate and clock:** macOS uses CoreAudio; Linux uses PipeWire and ALSA.
- **Demo presets:** Linux lets you try Save and Open in memory. They disappear when the demo closes and do not read or write your presets.

## Open gaps with Audient iD Control

- **Mixing:** No per-parameter stereo links or source-channel solo in cue mixes. Analogue strip mute silences mixer sends; it does not switch the hardware input mute. Reverb send level has no separate bypass that retains the level.
- **Monitoring:** Output meters can detach, but the Console and monitor controls remain in the main window. No manual monitor correction or RoomTune. Faders intentionally do not reset on double-click, to avoid abrupt level jumps.
- **Input processing:** No instrument-socket awareness or explicit frequency-band editor for variable phase. Some vendor EQ parameter ranges do not match; confirm the device semantics before changing them.
- **SmartGain:** The apps follow runs and results. The initial hardware arming state still needs safe readback. Setup changes apply immediately rather than through a Save/discard transaction.
- **Device and app controls:** No software FN trigger, FN assignment for ALT speaker switching, or restore-app-defaults action. Reconnect recall is host-side and is not standalone flash recall. Standalone save/load/reset and firmware updates are intentionally unsupported.

Compare with Audient's [Mixer](https://docs.audient.com/id2/id-control-mixer/), [Monitor & Mixes](https://docs.audient.com/id2/monitor-control-mixes/), [Settings & Routing](https://docs.audient.com/id2/settings-routing/), [Smartgain](https://docs.audient.com/id2/smartgain/) and [RoomTune](https://docs.audient.com/id2/roomtune-monitor-correction/) documentation. Any audible verification requires permission; demo does not validate live writes or the host audio stack.
