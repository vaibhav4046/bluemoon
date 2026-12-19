<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/windfall-logo-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/windfall-logo-light.png">
    <img src="assets/windfall-logo-light.png" alt="Windfall" width="340">
  </picture>
</h1>

<p align="center">
  <a href="https://github.com/vaibhav4046/windfall/actions/workflows/ci.yml"><img src="https://github.com/vaibhav4046/windfall/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D4?logo=windows" alt="Windows 10 and 11 x64">
  <img src="https://img.shields.io/badge/Rust-single%20exe-orange?logo=rust" alt="Rust single binary">
  <img src="https://img.shields.io/badge/models-BYOM-2A3342" alt="Bring your own model">
</p>

<p align="center"><b>Windows-native voice + screen agent in Rust. Bring your own model. Own your desktop.</b></p>

<p align="center">
  <img src="assets/windfall-demo.gif" alt="Windfall in motion: Canopy Glass popover and Studio dashboard in dark and light themes." width="760">
</p>

Windfall is a Windows-native, open-source alternative to OpenAI Skydive. It watches your screen, hears what you say, and operates your desktop: it plans in short command lines that execute the moment each line streams in. One about-28 MB Rust binary, no Python runtime, no Electron, no CDN, no telemetry. Every model role (planner, decider, speech-to-text, live voice) is a `provider:model` string you choose, from a hosted API down to a local server on your laptop.

