# iD2 native-app parity audit

Source/documentation audit, 2026-12-13, updated after demo-only window verification of quick wins 1–7. No hardware, PipeWire, ALSA or existing saved files were accessed. Rows are ordered by practical priority within each group: safety/core gaps first, then workflow, then covered baseline. **DONE** means implemented, not newly hardware-tested; demo verification is noted in the quick wins below. **PARTIAL** identifies the missing part. Effort S/M/L is an estimate for the remaining work; — means no parity work. Risk describes operating the proposed feature, not this research: **none** = host-only/existing meter stream; **read-only** = device queries; **write** = device/audio-state changes (which may be audible). Existing write gates and permission rules still apply.

## Evidence and scope

Official pages fetched individually with `read`: [Overview][O], [Quick start][Q], [Getting started][G], [Hardware controls][H], [Connections][C], [Digital I/O][D], [Mixer][M], [Monitor/mixes][N], [RoomTune][R], [Manual correction][E], [Metering][V], [Settings/routing][S], [Smartgain][A], [Loopback][L], [Troubleshooting][T], [Specifications][P], [Glossary][Y]. `/id2/` and `/quick-start/` returned 404; the published pages are `/overview/` and `/quick-start-guide/`. Only documentation text, not images or vendor code, was used. Entries below paraphrase, rather than reproduce, the documentation.

Repository evidence: `AGENTS.md`, `PRODUCT.md`, `docs/ROADMAP.md`, `docs/PROTOCOL.md`; `crates/idmix-core/src/{controls,session,state,dsp}.rs`; `crates/idmix/src/{main,mixer,eq,dynamics,smartgain,strip_controls,prefs,level_history}.rs`. UI was changing concurrently: line numbers are deliberately avoided; use the named files/functions. The merged UI now includes the detached output-meter window; its moving bars, close/dock and reopen behaviour were verified in demo.

## Missing in the Mixer

| Feature | Official behaviour | idmix status | Effort | Risk to device |
|---|---|---|---|---|
| Per-parameter stereo links [M] | Stereo pairs link preamp, tone, ORBIT, DSP and sends; individual link icons let each parameter remain independent. | **PARTIAL** — `mixer::set_link` shares fader/mute/send; digital pairs mirror processing as a block. Mic processing stays separate; no parameter-specific link/unlink choices. | L | write |
| Hardware-consistent analogue mixer mute [M,H] | Muting an analogue Mixer strip pulses the corresponding input button. | **PARTIAL** — strip M only silences send coefficients; separate Pre/FX Input mute uses `Ctl::InMute`. No shared hardware-mute indication/behaviour. Verify intended semantics before changing it. | M | write |
| Cue-mix audition [N] | Mix A/B Solo auditions that mix at the monitor output, including while its panel is collapsed. | **MISSING** — no bus Solo; `MonitorSource` can manually select A/B but is not a reversible audition action. | S | write |
| Channel solo in cue mixes [M] | Fader/Pan/Mute/Solo are described for building monitor mixes; bus audition is separately documented. | **PARTIAL** — source-channel Solo exists only in Main (`mixer.rs`); no A/B channel Solo. Docs do not fully specify cue-channel solo scope, so distinguish it from the explicit bus-Solo gap above. | M | write |
| Independent mono channel names [M] | Double-click each channel name to rename its source. | **DONE** — independent mono names coexist with stereo-pair names in host storage; renamed mic inputs also appear in Smartgain. | — | none |
| Mixer Sidebar display options [M] | Global Input Settings / DSP / Sends / Faders visibility; collapsible sidebar. | **MISSING** — per-strip Pre/FX panels exist, but no mixer-wide display switches/sidebar. | M | none |
| Alt-click fader [M] | Return a channel fader to 0 dB. | **DONE** — Alt+double-click resets Main/A/B/reverb sends and mix masters to 0 dB through the normal value-change path. Reset waits for the second release; Alt-drag does not jump or change values. Desktop Alt+mouse bindings take priority. Output/monitor faders deliberately have no reset: no established safe default. | — | write |
| Alt-click pan [M] | Reset pan to its default. | **DONE** for mono pan — double-click or Alt+double-click centres it on release; knobs likewise return to their own defaults. Alt-drag does not change values. Stereo strips still have no pan/balance control. | — | write |
| Reverb channel enable [M] | Separate channel reverb enable and send amount; bypass without losing amount. | **PARTIAL** — per-pair/mono send amount exists; no explicit send-enable switch retaining its amount. | S | write |
| Reverb editor/display [M] | Return minimised initially; expandable settings/full editor; Decay short–long, Damping 0–100%, Blend early–late. | **PARTIAL** — send bus/return and all three parameters exist; no minimise/full-editor modes; Damping exposed as Hz, not documented percentage. Mapping percentage requires evidence, not relabelling Hz. | M | write |
| Three monitor mixes [M,N] | Main plus independent A/B channel balances, master levels and automatic session recall. | **DONE** — `mixer.rs`, Console mix selector, A/B masters and per-device `.mixer` persistence. | — | write |
| Channel fader/pan/mute [M] | −128…+6 dB faders, pan, mute; monitor balance independent of recording gain. | **DONE** — `mixer::Strip`, coefficient compilation, mono pan and stereo faders. | — | write |
| Stereo grouping [M] | Fixed sequential pairs; shared fader, stereo meters, mute and solo; Virtual channels stereo by default; return to mono. | **DONE** for basic grouping — `mixer::pair/set_link`; parameter-link gap above. | — | write |
| Inputs and playback channels [M,D] | 2 analogue, rate/mode-dependent digital channels, 3 stereo Virtual pairs, stereo reverb return. | **DONE** — controls inventory and `follow_optical`/`Mixer::set_optical`. | — | read-only |
| Comfort Reverb engine [M,L] | Post-pan sends, stereo return usable in Main/A/B; dry ordinary recording, wet mix recordable via Loopback. | **DONE** — reverb bus follows Main pan, returns in mixes; `reverb_group`, loopback routing. | — | write |

