# Blue Moon Benchmarks

Measured on `windows / x86_64` (n = 30 runs per Suite A scenario). Raw JSON: `benchmarks/raw/suite-ab.json`.

> **Scope note:** Model latency columns in Suite A add the documented profile budget to Blue Moon's real measured Rust overhead. Live cloud model, human-voice (Suite D), and head-to-head Skydive/Freefall/NOCA runs are **not** claimed until measured raw JSON is committed.

## Blue Moon and Freefall on real tasks, 26 December 2026

One laptop with Windows 11, 10 GB of free memory, the same model (Claude Haiku), a new browser profile for each run. The order was Blue Moon, Freefall, Freefall, Blue Moon. A script read the address of the page or the windows of Windows. It did not trust the words of the agent.

| | Blue Moon 1.2.0, build b567f19 | Freefall |
|---|---|---|
| 16 tasks on public websites, 2 rounds | 27 of 32 passed | **30 of 32 passed** |
| Median time after the words | **4.7 s** | 7.5 s |
| Slowest tenth | 15.2 s | 16.6 s |
| 8 orders for this PC, 1 round | **8 of 8 passed** | 5 of 8 passed |
| Median time after the words | **2.1 s** | 4.2 s |

Read this with care:

- Freefall passed more website tasks. Blue Moon failed "play the first video" on YouTube in both rounds: it pressed videos behind the cookie panel. The other three failures were robot checks of a shop. Freefall had two of these.
- Blue Moon heard a synthetic voice. Freefall got the exact words as text, because its speech model could not be installed. So the hearing of Freefall was not measured.
- Our project wrote the tasks and the checks. The orders for this PC ran one time only.
- For the folder and the file by name, Freefall opened a search window and a web search. That is not a pass here.
- The fix for the cookie panel came after this run. It has a unit test, but no measurement yet.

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
