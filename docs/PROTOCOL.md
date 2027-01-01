# iD MK3 control protocol

Independent description, written for interoperability. It is based on observing how the official software talks to the device.

## Transport

All control traffic uses vendor-type control transfers on endpoint 0. The recipient is *interface*, and the interface number is the AudioControl interface (0). Linux usbfs allows vendor requests without claiming the interface, so control works while `snd-usb-audio` streams audio.
On macOS, vendor control transfers work alongside Apple's audio driver (verified: reads, and one same-value write).

| Operation | bmRequestType | bRequest | wValue | wIndex | Data |
|---|---|---|---|---|---|
| Read parameter | `0xC1` | 1 | `cs << 8 \| ch` | `unit << 8` | value |
| Write parameter | `0x41` | 1 | `cs << 8 \| ch` | `unit << 8` | value |
| Next pending change | `0xC1` | 3 | 0 | 0 | 4 bytes: `cs, ch, -, unit`; `cs = 0xFF` = queue empty |
| Meters | `0xC1` | 4 | group | 0 | `u16` levels, little endian |

Multi-byte values are little endian. A *parameter* is addressed by `(unit, ch, cs)`.

The device queues the address of every parameter that changes, including changes made over USB (your own writes come back as entries too). Poll it about every 10 ms, take one entry per request until `cs = 0xFF`, then read the changed parameters.

Meter words: `65535` = 0 dBFS, so dB = `20·log10(raw / 65535)`.

Request 7 uploads DSP filter coefficients (`0x41`, wValue `cs<<8 | ch`, wIndex `unit<<8`, 32 bytes: slot, sample rate, six fixed-point words, little endian). idmix uses it for the input high-pass filter (unit 7, cs 0x1d; enable at (1, input, 11)). Request 5 (device commands: save/reset/erase/reboot) is never used.

## Encodings

- **dB**: `i16` signed 8.8 fixed point, dB = raw / 256. −128 dB is the floor.
- **bool**: `u8`, 0 or 1.

## Parameters (iD2 MK3)