## Monitor/Outputs

| Feature | Official behaviour | idmix status | Effort | Risk to device |
|---|---|---|---|---|
| Actual Main/ALT speaker selection [H,N] | Mutually exclusive speaker selection, Main default; preserve ordinary routing. | **MISSING** — separate output gain/mute/routes are not an active Main/ALT selector. `MonitorSource` chooses a mix, not a speaker destination. | M | write |
| Reference-level value [N,S] | Store calibrated −128…0 dB monitor level; engage in software or FN. | **PARTIAL** — `Ctl::Reference` toggles engagement, but no stored reference-value control/editor/capture action. | M | write |
| Manual monitor correction EQ [E] | Main/ALT profiles; choose L/R; up to 20 bands, fixed shelves plus added parametrics; frequency/gain/Q, per-band bypass. | **MISSING** — input EQ is not output correction; no output-correction backend/editor. Roadmap parks it. No measurement mic required for manual entry. | L | write |
| Speaker alignment [E,R] | Correction profile includes independent speaker Trim and Delay. | **MISSING** — no output-correction trim/delay controls. Ordinary output volume is not equivalent profile trim. | M | write |
| Monitor profiles and bypass [E,R] | Named profiles assigned independently to Main/ALT, list selection, whole-profile on/off bypasses filtering and trim; up to 32 on device. | **MISSING** — only FN assignment code exists. Host profile storage/live upload can be safe-policy compatible; device profile persistence needs protocol/safety review and must not use request 5. | L | write |
| Monitor Reference view/window [N] | Dedicated larger monitoring view, same state as Mixer panel; detach, Show Expanded, Close & Dock. | **PARTIAL** — Console has monitor controls, not a dedicated/detachable Monitor Reference view. | M | none |
| Dedicated Metering view/window [V] | Main/ALT/HP1 output meters; separate window with raise/re-dock actions. | **DONE** — Console's Output meters button opens/raises a reusable six-bar window; Close & Dock and window close hide it cleanly. Uses the existing meter stream. | — | none |
| Mix Histographs [N] | Expanded mix has Volume, Solo, stereo meters and Histograph. | **PARTIAL** — `level_history.rs` provides one selectable Main output/Main mix/A/B/Phones history; not an individual history embedded in each mix panel. No need to invent a new meter stream. | S | none |
| Monitor level, mute, dim [H,N] | Monitor level; mute; adjustable −12…0 dB dim, default −10. | **DONE** — `monitor_row`, `Ctl::{MonitorVolume,MonitorMute,Dim,DimAmount}`. Roadmap notes device readback outside documented dim range; retain honest readback. | — | write |
| Mono and M/S [H,S] | Left/Centre/Right mono, M/S centre cancellation; M/S also indicates Mono active. | **PARTIAL** — switches/mode present; UI bindings reflect separate values rather than explicitly enforcing the documented M/S→Mono indication. Needs readback-semantics check, not an assumed extra write. | S | read-only |
| Talkback [H,S] | Choose any device input or None; latching on/off; dims monitors automatically. | **DONE** — `TalkbackSource`, `TalkbackOn`, monitor settings; protocol notes hardware dim/source timing. | — | write |
| Talkback source marker [S] | Icon on assigned input's channel header. | **DONE** — text badge follows the assigned input, including linked strips. | — | none |
| HP1 level/mute [H,N] | −128…0 dB, one independent path shared by both headphone sockets. | **DONE** — Phones output fader/mute uses output record 4. | — | write |
| HP1 source [N] | Main/A/B or Host computer 1+2 direct; cue mixes bypass main monitor mute/dim/mono/MS. | **PARTIAL** — Main/A/B offered; direct choice is labelled Virtual Thru 5+6, not documented Host 1+2. Routing code discrepancy is already an open question; do not silently change codes without approved audible verification. | M | write |
| Volume Recall [N] | Host restores previous monitor level after power-up; unavailable standalone. | **DONE** — `session::recall_volume`, saved monitor value and Volume Recall switch; obeys writes gate. | — | write |

