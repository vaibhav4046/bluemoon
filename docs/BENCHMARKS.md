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

Windows 11, x86_64, rustc 1.100.1, LTO release profile, `windfall bench -n 10`:

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.022 ms |
| Safety Tier-1 (3 commands) | 2.597 ms |
| Risk heuristic (1 command) | 0.418 ms |
| JPEG encode 1280x720 | 10.07 ms |
| Change gate (thumb + diff) | 0.007 ms |
| Input plan (click) | 0.0011 ms |
| Live capture (full screen) | 14.8 fps, 67.4 ms/frame |
| UIA tree (foreground window) | 997.9 ms, 150 elements |

## Honest reading

- Capture runs at the display's copy speed: the frame is a full-screen
  D3D11 readback plus JPEG, which is why the agent targets a handful of
  frames per second, not sixty.
- The UIA walk is dominated by the target app's tree size. It is a single
  cross-process round trip with a bulk cache request; the remaining cost is
  proportional to how many nodes the app exposes.
- Numbers are single-run per row on a shared machine; treat the third
  significant digit as noise.
