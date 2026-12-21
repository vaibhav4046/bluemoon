> This record describes the version before the rename. See README.md for the current application.

# PROGRESS - Blue Moon

Living state of the build. Updated after every milestone. Read this first when
resuming.

Legend: [x] done and verified, [~] done with a known limitation, [ ] not yet.

## Verified on this machine (Windows, rustc 1.100.1, MSVC BuildTools)

- [x] Reference architecture mapped (3 explorer passes over the Freefall repo:
  protocol/DSL, brain/safety/decisions, capture/providers/CLI/app) and written
  up in `docs/FREEFALL_PARITY_SPEC.md`.
- [x] Workspace: 10 crates. `cargo test --workspace -- --test-threads=1` green (378 tests passed, 0 failed across all unit + integration suites),
  `cargo clippy --workspace --all-targets -- -D warnings` green (0 errors, 0 warnings).
- [x] Shipped config guard (`crates/bluemoon-cli/tests/configs.rs`): the
  canonical `bluemoon.template.toml` and `bluemoon.example.toml` plus all five
  documented presets (Cloud Dual, 6 GB VRAM Local Single, Hybrid-Local,
  Offline Demo, Headroom Token Saver) parse through the real
  `BlueMoonConfig::parse` with their documented planner/routing wiring.
- [x] Optional Headroom token-saver preset (PRESET 5 in
  `bluemoon.example.toml`): `headroom:anthropic/claude-sonnet-4.6` via
  `[providers.headroom]` at `http://127.0.0.1:8787/v1`. Honest limitation:
  `headroom-ai` (the optional local proxy) is not installed on the build
  machine, so a live proxy round-trip has not been verified; the preset's
  parse wiring is tested and every built-in token saver works without it.
- [x] Real Windows Graphics Capture (WGC): D3D11 -> WinRT interop ->
  Direct3D11CaptureFramePool -> staging readback. First frame verified.
- [x] GDI BitBlt fallback verified.
- [x] Change-gated capture session (thumbnail diff + heartbeat) verified live.
- [x] Real COM UI Automation engine on a dedicated MTA thread: cached subtree
  walk with `ControlViewCondition` + `IsOffscreen == false` pruning, single
  cached `ValuePattern` + `RuntimeId` property, cheap-pass/enrich split, `#N`
  table, runtime-id re-location. Final release run: UIA walk of the foreground
  window 110.5 ms for 14 elements; an earlier run on a 150-element foreground
  window measured 486.9 ms (down from 998 ms, and 3547 ms before the redesign).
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
- [x] Window control: `window switch|left|right|center|maximize|minimize|restore|close "App"`
  through real Win32 calls (`SetForegroundWindow` with a foreground-lock retry,
  `SetWindowPos` on the monitor work area, `WM_CLOSE`), instant phrases
  ("switch to chrome", "put notes on the left"), confirm-gated close, and a
  fixture-window E2E test that really moves a window.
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
  with loopback-only local mode; `bluemoon voice` command.
- [x] Six-clock trace records, `bluemoon replay` table, `bluemoon notes`.
- [x] Windows Credential Manager vault (`CredWriteW/CredReadW/CredDeleteW`) +
  secret scrubbing; verified by a real store/read/delete roundtrip.
- [x] Embedded web dashboard (`bluemoon serve`): design tokens, dark/light/
  forced-colors, 12-column responsive grid, segmented mode control, replay
  player, metrics, compare, onboarding wizard, safety dialog, toast; served
  live with `/api/status`, `/api/runs`, `/api/replay/:id`, `/api/metrics`,
  `/api/compare`, `/api/notes`, token-gated `/api/act|task|stop|mode|notes`,
  and `/ws`.
- [x] UX verification tests: WCAG AA contrast audit of both themes, zero-CDN /
  ARIA / focus / reduced-motion / forced-colors audit, bundle < 150 KB,
  API integration over real JSONL fixtures, 401 without the token.
- [x] `bluemoon doctor` and `bluemoon bench` measure this machine for real.
- [x] UIA element-table cache in the live frame source: a table is reused for
  400 ms or while the capture frame sequence (`CapturedFrame::seq`) has not
  advanced for the same window, so one turn never pays the walk twice.

## Known limitations (honest list)

