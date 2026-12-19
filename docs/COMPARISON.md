# How Windfall compares with Skydive and Freefall

Researched on 18 December 2026 from primary sources. This file records what was
actually read, what Windfall measurably does, and where the honest gaps are.
No claim here is a same-machine head-to-head unless it says so.

## Sources

- OpenAI, "Meet Skydive" (openai.com/index/meet-skydive/), 14 Dec 2026,
  updated 18 Dec 2026 with the Windows rollout.
- Skydive documentation (learn.chatgpt.com/docs/features/skydive).
- YouTube, "Meet Skydive in ChatGPT" trailer (PTuBIC_1tmc) and the launch
  livestream (suIHOhNhgao). Only titles/descriptions were read; no transcript
  was available to this machine.
- Freefall repository and docs: github.com/walidboulanouar/freefall,
  freefall.run, README and comparison pages, read 18 Dec 2026.
- Windfall's own evidence: `docs/BENCHMARKS.md`, `docs/USE_CASE_UAT.md`, the
  release gate logs and `windfall bench` runs on this machine.

## The short version

Skydive is OpenAI's closed, subscription-only computer-use interface inside the
ChatGPT desktop app. Freefall is the 30k-star MIT macOS app that rebuilds the
idea in the open. Windfall is the Windows-native, MIT, single-executable
rebuild: bring your own model, local or cloud, with an MCP server and a Rust
safety gate. Each wins somewhere; none wins everywhere.

## Skydive: recorded facts

- **What it is:** a computer-use interface in the ChatGPT desktop app. It sees
  the screen and clicks, types and navigates apps. It runs on macOS 26+ and,
  since 18 Dec 2026, in the ChatGPT desktop app for Windows 10 2004+
  (build 19041) and Windows 11.
- **Who gets it:** ChatGPT Pro tiers (100/200/500) and Business Premium,
  region-limited at launch (outside the EEA, UK and Switzerland for Pro).
  Usage draws on ChatGPT and Codex limits; OpenAI lists hours per week per
  plan. Fastest model speed is Pro 500 only.
- **Models:** OpenAI only, from the GPT-6 family (GPT-6.1 Terra was named for
  Skydive at launch).