## Inputs/DSP

| Feature | Official behaviour | idmix status | Effort | Risk to device |
|---|---|---|---|---|
| High-rate availability [D,M] | EQ, Compressor and Comfort Reverb unavailable above 96 kHz. | **DONE (UI)** — processing panels/order/Record FX and reverb controls disable above 96 kHz with explanatory tooltips and re-enable at supported rates. No extra device operation. | — | none |
| EQ parameter coverage [M] | Four bands: low/high shelves and two parametrics; frequency/gain/Q, ±6 dB, documented Q 0.01…1/default .707; expanded editor. | **PARTIAL** — visual four-band editor/bypass/order present and ±12 dB exceeds official gain range; Q editor clamps .5…12, excluding documented .01…<.5. Confirm doc/protocol Q semantics before widening. | M | write |
| Variable Phase controls [M] | Independent variable-phase filter over a user-selected frequency band, separate polarity inversion. | **PARTIAL** — phase enable, angle, first/second order and graph exist in `eq::phase_editor`; no explicit frequency-band editor as described. Exact official parameter bounds are not documented. | M | write |
| Instrument/line-aware input UI [H,M,P] | JFET takes over Input 1; ORBIT not applicable to JFET; 48V unavailable there; line gain range −10…65 versus mic/instrument 0…75. | **PARTIAL** — physical switching is hardware; UI always exposes 0…75 gain, 48V and ORBIT and has no JFET/source awareness. Do not claim software can detect socket state without finding its readback. | M | read-only |
| Preamp Trim visibility/help [M,S] | Show Preamp Trim setting, hidden initially; 0…15 dB; first-use explanation/Confirm/Do not show again. | **DONE** for visibility/help — Pre's Show trim toggle preserves the initially hidden state and changes visibility only, never its value. Its tooltip explains analogue Gain, digital Trim and clipping headroom before use; no interrupting confirmation or persistent dismissal is needed for this tooltip. | — | none |
| Input gain/phantom [H,M] | Per-mic gain and +48 V, mirrored hardware/software. | **DONE** — `channel_panel`, `Ctl::{Gain,Phantom}`; idmix additionally requires configurable hold-to-enable. JFET availability gap above. | — | write |
| Tone Suite [H,M] | HMX, LIFT, combined GLOW with coherent status; ORBIT Vintage/Smooth/Punch. | **DONE** — `channel_panel` and `Ui::apply`; model/source applicability caveat above. | — | write |
| HPF [M] | Analogue high-pass on/off, fixed cutoff. | **DONE** — HPF switch; idmix additionally offers 20…250 Hz cutoff. Added cutoff remains hardware-unverified per roadmap. | — | write |
| Polarity [M] | Independent 180° inversion, can coexist with variable phase. | **DONE** — `Eq` polarity and phase state/upload. | — | write |
| Compressor [M] | Attack/release/threshold, 2/4/8/16 ratios, makeup, bypass, expanded editing. | **DONE** — `dynamics::panel`, wet/dry mix and transfer graph; no need to duplicate a separate popout merely for DSP access. | — | write |
| EQ/comp order and Record FX [M] | Swap processor order; monitor-only processing or processed DAW capture. | **DONE** — `processing`, `Ctl::{DspOrder,RecordFx}`, analogue and optical input processing. | — | write |
| Smartgain measurement [A] | Analogue/JFET only; select inputs, countdown, timed run; per-channel result, Finish/Cancel, Retry Failed/All, remembered selection. | **DONE** core — `smartgain.rs`, `follow_smartgain`, Keep/Undo/Retry; hardware-started runs also followed. Selection retained in session. | — | write |
| Smartgain selection/results polish [A] | Named input grid, Select All/Clear All, Assigned/Successful/Unsuccessful/Unassigned counts; opens when SMART first enters arming mode. | **PARTIAL** — custom input names, Select All/Clear All, selection counts and four result counts implemented and demo-verified. Initial hardware SMART arming entry remains unhandled; follower opens on running status. | S | none |
| Smartgain setup transaction [A] | Targets Safe −18/Standard −12/Impact −9/Hot −6; 3/5/10/20/30-second duration and countdown/off; Save commits, closing discards. | **PARTIAL** — all numeric choices exist; settings send immediately, no staged Save/discard setup transaction. | M | write |

