# Windfall

**Windows-native voice + screen agent in Rust. Bring your own model.**

Windfall watches your screen, hears what you say, and operates your desktop:
it plans in short command lines that execute as they stream. It runs entirely
as one native Rust binary - no Python runtime, no Electron - and every model
role (planner, decision model, speech-to-text, live model) is a
`provider:model` string you choose, from a cloud API down to a local server
on your laptop.

Inspired by [Freefall](https://github.com/walidboulanouar/freefall) (MIT), the
open-source alternative to OpenAI Skydive - rebuilt clean-room for Windows.

## Why Windfall

|  | OpenAI Skydive | Freefall | **Windfall** |
|---|---|---|---|
| Open source | No | Yes (MIT) | **Yes (MIT)** |
| Platform | macOS | macOS app; Windows/Linux preview CLI | **Windows-native** |
| Models | OpenAI only | Any (BYOM) | **Any (BYOM)** |
| Stack | - | Python brain + Swift app | **Rust, single binary** |
| Price | Paid ChatGPT plans | Free | **Free** |

Both Skydive and Freefall are macOS-first. Windows users had no native agent
of their own - Windfall is that: Windows Graphics Capture, UI Automation
background control, SendInput, low-level hooks, Direct2D overlay, per-monitor
DPI v2.

## Quickstart (Windows)

```powershell
cargo build --release
.\target\release\windfall.exe demo      # scripted dry run: no key, nothing touched
.\target\release\windfall.exe doctor    # what this machine has, and fixes in plain words
.\target\release\windfall.exe bench     # real measured timings on this machine
.\target\release\windfall.exe serve     # the local dashboard (web UI + JSON API)
.\target\release\windfall.exe voice     # talk instead of typing (needs model.stt)
.\target\release\windfall.exe replay    # six-clock latency table of the newest run
.\target\release\windfall.exe notes add Notepad "Use short lines"
```

Try it on your desktop (dry run is the default, and it injects nothing):

```powershell
.\target\release\windfall.exe run "open notepad and type hello" --provider ollama:qwen2.5-vl
```

Act for real - background mode controls the target window through UI
Automation while your pointer stays put:

```powershell
.\target\release\windfall.exe run "search for windfall in the browser" --mode background --provider openrouter:anthropic/claude-sonnet-4.6 --target-app chrome
```

Drive mode uses your real mouse and keyboard; moving the mouse takes over
instantly, Esc twice stops everything:

```powershell
.\target\release\windfall.exe run "fill the form" --mode drive --provider openai:gpt-4o
```

## Bring your own model

Every role is independent. Built-in presets: `openai`, `anthropic`, `gemini`,
`openrouter`, `groq`, `deepseek`, `xai`, `azure-openai`, `ollama`, `lmstudio`,
`vllm`, `llama-cpp`, `custom`.

```toml
[model]
planner  = "openrouter:anthropic/claude-sonnet-4.6"   # the VLM that plans
decider  = "local"                                    # fast judgments: offline or any model
stt      = "openai:gpt-4o-mini-transcribe"             # or whisper-local
live     = ""                                         # realtime model for Live mode
routing  = "dual"                                     # dual | single | hybrid-local
```

A 6 GB VRAM laptop preset:

```toml
[model]
planner = "llama-cpp:qwen2.5-vl-7b"
decider = "local"
routing = "single"
max_tokens = 512
```

Keys are read from the environment (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, ...)
at call time and never written to disk. Local servers need no key at all.

## How it works

```mermaid
flowchart LR
    S[WGC screen stream<br/>change-gated] --> P
    V[Voice<br/>VAD + STT] --> P
    P[Planner VLM<br/>one command per line] -->|each line as written| G
    D[Decision model<br/>fast bounded questions] --> G
    G[Safety gate<br/>rules + risk + confirmation] --> E[Executor<br/>UIA or SendInput]
    E --> M[Your Windows desktop]
    M -->|fresh frames| S
    U[You: Esc twice,<br/>mouse or keyboard] -.->|takeover| E
```

Four modes: **dry-run** (plans, clicks nothing), **background** (acts in the
target app through UI Automation, pointer untouched), **drive** (real input,
instant human takeover), **guide** (explains, points and draws, never acts).

## Measured, not claimed

`windfall bench` on this machine (Windows 11, release with LTO, x86_64):

| What | Measured |
|---|---|
| DSL assemble + parse (5 lines) | 0.022 ms |
| Safety Tier-1 (3 commands) | 2.6 ms |
| JPEG encode 1280x720 | 10.1 ms |
| Change gate (thumb + diff) | 0.007 ms |
| Input plan (click) | 0.001 ms |
| Live capture (full screen) | 14.8 fps, 67 ms/frame |
| UIA tree (foreground window) | 998 ms, 150 elements |

Full methodology: [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

## Safety
- The gate is non-bypassable: destructive shell commands are blocked,
  irreversible actions (send, delete, pay, credentials) need your yes, and a
  failed risk score fails closed.
- Password fields are never read; values never appear in the element table.
- The overlay is excluded from capture, so the agent never sees its own
  drawings.
- Nothing leaves your machine except frames and text sent to the model you
  picked. No telemetry.

## Use it from other agents (MCP)

```powershell
windfall mcp                     # stdio: claude mcp add windfall -- windfall mcp
windfall mcp --http 127.0.0.1:8766   # HTTP with a bearer token
```

Tools: `windfall_observe`, `windfall_run_task`, `windfall_task_status`,
`windfall_tasks`, `windfall_act`, `windfall_decide`, `windfall_stop`,
`windfall_set_mode`.

## Documentation

- [Architecture](docs/ARCHITECTURE.md) - crates, loop, invariants, threads.
- [Windows internals](docs/WINDOWS_INTERNALS.md) - WGC, UIA, hooks, overlay.
- [Freefall parity spec](docs/FREEFALL_PARITY_SPEC.md) - what was studied and
  how it maps to Windows.
- [Benchmarks](docs/BENCHMARKS.md) - measured, not claimed.
- [Demo script](docs/DEMO.md) - the 20-second pitch.
- [Progress](PROGRESS.md) - what is done, what is honest-limitation.

## License

MIT. See [LICENSE](LICENSE). Architecture inspired by Freefall (MIT); see
[NOTICE](NOTICE).
