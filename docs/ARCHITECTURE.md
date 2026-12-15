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
│   ├── windfall-uia       COM MTA UI Automation engine: cached subtree walk,
│   │                      #N tables, background actuation, pixel snapping
│   ├── windfall-input     SendInput actuator, key maps, Bezier cursor,
│   │                      low-level hooks, human preemption
│   ├── windfall-overlay   Direct2D click-through layered overlay, teach ink
│   ├── windfall-voice     WAV I/O, energy VAD, WASAPI mic capture, STT
│   ├── windfall-llm       BYOM router: OpenAI-compatible, Anthropic, Gemini,
│   │                      SSE reassembly, offline mock
│   ├── windfall-mcp       MCP server (stdio + HTTP), JSON-RPC dispatch,
│   │                      DesktopControl trait
│   └── windfall-cli       the `windfall` binary: brain loop, prompt, executor,
│                          LocalDesktop, doctor, bench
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

Invariants:

1. **The gate is non-bypassable.** Every line that could touch the desktop is
   assessed first; a `Block` is final, a `Confirm` needs a human, and a failed
   Tier-2 score fails closed.
2. **Dry-run posts nothing.** It prints the planned input operations, with
   typed text shown as `unicode U+XXXX`, never the characters.
3. **Background never moves the pointer.** It acts through UIA patterns; when
   there is no element it refuses instead of falling back to the mouse.
4. **No chat history.** Each turn rebuilds context from explicit lists
   (confirmed, feedback, transcript, tasks, notes, elements) - memory is
   deliberate, not accidental.
5. **Held input is always released.** On error, stop, or exit the backend
   drains its held keys/buttons, mouse buttons first.

## BYOM: every model role is a string

`provider:model` selects an endpoint from `[providers.*]` in `windfall.toml`.
The same trait serves cloud and local:

| Role | Config key | Default |
|---|---|---|
| Planner (VLM) | `model.planner` | `ollama:qwen2.5-vl` |
| Decider (fast judgments) | `model.decider` | `local` (offline heuristics) |
| Speech to text | `model.stt` | empty |
| Live (realtime) | `model.live` | empty |
| Fallbacks | `model.fallback_models` | `[]` |

`routing = dual | single | hybrid-local` decides how many models are in play;
on a 6 GB laptop `single` with a local VLM is the intended preset.

## Threads

| Thread | Owns | Talks via |
|---|---|---|
| main (tokio) | brain loop, MCP/daemon | channels |
| `windfall-capture` | WGC/D3D11 or GDI, change gate, JPEG | bounded frame channel |
| `windfall-uia` | COM MTA apartment, IUIAutomation | request/reply channel |
| `windfall-hooks` | WH_KEYBOARD_LL / WH_MOUSE_LL + message pump | shared atomics |
| `windfall-overlay` | layered window, Direct2D, message pump | shared ink + WM_APP |
| `windfall-mic` | WASAPI stream | audio chunk channel |
| task threads (MCP) | one Brain run each | task table |

COM pointers never cross threads: the UIA engine exposes only plain-data
requests (`hwnd`, `UiaElement`, action) over a channel.

## Wire protocol (for external clients and the daemon)

`windfall-core/src/protocol.rs` implements the JSON envelope
`{type, id, session, ts, data}` and the 13-byte binary media header
`>BdI` (kind, timestamp, seq) used by Freefall v1, so existing clients can
speak to a Windfall daemon. Only loopback transports are used.

## Safety model in one paragraph

Tier 1 (`windfall-safety/src/rules.rs`) is a pure function: destructive shell
text (recursive deletes, disk wipes, registry edits, download-and-execute,
shutdown) is blocked; irreversible actions (send, pay, post, credentials,
delete) are confirmed; dangerous hotkeys are confirmed or blocked in
background mode. Tier 2 asks a bounded model question for a 0..1 risk score,
runs on a blocking worker with a hard timeout, and can only raise severity.
Untrusted screen text is fenced (`injection.rs`) so it can never impersonate
instructions.