## Settings/Routing

| Feature | Official behaviour | idmix status | Effort | Risk to device |
|---|---|---|---|---|
| Virtual Thru loudness guard [S] | Warn before direct Host routing; Continue applies, Cancel leaves unchanged. | **DONE** — physical output routing warns before Virtual Thru; Cancel preserves the route and confirmation applies both channels. | — | none |
| Mono routing matrix [S] | Stereo destination pairs by default; Mono view permits separate L/R sources. | **PARTIAL** — core has per-destination `Route(u8)`, UI writes source/source+1 pairs only. | M | write |
| Full Virtual Thru choice per output [S] | Route any of three stereo Virtual pairs to physical outputs. | **PARTIAL** — Main offers only 1+2, ALT only 3+4, HP1 only 5+6; source code uncertainty also noted in roadmap. | M | write |
| Loopback remembered Virtual pair [L] | Choose virtual pair even while Main/A/B active; used next time Virtual Thru is selected. | **DONE** — separate Virtual-pair selector retains its host preference while Main/A/B is active; Virtual Thru restores it. | — | none |
| Loopback source marker [L] | Loopback icon on selected Virtual channel pair only in Virtual Thru mode; follows pair changes. | **DONE** — Loopback text badge follows the active Virtual pair and disappears in Main/A/B mode. | — | none |
| Loopback semantics/safety help [L,T] | Main is post monitor level/mute/dim/mono/correction; A/B independent; Virtual Thru bypasses mixer; feedback warning. | **DONE** — Console explains Main's post-monitor behaviour, A/B independence, Virtual Thru bypass and feedback avoidance. | — | none |
| Correction routing warning [S] | Warn when Main source assigned to ALT with profiles: both use source's correction. | **MISSING** — no confirmation; implement alongside correction/source semantics, not an unsupported unconditional warning. | S | none |
| Sample rate and clock [D] | Status plus controls for six rates, Internal/Digital 1; double-click status opens Settings. | **DONE** — Settings selectors and header status button; a single click opens Settings. Rates use PipeWire, clock uses ALSA; demo changes remain simulated. | — | none |
| Optical format/channel limits [D] | ADAT 8/4/2 by rate; S/PDIF stereo, unsupported ≥96 kHz; lock status. | **DONE** — `optical_channels`, optical format/clock/lock controls; unavailable channels hidden. | — | write |
| Basic output and Loopback routing [S,L] | Main/ALT/HP1 destinations; Main/A/B or direct playback; Loopback at capture 11+12. | **DONE** within restricted choices above — Console Outputs, `route_choices`, protocol/control map. | — | write |
| Global Mute enable [H,S] | Enable/disable wheel-press Global Mute; report current muted state. | **DONE** — Device switch and active-state row. | — | write |

