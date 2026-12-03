# victory-3060

A build of VIctory-NVIDIA tuned and measured on an **RTX 3060 (12 GB)**: the fork's
`main` plus the pull requests and switches below, each one kept only when a run showed it
helps on this card with the same picture.

Status: **work in progress, published so that others can test and help.** The goal is
30 fps with no drop below 25 at 720p (Series S scene) without frame generation, cutscenes
included, then the same at a native 1920x1080 scene. Today it is not reached.

## How it runs

```
victory play <game exe> --series-s --dlss off ^
  --set VICTORY_RENDERER_TEMPORAL=1 ^
  --set VICTORY_CARD_AWAKE=0 ^
  --set VICTORY_AMBIENT_LEAN=7 ^
  --set VICTORY_GATHER_FRAME=1 ^
  --set VICTORY_FLOAT_FAST=23 ^
  --set VICTORY_STORE_BESIDE=1 ^
  --set VICTORY_WATER_LIGHT=0
```

`Play-3060.cmd` does this, with the game at low integrity (it cannot write its own files)
and VIctory's data, caches and logs under `%USERPROFILE%\AppData\LocalLow\victory-nv`.

- **Series S profile**: the title renders a 1280x720 scene and outputs 1920x1080.
- **DLSS off**: the NVIDIA App's DLSS override forces 640x360 in every mode, which flickers
  (issue #329). Without it the picture is stable.
- **`VICTORY_RENDERER_TEMPORAL=1`**: the title's own temporal pass (renderer 6) instead of
  its FidelityFX path, +7% here.
- **`VICTORY_CARD_AWAKE=0`**: +4% here.
- **`VICTORY_AMBIENT_LEAN=7`** (PR #961): the indirect-light stand-in's lean passes, +3.5%,
  same picture.
- **`VICTORY_GATHER_FRAME=1`**: the stand-in's gather reused by the other lists of the same
  frame when its inputs are the same size and light, +1.5% (A/B inside one run).
- **`VICTORY_FLOAT_FAST=7`**: the translator's simple forms of the console's float max/min,
  legacy multiply and med3 (as on AMD hosts) instead of the exact emulation, which differs
  only in the sign of a zero: +2% (3 alternating pairs of runs, each pair won), same picture.
- **`VICTORY_FLOAT_FAST=23`** (adds bit 16): the legacy multiplies as plain products. Not
  exact: 0 times an infinity or no number gives no number instead of 0. +6-8% here (2 pairs,
  steady 24.8-25.0 vs 23.1-23.5, five minutes in 25.2-25.9 vs 23.9-24.4); screenshots over
  3.5 minutes of cutscene and cell show no stuck dark or white pixels.
- **`VICTORY_STORE_BESIDE=1`**: a title store that faults on a guarded block is done by the
  layer and the thread goes on, instead of opening the block (about 1,300 guard faults a
  frame on the title's threads in the opening). Faster in 6 of 6 rounds of an in-run A/B,
  1.9 ms a frame on average; `VICTORY_COPY_BESIDE` mixed, `VICTORY_GUARD_HOT` slower.
- **`VICTORY_WATER_LIGHT=0`**: the water's two tiled light programs left out. On 32-lane cards
  they translate in a wave-wide form that leaves dark tile-sized blocks under water and along
  the surface (issue #739, seen here at the first dive), and cost 5-15 ms of the card a frame
  where there is water. Without them the water is darker and bluer (upstream #1926 makes this
  the default on 32-lane hosts).

## On older and Intel CPUs

The title is built for the console's AMD CPU and uses a few instructions an Intel CPU (or an
older one) lacks; each one it runs is an exception the layer emulates, a trip into Windows and
back. `clzero` loops, `monitorx` / `mwaitx` and `clwb` were already replaced in the title's code
at their first exception. **SSE4a's `extrq` / `insertq`** (AMD's alone) were still emulated
every time: about 1,200 exceptions a second in the cell on a tester's Intel CPU (issue #1),
all from one `insertq xmm0, xmm1, 16, 16`.

Now the forms with the field in immediates are replaced too, by a jump to the same operation
in SSE2 (`crates/victory-loader/src/console_insn_stub.rs`). The stubs give the XMM registers
the emulation gives, bit for bit, and touch no general register, flag or memory: a test runs
every register (and pair), field length and index against the emulation (1,114,114 stubs).
On by default; `--set VICTORY_PATCH_SSE4A=0` goes back to emulating each time. The register
forms are 4 bytes, too short for the jump, and stay emulated. The picture is the same; the
gain is CPU time on the title's threads (on Intel CPUs), not GPU time.

## Measuring a run

```
python scripts\fps-summary.py "%USERPROFILE%\AppData\LocalLow\victory-nv\logs\<play log>"
```

prints the average frame rate over the time in game (loading and the first pipeline builds
left out), the median, the 5 % and 1 % lows, the share of time under 30 / 25 / 20 fps, the
CPU and GPU milliseconds of a frame, and the console CPU instructions emulated a second.
`--from` / `--to` (seconds) cut a stretch, `--all` keeps everything. Paste it into the test
report issue form.

## What else is in it

| Change | Effect on the RTX 3060 |
| --- | --- |
| #1114 primed static samplers in the pipeline library | the library loads instead of recompiling |
| #1268 prefetch of the known pipelines | first world frame at full speed in 7-40 s instead of ~4.5 min at 3.5 fps |
| #1115 DLSS Ultra Performance 360p | kept for reference; off in the preset (flicker) |
| #458, #42, #814, #850 | 17.6 -> 19.4 fps in the cell, cutscenes ~15 -> ~18 |
| The game's package is read-only to it | no write reaches the game files (0 refused in a full run) |
| Barrier groups after nothing written record no UAV wait | 22% fewer barriers, no fps change |

## Measured (the prison cell at the start, Series S profile)

| Build | Steady | Cutscenes |
| --- | --- | --- |
| fork main | 17.6 fps | ~15 |
| + #458 #42 | 19.4 | |
| + title TAA | 20.7 | |
| + CARD_AWAKE=0 | 22.3 | ~17.5 |
| + AMBIENT_LEAN=7 | 23.1 | ~19 |
| + GATHER_FRAME=1 | 23.4 | |
| + FLOAT_FAST=7 | 22.7-23.2 (pairs: +0.2..+0.9) | ~17-18 |
| + FLOAT_FAST=23 | 24.8-25.0 (25.2-25.9 after 5 min) | ~18-19 |
| + STORE_BESIDE=1 | 24.1-24.9 cell, 29.9-33.2 corridor | ~21 |

The last row is a replayed route (`VICTORY_KEYS` + `VICTORY_KEYS_FROM=world`, keys recorded
from a played run): the opening cutscene, the cell, the corridor to the common room.

Runs differ by up to ±1.5 fps from one launch to the next; `VICTORY_AB_LINES=<n>` flips an
experiment every *n* frame-rate lines inside one run so both sides are measured together.

## Where the time goes (Nsight Graphics GPU Trace, one frame)

- The card is ~97% busy: the frame is bound by the GPU.
- ~80% is the title's own shaders as translated. The profile is flat: the costliest one is
  5.6% of the samples. Stalls are mostly memory latency (36%) and fixed-latency dependencies (16%).
- The layer's own passes: indirect-light stand-in ~2.4 ms, card copy hashing ~1.5 ms,
  indirect argument clamp ~1.1 ms.
- Thousands of small dispatches and indirect executions per frame (median ~5 us each).

## Experiments not adopted (no gain, or a broken picture)

#1014, #733, #1003, #1033; wider indirect groups; async compute (the
compute queues are 3.6-3.9 ms of the frame); buffer recycling; dropping group UAV barriers
(+6% but a broken picture); native 1080p (the title stops at a pool allocator check).
Also measured with no change (alternating run pairs or in-run A/B): `VICTORY_SHADER_OPT=511`
(wide loads), `VICTORY_D3D12_BACKGROUND=0` (the driver's background compiles last only the
first minutes), `VICTORY_FAULT_UNLOCKED=1` (the guards' lock waits drop from ~54 to ~10 ms
a frame, the frame rate stays).

Diagnostics added on the way: `VICTORY_BARRIER_CENSUS=1` (barriers and copies per frame by
line), `VICTORY_NAME_OBJECTS=1` (pipelines named after the title's programs and the layer's
lines, for GPU traces), `VICTORY_CAST_9E5=1` (R9G9B9E5 views without a copy, experiment).
