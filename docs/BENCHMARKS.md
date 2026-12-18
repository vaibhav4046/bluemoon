# Benchmarks

Every number here is produced by `windfall bench` on the machine that ran the
build - no estimates, no copied figures. `cargo run --release -p windfall-cli
-- bench -n 10` reprints the table.

## What is measured

| Row | Method |
|---|---|
| DSL assemble + parse | Feed a 5-line script through `LineAssembler` and `parse_command`. |
| Safety Tier-1 | `Gate::tier1` on a click, a typed string and a key combo. |
| Risk heuristic | The offline `HeuristicScorer` on typed text. |
| JPEG encode | 1280x720 BGRA -> JPEG at quality 75. |
| Change gate | 64x36 luma thumbnail + change ratio on a full frame. |
| Input plan | `plan()` of one click against a fresh held state. |
| Live capture | A real capture session at 60 fps with the gate forced open: delivered frames per second. |
| UIA tree | The real COM walk of the foreground window, up to 150 elements. |

## Results (release build, this machine)

Windows 11 Home 10.0.26200, x86_64, rustc 1.100.1, LTO release profile,
`target\release\windfall.exe bench -n 10` (18 Dec 2026, rebuild #5 with the
local tools, binary SHA-256
`f3b3db7ea6159c0ff7bfbc153b982d2b1a8edf421dbafa959a41d5f923bcfddc`):

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.008 ms |
| Safety Tier-1 (3 commands) | 0.921 ms |
| Risk heuristic (1 command) | 0.244 ms |
| JPEG encode 1280x720 | 9.51 ms |
| Change gate (thumb + diff) | 0.009 ms |
| Input plan (click) | 0.0013 ms |
| Live capture (full screen) | 21.5 fps, 46.5 ms/frame |
| UIA tree (foreground window) | 2094.0 ms, 150 elements |

A second run of the same binary read 0.010 / 0.944 / 0.236 / 9.70 / 0.008 /
0.0010 ms, 23.1 fps (43.2 ms) and 1969.4 ms for the same 150-element window.
Both UIA runs hit the 150-element cap on a different foreground app than
rebuild #4, which is why that row is higher than the 857.1 ms below.

Rebuild #4, before the local tools (binary SHA-256
`e51b1ee555afa07bdb9dc6100a1422886de1f95770d13567d7d7d827144b9292`), read:

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.007 ms |
| Safety Tier-1 (3 commands) | 1.116 ms |
| Risk heuristic (1 command) | 0.240 ms |
| JPEG encode 1280x720 | 9.78 ms |
| Change gate (thumb + diff) | 0.008 ms |
| Input plan (click) | 0.0012 ms |
| Live capture (full screen) | 11.8 fps, 84.6 ms/frame |
| UIA tree (foreground window) | 857.1 ms, 130 elements |

Rebuild #3, the same code before the SAPI mapping (binary SHA-256
`57a875ddc46fa524cf147bc2d60bcdb7b2a2323a483484bba6c1c3e9b70b8d67`), read:

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.007 ms |
| Safety Tier-1 (3 commands) | 0.965 ms |
| Risk heuristic (1 command) | 0.244 ms |
| JPEG encode 1280x720 | 9.69 ms |
| Change gate (thumb + diff) | 0.008 ms |
| Input plan (click) | 0.0021 ms |
| Live capture (full screen) | 20.0 fps, 49.9 ms/frame |
| UIA tree (foreground window) | 870.5 ms, 142 elements |

An earlier run the same day, before the embedded CSS `[hidden]` fix (Rust
code otherwise identical, binary SHA-256
`cd41f6149f68503d155568464e91d5a55821ac74448d7e24d81c6ff25b5cd942`), read:

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.007 ms |
| Safety Tier-1 (3 commands) | 1.016 ms |
| Risk heuristic (1 command) | 0.252 ms |
| JPEG encode 1280x720 | 9.88 ms |
| Change gate (thumb + diff) | 0.009 ms |
| Input plan (click) | 0.0026 ms |
| Live capture (full screen) | 5.2 fps, 193.6 ms/frame |
| UIA tree (foreground window) | 110.5 ms, 14 elements |

Previous runs on the same machine for context (same code, different load and
different foreground window): live capture read 14.8 fps / 67.4 ms/frame
earlier the same day and 27.0 fps / 37.0 ms/frame on 17 Dec; a UIA walk of a
150-element window was 486.9 ms after the bulk-cache redesign (down from
998 ms).

## Honest reading

- Capture runs at the display's copy speed plus JPEG encode: the frame is a
  full-screen D3D11 readback plus JPEG, which is why the agent targets a
  handful of frames per second, not sixty. The live-capture row has varied
  from 5.2 fps to 27.0 fps across runs on this shared desktop (20.0, 11.8,
  21.5 and 23.1 fps in the runs above), so treat it as a load-sensitive
  range, not a spec.
- The UIA walk is dominated by the target app's tree size: it is a single
  cross-process round trip with a bulk cache request, and the remaining cost
  is proportional to how many nodes the app exposes. The same code measured
  110.5 ms against a 14-element window, 486.9 ms against a 150-element
  window in an earlier run, 857.1 ms against a 130-element window in
  rebuild #4, and 1969.4 / 2094.0 ms against a different 150-element window
  in rebuild #5. The bench row is only comparable when the foreground app and
  its tree size are recorded.
- Numbers are single-run-per-row averages over n = 10 on a shared machine;
  treat the third significant digit as noise.
