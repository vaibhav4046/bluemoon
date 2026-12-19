# Windfall architecture

Native Windows voice + screen agent in Rust. One binary, ten crates, every
model role pluggable (BYOM).

## Crate map

```
windfall/
├── crates/
│   ├── windfall-core      shared types, streaming DSL, coordinates, config,
│   │                      wire protocol, frame codec, change gate, trace store,
│   │                      window/process identity
│   ├── windfall-safety    deterministic two-tier gate, risk heuristics,
│   │                      prompt-injection shield
│   ├── windfall-capture   WGC + GDI backends, display enumeration, the
│   │                      change-gated capture session with privacy masking
│   │                      (excluded apps + Private one-app-only mode)
│   ├── windfall-uia       COM MTA UI Automation engine: cached subtree walk,
│   │                      #N tables, background actuation, pixel snapping
│   ├── windfall-input     SendInput actuator, key maps, Bezier cursor,
│   │                      low-level hooks, human preemption
│   ├── windfall-overlay   Direct2D click-through layered overlay, teach ink,
│   │                      Drop flight/ripple, status pill, safety modal
│   ├── windfall-voice     WAV I/O, energy VAD, WASAPI mic capture, STT
│   │                      (SAPI offline, OpenAI/Gemini/DeepSeek/chat-audio)
│   ├── windfall-llm       BYOM router: OpenAI-compatible, Anthropic, Gemini,
│   │                      OpenCode Zen, OpenAI Responses, ChatGPT/Codex,
│   │                      decider, fallback chain, live backends, Dexter
│   ├── windfall-mcp       MCP server (stdio + HTTP), JSON-RPC dispatch,
│   │                      DesktopControl trait, loopback dashboard API +
│   │                      embedded Companion UI (`crates/windfall-mcp/ui/`)
│   └── windfall-cli       the `windfall` binary: brain loop, live desktop,
│                          steering + escalation, prompt, executor, tray,
│                          doctor, bench
```

Dependency direction is strictly downward: `cli -> {brain deps} -> core`, never
a cycle. `core` is OS-neutral (Windows code behind `cfg(windows)`); every
Win32 backend lives in its dedicated crate.

## The agent loop (`windfall-cli/src/brain.rs`)

```
        +-------------+     +-------------+     +-------------+
        | FrameSource |---->|   prompt    |---->|  ModelProvider |
        |  (capture + |     | system +    |     |  (BYOM router) |
        |   UIA table)|     | context     |     +-------+--------+
        +-------------+     +-------------+             |
                                                       v  streamed text
                                              +-----------------+
                                              | LineAssembler    |
                                              |  complete lines  |
                                              +--------+--------+
                                                       |
                                              +--------v--------+
                                              |   SafetyGate     |  Tier 1 rules
                                              |  allow/confirm/  |  + Tier 2 score
                                              |      block       |
                                              +--------+--------+
                                                       | allow
                                              +--------v--------+
                                              |    Executor      |  dry-run / background
                                              |  (UIA or input)  |  / drive / guide
                                              +--------+--------+
                                                       |
                                              +--------v--------+
                                              | TraceStore JSONL | + feedback -> next turn
                                              +-----------------+
```

Before a turn, the loop records the frame-transform (origin, scale) from the
capture session and hashes the latest JPEG (`fnv1a_64`). If a Drive or
Background turn follows a previous action and the screen pixels did not change
(`turns > 1`, hash unchanged), the context gets the explicit warning
`visual check: screen pixels did not change after the previous action — verify
focus, target coordinates, or try a different element`. The `Brain` is built
from a config snapshot and a `FrameSource`, so tests can drive it with mock
frames and a loopback model server.

Invariants:

1. **The gate is non-bypassable.** Every line that could touch the desktop is
   assessed first; a `Block` is final, a `Confirm` needs a human, and a failed
   Tier-2 score fails closed.
2. **Dry-run posts nothing.** It prints the planned input operations, with
   typed text shown as `unicode U+XXXX`, never the characters.
3. **Background never moves the pointer.** It acts through UIA patterns; when
   there is no element it refuses instead of falling back to the mouse.
4. **History is explicit and bounded.** Each turn rebuilds context from
   explicit lists (confirmed, feedback, transcript, tasks, notes, elements).
   The chat log is a capped, clearable 24 entries; its last 10 lines feed
   `Brain::with_history`, mid-task steering enters through `with_steer`
   (`POST /api/steer`), and a repeated or failed turn escalates through
   `with_escalation` to the fallback provider. `POST /api/chat/clear` resets
   the log; nothing accumulates silently.
