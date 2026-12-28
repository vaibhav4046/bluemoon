# Architecture

Blue Moon is one Windows executable, written in Rust, with 14 crates.

| Crate | Function |
|---|---|
| `bluemoon-core` | Shared types, command language, configuration, secrets |
| `bluemoon-safety` | Safety gate and prompt-injection shield |
| `bluemoon-capture` | Screen capture and privacy masks |
| `bluemoon-uia` | Windows UI Automation |
| `bluemoon-input` | Mouse and keyboard input, stop hooks |
| `bluemoon-overlay` | The island, ink, and the confirmation window |
| `bluemoon-voice` | Microphone, speech to text, text to speech |
| `bluemoon-llm` | Model providers and the decider |
| `bluemoon-mcp` | MCP server, local web server, interface files |
| `bluemoon-cdp` | Optional Chrome DevTools control, on this PC only |
| `bluemoon-term` | Optional terminal and file control, off at the start |
| `bluemoon-broker` | Optional local server that keeps provider keys away from its callers |
| `bluemoon-worker` | Optional token-protected controllers for another machine |
| `bluemoon-cli` | The `bluemoon` command, the two agents, dictation, tray |

## The two agents

A common command, such as "scroll down", is a rule and needs no model call. A longer task goes to one of two agents.

### The step agent

The code is in `bluemoon-cli/src/hands.rs`. A task from your voice for one window starts here.

1. Blue Moon reads the controls of the window with UI Automation, and numbers them.
2. The model answers with short lines, such as `set #3 Ada` or `press #8`.
3. Code checks each line against the safety rules, does it, and reads the control again.
4. The model gets what is true now, and gives the next lines.

If the window has no readable controls, the picture agent continues.

### The picture agent

The loop is in `bluemoon-cli/src/brain.rs`. The command line, the MCP server and tasks with no readable controls use it.

1. Blue Moon captures the screen and reads the UI elements.
2. It sends them to the planner model.
3. The model returns command lines as a stream.
4. The safety gate examines each line.
5. The executor does the permitted lines.

## Dictation

The code is in `bluemoon-cli/src/flow.rs`.

1. The microphone records speech.
2. Silence ends a sentence: 650 ms in dictation. For commands it is 550 ms to 1600 ms, and depends on the words so far. In hold-to-talk mode, the release of the right Ctrl key ends it.
3. A speech engine changes the audio to text. The local model has priority.
4. Plain text goes into the field that has the focus.
5. Text that starts with "Blue Moon" goes to the agent and the safety gate.

`bluemoon flow`, `bluemoon flow --hold`, and the two icons in the popover use this code.

## Models

A model setting is a `provider:model` string. The settings are in `bluemoon.toml`.

| Setting | Use |
|---|---|
| `model.planner` | Plans the task from the screen |
| `model.decider` | Answers small typed questions |
| `model.stt` | Speech to text |
| `model.live` | Live conversation |
| `model.fallback_models` | Models to try when the planner fails |

### `claude-code:<model>`

This provider uses the Claude Code CLI that you signed in to (`bluemoon-llm/src/claude_code.rs`). It needs no API key. The CLI runs with no tools, no MCP servers, and no customizations. Blue Moon stops it after 60 seconds with no output.

`bluemoon start` sees no API key for this provider. If a local Ollama model is available, `start` uses that model. To keep Claude Code, select it in the controls.

### Decider

The default decider is `local`. It uses offline rules.

`decider = "jev"` sends typed questions to TypeSafe Jev (`bluemoon-llm/src/decide.rs`). Set `TYPESAFE_API_KEY`. In `bluemoon run`, the decider also gives the risk score for the safety gate. If it fails or is too slow, the offline rules give the score. Tasks from the popover use the offline rules for the risk score.

## Local server

The server listens on `127.0.0.1:8765` by default. It supplies the popover and a JSON API. Action routes and `/api/frame` need a token.

## MCP

`bluemoon mcp` serves MCP on stdio, or on HTTP with `--http`. The tools are `bluemoon_observe`, `bluemoon_run_task`, `bluemoon_task_status`, `bluemoon_tasks`, `bluemoon_act`, `bluemoon_decide`, `bluemoon_stop`, and `bluemoon_set_mode`.

## Safety gate

- Tier 1 is a set of fixed rules. It blocks destructive shell text. It asks for confirmation before actions that you cannot undo.
- Tier 2 is a risk score. It can only increase the level.