## App/Window (presets, shortcuts, windows)

| Feature | Official behaviour | idmix status | Effort | Risk to device |
|---|---|---|---|---|
| Mixer preset Save/Open [M] | Named saved configurations, selectable later through application menu. | **PARTIAL** — automatic single per-device `.state/.mixer/.eq` and connect sync are not user-managed presets; no Open/Save or file chooser. Save alone host-only; loading changes audio state. | M | write |
| Restore Default [M] | Confirm before restoring default application configuration. | **MISSING** — no reset action/dialog. Must distinguish host/app defaults from forbidden device/standalone reset; do not implement via request 5. | M | write |
| Detach/redock Mixer [M] | Separate Mixer window; Show Expanded raises it, Close & Dock returns it. | **MISSING** — Console stays in main window. Dedicated monitor/meter windows are listed above. | M | none |
| Navigation collapse [M] | Mixer/Monitor/Metering navigation collapses to icons. | **MISSING** as that layout — idmix uses Console/Signal map/Device tabs; no collapsible side navigation. Design difference, not an audio-capability blocker. | S | none |
| Application menu/About [M] | Open, Save, Restore Default, Close, Quit; About shows app version/copyright. | **PARTIAL** — menu provides About (version, licence and unofficial/model disclaimer) and Quit; preset Open/Save and Restore Default remain absent. | S | none |
| Keyboard shortcuts [M] | macOS Cmd O/S/W/Q, Cmd H and Opt-Cmd-H; Windows Ctrl-H and Alt-Ctrl-H hiding. | **MISSING** — no app accelerators. Use Linux desktop equivalents for Open/Save/Close/Quit; hiding other applications is platform-specific, not required audio parity. Preset recall still needs write gating. | S | none |
| Resize/scroll and connected state [M] | Resizable window, horizontal/vertical overflow; hardware/software state synchronised; one device controlled at a time; Mixer opens initially. | **DONE** — Console default, scrolling panels, change queue, session worker and per-device sync. | — | read-only |
| Smartgain launch location [A] | App-header Smartgain button. | **DONE** — global header SmartGain button opens the overlay from every page. | — | none |

## Hardware-button integration

Hardware-native actions need not be reimplemented by the app; the parity question is whether software can configure them and truthfully follows their state.

| Feature | Official behaviour | idmix status | Effort | Risk to device |
|---|---|---|---|---|
| FN ALT assignment [H] | FN can toggle active Main/ALT speaker destination. | **MISSING** — `FN_ASSIGNMENTS` lacks ALT selection. Finding a safe correct register encoding is required. | M | write |
| Software FN control/menu [H,N] | Linked on-screen FN activates assigned action and offers assignment menu in monitor panel. | **PARTIAL** — Device has assignment selector, no software FN action or monitor-panel menu. | S | write |
| FN monitor correction [H] | FN enables/disables current correction profile. | **PARTIAL** — assignment word offered, but no correction state/profile UI/readback; assigning it does not supply correction support. | M | write |
| Other documented FN assignments [H] | Unassigned, Dim, Mono, M/S, Reference, Talkback. | **DONE** assignment choices — `FN_ASSIGNMENTS`; Reference value gap remains. Mute is an additional idmix choice. | — | write |
| Wheel/output buttons [H] | Wheel changes focused level/gain; wheel tap global mute; MAIN/HP focus; hold output 1 s mutes active speaker/HP; LEDs reflect software. | **DONE** hardware-native plus parameter/change-queue readback for exposed volume/mute/gain. Output focus itself is not surfaced as an app state. | — | read-only |
| Input/48V/GLOW buttons [H] | Input focus selects gain; hold input mutes; +48 V follows focused input and rejects JFET; GLOW follows HMX+LIFT. | **DONE** hardware-native with exposed setting readback; mixer-M and JFET-awareness gaps above. No need to emulate LED timing. | — | read-only |
| SMART arming/countdown LEDs [A] | First SMART enters arming/open UI, input press arms, second starts; pulse/steady LEDs reflect state. | **PARTIAL** — firmware handles buttons; app follows runs/results, but initial Smartgain-open/arming state is not handled by inspected `follow_smartgain` (see Inputs). | S | read-only |
| Front-panel meters [H] | Fixed output ladder follows Main/ALT or focused HP; LED ring shows gain/level and brief software changes. | **DONE** hardware-native and `FrontMeterSource` selector; app need not draw a duplicate hardware ladder. ALT-selection gap above. | — | read-only |

