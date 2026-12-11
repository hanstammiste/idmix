---
version: 1
slug: "crates-idmix-src-main-rs"
primary_target: "crates/idmix/src/main.rs"
related_targets: ["crates/idmix/src/mixer.rs","crates/idmix/src/eq.rs"]
---

# idmix app window

Scope: the whole idmix GTK window (all pages, the signal map, the meters window, the Smartgain
overlay). Mode: operate. Audience and job: see PRODUCT.md; most frequent job is monitor level,
mute and dim; open, change, close.

## Direction contract

THESIS: Sound moves like a train on a transit network. Every source, mix, level and destination is a
station; live paths are drawn as thick lines in their mix's colour. Refuses the grey settings-list
look of the category default.

OWN-WORLD: International Typographic Style signage. A black band carries navigation in white
grotesk; the ground follows the system light/dark setting. Onest (bundled, user-chosen over Helvetica-class
faces as more modern), bold, tight, tabular figures; big numbers for the value that matters. Hairline
rules and 2 px black rules separate areas; no shadows or gradients. Line colours are fixed roles:
Main Mix red #e2231a, Mix A blue #0a6fd6, Mix B green #16a34a, reverb amber #f59e0b. Meters are
segmented green/yellow/red (defaults −18 and −6 dBFS, user-adjustable). Controls stay native GTK,
restyled: toggles that matter (Mute, Dim) are large keys that fill red when on.

STORY: The user opens idmix, reads the monitor level as one huge number with the path it controls
drawn above it, changes it or hits Mute/Dim, and closes. When curious, the signal map shows exactly
where every sound goes.

FIRST VIEWPORT: Black band (idmix, six page tabs with a red dot on the current one, status, Signal
map button). Monitor page, no path diagram (the user found it uninformative; routing lives in the
Signal map): left 7/12: the dB value at ~130 px as the heading-sized hero, the slider and ticks, Mute
and Dim keys; right 5/12: vertical segmented output meters (Main, ALT, Phones); below, Source and the
secondary switches in one row. No eyebrow/kicker labels; headings carry their own weight.

FORM: Swiss transit-signage grammar on native GTK controls, fused with Braun-style functional
grouping (one dominant control, keys for the frequent toggles) and grid-specimen meter strips.
seed: seed:8946479df1092633 (assigned direction, user-requested fusion with the Braun pick and the
Crouwel challenger's meter strips).

SIGNATURE: The Signal map page: every input, mix, level and output as a station on a transit
diagram, live sends drawn in their mix colour from the real device state, unused paths faint;
clicking a station jumps to its controls. Also: a value changed on the iD2 itself stays lit in red
for a few seconds.

## Unresolved

- Mixer page as vertical channel strips (sketched) vs. the current rows: build strips.
- Pencil/rename placement: double-click a channel name to rename.
