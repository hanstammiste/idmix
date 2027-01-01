# Native bridge protocol

`idmix_start(demo, callback)` starts one session, returning false if already started, the callback is missing, or the worker cannot start. A non-demo session opens/reconnects the iD2 automatically. `idmix_send(bytes, length)` queues one UTF-8 JSON object (a trailing newline is optional; at most 64 KiB). It returns false when it cannot queue the command. An invalid queued object produces an `error` event. `idmix_stop()` sends quit, restores any active bus audition, flushes host state and joins the workers. Calls to `start`, `send`, and `stop` are serialized; call them outside the callback.

Each callback gets exactly one UTF-8 JSON line, without a NUL terminator, on the bridge worker. The pointer is borrowed for the call; decode or copy it before returning. Dispatch UI updates to the main thread. The bridge never writes to the iD2 without `IDMIX_ENABLE_WRITES=1`. Demo mode bypasses hardware, CoreAudio and saved state; it accepts simulated writes but does not support stored presets.

## Commands

Fields other than `type` are shown below. Indices are zero-based. Control identifiers are the `Debug` names of `idmix_core::controls::Ctl` (e.g. `MonitorMute`, `Route(0)`, `Send { mix: 0, input: 0, right: false }`); subscribe to `value` to see every identifier supported by the device session. Values use `controls::Value` units (dB, Hz, integer selection code, boolean, etc.).

| `type` | Fields |
|---|---|
| `demo` | None; enters demo if currently disconnected. |
| `metering` | `enabled: bool`; suspends polling and delivery when false. Optional `history: bool` requests a `meter_tick` instead of dropping unchanged frames. |
| `set` | `control: string, value: bool or number`; use the control's type. |
| `loopback` | `source: 39` (Main), `30` (A), `32` (B) or `0` (remembered Virtual Thru pair). Routes both channels. |
| `loopback_virtual` | `source: 12`, `14` or `16`. Remembers the virtual pair, and routes both channels if Virtual Thru is active. |
| `sync` | `choice: "from_device"`, `"to_device"` or `"skip"`; `to_device` requires writes. |
| `mixer` | `mix: 0..3, input: 0..17, edit: "level"/"pan"/"mute"/"solo", value: number or bool`. Mix order: Main, A, B, Reverb. A linked strip targets both members. Pan is −64…64 on mono strips, mute belongs to Main/A/B, and strip solo belongs to Main. Reverb is post-pan and has no return send. |
| `link` | `pair: 0..8, enabled: bool`. |
| `rename` | `pair: 0..8, input: int or null, name: string`; null targets the stereo name, empty restores the default. |
| `audition` | `source: 30` (A), `32` (B) or `null` (restore). Temporary monitor routing is not persisted. |
| `eq` | `input: 0..9`, plus one of `{ "edit": "on", "enabled": bool }`, `{ "edit": "reset", "band": 0..3 }`, `{ "edit": "band", "band": 0..3, "kind": int, "freq": number, "gain_db": number, "q": number, "enabled": bool }`. Band IDs: 1 high cut, 3 low cut, 5 low shelf, 7 high shelf, 8 bell. |
| `phase` | `input: 0..1, enabled: bool, second_order: bool, degrees: number, polarity: bool`. |
| `preset_list` | None. |
| `preset_save` | `name: string, overwrite: bool` (default false). Captures the device snapshot and shared host mixer/EQ state. |
| `preset_apply` | `name: string`. Uses the same session safety rules as connect-time restore. |

## Events

| `type` | Fields |
|---|---|
| `connected` | `demo: bool, writes: bool, firmware: string, serial: string or null`. A hardware connection can still await sync. The UI shows the serial only on explicit request. |
| `disconnected` | `message: string`. |
| `value` | `control: string, value: bool or number, display: string` (formatted units/choice label). |
| `meters` | `inputs: [number;18], mixes: [number;8], outputs: [number;6]`, in dBFS. Stereo channels are adjacent. |
| `meter_tick` | No fields. Levels are unchanged from the last `meters` event. |
| `sync_needed` | `differences: [string]`; answer once with `sync`. An empty comparison adopts the device automatically. |
| `ready` | `message: string or null`; sent after connection/sync and the initial mixer/EQ snapshots. |
| `mixer` | `strips: [{ input, name, pair_name, linked, present, solo, mixes: [{ level, pan, muted };4] }]`, `routing: [[pair_name, [level or null;4]]]`, `loopback_virtual: int`. `routing` uses compiled audible sends after mute, solo and pan. |
| `eq` | `eq_inputs: [{ input, enabled, bands: [{ kind, freq, gain_db, q, enabled };4], phase: { enabled, degrees, second_order, polarity } }]`. Phase is applicable only to mic inputs. |
| `preset_list` | `names: [string]`. |
| `preset_saved`, `preset_overwrite` | `name: string`. For overwrite, ask before resending `preset_save` with `overwrite: true`. |
| `preset_applied` | `name: string, applied: int, remaining: int`; mixer and EQ snapshots precede this event. |
| `error` | `message: string`. |

Optical stereo links copy EQ and input processing from left to right, then mirror edits.
A mic stereo link affects the mixer only, not preamps, phase or other input processing.
EQ, phase, compressor, order, and Record FX edits are unavailable above 96 kHz;
hardware input mute and preamp controls remain available.