## Other

| Feature | Official behaviour | idmix status | Effort | Risk to device |
|---|---|---|---|---|
| RoomTune measurement engine [R] | Stereo room measurement/correction for Main or ALT via RM1 calibration; not ordinary input EQ. | **MISSING** — parked. Requires measurement mic, calibration input and approved audible measurements. An independent calibrated-mic workflow is possible; do not assume Audient's private calibration service is reusable. | L | write |
| RoomTune setup/tutorial [R] | Interface/mic identity check; retry/manual mic entry, after 3 failures optional generic curve; speaker placement tutorial; mic input/48V/signal checks; L/R speaker check; distance cm/in. | **MISSING** — no wizard. First-time guidance mandatory officially; returning users can revisit. Serial data must stay private. | L | write |
| RoomTune measurement flow [R] | Automatic gain/noise ramp to 75 dB SPL; Beginner/Advanced; 26 positions including 3 tutorial points; Spotlight/Radar/Room view, hold-still captures, pause/resume. | **MISSING** — no audio generation/capture/position guidance. Measurement must not run without permission; 75 dB is audible. | L | write |
| RoomTune safety/recovery [R] | Hardware locked except Global Mute; mute pauses; auto-level interruption restores levels/restarts setup; off-centre Retry/Continue; signal/noise/output errors with Retry/Tutorial/Support. | **MISSING** — no calibration lifecycle/rollback. Do not omit these safeguards when adding measurement. | L | write |
| RoomTune results [R] | Measured/predicted/Flat curves, trim/delay, Pre/Post meters; Restart; calculate before Export; name profile, activate and enable it. | **MISSING** — no analysis/results/export. On-device persistence subject to hard-rule review. | L | write |
| Standalone save/reset [H] | File menu saves routing, cue balances/levels, FN and input DSP to device flash; reset clears stored state; power-up recalls it independent of later host sessions. | **NOT POSSIBLE/FORBIDDEN under project rules** — request-5 flash save/load/reset/erase/reboot prohibited. Host reconnect restore is not standalone flash parity. | — | write |
| Firmware update [Q,G] | iD Control may offer firmware update on launch; follow its on-screen flow. Requested docs do not specify update stages/recovery details. | **NOT POSSIBLE/FORBIDDEN** — no DFU/firmware operations. Firmware display is available; optional read-only notices would not be an updater. | — | write |
| Physical I/O and conversion [O,C,P] | 2 combi preamps, 1 JFET takeover, Main/ALT 4 TRS outputs, shared dual-socket HP1, optical input, USB2/USB-C, 32-bit conversion, 44.1…192 kHz. | **DONE — hardware/OS capability**, not missing app features. Gain/routing controls covered above; conversion quality is not software functionality. | — | none |
| Power/security/standalone hardware [G,C] | Bus power or 5 V/1.5 A supplementary power-only ALT USB-C; Kensington slot; power/insufficient-power LED indications; standalone audio. | **DONE — hardware capability**, not controllable app options. Add help only if wanted; cannot create extra sockets or power capacity in software. | — | none |
| Installation/DAW/help [G,Q,T,Y] | ARC registration/vendor installer for supported Windows/macOS, DAW selection, direct-vs-DAW monitoring, cabling/clock/loopback diagnostics and glossary/support. | **PARTIAL / platform-specific** — Linux direct USB and existing docs replace vendor installer/driver; no in-app contextual help/troubleshooting/glossary. ARC/plugins are external services, not idmix DSP gaps. | S | none |
| Extra-model hardware [model links below] | Plus models have additional physical I/O/controls. | **NOT POSSIBLE on iD2 hardware** — do not count extra sockets, HP2, extra mixes, inserts or word-clock output as missing iD2 controls. | — | none |