- [~] Drive mode injects real input through `DriveBackend::execute`
  (`SendInput` in `crates/bluemoon-input/src/backend.rs`); automated tests only
  plan it, so a human at the desk is still needed to exercise real injection.
- [x] Cloud & fake Live-mode WebSocket backends wired into the brain (`run_live`
  and `bluemoon run --live`): `GeminiLiveBackend` (`BidiGenerateContent`, context
  compression, session resumption, thought skipping, `toolResponse`) and
  `OpenAiRealtimeBackend` (`session.update`, server VAD, max 2 image item
  pruning, `function_call_output`) over `tokio-tungstenite` (`rustls`), plus
  `FakeLive`; verified end-to-end against loopback WebSocket servers in
  `crates/bluemoon-llm/tests/live_ws.rs` (including API-key redaction).
- [x] 7-state companion orb in the overlay (Idle, Listening, Thinking,
  Working, Paused, Error, Done): state colors, ring and one-word label, drawn
  live on the layered window; the ring only appears when Windows allows
  animations (`SPI_GETCLIENTAREAANIMATION`).
- [x] Interactive status pill (with Stop square), native safety confirmation
  modal with Hold-Amber circular countdown ring, Freefall Drop silhouette with
  quadratic Bézier arc `Flight` + 12-dot trail + landing `ClickRipple`, type-on
  `SpeechBubble`, and `OrbAnimator` motion (16 ms timer, stopped when idle,
  gated by `SPI_GETCLIENTAREAANIMATION`) in `bluemoon-overlay`.
- [x] Offline & BYOM Windows Speech (`bluemoon-voice`):
  - Native Windows offline TTS (`bluemoon-voice::tts`): SAPI `SpVoice` on a
    dedicated COM thread with `list_voices()`, voice filter, and speech rate
    (`bluemoon say --list-voices --voice --rate`, `bluemoon run --speak`).
  - Native Windows offline STT (`bluemoon-voice::native_stt`): Win32 SAPI 5.4
    `SpInprocRecognizer` + `SpStream::BindToFile` on a dedicated MTA COM thread;
    `bluemoon voice` defaults to offline `"native"` when `voice.stt` is empty.
  - Pinned Freefall ONNX speech model catalog (`bluemoon-voice::local_speech`
    + `bluemoon speech-model`): `parakeet:v3` (639 MB), `canary:180m-flash`
    (555 MB), `whisper:small` (239 MB), and `whisper:turbo` (1036 MB) with
    atomic SHA-256 verified downloads.
  - `AudioPlayer` (`bluemoon-voice::audio_out`) via `cpal` WASAPI output with
    resampling and barge-in `stop()` for live PCM16 voice responses.
  - Cloud & local HTTP STT (`bluemoon-voice::stt`): OpenAI-compatible,
    `GeminiStt`, `DeepSeekStt`, and strict IP-literal `is_loopback_ip` /
    `probe_local` (`whisper-local`) plus Freefall-compatible `normalize_language`.