5. **Held input is always released.** On error, stop, or exit the backend
   drains its held keys/buttons, mouse buttons first.
6. **Privacy masking happens at capture.** `exclude_apps` rectangles and, in
   Private one-app mode, every pixel outside the selected `only_app` window
   are painted black inside `CaptureSession` before the frame leaves it
   (`mask_excluded` / `mask_outside_rects`, tested by
   `mask_outside_keeps_only_private_app_pixels`).

## BYOM: every model role is a string

`provider:model` selects an endpoint from `[providers.*]` in `windfall.toml`.
The same trait serves cloud and local:

| Role | Config key | Default |
|---|---|---|
| Planner (VLM) | `model.planner` | `ollama:qwen2.5-vl` |
| Decider (fast judgments) | `model.decider` | `local` (offline heuristics) |
| Grounder (visual `@"target"` refs) | `model.grounder` | empty (UIA/decider fallback) |
| Speech to text | `model.stt` | empty (offline `native` SAPI) |
| Live (realtime) | `model.live` | empty |
| Escalation / fallbacks | `model.fallback_models` | `[]` |

`routing = dual | single | hybrid-local` decides how many models are in play;
on a 6 GB laptop `single` with a local VLM is the intended preset.

Newer providers include OpenCode Zen (`opencode` / `opencode-go`, key env
`OPENCODE_API_KEY` / `OPENCODE_CUSTOM_API_KEY`, base
`https://opencode.ai/zen/v1`; the OpenAI-compatible adapter adds a random
`x-opencode-session` UUID header there). STT resolves `opencode*` providers to
`OpenAiChatAudioStt` (`windfall-voice/src/stt.rs`), so a chat-audio endpoint
can transcribe without a separate whisper server.

`fallback_models` does two jobs. `resolve_with_fallbacks` walks the chain when
the primary provider cannot be resolved or errors; `LocalDesktop` also takes
the first entry that names a different model and attaches it through
`Brain::with_escalation` (`desktop.rs`). When a turn has a failed command or
another turn starts to repeat, the next turn is sent to the escalation
provider, which emits the trace text
`adaptive escalation -> <provider> (turn N)`; tested by
`adaptive_escalation_and_visual_check_trigger_on_failure`.

## Token savers and the optional Headroom proxy

Before spending a model call, Windfall tries local instant commands, the
change gate, a 24-entry/10-line chat history bound, the offline decider,
adaptive escalation, and UIA table reuse. See
[docs/TOKEN_SAVING.md](TOKEN_SAVING.md) for the table and the tested claims.
An optional third-party Headroom proxy can sit behind the `headroom` provider
entry shipped in `windfall.example.toml` (`PRESET 5`, loopback
`http://127.0.0.1:8787/v1`); that preset is parse-tested only, because
`headroom-ai` was not installed on the build machine and a live proxy
round-trip was not verified.

## Local tools (`timer`, `search`, `record`, `clipboard`)

Four commands run in the brain instead of the input executor, because they do
not move the pointer:

- `timer 5m "tea"` schedules a callback on `windfall_core::timer::TimerBoard`
  (one sleeping thread per reminder). While the process runs, the callback
  speaks the label with the offline voice and updates the companion overlay.
- `search "query"` calls `windfall_llm::websearch` (Bing HTML first,
  DuckDuckGo fallback, both keyless) and feeds titled URLs and snippets back
  to the model for fact-checking.
- `record 3` drives a normal `CaptureSession` through
  `windfall_capture::record` into a motion-JPEG AVI with a real idx1 index.
- `clipboard copy "text"` and `clipboard read` use
  `windfall_core::clipboard` (Win32 clipboard behind a trait with a memory
  test double). `clipboard paste` is rewritten to `press control+v`, so it is
  planned in dry-run and refused in background mode like any shortcut.

## Local ONNX speech (`windfall-voice/src/local_onnx.rs`)

The built-in local recognizer runs Whisper through sherpa-onnx (ONNX Runtime,
statically linked into the executable). Weights come from the pinned catalog in
`local_speech.rs` (five loadable Whisper models: `sherpa:whisper-base.en`,
`whisper-small`, `whisper-base`, `whisper-tiny.en`, `whisper-tiny`, the last
three multilingual) and are installed with `windfall speech-model install
<spec>` after SHA-256 verification. `stt = "local"` loads the best installed
model; `windfall transcribe clip.wav --stt local` runs it on a file. Audio is
resampled to 16 kHz mono and inferred on a blocking thread, so the async voice
loop stays free. The four Freefall-compatible catalog entries (parakeet,
canary, whisper-small/turbo) are downloaded and verified but not loadable by
this engine yet.