## Model boundaries

- [iD2+ overview](https://docs.audient.com/id2plus/overview/): still 2 preamps/1 JFET/1 independent headphone path/2 cue mixes, but adds optical output, word-clock output, two hardware insert paths and dedicated DIM/ALT/TALK buttons. These are not iD2 omissions.
- [iD4+ overview](https://docs.audient.com/id4plus/overview/): 4 preamps, 2 JFETs, HP1+HP2 independently controlled, dual optical I/O, four cue mixes, word-clock out and inserts, dedicated DIM/ALT/TALK. These are not iD2 omissions.
- iD1: both `https://docs.audient.com/id1/overview/` and `/iD1/overview/` returned 404; [published family index](https://docs.audient.com/id/) lists desktop iD2/iD2+/iD4+, not iD1. No official iD1 feature comparison could be established from those pages; do not substitute the README's claims for official model specifications.
- All models other than iD2 MK3 remain untested by idmix. The Settings page's generic note about digital-output S/PDIF is inapplicable to the input-only iD2; do not implement imaginary digital outputs.

## Other open-source app: README-only comparison

Source: [1ps3/id-interface README](https://github.com/1ps3/id-interface/blob/main/README.md). These are author claims, not independently tested behaviour. In particular its shortcut table does **not** establish system-wide/global registration.

| Feature | README behaviour | idmix status | Effort | Risk to device |
|---|---|---|---|---|
| Four scenes | Alt+1…4 recall full desk; reselect active scene returns to live working mix. | **MISSING** named scenes; existing automatic state is not scenes. | M | write |
| Compact floating controller | Resizable always-on-top faceplate, C toggle, optional waveform history; main/phones/gain/48V/mute/dim/HPF/meters. | **MISSING** compact mode; normal Console/history already exist. | M | none |
| Theme collection | macOS-native appearance plus nine studio themes. | **MISSING** selectable theme collection; idmix has its own styling, not an audio-parity requirement. | M | none |
| Action shortcuts | M/D/O/T/C and scene keys; Shift fine drag/scroll. | **PARTIAL** fine adjustment exists; no app action/scene shortcuts. **Global shortcuts unverified by README.** | S | write |
| Hot-plug restore guard | Auto restores full session/rate/clock/buffer, excludes 48V/master volume; guards against post-connect rate reset. | **PARTIAL** reconnect worker/saved state/sync policy exist; no ASIO buffer (not Linux), no explicit post-connect sample-rate guard; idmix Volume Recall intentionally differs. | M | write |
| Custom FN actions | Thirteen extra studio actions, including mic/headphone mute, swap, DSP A/B and scene toggles. | **MISSING** custom actions; baseline FN choices present. Claimed register safety is unverified; do not copy private-protocol assumptions. | M | write |
| Hardware flash SAVE/RELOAD | Persist/restore onboard state. | **NOT POSSIBLE/FORBIDDEN** request 5. | — | write |
| Desktop integration | Tray/menu-bar mode, close-to-tray choice, remembered window/compact positions, fullscreen. | **MISSING** app-specific integrations; compositor may provide ordinary fullscreen/tiling. | M | none |
| Update/distribution | Release packages, update badge/check; Linux opens AppImage/deb download; Windows/macOS self-install/restart. | **MISSING** packaged release/update flow; not a firmware updater. | M | none |
| Metering/GR | Claimed 60 Hz peak+RMS, 900-ms holds, hardware compressor reduction. | **PARTIAL** existing 25 Hz meters/history; no demonstrated hardware GR stream/peak+RMS per strip. Do not label smoothing of peak samples true RMS. | M | read-only |
| Correction/soundstage | Claimed 3D view, correction bypass, six-band per-speaker EQ, profile/speaker trim and delay. | **MISSING** output correction/view; six bands is not the official manual's 20-band target. | L | write |
| Other models/platforms | iD1/iD2+/iD4+, Windows/macOS/Linux; optional ADM mode. | **MISSING / out of iD2-Linux scope**; only iD2 MK3 tested here. | L | write |

## Quick wins — S effort, no additional device risk

1. **DONE** — Virtual Thru confirmation/cancel and loopback feedback/post-monitor-level help; both dialog responses verified in demo.
2. **DONE** — EQ/compressor/reverb UI disables above 96 kHz with tooltips and re-enables below; verified at 192/176.4 kHz and 96/48 kHz, without device operations.
3. **DONE** — Talkback and Virtual Thru loopback strip badges; both visible in demo window screenshots and loopback marker follows routing.
4. **DONE** — independent mono channel names and separately remembered inactive loopback Virtual pair; renamed both mic inputs and switched Main/A/Virtual modes in demo. Persistence remains host-only (demo saves no user files).
5. **DONE** — detachable Main/ALT/Phones output meters reuse the existing stream; successive screenshots show movement, and close/dock/reopen verified. Selectable level history already exists.
6. **DONE** — About/menu, status-to-Settings jump and global SmartGain access implemented and demo-verified; Pre's Show trim toggle includes Gain/Trim/headroom help. Preset menu actions are separate gaps above.
7. **DONE** — Smartgain uses custom input names, selection/result counts and Select All/Clear All; demo verified zero/two assigned selections and named successful results. Initial hardware SMART arming entry remains a separate gap above.

Trim/reset verification: a temporary demo-only signal harness checked Show trim with a nonzero value and exercised real GTK pointer events via XTest. With click-to-jump both off and on, Alt-single-click and Alt-drag left sends/pan unchanged; Alt+double-click reset sends/pan, and a knob reset reached the simulated device. A second Alt-click turned into a drag did not reset. The harness was removed. README screenshots were retaken from the compositor as dark 1400×900 demo windows.

Verification boundary: demo UI checks do not verify real host-audio helper failures or hardware behaviour; demo must not reach PipeWire, ALSA or the device.

Alt-click reset, FN actions, scene/preset load and mix audition may be small but are **not no-write operations**. Host-only preset Save could ship separately, but full preset Open/Save needs safe application of writes.

## Needs device writes

- Main/ALT selection and FN ALT assignment; software FN trigger; calibrated reference value/recall.
- Cue-bus audition, cue-channel solos where supported, hardware-consistent analogue mute, per-parameter stereo linking, send bypass.
- Complete mono/stereo routing choices and HP1 Host source, only after approved routing-code verification.
- Preset/scene recall and confirmed app-default restore (never device reset); transactional Smartgain setup application.
- Missing EQ Q range/phase frequency controls once semantics are established; source-aware controls must first find safe readback.
- Live output-correction EQ, trim/delay and bypass; profile activation/upload. Device storage is allowed only if its implementation avoids all forbidden commands.
- Room measurement necessarily changes gain/output/48V and emits sound: needs a suitable calibrated mic and explicit permission, plus calibration rollback/mute safeguards.
- **Never implement** firmware/DFU or request-5 standalone save/load/reset/erase/reboot under current rules, regardless of competing app support.

Skipped: hardware probes, audible checks and protocol experiments; iD1 official docs unavailable at tried URLs. Risk: demo UI verification does not establish unknown write encodings or real host-audio helper behaviour; obtain approval before audible verification.

[O]: https://docs.audient.com/id2/overview/
[Q]: https://docs.audient.com/id2/quick-start-guide/
[G]: https://docs.audient.com/id2/getting-started/
[H]: https://docs.audient.com/id2/hardware-controls-monitoring/
[C]: https://docs.audient.com/id2/connections/
[D]: https://docs.audient.com/id2/digital-io-clocking/
[M]: https://docs.audient.com/id2/id-control-mixer/
[N]: https://docs.audient.com/id2/monitor-control-mixes/
[R]: https://docs.audient.com/id2/roomtune-monitor-correction/
[E]: https://docs.audient.com/id2/manual-monitor-correction/
[V]: https://docs.audient.com/id2/metering/
[S]: https://docs.audient.com/id2/settings-routing/
[A]: https://docs.audient.com/id2/smartgain/
[L]: https://docs.audient.com/id2/audio-loopback/
[T]: https://docs.audient.com/id2/troubleshooting/
[P]: https://docs.audient.com/id2/technical-specifications/
[Y]: https://docs.audient.com/id2/glossary/
