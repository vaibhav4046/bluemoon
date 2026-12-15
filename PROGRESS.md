# PROGRESS - Windfall

Living state of the build. Updated after every milestone. Read this first when
resuming.

Legend: [x] done and verified, [~] done with a known limitation, [ ] not yet.

## Verified on this machine (Windows, rustc 1.100.1, MSVC)

- [x] Reference architecture mapped (3 explorer passes over the Freefall repo:
  protocol/DSL, brain/safety/decisions, capture/providers/CLI/app).
- [x] Workspace: 10 crates, `cargo test --workspace` green (210 tests),
  `cargo clippy --workspace --all-targets -- -D warnings` green.
- [x] Real Windows Graphics Capture (WGC): D3D11 -> WinRT interop ->
  Direct3D11CaptureFramePool -> staging readback. First frame verified on the
  primary monitor.
- [x] GDI BitBlt fallback verified.
- [x] Change-gated capture session (thumbnail diff + heartbeat) verified live.
- [x] Real COM UI Automation engine on a dedicated MTA thread: cached subtree
  walk, `#N` table, control-view condition, runtime-id re-location.
- [x] Background-mode proof against a real Win32 fixture window: UIA pressed
  its button (WM_COMMAND fired), the password field's value never appeared,
  the cursor never moved.
- [x] SendInput actuator (absolute virtual-desktop coordinates, unicode
  typing, extended keys, event tagging) + low-level hooks on their own thread
  (Esc twice stops, mouse/key takeover, assistive deadzone).
- [x] Direct2D click-through layered overlay: real window shown, ink drawn,
  cleared, closed; `WDA_EXCLUDEFROMCAPTURE` so it never sees itself.
- [x] Streaming line DSL: quotes/escapes, `#N` elements, `xN` counts, ink
  verbs, markdown fence tolerance, 64 KiB line cap.
- [x] Deterministic two-tier safety gate: destructive shell/hotkey blocks,
  irreversible-action confirms, offline risk heuristic, fail-closed.
- [x] Prompt-injection shield: untrusted fences that cannot be closed from
  inside, chat-marker stripping.
- [x] BYOM router: OpenAI-compatible, Anthropic Messages, Gemini, offline
  mock; SSE reassembly across chunk boundaries; key scrubbing in errors.
- [x] Brain loop: streaming dispatch, gate per line, dry-run/background/
  drive/guide execution, stuck detection, stop flag, turn/step verification.
- [x] End-to-end over a real HTTP SSE server (not the in-process mock).
- [x] MCP server (stdio + loopback HTTP with bearer token): 8 tools, JSON-RPC
  dispatch, wired to a real `LocalDesktop` bridge.
- [x] Voice: WAV read/write, energy VAD, WASAPI mic capture, OpenAI-compatible
  STT with a loopback-only local mode.
- [x] `windfall doctor` and `windfall bench` measure this machine for real.

## Known limitations (honest list)

- [~] Drive mode injects real input; automated tests only plan it (real
  injection needs `WINDFALL_REAL_INPUT=1` and a human at the desk).
- [~] Live mode (realtime multimodal) is a provider scaffold, not wired into
  the brain loop yet.
- [~] The overlay draws ink and text; the status pill and the confirmation
  modal are not separate widgets yet.
- [~] STT is HTTP-based (cloud or a local whisper server); no bundled model.
- [~] `inspect` is parsed and gated but not executed (no crop-zoom image yet).
- [~] MCP `act` uses Tier-1 + offline risk (no network judge) by design.
- [~] UIA tree cost grows with the target app's tree; the control-view
  condition and cheap-pass/enrich split keep it bounded, but a huge app can
  still take hundreds of ms.
- [ ] System tray, onboarding wizard UI, embedded dashboard.
- [ ] MSI packaging for Windfall itself (the reference has one; ours is CLI +
  client today).

## Next actions

1. Wire Live mode into the brain (realtime audio in, tool calls out).
2. Overlay: status pill + confirmation modal as hit-testable sub-regions.
3. Tray icon + single-instance daemon.
4. CI workflow on `windows-latest`.
5. Tune UIA walk further (per-window cache keyed by frame seq).
