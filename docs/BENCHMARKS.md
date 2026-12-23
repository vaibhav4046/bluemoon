# Blue Moon Benchmarks

Measured on `windows / x86_64` (n = 30 runs per Suite A scenario). Raw JSON: `D:\project\windfall\benchmarks\raw\suite-ab.json`.

> **Scope note:** Model latency columns in Suite A add the documented profile budget to Blue Moon's real measured Rust overhead. Live cloud model, human-voice (Suite D), and head-to-head Skydive/Freefall/NOCA runs are **not** claimed until measured raw JSON is committed.

## Core Micro-Benchmarks

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.004 ms |
| Safety Tier-1 (3 commands) | 0.421 ms |
| Risk heuristic (1 command) | 0.083 ms |
| JPEG encode 1280x720 | 9.73 ms |
| Change gate (thumb + diff) | 0.007 ms |
| Input plan (click) | 0.0008 ms |
| Suite B dirty-grid reduction | 87.5% (24 -> 3 frames, popup=true) |
| Live capture (full screen) | 12.1 fps, 82.4 ms/frame |
| UIA tree (foreground window) | 451.4 ms, 150 elements |

## Suite A — 6-Clock Offline Overhead

| Profile | Scenario | Rust p50 (ms) | Rust p95 (ms) | Modeled total p50 (ms) |
|---|---|---:|---:|---:|
| zero-model | scroll | 0.0014 | 0.0133 | 0.00 |
| measured-model | scroll | 0.0014 | 0.0133 | 90.00 |
| fast-model | scroll | 0.0014 | 0.0133 | 90.00 |
| zero-model | search | 0.0006 | 0.0008 | 0.00 |
| measured-model | search | 0.0006 | 0.0008 | 1690.00 |
| fast-model | search | 0.0006 | 0.0008 | 690.00 |
| zero-model | answer | 0.0005 | 0.0006 | 0.00 |
| measured-model | answer | 0.0005 | 0.0006 | 1690.00 |
| fast-model | answer | 0.0005 | 0.0006 | 690.00 |
| zero-model | find | 0.0004 | 0.0006 | 0.00 |
| measured-model | find | 0.0004 | 0.0006 | 1690.00 |
| fast-model | find | 0.0004 | 0.0006 | 690.00 |
| zero-model | click | 0.0004 | 0.0007 | 0.00 |
| measured-model | click | 0.0004 | 0.0007 | 1690.00 |
| fast-model | click | 0.0004 | 0.0007 | 690.00 |
| zero-model | cdp_form | 0.0008 | 0.0009 | 0.00 |
| measured-model | cdp_form | 0.0008 | 0.0009 | 1690.00 |
| fast-model | cdp_form | 0.0008 | 0.0009 | 690.00 |

## Suite B — Busy-Screen 8x8 Dirty-Grid

- Ticks: 24
- Baseline `ChangeGate` frames sent: 24
- `DirtyGridGate` (8x8, stable=3) frames sent: 3
- Frame reduction: **87.5%**
- New popup cell detected immediately: **true**