- [x] Freefall BYOM Parity Architecture (`bluemoon-core`, `bluemoon-llm`,
  `bluemoon-cli`, `bluemoon-mcp`):
  - Role routing & untrusted-cwd hardening (`bluemoon-core::config`): `planner`,
    `decider`, `grounder`, `live`, `pointer`, `dexter_url`,
    `dexter_allow_cleartext`, `codex_bin`/`codex_effort`, `coordinate_space`,
    `ollama_think`, Freefall presets/aliases (`anthropic`/`claude`,
    `gemini`/`google`/`gemini-live`, `gemini-computer-use`,
    `openai`/`openai-responses`, `openai-realtime`/`realtime`,
    `qwen-live`/`dashscope`, `chatgpt`/`codex`, `openai-compatible`,
    `whisper-local`), `check_base_url`, and `merge_untrusted_cwd`.
  - Expanded BYOM providers (`bluemoon-llm`): `OpenAiResponses` (`/responses`
    SSE, `store: false`), `OpenAiCompat::with_think`, `GeminiComputerUse`
    (`computerUse` + 0..999 grid + fail-closed `safety_decision`),
    `ChatGptCodexProvider` (`chatgpt:`/`codex:`, read-only `codex app-server`
    with stripped env), OpenRouter & Vercel public `/models` catalog (`bluemoon
    models`, 24h cache + stale fallback), and unified `key_for` (env ->
    `key_env` -> `default_key_envs` -> Credential Manager vault + canonical
    aliases, managed via `bluemoon vault`).
  - Bounded Decider (`bluemoon-llm::decide`, `bluemoon-cli::brain`):
    `LocalDecider`, `StructuredDecider`, `OpenAiDecider`, `FakeDecider`,
    `DeciderRiskScorer`, and real `step_done` goal verification on `done`.
  - Dexter Protocol 106 sub-frame pointer lane (`bluemoon-llm::dexter*`):
    pure-Rust MessagePack Protocol 106 client (`dexter_wire`,
    `dexter_gestures`, `DexterPointer`) wired to `Command::Point`
    described-target commands.
  - 6-Tool Live Multimodal Agent & 3-Tier Resolver (`bluemoon-llm::live*`,
    `bluemoon-cli::resolve`, `bluemoon-cli::brain`): `GeminiLiveBackend`,
    `OpenAiRealtimeBackend`, `QwenOmniBackend` + PCM16 `AudioOut` playback,
    3-tier `Resolver` (UIA -> Decider -> grounder) with `@"target"` / `@tN`
    refs, and all 6 live tools (`act` fail-closed batch stop, `find`, `check`,
    `say`, `draw`, `task`).
  - Full-duplex voice in live sessions: `bluemoon run --live` starts
    `MicCapture` (`Brain::with_mic`, text-only fallback if no input device),
    `Brain::run_live` polls backend events and mic chunks together
    (`LiveBackend::{try_next_event, is_closed, input_sample_rate}`),
    `pump_mic` forwards every chunk resampled via `resample_pcm16` to the
    backend's input rate, and `EnergyVad` speech onset cuts agent speech
    through `AudioPlayer::stop()` (barge-in); verified by
    `live_duplex_streams_mic_resamples_to_backend_and_barges_in`.
  - Dashboard & CLI surfacing (`bluemoon-cli`, `bluemoon-mcp`): `bluemoon
    models`, `bluemoon speech-model`, `bluemoon vault`, `doctor` BYOM +
    Windows Speech probes, `/api/models`, `/api/speech`, extended
    `/api/status` & `/api/config`, and Settings "BYOM Roles & Native Speech" UI.
- [~] MCP `act` uses Tier-1 + offline risk (no network judge) by design.
- [~] UIA cost still grows with the target app's tree (110.5 ms for 14
  elements in the final release run; 486.9 ms for a 150-element window, down
  from 998 ms).
- [x] Combined E2E harness (`crates/bluemoon-cli/tests/e2e_fixture.rs`): a real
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
  the actual `bluemoon.exe` is spawned as a child process, binds the fixture
  window by exe name, talks to the mock SSE model, captures, walks UIA and
  presses the fixture button - verified with the debug binary and re-run with
  `BLUEMOON_RELEASE_BIN` pointing at the release build.
- [x] `inspect X Y W H` executes: the newest JPEG frame is decoded, the region
  cropped (clamped to the frame), re-encoded and attached as an extra image to
  the next planner request. Unit-tested for bounds; a brain test proves turn 2
  carries one extra image.
- [x] Companion overlay wired into `bluemoon run --overlay`: `OverlayConfirmer`
  routes risky-action confirmation to the native Direct2D modal (`ask_modal`),
  and `Brain::run` / `Brain::run_live` drive the 7-state orb and status pill.
- [x] Canopy Glass Companion Popover & Studio UI (`crates/bluemoon-mcp/ui/` +
  `DESIGN.md`): frosted glassmorphism surfaces (`backdrop-filter: blur(...)
  saturate(165%)`, specular 1px rims, recessed wells) over atmospheric dark
  obsidian and daylight alabaster themes (WCAG 2.2 AA verified in both themes),
  Windows 11 variable display/text typography + `Cascadia Code` with
  `tabular-nums`, DropMark header, `?view=popover` compact mode, mic + instant
  command chips, Live WebSocket switch, 4-segment Mode track, Answer card
  (Copy/Insert/Dismiss), live `Now` step timeline, hover-pausable ConfirmPill
  countdown modal with `@starting-style` + `allow-discrete` top-layer motion,
  and 7-step gated onboarding.