| Control | unit | ch | cs | Type |
|---|---|---|---|---|
| Device ready | 0 | 0 | 0 | u8, nonzero = ready |
| Serial number | 0 | 0 | 1 | text, 32 bytes |
| Sample rate (read only) | 0 | 0 | 2 | i32 Hz |
| Clock source (read only) | 0 | 0 | 3 | u8: 0 internal, 1 optical |
| Front panel meter source | 0 | 0 | 8 | u8: 0 main, 1 phones |
| Global mute: enabled / muted (volume knob press) | 0 | 0 | 9 / 10 | bool |
| Mic gain | 1 | input 0–1 | 0 | dB, 0…75 |
| Input mute / HMX / ORBIT impedance / 48V / LIFT | 1 | input | 1 / 3 / 4 / 5 / 10 | bool; ORBIT u8: 0 Punch 2.8 kΩ, 1 Smooth 1.2 kΩ, 3 Vintage 220 Ω |
| Output source (routing) | 2 | dest 0–7 | 0 | u8 source code |
| Output level | 2 | 0–3 = outs 1–4, 4 = phones | 1 | dB |
| Output mute | 2 | same | 2 | bool |
| Optical clock lock | 3 | 0 | 1 | bool |
| Optical input mode | 3 | 0 | 2 | u8: 0 ADAT, 1 S/PDIF |
| Mono / mid-side / monitor mute | 4 | 0 | 0 / 1 / 2 | bool |
| Dim (bit 0) / dim amount | 4 | 0 | 3 / 4 | u8 / dB |
| Monitor level | 4 | 0 | 10 | dB |
| Monitor source | 4 | 0 | 12 | u8 source code |
| FN button | 4 | 0 | 13 | i32 assignment word |
| Mono channel | 4 | 0 | 18 | u8: 1 left, 0 centre, 2 right |
| Reference level | 4 | 0 | 19 | dB, −128…0; −20 dB observed |
| Reference level on | 4 | 0 | 20 | bool |
| Output level pairs | 2 | 0/1, 2/3 | 1 | writing one side of a speaker pair changes both, but only the written side appears in the change queue (seen on outputs 3–4) |
| Speaker select (ALT) | 4 | 0 | 7 | u8: 0 Main, 1 ALT. Outputs 3–4 must be routed from monitor ALT (41/42). ALT trim is (4, 0, 8), dB, not used by idmix |
| Volume recall | 0 | 0 | 12 | bool; a host feature (the app restores the monitor level); the iD2 only stores the flag |
| Mixer send (mix m, input n) | 5 | input 0–17 | 2m+1 left / 2m+2 right | dB (pan applied host-side) |
| Mix master (m) | 6 | 2m left / 2m+1 right | 0 | dB |
| Reverb decay / blend | 9 | 0 | 2 / 4 | i16, value 0…1 = raw / 32767 |
| Reverb damping | 9 | 0 | 3 | i16, Hz |
| Talkback on | 4 | 0 | 5 | bool; the iD2 dims the monitors itself while on. Set the source first and wait a moment, or "on" is dropped |
| Talkback source | 4 | 0 | 6 | u8: input 0–9, 57 = none |
| Preamp trim | 7 | input 0–1 | 15 | dB, 0…15 |
| Record FX | 1 | input 0–9 | 13 | bool; 1 = input processing goes to the computer too (verified by capture) |
| Processing order | 7 | input 0–9 | 5 | u8: 0 EQ → compressor, 1 compressor → EQ |
| Compressor attack / release | 7 | input | 0 / 1 | u16, ms = raw / 6 |
| Compressor threshold / makeup | 7 | input | 2 / 14 | dB |
| Compressor ratio | 7 | input | 3 | u16, ratio = raw / 256 (Audient offers 2, 4, 8, 16) |
| Compressor mix | 7 | input | 4 | i16, 0…1 = raw / 32767; 0 = bypassed |
| Smartgain status | 11 | 0 | 0 | u8: 0 ready, 1 running (incl. countdown), 2 done, 3 failed |
| Smartgain duration / countdown | 11 | 0 | 1 / 2 | i32 ms (countdown 0 = off) |
| Smartgain trigger | 11 | 0 | 4 | u8: 1 run, 2 restore previous gains, 0 stop. Returns to 0 by itself when a run ends |
| Smartgain result / armed / target | 1 | input 0–1 | 7 / 8 / 9 | u8 (0 –, 1 pass, 2 timed out, 3 too hot, 4 no signal) / bool / dB. A run with nothing armed stops at once; a successful run clears the arming |

Routing destinations: 0–5 = physical outputs 1–6 (5–6 = headphones), 6–7 = loopback capture inputs 11–12.

Source codes: 0–1 mic inputs, 2–9 optical inputs, 12–17 computer playback 1–6, 28/30/32 Main mix / Mix A / Mix B (left; right = +1), 39 monitor Main, 41 monitor ALT, 43 headphone Main. For HP1 Host (computer playback 1+2), write source 12 to destination 4 and source 13 to destination 5. Each side is independently addressable; stereo selections write both sides.

Mixes: 0 Main, 1 Mix A, 2 Mix B, 3 reverb send bus (inputs 0–15 only; the send follows the Main pan). Cue-mix solo is host-side: temporarily select 30 (Mix A) or 32 (Mix B) at the monitor source, then restore the normal monitor source. There is no separate cue-mix solo register used for this.

Meter groups: 0 = inputs, after input processing (mic 1–2, optical 1–8, computer 1–6, reverb L/R); 1 = mix buses; 2 = outputs (Main L/R, ALT L/R, phones L/R). On the iD2 the ALT pair of group 2 repeats Main whatever ALT is routed from, so idmix takes the ALT meters from the routed mix bus (for the ALT monitor source: silent until ALT is selected, then the monitored mix; none for Virtual Thru). Output meters ignore the output level.