- **Speed claims (OpenAI's own):** 17x faster response on the Default tier and
  26x on Fastest versus the previous ChatGPT computer use; on OSWorld 2.1 it
  reports about 2 minutes per task versus 11 minutes, with similar accuracy,
  while the reported median human time is 1.6 hours.
- **How it is fast:** a live video feed of the whole desktop plus streamed
  audio tokens, instead of screenshot-request turn loops. The model sees the
  screen continuously, including while actions run.
- **Interaction:** voice and text in one session; steering while it works;
  interrupt by moving the mouse or typing; on-screen stop button; Esc twice
  within one second; overlay text, drawings and annotations with adjustable
  colors; mouse-speed setting; custom instructions; memory reset.
- **Privacy:** OpenAI says images, video and audio are not saved; a transcript,
  a text summary of the screen and an action record may be retained when
  safety checks flag something.
- **Safety:** real-time safeguards that can block or stop actions, plus a
  pause for review before some actions such as sending or permanent deletes.
- **Price:** a ChatGPT subscription (Freefall's comparison lists Pro from
  $100 a month).

## Freefall: recorded facts

- **Project:** MIT, 30,300 stars and 5,270 forks on 18 Dec 2026, homepage
  freefall.run. A macOS menu-bar app in Swift/SwiftUI plus a Python brain,
  with Windows and Linux preview clients.
- **Models:** any `vendor:model` string (OpenAI, Anthropic, Gemini,
  OpenRouter, DeepSeek, Ollama, LM Studio, vLLM, any OpenAI-compatible
  server), or a ChatGPT plan through the Codex CLI. Local models are a
  documented first-class path.
- **Voice:** push-to-talk, Live mode (gemini-live by default, openai-realtime
  supported but described as not yet run against the live API, qwen
  experimental), local Whisper option, many STT languages.
- **Screen:** continuous capture of changed frames only, Retina and
  multi-display aware, `--exclude-app`, and a Private one-app mode.
- **Speed work:** instant commands without a model, commands dispatched line
  by line as they stream, a decision model for small judgments, overlapping
  risk checks, and a published latency table. From releasing the talk keys to
  the first acknowledged action, offline on an M1 Pro: instant command 23 ms
  p50 / 27 ms p95; type into a field 46 / 56 ms; pixel click 45 / 49 ms, model
  time excluded.
- **Safety:** background mode by default, confirmations only for
  irreversible actions (send, delete, pay, credentials), Esc twice, no
  telemetry, MCP bound to loopback with a bearer token.
- **Interoperability:** MCP server, brain server over local WebSocket, six
  clocks per action, `freefall replay` and `freefall bench`.

## Windfall: what it is today

- Windows 10 / 11 x64 native, one Rust `windfall.exe` (13.7 MB in v0.2.0),
  MIT, no telemetry, no Node/npm/CDN at runtime, embedded WebView2 UI.
- Bring your own model: hosted providers and local OpenAI-compatible servers,
  with five parse-tested presets. Keys live in Windows Credential Manager.
- Four operating modes (dry-run, background, drive, guide), live voice,
  instant commands, streaming command lines, UIA element table, safety gate
  with confirmation, deny list and Esc twice, Direct2D overlay, MCP server and
  loopback dashboard.
- Local tools as of v0.2.0: timers/reminders, keyless web search, motion-JPEG
  AVI proof-clip recording, clipboard copy/paste/read.
- Measured local command pipeline (instant match, parse, Tier-1 gate, input
  plan) on this machine: 0.0013 ms p50 / 0.0231 ms p95 at n = 10, and
  0.0024 / 0.0031 ms at n = 30. That is the part Windfall owns; model time and
  OS input dispatch are not included.
- UAT matrix: 5 implemented, 74 partial, 1 gap (camera/gesture input) out of
  80 shared use cases.
- Known limits: unsigned binaries, SAPI-only offline speech (ONNX runtime not
  wired), Headroom preset parse-tested but not live-verified, no camera
  gestures.

## Feature matrix

| | Skydive | Freefall | Windfall |
|---|---|---|---|
| Open source | No | Yes, MIT | **Yes, MIT** |
| Platforms | macOS, Windows (ChatGPT desktop) | macOS app; Windows/Linux preview CLI | **Windows 10/11 x64** |
| Models | OpenAI only | Any, incl. local | **Any, incl. local** |
| Subscription required | ChatGPT Pro / Business | No | **No** |
| Real-time live video + audio to the model | Yes, core design | Live mode, preview | **Live voice mode; frame streaming is change-gated, not continuous video** |
| On-screen overlay drawing | Yes | Yes | **Yes** |
| Steering mid-task | Yes | Yes | **Yes (`/api/steer`)** |
| Esc twice to stop | Yes | Yes | **Yes** |
| Confirmation before irreversible actions | Yes | Yes | **Yes** |
| MCP server for other agents | No public MCP surface documented | Yes | **Yes** |
| Local model support | No | Yes | **Yes** |
| Local speech-to-text | No (OpenAI speech only) | Yes (ONNX Whisper/Parakeet, local) | **Yes (ONNX Whisper via sherpa-onnx, 5 pinned models incl. multilingual)** |
| Private one-app capture | Not documented | Yes | **Yes** |
| Published latency numbers | Relative speedups only | Yes (p50/p95 table) | **Component timings; local pipeline p50/p95** |
| Price | ChatGPT subscription | Free + model usage | **Free + model usage** |

## Where Windfall leads, matches and trails

**Leads or matches**

- Windows-native and open source: neither competitor ships an MIT Windows-native desktop agent as one Rust executable.
- Model freedom and interoperability: BYOM including local servers, plus an MCP server and loopback dashboard.
- In-process ONNX speech on Windows: `stt = "local"` runs Whisper without a server or Python, with five pinned models including multilingual ones.
- No subscription, no telemetry, local keys in Credential Manager.
- Overlay, guide mode, element targeting, Esc twice, confirmation gate, private one-app capture: all present and tested.
- Local command overhead is microseconds, measured, and published.

**Trails**

- Skydive's continuous video and audio streaming into a frontier model is the
  main reason it reports 5x to 26x speedups. Windfall's Live mode streams voice
  and change-gated frames, not continuous video.
- Skydive has OpenAI's frontier models; Windfall has whatever model the user
  brings. Model quality is not something the Windfall code can fix.
- Freefall has a macOS-native app, 30k stars of community, a broader local
  ONNX speech catalog (parakeet, canary, whisper variants) and a public
  p50/p95 latency page. Windfall now runs ONNX Whisper in-process too
  (sherpa-onnx, statically linked, `stt = "local"`) with five pinned models
  including multilingual ones (French and German clips verified), but
  Freefall's engine also loads its parakeet/canary models, and Windfall's
  latency evidence is component-level.
- Freefall also covers macOS and preview Linux; Windfall is Windows-only.

## Why the HF-format speech catalog stays server-only

The four pinned Freefall-compatible exports (parakeet, canary, whisper-small,
whisper-turbo) are Hugging Face Optimum graphs: a merged KV-cache decoder with
per-layer past tensors and a GPT-2 BPE tokenizer. The in-process engine is
sherpa-onnx, whose Whisper decoder expects six tensors (tokens, self K, self V,
cross K, cross V, offset) with whisper.cpp-style cache shapes and model metadata
such as `n_text_layer`, `sot_sequence` and `n_text_ctx` (see the vendored
`offline-whisper-model.cc` in the sherpa-rs-sys crate). Those interfaces do not
match, so loading them would mean adding a second inference engine and a second
ONNX Runtime to the binary. They stay downloadable for `whisper-local` servers,
and `windfall speech-model list` labels them that way.

## Rules this project keeps

- Never say "beats" without a same-machine measurement of the same task.
- Quote the competitor's own claim as theirs (OpenAI's 17x, Freefall's 23 ms),
  never as an independent verification.
- A feature is "implemented" only with code and a test; see
  `docs/USE_CASE_UAT.md`.
- Update this file when a competitor's public facts change; the date above is
  the research date.
