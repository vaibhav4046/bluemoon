# PROGRESS - Windfall

Living state of the build. Updated after every milestone. Read this first when
resuming.

Legend: [x] done and verified, [~] done with a known limitation, [ ] not yet.

## Verified on this machine (Windows, rustc 1.100.1, MSVC BuildTools)

- [x] Reference architecture mapped (3 explorer passes over the Freefall repo:
  protocol/DSL, brain/safety/decisions, capture/providers/CLI/app) and written
  up in `docs/FREEFALL_PARITY_SPEC.md`.
- [x] Workspace: 10 crates. `cargo test --workspace` green (251 tests),
  `cargo clippy --workspace --all-targets -- -D warnings` green.
- [x] Real Windows Graphics Capture (WGC): D3D11 -> WinRT interop ->
  Direct3D11CaptureFramePool -> staging readback. First frame verified.
- [x] GDI BitBlt fallback verified.
- [x] Change-gated capture session (thumbnail diff + heartbeat) verified live.
- [x] Real COM UI Automation engine on a dedicated MTA thread: cached subtree
  walk with the control-view condition, cheap-pass/enrich split, `#N` table,
  runtime-id re-location. UIA walk of the foreground window: 998 ms (was
  3547 ms before the redesign) for 150 elements.
- [x] Background-mode proof against a real Win32 fixture window: UIA pressed
  its button (WM_COMMAND fired), the password field's value never appeared,
  the cursor never moved.
- [x] SendInput actuator (absolute virtual-desktop coordinates, unicode
  typing, extended keys, event tagging) + low-level hooks on their own thread
  (Esc twice stops, mouse/key takeover, assistive deadzone).
- [x] Direct2D click-through layered overlay (`WDA_EXCLUDEFROMCAPTURE`): real
  window shown, ink drawn, cleared, closed.
- [x] Streaming line DSL + markdown fence tolerance + 64 KiB line cap.
- [x] Instant commands: scroll/tabs/zoom/clicks/type/open/again, matched before
  any model call (proven by a test whose provider would count a call).
- [x] Two-tier safety gate: Tier 1 destructive patterns + confirm combos,
  Tier 2 bounded risk with fail-closed, blocking worker for real timeouts.
- [x] Prompt-injection shield: unforgeable untrusted fences, marker stripping.
- [x] BYOM router: OpenAI-compatible, Anthropic, Gemini, offline mock; SSE
  reassembly across chunk splits; key scrubbing in errors.
- [x] Brain loop: streaming dispatch, gate per line, 4 modes, stuck detection,
  stop flag, instant-command fast path.
- [x] End-to-end over a real HTTP SSE server.
- [x] MCP server (stdio + HTTP bearer): 8 tools, real `LocalDesktop` bridge
  with background tasks and stop flags.
- [x] Voice: WAV I/O, energy VAD, WASAPI mic capture, OpenAI-compatible STT
  with loopback-only local mode; `windfall voice` command.
- [x] Six-clock trace records, `windfall replay` table, `windfall notes`.
- [x] Windows Credential Manager vault (`CredWriteW/CredReadW/CredDeleteW`) +
  secret scrubbing; verified by a real store/read/delete roundtrip.
- [x] Embedded web dashboard (`windfall serve`): design tokens, dark/light/
  forced-colors, 12-column responsive grid, segmented mode control, replay
  player, metrics, compare, onboarding wizard, safety dialog, toast; served
  live with `/api/status`, `/api/runs`, `/api/replay/:id`, `/api/metrics`,
  `/api/compare`, `/api/notes`, token-gated `/api/act|task|stop|mode|notes`,
  and `/ws`.
- [x] UX verification tests: WCAG AA contrast audit of both themes, zero-CDN /
  ARIA / focus / reduced-motion / forced-colors audit, bundle < 150 KB,
  API integration over real JSONL fixtures, 401 without the token.
- [x] `windfall doctor` and `windfall bench` measure this machine for real.
- [x] UIA element-table cache in the live frame source: a table is reused for
  400 ms for the same window, so one turn never pays the walk twice.

## Known limitations (honest list)

- [~] Drive mode injects real input; automated tests only plan it (real
  injection needs `WINDFALL_REAL_INPUT=1` and a human at the desk).
- [x] Live-mode event loop wired into the brain (`run_live`): realtime
  events (transcripts, tool calls, turn completion, errors) feed the same
  safety gate and executor as the planner; `act` and `say` tools; tested with
  the offline `FakeLive` backend.
- [~] The real Gemini Live / OpenAI Realtime WebSocket backends are not
  implemented: only the backend trait and the offline fake exist.
- [x] 7-state companion orb in the overlay (Idle, Listening, Thinking,
  Working, Paused, Error, Done): state colors, ring and one-word label, drawn
  live on the layered window; the ring only appears when Windows allows
  animations (`SPI_GETCLIENTAREAANIMATION`).
- [~] The overlay has no animated transitions (shimmer, trail, shake): states
  switch instantly. The status pill and confirmation modal live in the web
  dashboard, not the overlay yet.
- [x] Offline Windows TTS (`windfall-voice::tts`): SAPI `SpVoice` on a
  dedicated COM thread; `Speaker` trait + `MockSpeaker`; async `speak` and
  blocking `speak_blocking` (edge `WaitUntilDone`); `windfall say "text"` and
  `windfall run --speak` speak the outcome. No key, no network. Silence with a
  one-line note when no voice is installed.
- [~] STT is HTTP-based (cloud or a local whisper server); no bundled model.
- [~] MCP `act` uses Tier-1 + offline risk (no network judge) by design.
- [~] UIA cost still grows with the target app's tree (998 ms on a huge
  foreground window).
- [x] Combined E2E harness (`crates/windfall-cli/tests/e2e_fixture.rs`): a real
  Win32 fixture window on a pumped thread, a mock SSE model over loopback HTTP,
  real WGC capture of its region, the real UIA tree, the safety gate and the
  background executor - one run presses the fixture button (WM_COMMAND fired)
  and the pointer never moves.
- [x] Canary password in the combined harness: the field is in the table but its
  value is never read, the canary never appears in elements or the trace, and
  acting on it by `#N` is refused.
- [x] Hook-driven Esc-twice preemption: real WH_*_LL hooks installed, two Esc
  key-downs through the same code path as the callback stop the brain mid-stream.
- [x] Cross-process binary test (`the_real_binary_presses_the_fixture_button`):
  the actual `windfall.exe` is spawned as a child process, binds the fixture
  window by exe name, talks to the mock SSE model, captures, walks UIA and
  presses the fixture button - verified with the debug binary and re-run with
  `WINDFALL_RELEASE_BIN` pointing at the release build.
- [x] `inspect X Y W H` executes: the newest JPEG frame is decoded, the region
  cropped (clamped to the frame), re-encoded and attached as an extra image to
  the next planner request. Unit-tested for bounds; a brain test proves turn 2
  carries one extra image.
- [ ] System tray, native companion orb animation, MSI packaging, signed
  releases.

## Next actions

1. Wire Live mode into the brain (realtime audio in, tool calls out).
2. Overlay: animated state transitions, hit-testable pill and modal.
3. Tray icon + single-instance daemon.
4. Extend the combined harness to drive the release binary.
5. Tune UIA further (per-window cache keyed by frame seq).
