# iD2 MK3 feature parity

The native macOS app is the priority. Linux GTK receives fixes, but does not have to match the native app feature for feature. The [README](../README.md) and [LINUX.md](LINUX.md) list the available controls. Implemented does not mean hardware-verified; see the [roadmap](ROADMAP.md) for pending checks.

## Platform differences

| Workflow | Native macOS | Linux GTK |
|---|---|---|
| Mixer presets | File menu Save/Open; recall preserves listening levels, monitor/output mutes, Dim, 48V and speaker selection. | No preset menu. |
| Mix A/B audition | Hold Solo on the mix master to audition the mix, release to restore. | Manual monitor source selection. |
| Reference level | Adjustable monitor reference level and engagement. | Engagement only. |
| Output routing | Separate L/R routing and direct Host 1+2 for headphones. | Stereo-pair routing; a more limited choice of direct sources. |
| Fader input | Option-scroll for fine adjustment; no click-to-jump or wheel preference. | Preferences for click-to-jump, wheel targets, hold key and step size. |
| Sample rate and clock | CoreAudio. | PipeWire and ALSA, respectively. |

## Open gaps with Audient iD Control

- **Mixing:** No per-parameter stereo links or source-channel solo in cue mixes. Analogue strip mute silences mixer sends; it does not switch the hardware input mute. Reverb send level has no separate bypass that retains the level.
- **Monitoring:** Output meters can detach, but the Console and monitor controls remain in the main window. No manual monitor correction or RoomTune. Faders intentionally do not reset on double-click, to avoid abrupt level jumps.
- **Input processing:** No instrument-socket awareness or explicit frequency-band editor for variable phase. Some vendor EQ parameter ranges do not match; confirm the device semantics before changing them.
- **SmartGain:** The apps follow runs and results. The initial hardware arming state still needs safe readback. Setup changes apply immediately rather than through a Save/discard transaction.
- **Device and app controls:** No software FN trigger, FN assignment for ALT speaker switching, or restore-app-defaults action. Reconnect recall is host-side and is not standalone flash recall. Standalone save/load/reset and firmware updates are intentionally unsupported.

Compare with Audient's [Mixer](https://docs.audient.com/id2/id-control-mixer/), [Monitor & Mixes](https://docs.audient.com/id2/monitor-control-mixes/), [Settings & Routing](https://docs.audient.com/id2/settings-routing/), [Smartgain](https://docs.audient.com/id2/smartgain/) and [RoomTune](https://docs.audient.com/id2/roomtune-monitor-correction/) documentation. Any audible verification requires permission; demo does not validate live writes or the host audio stack.