## Threads

| Thread | Owns | Talks via |
|---|---|---|
| main (tokio) | brain loop, MCP/daemon | channels |
| `windfall-capture` | WGC/D3D11 or GDI, change gate, JPEG | bounded frame channel |
| `windfall-uia` | COM MTA apartment, IUIAutomation | request/reply channel |
| `windfall-hooks` | WH_KEYBOARD_LL / WH_MOUSE_LL + message pump | shared atomics |
| `windfall-overlay` | layered window, Direct2D, message pump | shared ink + WM_APP |
| `windfall-mic` | WASAPI stream | audio chunk channel |
| timer threads | one sleeping thread per reminder | callback |
| live desktop | `LocalDesktop` live task thread + mic/audio pumps | events broadcast + steering channel |
| task threads (MCP) | one Brain run each | task table + chat log |

COM pointers never cross threads: the UIA engine exposes only plain-data
requests (`hwnd`, `UiaElement`, action) over a channel.

## Live desktop and Companion API (`windfall-cli/src/desktop.rs`, `windfall-mcp/src/dashboard.rs`)

`LocalDesktop` is the `windfall-mcp::DesktopControl` implementation behind the
CLI and the loopback dashboard. It owns the task table, a capped chat log
(24 entries; last 10 lines feed `Brain::with_history`), the active live task
handle, and a single steering sender (`POST /api/steer` delivers text into
the running brain; tested by `mid_task_steering_reaches_brain_turn_context`).
Each task thread builds its own `CaptureSession` (with `exclude_apps` and the
selected `only_app`), UIA tree, gate and executor, and turns are scaled back
to physical desktop coordinates by `scale_command_to_desktop`.

Dashboard HTTP surface (loopback only, embedded in the binary):

| Method | Route | Auth |
|---|---|---|
| GET | `/`, `/assets/*` | open; HTML has the session token injected into a `<meta name="wf-token">` tag |
| GET | `/ws` | open (read-only status + event stream) |
| GET | `/api/status`, `/api/config`, `/api/apps`, `/api/models`, `/api/speech`, `/api/windows`, `/api/runs`, `/api/replay/:id`, `/api/metrics`, `/api/notes`, `/api/compare` | open (read-only telemetry; `api/config` returns provider names only, not keys) |
| GET | `/api/frame` | bearer token - Live Vision Peek: one masked JPEG + element count |
| POST | `/api/act`, `/api/task`, `/api/voice`, `/api/stop`, `/api/mode`, `/api/notes`, `/api/connect` | bearer token |
| POST | `/api/steer`, `/api/private`, `/api/model`, `/api/chat/clear`, `/api/live/start`, `/api/live/stop` | bearer token |

The UI in `crates/windfall-mcp/ui/` is zero-dependency HTML/CSS/JS: `?view=popover`
is the default 392px Companion popover (chat thread, single voice+text dock,
orb, mode track, confirm pill); `?view=studio` is the full Studio view. Both
ship inside the binary via `include_str!` and make no external requests.

## Wire protocol (for external clients and the daemon)

`windfall-core/src/protocol.rs` implements the JSON envelope
`{type, id, session, ts, data}` and the 13-byte binary media header
`>BdI` (kind, timestamp, seq) used by Freefall v1, so existing clients can
speak to a Windfall daemon. Only loopback transports are used.

The local control surface on top of that is HTTP/WebSocket (above) and the MCP
JSON-RPC server (`windfall mcp` over stdio, or `mcp --http`); MCP exposes 8
tools (`windfall_observe`, `windfall_run_task`, `windfall_task_status`,
`windfall_tasks`, `windfall_act`, `windfall_decide`, `windfall_stop`,
`windfall_set_mode`).

## Safety model in one paragraph

Tier 1 (`windfall-safety/src/rules.rs`) is a pure function: destructive shell
text (recursive deletes, disk wipes, registry edits, download-and-execute,
shutdown) is blocked; irreversible actions (send, pay, post, credentials,
delete) are confirmed; dangerous hotkeys are confirmed or blocked in
background mode. Tier 2 asks a bounded model question for a 0..1 risk score,
runs on a blocking worker with a hard timeout, and can only raise severity.
Untrusted screen text is fenced (`injection.rs`) so it can never impersonate
instructions.