It was rebuilt clean-room for Windows after studying [Freefall](https://github.com/walidboulanouar/freefall) (MIT). Where Freefall pairs a Python brain with a macOS Swift app, Windfall is a single MSVC binary using Windows Graphics Capture, COM UI Automation, SendInput, low-level hooks, Direct2D, WASAPI and Windows Speech.

## Why Windfall

| | OpenAI Skydive | Freefall | **Windfall** |
|---|---|---|---|
| Open source | No | Yes (MIT) | **Yes (MIT)** |
| Platform | macOS and Windows (ChatGPT desktop app) | macOS app; Windows and Linux preview CLI | **Windows 10 / 11 x64 native** |
| Stack | Closed | Python brain + Swift app | **Rust workspace, one `windfall.exe`** |
| Models | OpenAI only | Any (BYOM) | **Any (BYOM), 6 ready presets** |
| Surface | ChatGPT desktop interface | macOS companion + CLI | **Skydive-style glass popover, 12-column Studio dashboard, system tray, CLI, MCP server** |
| Token savers | n/a | local instant commands, live session trims | **Instant fast path, change-gated capture, UIA cache, adaptive escalation, live trims, optional Headroom proxy preset** |
| Price | ChatGPT Pro / Business Premium subscription | Free, you pay model usage | **Free, MIT, you pay model usage** |

## Install

**Prebuilt (Releases).** Grab `windfall.msi` (x64 installer) or the portable `windfall.exe` from [Releases](https://github.com/vaibhav4046/windfall/releases/latest), then verify the SHA-256 printed in the release notes.

> **Honest note:** binaries are not Authenticode-signed yet (no organization certificate yet), so Windows SmartScreen may warn on first launch. Verify the hash or build from source below.

**From source** (needs Windows 10/11 x64, a Rust stable MSVC toolchain, and LLVM's libclang for the local speech bindings; set `LIBCLANG_PATH` if bindgen cannot find it):

```powershell
git clone https://github.com/vaibhav4046/windfall.git
cd windfall
cargo build --release --locked
.\target\release\windfall.exe --help
```

`.\scripts\build-release.ps1` does the full release path: locked release build, the cross-process `WINDFALL_RELEASE_BIN` E2E test against the built exe, SHA-256 printout, and `target\release\windfall.msi` when WiX v4 is installed (`dotnet tool install --global wix`).

## Quickstart

```powershell
windfall               # a short welcome with what to try first
windfall start         # open the companion and just talk (starts your local model when needed)
windfall demo          # scripted dry run: no key, no network, nothing touched
windfall doctor        # checks OS, hardware tier, displays, capture, UIA, hooks, models
windfall bench         # real measured timings on this machine
windfall discover      # finds installed AI apps, local servers, configured keys
windfall connect --all # registers Windfall MCP with Claude, Cursor, Windsurf, VS Code, Antigravity, Gemini CLI, OpenCode
windfall serve         # local dashboard on loopback (web UI + JSON API)
windfall tray          # single-instance tray daemon; Ctrl+Shift+Space opens the Companion Popover
windfall voice         # push-to-talk: record one utterance, transcribe it, run it
windfall say "All done."  # offline Windows SAPI speech: no network, no key
```

Try a task without a key (dry-run is the default and posts nothing):

```powershell
windfall run "open notepad and type hello" --provider fake:demo
```

Act for real inside one app while your pointer stays put (background mode uses UI Automation):

```powershell
windfall run "search for windfall in the browser" --mode background --provider openrouter:anthropic/claude-sonnet-4.6 --target-app chrome
```

Use your real mouse and keyboard, with instant human takeover (drive mode):

```powershell
windfall run "fill the form" --mode drive --provider openai:gpt-4o
```

Full-duplex Live mode over WebSocket (microphone streams in, replies play through WASAPI, speaking cuts the agent's audio for barge-in):

```powershell
windfall run "watch the browser and summarize errors" --live --provider gemini-live:gemini-2.5-flash
windfall run "help me fill this form" --live --mode background --provider openai-realtime:gpt-4o-realtime-preview
```

## Four modes

| Mode | What it does | Your pointer | When you touch mouse or keyboard |
|---|---|---|---|
| **dry-run** (default) | Plans the input and shows each step. Posts nothing. | untouched | current command stops |
| **background** | Acts inside the target app through UI Automation (press, focus, insert text), falling back to app-directed input. Another app can stay in front. | never moves | nothing, keep working in other apps |
| **drive** | Real mouse and keyboard input through SendInput, like a person. | moves | you take over: the command stops and held keys and buttons are released |
| **guide** | Answers "how do I...?" and draws on the screen (point, circle, arrow, highlight, ink). Refuses acting commands. | never moves | nothing, you are meant to follow along |

In every mode, **Esc twice within one second** stops everything. Risky actions open a native Hold-Amber countdown confirmation (Cancel on Esc, Now on Enter); no answer means no. Moving the mouse or typing also preempts a run.

## Instant commands

These phrases are answered locally by the built-in fast path before any planner request, so they cost zero model tokens (a test proves the provider is never called):

| Say or type | Runs |
|---|---|
| scroll up / down [N], a little more, again | `scroll` at the pointer or screen centre |
| next tab, previous tab | `press control+tab`, `press control+shift+tab` |
| zoom in, zoom out | `press control+=`, `press control+-` |
| click, double click, right click | click at the pointer |
| type hello, type "see you at 5, ok" | `type "..."` |
| open notepad, open chrome, open example.com | `open "..."` (apps, folders, bare domains, `mailto:`) |
| pause the music, next track, previous track, stop media | media transport keys |
| switch to chrome, put notepad on the left, maximize it, close it | real Win32 window move / arrange / close (close is confirm-gated) |
| set a timer for 5 minutes, remind me in 90 seconds to stretch | `timer ...` (fires while Windfall runs) |
| record my screen for 3 seconds | `record 3` proof clip |

## Local tools

These commands need no model and no key, and they work in every mode:

| Command | What it does |
|---|---|
| `timer 5m "tea"` | reminder that fires while Windfall runs: speaks the label and shows it in the companion overlay |
| `search "query"` | real keyless web search (Bing HTML, DuckDuckGo fallback); titled URLs and snippets come back to the model as feedback, or print with `windfall search` |
| `record 3 ["clip.avi"]` | records the screen into a motion-JPEG AVI proof clip (also `windfall record 3 --out clip.avi`) |
| `clipboard copy "text"`, `clipboard paste`, `clipboard read` | text clipboard round trip; paste goes through the normal mode path |

## Bring your own model

Every role is independent:

```toml
[model]
planner  = "openrouter:anthropic/claude-sonnet-4.6"   # the VLM that plans
decider  = "local"                                    # fast judgments: offline heuristics or any model
stt      = "native"                                   # offline Windows SAPI, local ONNX (sherpa), whisper-local, openai:..., groq:..., gemini:...
live     = ""                                         # realtime model for Live mode
routing  = "dual"                                     # dual | single | hybrid-local
```

Provider presets built in: `openai`, `openai-realtime`, `anthropic`, `gemini`, `gemini-live`, `gemini-computer-use`, `openrouter`, `groq`, `deepseek`, `xai`, `qwen-live`, `vercel`, `azure-openai`, `chatgpt` / `codex`, `ollama`, `lmstudio`, `jan`, `gpt4all`, `koboldcpp`, `anythingllm`, `foundry-local`, `vllm`, `llama-cpp`, `openai-compatible`, `whisper-local`, `custom`, plus `fake:demo` for offline runs.

`windfall.example.toml` carries six presets that are parse-tested against the real config parser:

1. **Cloud Dual**: strong cloud planner plus a cheap decider model.
2. **6 GB VRAM Local Single**: `llama-cpp:qwen2.5-vl-7b` with `max_tokens = 512`.
3. **Hybrid-Local**: local planner first, cloud fallback only when a command visibly failed.
4. **Offline Demo**: `fake:demo`, no key, no network, nothing touched.
5. **Headroom Token Saver**: points `headroom:...` at a local Headroom proxy on `127.0.0.1:8787` (optional third-party tool, see below).
6. **Local Gemma 4B**: `ollama:gemma3:4b`, a free offline planner through Ollama.

Keys are read at call time from environment variables (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, `OPENROUTER_API_KEY`, ...) or from Windows Credential Manager (`windfall vault set/get/list/delete`, never echoes secrets). Local servers need no key. Keys are scrubbed from errors and never written by Windfall to config files or logs.

## How it works

```mermaid
flowchart LR
    S[WGC / GDI screen stream<br/>change-gated] --> P
    V[Voice<br/>VAD + STT] --> P
    P[Planner VLM<br/>one command per line] -->|each line dispatched as written| G
    D[Decider<br/>fast bounded questions] --> G
    G[Two-tier safety gate<br/>rules + risk + confirm] --> E[Executor<br/>UIA background or SendInput]
    E --> M[Your Windows desktop]
    M -->|fresh frames| S
    U[You: Esc twice,<br/>mouse or keyboard] -.->|takeover| E
    I[Instant commands] --> G
```

Frames arrive as the screen changes instead of as screenshot turns, and each command line is gated and executed while the model is still writing the next one. Element commands like `press #3` or `type #5 "text"` target UI Automation elements by table number; the element is re-checked before acting and password field values are never read. `windfall tray` adds the system tray icon and the `Ctrl+Shift+Space` glass Companion Popover (`?view=popover`) next to the full Studio dashboard.

## Measured, not claimed

`windfall bench -n 10` on the release build (Windows 11 Home 10.0.26200, x86_64, rustc 1.100.1, LTO):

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

Both the capture and UIA rows are load- and target-sensitive. On the same machine and code, live capture has read between 3.3 and 27.0 fps across runs (12.8 fps here, on a busy machine), and the UIA walk between 110.5 ms against a 14-element window and about 2 s against a 150-element one (271.6 ms against this 3-element one). The local pipeline row is the part Windfall owns: instant match, parse, safety gate and input plan, with model time and OS dispatch excluded. Treat them as measured range, not a spec. Methodology and all full tables: [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

## Saving tokens

Before spending a call, Windfall tries not to make it. The built-in savers always work with no proxy: instant commands skip the planner, change-gated capture skips JPEG encoding on unchanged screens (about 0.01 ms), the UIA element table is cached for 400 ms or until frames advance, chat history is bounded to the newest 24 entries with 10 lines per turn, adaptive escalation reaches for a bigger model only after a visible failure, hardware tiers tune capture FPS and quality, and Live sessions enable context compression, session resumption and image pruning.

**Optional Headroom proxy:** [Headroom](https://pypi.org/project/headroom-ai/) (`headroom-ai` 0.46.0) is a separate local proxy that compresses tool output and history. `[providers.headroom]` points at `http://127.0.0.1:8787/v1`, and PRESET 5 wires `planner = "headroom:anthropic/claude-sonnet-4.6"`. The preset is parse-tested; `headroom-ai` was not installed on the build machine, so a live proxy round-trip is unverified and no compression percentage is claimed. Details: [docs/TOKEN_SAVING.md](docs/TOKEN_SAVING.md).

## Safety

- **Two-tier deterministic gate.** Tier 1 blocks destructive shell patterns and risky key combinations. Tier 2 asks a bounded risk model (or the offline heuristic); a failed or timed-out risk check fails closed. Sending, deleting, paying and entering credentials require your explicit yes.
- **Passwords stay out.** Password and secure fields are never read; their values never appear in the UIA table or traces, and acting on them by element number is refused.
- **Your input wins.** Esc twice stops everything. In drive mode a human mouse or keyboard event preempts the agent and releases held keys; assistive pointer tolerance is configurable.
- **No self-capture.** The Direct2D overlay uses `WDA_EXCLUDEFROMCAPTURE`, so the agent never sees its own ink or dialogs. Excluded apps (password managers by default) and Private one-app mode keep other windows out of frames.
- **Nothing leaves your machine** except frames, text and audio sent to the model provider you chose. No telemetry. Local APIs bind loopback and require a bearer token.

## Use it from other agents (MCP)

```powershell
windfall mcp                            # stdio: claude mcp add windfall -- windfall mcp
windfall mcp --http 127.0.0.1:8766      # streamable HTTP with a bearer token
windfall connect --all                  # register with every detected AI app on this PC
```

| Tool | What it does |
|---|---|
| `windfall_observe` | Latest frame label, mode, active tasks and desktop state |
| `windfall_run_task` | Start a task (`text`, `mode`, optional provider/target app), returns a task id |
| `windfall_task_status`, `windfall_tasks` | Follow one task or list them |
| `windfall_act` | Send command lines through the Tier 1 gate and offline risk check |
| `windfall_decide` | Ask the decision model a bounded question about the current frame |
| `windfall_stop` | Stop the planner and cancel pending commands |
| `windfall_set_mode` | Switch between `dry-run`, `background`, `drive` and `guide` while idle |

## Windows internals

- **Capture:** Windows Graphics Capture (`Direct3D11CaptureFramePool` to staging readback) with a GDI BitBlt fallback, change-gated by a 64x36 luma thumbnail diff and heartbeat.
- **UI Automation:** COM MTA engine on a dedicated thread with a cached subtree walk (`ControlViewCondition`, offscreen pruning), `#N` element tables and runtime-id relocation, verified against real Win32 fixture windows.
- **Input:** SendInput with absolute virtual-desktop coordinates and unicode typing, low-level keyboard and mouse hooks, Bezier cursor motion, human preemption.
- **Overlay:** Direct2D click-through layered window with the 7-state companion orb, status pill, Freefall-style Drop flight along a quadratic Bezier arc with a 12-dot trail, speech bubble, click ripple and Hold-Amber confirmation countdown.
- **System integration:** Windows Credential Manager vault, WASAPI audio in/out, SAPI 5.4 offline TTS and STT, per-monitor DPI v2, system tray with single-instance mutex and global hotkey.

## Documentation

- [Architecture](docs/ARCHITECTURE.md): ten crates, brain loop, invariants, threads.
- [Windows internals](docs/WINDOWS_INTERNALS.md): WGC, UIA, hooks, overlay, tray.
- [Freefall parity spec](docs/FREEFALL_PARITY_SPEC.md): what was studied and how it maps to Windows.
- [Benchmarks](docs/BENCHMARKS.md): measured numbers and methodology.
- [Saving tokens](docs/TOKEN_SAVING.md): built-in savers and the optional Headroom preset.
- [Design system](docs/DESIGN_SYSTEM.md): Canopy Glass tokens, themes and accessibility.
- [Use-case UAT matrix](docs/USE_CASE_UAT.md): honest status of 80 real use cases (5 implemented, 74 partial, 1 gap).
- [How Windfall compares with Skydive and Freefall](docs/COMPARISON.md): sourced facts, a feature matrix and where each product actually leads.
- [Demo script](docs/DEMO.md): the 20-second pitch.
- [Progress](PROGRESS.md): what is done and every known limitation.
- [Security policy](SECURITY.md) and [Contributing](CONTRIBUTING.md).

## FAQ

**Do I need an API key?** Not to try it. `windfall demo` is scripted and offline, `fake:demo` needs no key, and a local Ollama, LM Studio, llama.cpp or vLLM server needs none either. Cloud providers need their own key in the environment or `windfall vault`.

**Why did `windfall doctor` exit 1?** It reports every check and fails when the configured cloud provider's key is missing or a probe fails. Point the config at a local model or set the named environment variable.

**Is it code-signed?** Not yet. There is no Authenticode certificate, so the shipped `.exe` and `.msi` are unsigned. Verify the SHA-256 in the release notes.

**What about offline speech-to-text?** Offline TTS and STT default to Windows SAPI 5.4 (`native`, no network, no key). Windfall also runs ONNX speech models in-process through sherpa-onnx: `windfall speech-model install sherpa:whisper-base.en`, then `stt = "local"` (or `windfall transcribe clip.wav --stt local`). The pinned catalog is five Whisper models, all loadable in-process, including multilingual `sherpa:whisper-small`, `sherpa:whisper-base` and `sherpa:whisper-tiny`. `whisper-local` remains a separate provider for any loopback Whisper server you run.

**Is Headroom integrated?** As an optional, parse-tested proxy preset only. Windfall does not bundle Headroom, and the preset was not exercised against a live proxy on the build machine.

**Why is the use-case matrix mostly partial?** Many tasks are reachable through generic primitives (planner, safety gate, executor, UIA, SendInput) but lack app-specific automation and a dedicated test. The [UAT matrix](docs/USE_CASE_UAT.md) marks every row honestly; the remaining gap is camera/gesture input, while timers/reminders, live web search and screen recording now have real primitives.

**Windows only?** Yes. Windfall targets Windows 10/11 x64 and uses Windows-only APIs throughout.

## Roadmap

- Authenticode-signed `.exe` and `.msi` releases.
- Broader multilingual speech model coverage.
- Verified live Headroom proxy round-trip and measured token savings.
- App-specific automation for the remaining use-case gaps.
- Wider live-provider test coverage.

## Contributing

Pull requests are welcome. Tests run offline with no network and no real input injection; see [CONTRIBUTING.md](CONTRIBUTING.md) for setup, the local gate commands, and the rules that keep the safety gate trustworthy. Report vulnerabilities privately per [SECURITY.md](SECURITY.md).

## License

MIT. See [LICENSE](LICENSE). Architecture inspired by Freefall (MIT); see [NOTICE](NOTICE). Not affiliated with OpenAI, Anthropic, or the Freefall maintainers.
