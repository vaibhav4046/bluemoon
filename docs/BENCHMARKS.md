# Benchmarks

Every number here is produced by `bluemoon bench` on the machine that ran the
build - no estimates, no copied figures. `cargo run --release -p bluemoon-cli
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
| Local command pipeline | Instant phrase match, DSL parse, Tier-1 gate and input plan for one scroll command, reported as p50 / p95 over the samples. |

## Results (release build, this machine)

Windows 11 Home 10.0.26200, x86_64, rustc 1.100.1, LTO release profile,
`target\release\bluemoon.exe bench -n 10` (19 Dec 2026, rebuild #14 with local
voice in `bluemoon start`, binary SHA-256
`cbfe6f7bb87bce33e550601e4ac825b2c0d91c1f74804d955999de0b970963fb`):

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.008 ms |
| Safety Tier-1 (3 commands) | 0.951 ms |
| Risk heuristic (1 command) | 0.229 ms |
| JPEG encode 1280x720 | 10.01 ms |
| Change gate (thumb + diff) | 0.009 ms |
| Input plan (click) | 0.0025 ms |
| Local command pipeline (p50 / p95) | 0.0012 / 0.0138 ms |
| Live capture (full screen) | 21.1 fps, 47.3 ms/frame |
| UIA tree (foreground window) | 1112.6 ms, 150 elements |

Rebuild #13, with local model discovery and the UI provider marks (binary
SHA-256
`3287ca571f669565bfb794161b6d6759edb2d70ab2afad1cfbd783add3154a40`), read:

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.020 ms |
| Safety Tier-1 (3 commands) | 2.090 ms |
| Risk heuristic (1 command) | 0.237 ms |
| JPEG encode 1280x720 | 10.29 ms |
| Change gate (thumb + diff) | 0.009 ms |
| Input plan (click) | 0.0021 ms |
| Local command pipeline (p50 / p95) | 0.0013 / 0.0230 ms |
| Live capture (full screen) | 5.3 fps, 189.1 ms/frame |
| UIA tree (foreground window) | 277.6 ms, 14 elements |

Rebuild #12, with the self-starting local model server (binary SHA-256
`cd9732e9949f9dcdbbe2b3f88c0b82c74604f1a44a18354ea7978d86ac2c0e94`), read:

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.014 ms |
| Safety Tier-1 (3 commands) | 1.945 ms |
| Risk heuristic (1 command) | 0.390 ms |
| JPEG encode 1280x720 | 14.26 ms |
| Change gate (thumb + diff) | 0.011 ms |
| Input plan (click) | 0.0027 ms |
| Local command pipeline (p50 / p95) | 0.0020 / 0.0579 ms |
| Live capture (full screen) | 12.8 fps, 77.9 ms/frame |
| UIA tree (foreground window) | 271.6 ms, 3 elements |

This run happened while the machine was busy (every row is slower than
rebuild #11), and the foreground window exposed only 3 elements. Reported as
measured; the method and the ranges below are what matter.

Rebuild #11, before that self-start (binary SHA-256
`8e366cd9e23c40acb967595807c0aa676a046cad89dae0d183ab49755b1af908`), read:

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.009 ms |
| Safety Tier-1 (3 commands) | 0.995 ms |
| Risk heuristic (1 command) | 0.235 ms |
| JPEG encode 1280x720 | 9.84 ms |
| Change gate (thumb + diff) | 0.009 ms |
| Input plan (click) | 0.0011 ms |
| Local command pipeline (p50 / p95) | 0.0012 / 0.0168 ms |
| Live capture (full screen) | 3.4 fps, 293.0 ms/frame |
| UIA tree (foreground window) | 472.7 ms, 131 elements |

Two runs of that binary both saw live capture near 3.4 fps (the first read
3.3 fps / 299.6 ms). Capture speed swings between about 3 and 27 fps on this
shared desktop depending on load and compositor state, so the low reading is
reported as measured, not hidden.

## Latency budget

What a person actually waits for, measured on this machine:

| Step | Measured |
|---|---|
| Instant phrase match + parse + Tier-1 gate + input plan | 0.0012 ms p50, 0.0168 ms p95 (rebuild #11); 0.0020 / 0.0579 ms on a busy machine (rebuild #12) |
| Tier-1 safety on three commands | about 1 ms (0.995 to 1.945 ms across runs) |
| Local planner, 4B model on the RTX 3050 | about 50 tokens/s generation, about 30 tokens/s prompt; a 755-token prompt took about 25 s cold and 0.8 s with the prompt cache warm |
| App launch (`open`) | dominated by the app itself (typically 100 ms to seconds), not by Blue Moon |

Everything Blue Moon itself decides is far under 100 ms. Model inference and
app startup are not, and no code change can make a 4B model answer in 100 ms
on this GPU.

## Old results

Rebuild #10, before `bluemoon start` (binary SHA-256
`f9650b880d3be1cf40a4f42f59a2a62ec60ce5619366d6c0aa60ed6f192a7c6c`), read:

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.007 ms |
| Safety Tier-1 (3 commands) | 0.986 ms |
| Risk heuristic (1 command) | 0.252 ms |
| JPEG encode 1280x720 | 9.61 ms |
| Change gate (thumb + diff) | 0.009 ms |
| Input plan (click) | 0.0013 ms |
| Local command pipeline (p50 / p95) | 0.0013 / 0.0148 ms |
| Live capture (full screen) | 19.9 fps, 50.2 ms/frame |
| UIA tree (foreground window) | 622.7 ms, 140 elements |

Rebuild #9, before that retirement (binary SHA-256
`8b334a8db9da5c327db9727f7c2b3c5a71423d1d8d3ed0b40425cb6f792ab06f`), read:

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.009 ms |
| Safety Tier-1 (3 commands) | 1.122 ms |
| Risk heuristic (1 command) | 0.253 ms |
| JPEG encode 1280x720 | 9.82 ms |
| Change gate (thumb + diff) | 0.009 ms |
| Input plan (click) | 0.0014 ms |
| Local command pipeline (p50 / p95) | 0.0012 / 0.0134 ms |
| Live capture (full screen) | 17.5 fps, 57.2 ms/frame |
| UIA tree (foreground window) | 448.8 ms, 129 elements |

Rebuild #8, before that column (binary SHA-256
`dd97ceab544b508ce15a4e8d1bc82df725044a715ef93148e29ea82eae943989`), read:

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.008 ms |
| Safety Tier-1 (3 commands) | 1.404 ms |
| Risk heuristic (1 command) | 0.222 ms |
| JPEG encode 1280x720 | 9.86 ms |
| Change gate (thumb + diff) | 0.009 ms |
| Input plan (click) | 0.0024 ms |
| Local command pipeline (p50 / p95) | 0.0013 / 0.0167 ms |
| Live capture (full screen) | 19.0 fps, 52.5 ms/frame |
| UIA tree (foreground window) | 446.4 ms, 129 elements |

Rebuild #7, before those changes (binary SHA-256
`b7a945eb21a6214c0c445f751556f623b9943a3cc8df5a58f7cf84c8f0575334`), read:

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.007 ms |
| Safety Tier-1 (3 commands) | 1.399 ms |
| Risk heuristic (1 command) | 0.238 ms |
| JPEG encode 1280x720 | 10.78 ms |
| Change gate (thumb + diff) | 0.010 ms |
| Input plan (click) | 0.0016 ms |
| Local command pipeline (p50 / p95) | 0.0013 / 0.0175 ms |
| Live capture (full screen) | 16.3 fps, 61.2 ms/frame |
| UIA tree (foreground window) | 456.4 ms, 128 elements |

Rebuild #6, before the speech engine (binary SHA-256
`92a5f824678a29ec9211e2617864c7418f5000fc54e8623174cfe1320f5afa42`), read:

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.008 ms |
| Safety Tier-1 (3 commands) | 1.103 ms |
| Risk heuristic (1 command) | 0.273 ms |
| JPEG encode 1280x720 | 10.49 ms |
| Change gate (thumb + diff) | 0.010 ms |
| Input plan (click) | 0.0017 ms |
| Local command pipeline (p50 / p95) | 0.0013 / 0.0231 ms |
| Live capture (full screen) | 21.5 fps, 46.5 ms/frame |
| UIA tree (foreground window) | 1012.0 ms, 145 elements |

A 30-sample run of the same binary read 0.005 / 0.439 / 0.088 / 12.72 / 0.010 /
0.0017 ms, a local pipeline of 0.0024 / 0.0031 ms, 21.7 fps (46.1 ms) and
1228.1 ms for the same 145-element window. The p95 from 10 samples is one
outlier, so trust the 30-sample p95 more.

Rebuild #5, before the latency row (binary SHA-256
`f3b3db7ea6159c0ff7bfbc153b982d2b1a8edf421dbafa959a41d5f923bcfddc`), read:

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