- [x] System tray + single-instance daemon (`bluemoon tray`): Win32 named mutex
  (`Local\BlueMoonSingleInstance`), hidden `HWND_MESSAGE` window +
  `Shell_NotifyIconW` tray icon (left-click opens `?view=popover` in a
  chromeless 392x700 window, right-click menu with Popover, Studio, 4 modes,
  Stop tasks, Companion overlay toggle, Quit) and global `Ctrl+Shift+Space`
  hotkey (`RegisterHotKey`), running the local dashboard and Direct2D overlay
  together.
- [x] Windows x64 MSI installer & live system install (`packaging/bluemoon.wxs` +
  `scripts/build-release.ps1` + WiX v4 `4.0.6`): `--locked` release build of
  `target\release\bluemoon.exe` (rebuild #3, after the embedded CSS
  `[hidden]` fix, SHA-256
  `57a875ddc46fa524cf147bc2d60bcdb7b2a2323a483484bba6c1c3e9b70b8d67`),
  cross-process `BLUEMOON_RELEASE_BIN` E2E test rerun against rebuild #3
  (4/4 passed in 30.43 s, proving 1.5x
  frame-to-physical coordinate scaling from `1280x720` screenshots to
  `1920x1080` physical Windows desktop), `-arch x64` `target\release\bluemoon.msi`
  (`Template=x64;1033`, SHA-256
  `b84e03ee0dab54b9f57b1e3f3b3e023f02b51f84cce82563d721dfde081f6b06`),
  an earlier MSI (17 Dec build, SHA-256
  `250e597f99638c58cc145e299fa828bc745e4a92be9059e20a320d5a49588373`)
  verified installed via `msiexec` to `C:\Program Files\Blue Moon\bluemoon.exe`
  (the rebuild #3 binaries are unsigned, like every build so far; no
  Authenticode certificate is available),
  wired to pixel-accurate frame-to-desktop coordinate transform (`FrameSource::frame_transform`
  + `scale_command_to_desktop`), persistent multi-turn conversation memory
  (`LocalDesktop::chat` + `Brain::with_history` + `POST /api/chat/clear`),
  non-greedy instant commands + expanded Windows app/site aliases (`instagram`,
  `vs code`, `spotify`, `whatsapp`, `discord`, `notion`, etc.), minimal OpenAI
  Skydive floating glass Companion UI (default `popover` view, luminescent orb,
  continuous chat thread, single capsule voice+text dock, collapsible `⚙`
  controls drawer), Direct2D live spatial ink, closed-loop frame-diff visual
  self-check + adaptive fast-to-flagship model escalation, authenticated
  `GET /api/frame` Live Vision Peek, `OpenAiChatAudioStt` (OpenCode Zen
  `gemini-3.5-flash-lite`) + SAPI fallback, and official Antigravity + OpenCode
  MCP.
- [x] Native all-device Windows hardware & power adaptation
  (`bluemoon-core::hardware`): probes CPU cores, architecture (`x86_64` /
  `aarch64`), `GlobalMemoryStatusEx`, and `GetSystemPowerStatus` into
  `EcoLaptop` / `Balanced` / `Workstation` tiers to tune capture FPS, resolution,
  JPEG quality, and local model recommendations; surfaced in `bluemoon doctor`
  and `/api/apps`.
- [x] Universal AI app MCP connector & BYOM discovery
  (`bluemoon-core::connect`, `bluemoon connect`, `bluemoon discover`,
  `/api/apps`, `/api/connect`, and Settings UI): non-destructive JSON merging for
  Claude Desktop, Claude Code, Cursor, Windsurf, Antigravity, Gemini CLI, VS
  Code, and OpenCode, plus parallel loopback probing of 9 local runtimes
  (Ollama, LM Studio, Jan, llama.cpp, vLLM, KoboldCpp, GPT4All, Microsoft
  Foundry Local, AnythingLLM) and cloud BYOM env/vault key detection.
- [x] Model fallback chain (`bluemoon-llm::fallback::FallbackProvider` via
  `resolve_with_fallbacks`) plus working-memory `TaskBoard` (`task add` /
  `task activate` / `task done`), persistent per-app notes (`note "..."`), and
  live cursor coordinates injected into every turn of `Brain::run`.
