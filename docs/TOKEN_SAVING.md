# Saving tokens

Every model call costs money, latency, or both. Blue Moon tries to not make the
call at all before it tries to make the call smaller, and it only reaches for a
bigger model when the cheap path visibly failed. Nothing here needs a proxy or
an extra service; an optional Headroom proxy preset is described at the end.

## Built in, always on

| Saver | Where it lives | What it does |
|---|---|---|
| Instant-command fast path | `bluemoon-core::instant` + `Brain::run` | Scroll, zoom, tab, open-app, window and media transport phrases are answered locally before any planner request. A test proves the provider is never called. |
| Change-gated capture | `bluemoon-capture` | A 64x36 luma thumbnail diff (plus a heartbeat) decides whether a changed frame is worth JPEG-encoding and attaching. Unchanged screens cost about 0.01 ms. |
| Bounded chat memory | `LocalDesktop::push_chat` / `history_lines` | The live chat log keeps the newest 24 entries; a turn receives only the newest 10 lines as history. Older turns roll off instead of growing every prompt. |
| Adaptive escalation | `Brain::with_escalation` + `model.fallback_models` | The cheap planner runs first. After a failed command, a repeated answer, or an unchanged-screen visual self-check, the next turn goes to the first fallback model and the trace says `adaptive escalation -> <provider>`. |
| Tiered routing | `model.routing = dual \| single \| hybrid-local` | `decider = "local"` scores risk and simple judgments offline with heuristics. `hybrid-local` keeps the planner local and only escalates to cloud on failure. |
| One-region peek | `inspect X Y W H` | Crops only the requested region out of the newest JPEG and attaches that single image, instead of re-sending a full screen at extra resolution. |
| UIA cache | live frame source | The foreground window's element table is reused for 400 ms or while frames have not advanced, so one turn does not pay for the walk twice. Element tables carry roles and names, never password values. |
| Hardware-tier capture profile | `bluemoon-core::hardware` | `EcoLaptop` / `Balanced` / `Workstation` tune capture FPS, resolution, and JPEG quality; `bluemoon doctor` prints the chosen tier. |
| Live session trims | `bluemoon-llm::live` | Gemini Live turns on context compression and session resumption and skips thought parts; the OpenAI Realtime adapter prunes image items (max 2) and uses server VAD. |
| Generation caps | `model.max_tokens` | Presets cap planner output (for example `512` on the local preset), which also bounds how many command lines can arrive per turn. |

These are code paths with unit or integration tests in the workspace. Numbers
such as the change-gate cost come from `bluemoon bench` on this machine; see
[docs/BENCHMARKS.md](BENCHMARKS.md).

## Optional: Headroom proxy preset

[Headroom](https://pypi.org/project/headroom-ai/) (`headroom-ai` on PyPI) is a
separate, third-party local proxy that compresses tool outputs, logs, JSON and
chat history before forwarding requests upstream. It is not bundled with
Blue Moon and Blue Moon works without it.

`bluemoon.example.toml` ships PRESET 5 for it:

```toml
# PRESET 5 - Headroom Token Saver: local Headroom proxy on port 8787 (optional).
[model]
planner = "headroom:anthropic/claude-sonnet-4.6"
decider = "local"
routing = "single"
```

and a matching provider entry near the top of the file:

```toml
[providers.headroom]
kind = "openai-compatible"
base_url = "http://127.0.0.1:8787/v1"
key_env = ""
```

To try it yourself:

```powershell
pip install "headroom-ai[code]"
headroom proxy --port 8787
# then put the [providers.headroom] block and PRESET 5 [model] into your bluemoon.toml
bluemoon doctor
```

`headroom` is not a built-in provider name; it resolves because the
`[providers.headroom]` entry declares an OpenAI-compatible endpoint. Loopback
HTTP is allowed by `check_base_url`, which otherwise rejects cleartext remote
base URLs. Requests go to the proxy at `127.0.0.1:8787`, which forwards them
upstream under its own configuration, so any upstream key the proxy needs is
configured in Headroom, not in Blue Moon.

**Status, honestly:** the preset and provider block parse through
`BlueMoonConfig::parse` and are covered by
`crates/bluemoon-cli/tests/configs.rs::every_example_preset_parses`. On the
machine this release was built on, `headroom-ai` is not installed, so a live
proxy round-trip has not been verified and no token-savings percentage is
claimed. Headroom's own compression only helps if you actually run the proxy;
Blue Moon's built-in savers above are active without it.