- [x] Local tools: timers/reminders, keyless web search, proof-clip recording,
  clipboard (`timer`, `search`, `record`, `clipboard` DSL plus `bluemoon timer
  | search | record` CLI): `bluemoon_core::timer::TimerBoard` fires reminders
  that speak and update the overlay while the app runs;
  `bluemoon_llm::websearch` retrieves real Bing results (DuckDuckGo fallback)
  with a pure tested parser; `bluemoon_capture::record::AviWriter` writes a
  motion-JPEG AVI with a real idx1 index; `bluemoon_core::clipboard` wraps the
  Win32 clipboard behind a trait. UAT: three gaps closed (5 implemented, 74
  partial, 1 gap).
- [x] Competitor research + comparison (`docs/COMPARISON.md`): read the
  official Skydive page/docs (14-18 Dec 2026), the YouTube trailer and
  livestream metadata, and Freefall's README/docs site (MIT, 30.3k stars on
  18 Dec 2026). Corrected the public comparison (Skydive now ships in the
  ChatGPT desktop app on macOS and Windows; price is a ChatGPT Pro/Business
  Premium subscription) and added a p50/p95 local command pipeline row to
  `bluemoon bench` so Blue Moon's own latency is measured, not claimed.
- [x] Release rebuild #6: `target\release\bluemoon.exe` SHA-256
  `92a5f824678a29ec9211e2617864c7418f5000fc54e8623174cfe1320f5afa42`,
  cross-process E2E 4/4 passed in 30.96 s against it,
  `target\release\bluemoon.msi` SHA-256
  `2cbf04322b4be5eda4e0231496ae491d18de76c06062fe2c23b2acbaab491339`.
  Full gate: 397 passed / 0 failed. Bench (`-n 10`): local command pipeline
  0.0013 ms p50 / 0.0231 ms p95 (0.0024 / 0.0031 at n = 30), safety Tier-1
  1.103 ms, DSL 0.008 ms, JPEG 10.49 ms, live capture 21.5 fps / 46.5 ms,
  UIA 1012.0 ms / 145 elements.
- [x] Release rebuild #5 (local tools): `target\release\bluemoon.exe`
  SHA-256 `f3b3db7ea6159c0ff7bfbc153b982d2b1a8edf421dbafa959a41d5f923bcfddc`,
  cross-process E2E 4/4 passed in 30.33 s against it, `target\release\bluemoon.msi`
  SHA-256 `f873daa3af691c2515e3bc6ce53cad8e023e272c77ddff3266f594302f20afb4`.
  Full gate after the feature work: 397 passed / 0 failed. Bench (`-n 10`):
  DSL 0.008 ms, safety Tier-1 0.921 ms, risk 0.244 ms, JPEG 9.51 ms, change
  gate 0.009 ms, input plan 0.0013 ms, live capture 21.5 fps / 46.5 ms, UIA
  2094.0 ms / 150 elements (a second run read 1969.4 ms; the foreground app,
  not the code, dominates that row).
- [x] Local ONNX speech engine (`bluemoon-voice/src/local_onnx.rs` +
  `sherpa-rs` 0.6.8, statically linked): `stt = "local"` runs Whisper through
  sherpa-onnx with no server and no Python; `bluemoon transcribe clip.wav`
  transcribes any WAV with the configured (or `--stt` given) engine. Pinned
  loadable models `sherpa:whisper-base.en` / `sherpa:whisper-tiny.en` were
  added to the SHA-256 catalog and installed through the existing verified
  downloader. Verified live: a SAPI-generated 16 kHz WAV ("open notepad and
  type hello world") transcribed as "Open Notepad and Type Hello World." with
  base.en and tiny.en (opt-in test `crates/bluemoon-voice/tests/sherpa_smoke.rs`).
  Builds need libclang for bindgen (documented); `.cargo/config.toml` adds the
  Windows system libs the static sherpa/ONNX Runtime archives reference.
- [x] Release rebuild #7 (local ONNX speech): `target\release\bluemoon.exe`
  27,788,288 bytes, SHA-256
  `b7a945eb21a6214c0c445f751556f623b9943a3cc8df5a58f7cf84c8f0575334`,
  cross-process E2E 4/4 passed in 29.57 s, `target\release\bluemoon.msi`
  SHA-256 `862e373d87b2847b76395006764a3796e13584300aea983039b19c5fab5a0bcb`.
  Full gate: 401 passed / 0 failed. Bench (`-n 10`): DSL 0.007 ms, safety
  Tier-1 1.399 ms, risk 0.238 ms, JPEG 10.78 ms, change gate 0.010 ms, input
  plan 0.0016 ms, local pipeline 0.0013 / 0.0175 ms p50/p95, live capture
  16.3 fps / 61.2 ms, UIA 456.4 ms / 128 elements.
- [x] Local speech, third pass: multilingual output verified with real audio
  from public speechbrain example clips, not English-only guesses:
  `speechbrain/asr-wav2vec2-commonvoice-fr` example-fr.wav (44.1 kHz, resampled)
  transcribed as "mon chien est le plus beau" with `--language fr`, and
  `speechbrain/asr-wav2vec2-commonvoice-de` example-de.wav (16 kHz) as
  "Wir würden gerne am Dienstag zum Essen kommen. Geht das?" with
  `--language de`, both through `bluemoon transcribe --stt sherpa:whisper-base`.
- [x] Local speech, second pass: multilingual Whisper models added to the
  loadable catalog (`sherpa:whisper-tiny`, `whisper-base`, `whisper-small`;
  `whisper-tiny` verified live: "Open Notepad and Type Hello World"), and the
  release link no longer mixes C runtimes (`/NODEFAULTLIB:LIBCMT` in
  `.cargo/config.toml`: the release build has no LNK4098; debug test links
  still warn because the prebuilt sherpa archive is release-CRT).
- [x] Release rebuild #8: `target\release\bluemoon.exe` 27,788,800 bytes,
  SHA-256 `dd97ceab544b508ce15a4e8d1bc82df725044a715ef93148e29ea82eae943989`,
  cross-process E2E 4/4 passed in 29.91 s,
  `target\release\bluemoon.msi` SHA-256
  `6ef2370a693ad44fa4ffe67e1b666e3ba1817166e9c4eb3918e185e32e2f7333`.
  Full gate: 402 passed / 0 failed. Bench (`-n 10`): DSL 0.008 ms, safety
  Tier-1 1.404 ms, risk 0.222 ms, JPEG 9.86 ms, change gate 0.009 ms, input
  plan 0.0024 ms, local pipeline 0.0013 / 0.0167 ms p50/p95, live capture
  19.0 fps / 52.5 ms, UIA 446.4 ms / 129 elements.
- [x] Release rebuild #9: `speech-model list` now tags every model with what
  runs it (`in-process` for the built-in ONNX engine, `whisper-local` for a
  loopback server), so the documented loadable path is visible in the product.
  `target\release\bluemoon.exe` 27,790,848 bytes, SHA-256
  `8b334a8db9da5c327db9727f7c2b3c5a71423d1d8d3ed0b40425cb6f792ab06f`,
  cross-process E2E 4/4 passed in 29.89 s,
  `target\release\bluemoon.msi` SHA-256
  `b6c305c3622e1172b82161171a3587f01478ce2e9688f73edc2778441f644f15`.
  Full gate: 403 passed / 0 failed. Bench (`-n 10`): DSL 0.009 ms, safety
  Tier-1 1.122 ms, risk 0.253 ms, JPEG 9.82 ms, change gate 0.009 ms, input
  plan 0.0014 ms, local pipeline 0.0012 / 0.0134 ms p50/p95, live capture
  17.5 fps / 57.2 ms, UIA 448.8 ms / 129 elements.
- [x] Release signing is wired: `scripts/sign-release.ps1` signs and verifies
  the exe and MSI when `BLUEMOON_SIGN_CERT` or `BLUEMOON_SIGN_PFX` is set, and
  skips cleanly otherwise (skip path verified; signtool still has to be
  installed with the Windows SDK). Only a certificate is missing.
- [x] HF-format catalog entries stay server-only, now with source-level
  evidence: sherpa-onnx's Whisper decoder expects six tensors in
  whisper.cpp layout plus model metadata, not Hugging Face Optimum merged-KV
  graphs (`docs/COMPARISON.md`).
- [x] Speech catalog retired down to what the engine runs: the four HF
  Optimum exports (parakeet, canary, whisper-small/turbo) are gone from
  `CATALOG` in v0.5.0 because sherpa-onnx's Whisper decoder cannot consume
  their merged KV-cache graphs (evidence in `docs/COMPARISON.md`). The catalog
  is now five loadable Whisper models; `whisper-local` still serves any local
  server with its own models.
- [x] Release rebuild #10 (HF catalog entries retired): `target\release\bluemoon.exe`
  27,786,240 bytes, SHA-256
  `f9650b880d3be1cf40a4f42f59a2a62ec60ce5619366d6c0aa60ed6f192a7c6c`,
  cross-process E2E 4/4 passed in 29.72 s,
  `target\release\bluemoon.msi` SHA-256
  `98dfef2ca4fb449fd91dac0ee83182493892e9cf85d6b9f7dc7b9a169ea11c51`.
  Full gate: 403 passed / 0 failed. Bench (`-n 10`): DSL 0.007 ms, safety
  Tier-1 0.986 ms, risk 0.252 ms, JPEG 9.61 ms, change gate 0.009 ms, input
  plan 0.0013 ms, local pipeline 0.0013 / 0.0148 ms p50/p95, live capture
  19.9 fps / 50.2 ms, UIA 622.7 ms / 140 elements.
- [x] Local Gemma 4B pairing on this machine (RTX 3050 6 GB, 15.7 GB RAM):
  `gemma3:4b` (3.4 GB, 3.88 B params, Q4_K_M) runs 100% on the GPU in Ollama
  0.40.24 at about 50 tokens/s generation. A Blue Moon dry-run task through
  `ollama:gemma3:4b` streamed real command lines (26 s cold, 1.1 s warm, 16.5 s
  after a server restart). PRESET 6 added to `bluemoon.example.toml`
  (parse-tested). Ollama could not read manifests through the
  `~\.ollama\models` junction, so `OLLAMA_MODELS` is set to
  `D:\ollama\models`.
- [x] Zero-config entry point (`bluemoon start`, `bluemoon-cli/src/start.rs`):
  bare `bluemoon` prints a short welcome and detects a free local model; `start`
  probes Ollama on loopback, picks the best local model (or keeps a keyed cloud
  model) and launches the tray + companion. Verified: `bluemoon start --bind
  127.0.0.1:8771 --no-overlay` printed "Using the free local model
  ollama:gemma3:4b on this PC (no key needed)." and `/api/status` returned
  `"decider":"local"` with `"disclosure":"Local only -> Ollama (gemma3:4b)"`.
  8 unit tests (pure model choice, tags parsing, loopback mock server).
- [x] Release rebuild #11: `target\release\bluemoon.exe` 27,841,536 bytes,
  SHA-256 `8e366cd9e23c40acb967595807c0aa676a046cad89dae0d183ab49755b1af908`,
  cross-process E2E 4/4 passed in 29.91 s,
  `target\release\bluemoon.msi` SHA-256
  `5e7d7d16a1036cbbf0d5d07cdfff9f90935cf62accce39184fecd04cfbde12a8`.
  Full gate: 411 passed / 0 failed. The E2E fixture's post-run deadline was
  raised from 5 s to 15 s after one flaky failure under load (it passed on
  rerun). Bench (`-n 10`): DSL 0.009 ms, safety Tier-1 0.995 ms, risk
  0.235 ms, JPEG 9.84 ms, change gate 0.009 ms, input plan 0.0011 ms, local
  pipeline 0.0012 / 0.0168 ms p50/p95, live capture 3.4 fps / 293.0 ms, UIA
  472.7 ms / 131 elements.
- [x] `bluemoon start` now brings the local model server up itself: when
  Ollama is installed but not answering, it is started hidden and probed for
  up to 3 s (`start::ensure_ollama`). Verified with Ollama stopped:
  `/api/status` reported `decider: local` and
  `disclosure: "Local only -> Ollama (gemma3:4b)"`.
- [x] Release rebuild #12 (self-starting local model server):
  `target\release\bluemoon.exe` 27,845,120 bytes, SHA-256
  `cd9732e9949f9dcdbbe2b3f88c0b82c74604f1a44a18354ea7978d86ac2c0e94`,
  cross-process E2E 4/4 passed in 31.38 s,
  `target\release\bluemoon.msi` SHA-256
  `15a2e604055bf1eec8cbaa63e1b6f89ca4d6666b60ec079d6666878fb766e259`.
  Full gate: 412 passed / 0 failed. Bench (`-n 10`, busy machine): DSL
  0.014 ms, safety Tier-1 1.945 ms, risk 0.390 ms, JPEG 14.26 ms, change gate
  0.011 ms, input plan 0.0027 ms, local pipeline 0.0020 / 0.0579 ms p50/p95,
  live capture 12.8 fps / 77.9 ms, UIA 271.6 ms / 3 elements.
- [x] Local model discovery everywhere: `bluemoon_core::connect::list_local_models`
  probes the nine known loopback runtimes and reads their model lists
  (`/api/tags` for Ollama, `/v1/models` for OpenAI-style servers), with a
  tolerant HTTP reader that keeps bytes received before a timeout. Surfaced as
  `bluemoon models --local [--json]`, as `/api/local-models` on the dashboard,
  and as an "On this PC" group plus server chips in the companion UI. Verified
  live: `ollama:gemma3:4b` listed by the CLI and the UI.
- [x] Companion UI polish: inline SVG provider marks next to each model role,
  local-server chips, a Drop favicon, and the CSP now allows inline style
  attributes (`style-src 'self' 'unsafe-inline'`, scripts stay strict), which
  removes the console errors the embedded UI had on every load.
- [x] Release rebuild #13: `target\release\bluemoon.exe` 27,892,224 bytes,
  SHA-256 `3287ca571f669565bfb794161b6d6759edb2d70ab2afad1cfbd783add3154a40`,
  cross-process E2E 4/4 passed in 31.96 s,
  `target\release\bluemoon.msi` SHA-256
  `7163f1bd2585545d0a7090a42463f26ac205dee63eb309c2da995ee0c275b0a9`.
  Full gate: 410 passed / 0 failed. Bench (`-n 10`): DSL 0.020 ms, safety
  Tier-1 2.090 ms, risk 0.237 ms, JPEG 10.29 ms, change gate 0.009 ms, input
  plan 0.0021 ms, local pipeline 0.0013 / 0.0230 ms p50/p95, live capture
  5.3 fps / 189.1 ms, UIA 277.6 ms / 14 elements.
- [x] `bluemoon start` also fills an empty STT role with the in-process ONNX
  engine when a model is installed; `doctor` reports the local speech engine
  with its model path, and the welcome says when ONNX voice is ready. Verified
  live: start printed both "Using ..." lines and `/api/status` reported
  `stt=local`; doctor printed
  `[ok] STT local ONNX (sherpa-onnx, ...\sherpa-whisper-base.en)`.
- [x] Release rebuild #4 + CI portability fix
  (`crates/bluemoon-voice/src/tts.rs`): SAPI's `SPERR_NOT_FOUND`
  (`0x8004503A`, reported when no voice is installed on a bare GitHub runner)
  now maps to "no speech voice is installed" instead of a raw HRESULT.
  Full gate re-run after the change: `cargo fmt --check`, clippy
  `--workspace --all-targets -- -D warnings`, and
  `cargo test --workspace -- --test-threads=1` with 378 passed / 0 failed
  (log `gate6`). Rebuilt `target\release\bluemoon.exe` (SHA-256
  `e51b1ee555afa07bdb9dc6100a1422886de1f95770d13567d7d7d827144b9292`),
  cross-process E2E 4/4 passed in 31.17 s against it, and rebuilt
  `target\release\bluemoon.msi` (SHA-256
  `ac1d607ae1097daf1984dfe0eeb9d91c08827811de6085409d71f6b0aace4ff8`).
  Bench on rebuild #4 (`-n 10`): DSL 0.007 ms, safety Tier-1 1.116 ms,
  risk 0.240 ms, JPEG 9.78 ms, change gate 0.008 ms, input plan 0.0012 ms,
  live capture 11.8 fps / 84.6 ms, UIA 857.1 ms / 130 elements.
- [~] Authenticode code-signing requires an organization certificate; the
  shipped `.exe` and `.msi` are unsigned until one is available.

## Next actions

1. Optionally install the Headroom proxy (`pip install "headroom-ai[code]"`,
   `headroom proxy --port 8787`) and verify a live `headroom:` round-trip;
   until then PRESET 5 is parse-tested only.
2. Optionally download a pinned ONNX model (`bluemoon speech-model download parakeet:v3`) + wire local ONNX inference runtime if offline ASR beyond Windows SAPI 5.4 is desired without a local `whisper-local` server.
3. Obtain an Authenticode certificate on CI for signed `.msi` and `.exe` releases.
