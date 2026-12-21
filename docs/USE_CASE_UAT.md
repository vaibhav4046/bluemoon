> This record describes the version before the rename. See README.md for the current application.

# Use-case UAT matrix (80 cases)

Source of the use-case universe: `decode.md` §5 (80 numbered prompts, shared by
Skydive and Freefall). This file records honestly what Blue Moon does today for
each one, tied to real code and tests. It is a living document; a row moves up
only when code and a test land.

Status vocabulary:

- **implemented** - direct code for the use case's core, plus a test.
- **partial** - some real part exists, and/or the whole task is reachable only
  through generic primitives (planner, safety gate, executor, UIA, SendInput)
  with no app-specific automation and no test for that use case.
- **gap** - a required primitive is missing entirely; the task cannot be done.

Summary: **5 implemented, 74 partial, 1 gap** out of 80.

---

## A. Hands-free basics / accessibility

| # | Use case | Status | Evidence / what is missing |
|---|----------|--------|----------------------------|
| 1 | Open/close/switch apps, arrange windows, fullscreen, split view | implemented | `open <app>` (`executor.rs::resolve_open_target`/`open_target`), and `window switch|left|right|center|maximize|minimize|restore|close "App"` backed by real Win32 calls (`crates/bluemoon-core/src/winlist.rs::find_window/activate/arrange/close_window`, `SetForegroundWindow` with a foreground-lock retry, `SetWindowPos` on the monitor work area, `WM_CLOSE`). `close` is confirm-gated (`crates/bluemoon-safety/src/rules.rs`). Tests: `dsl::tests::parses_window_commands`, `executor::tests::{window_commands_plan_in_dry_run_and_never_act, background_refuses_window_commands, drive_window_on_unknown_app_fails_without_acting}`, `rules::tests::closing_a_window_confirms_but_tiling_does_not`, `instant::tests::window_phrases_map_to_window_commands`, E2E `window_control_arranges_the_fixture` (moves a real window). Fullscreen is maximize; split view is left + right. |
| 2 | Dictate notes, packing lists, to-dos | partial | `bluemoon voice` records one utterance, transcribes it and runs it (`crates/bluemoon-cli/src/main.rs::voice`, `crates/bluemoon-voice/src/stt.rs`); `bluemoon transcribe clip.wav` transcribes any WAV; `type` DSL; per-app notes (`crates/bluemoon-core/src/notes.rs`). STT is pluggable (offline SAPI, in-process ONNX Whisper via sherpa-onnx with `stt = "local"`, OpenAI, Gemini, DeepSeek, and `OpenAiChatAudioStt` for `opencode*` providers). No continuous dictation. |
| 3 | Read screen aloud / summarise what is open | partial | TTS exists (`crates/bluemoon-voice/src/tts.rs::WindowsTts`, `bluemoon say`), screen text via `inspect` and capture frames, `Command::Say` in `crates/bluemoon-cli/src/brain.rs`. No dedicated read-aloud/summarise flow. |
| 4 | Point-and-teach any UI ("point only, circle it") | implemented | Guide mode allows only Point/Circle/Arrow/Highlight/Clear (`crates/bluemoon-cli/src/executor.rs`), overlay ink board (`crates/bluemoon-overlay/src/ink.rs`, `overlay.rs::set_ink`). Tests: `executor::tests::guide_refuses_acting_commands`, `overlay::tests::overlay_shows_ink_and_clears`, `ink::tests::ink_commands_map`. |
| 5 | Full voice control with limited mobility | partial | Full-duplex live voice with mic pump and barge-in (`crates/bluemoon-cli/src/brain.rs::pump_mic`, `crates/bluemoon-llm/src/live.rs`), STT/TTS, Drive mode and the safety gate. Live desktop (`crates/bluemoon-cli/src/desktop.rs::LocalDesktop`) adds background task threads, steering (`POST /api/steer`, test `mid_task_steering_reaches_brain_turn_context`), adaptive escalation, and the embedded Companion UI (`crates/bluemoon-mcp/src/dashboard.rs`). No app-specific browse/message automation. |
| 6 | Gesture/snap triggers via camera/screen | gap | No camera capture and no gesture recognition anywhere in `crates/`; WGC captures the screen only. |
| 7 | Music/media: playlist, pause, skip, volume, DJ | partial | Volume/mute and media transport keys (playpause, nexttrack, prevtrack, stopmedia) are mapped in `crates/bluemoon-input/src/keys.rs`; instant phrases ("pause the music", "next track") map to them. No playlist or DJ automation. |
| 8 | Timers, reminders, calendar check/reschedule | partial | `timer DURATION ["label"]` DSL and `bluemoon timer 5m "tea"` CLI schedule reminders on `bluemoon_core::timer::TimerBoard`; they fire in the background while Blue Moon runs, speak the label and show it in the companion overlay. Calendar check/reschedule is still generic app control. Tests: `timer::tests::{parses_common_durations, timer_fires_after_the_delay, timers_run_independently}`, `dsl::tests::parses_local_tool_commands`, `instant::tests::timer_phrases_map_to_timer_commands`. |

## B. Inbox, messages, calendar

All rows here are **partial**: Blue Moon can open the app and type or click
through generic UIA/SendInput under the safety gate, but there is no
email/calendar/messaging connector or app-specific automation, and no test.

| # | Use case | Status | Evidence / what is missing |
|---|----------|--------|----------------------------|
| 9 | Triage inbox (draft replies, send nothing) | partial | Generic `open`/`type`/UIA press only; no mail connector. |
| 10 | Draft + format email by voice, explicit send | partial | Generic typing and formatting shortcuts; no email-specific code and no special "send" guard beyond the gate's confirm rules. |
| 11 | Reply with an attachment made on the spot | partial | Screenshot capture exists (`crates/bluemoon-capture/src/session.rs`); no screen recording and no compose/attach flow. |
| 12 | Meeting prep brief from thread + doc + calendar | partial | Can open the apps and read frames; no brief builder. |
| 13 | Reschedule chains across parties | partial | Generic app control only; no calendar logic. |
| 14 | Slack/WhatsApp/Messages: find, draft, never send silently | partial | Generic app control; no messaging connector. |
| 15 | Follow-up sweep (threads waiting >3 days) | partial | No inbox data access. |

## C. Research, browsing, shopping, travel

| # | Use case | Status | Evidence / what is missing |
|---|----------|--------|----------------------------|
| 16 | Multi-tab research with live narration | partial | Browser tab instant commands (`new tab`, `close tab`, `next tab` in `crates/bluemoon-core/src/instant.rs`), `say`, capture. No narration loop. |
| 17 | Cheapest flight/hotel hunt, book nothing | partial | Generic browse/read/compare; no travel automation. |
| 18 | Recipe photo -> ingredients -> grocery basket | partial | Vision input can read an image; generic typing. No grocery automation; stops before checkout only by the gate's confirm rules. |
| 19 | Product comparison, price watch, wishlist | partial | Generic browsing; no watch/scheduler. |
| 20 | Maps/elevation research -> screenshot -> email | partial | Screenshot yes; attaching to email no. |
| 21 | Form filling from your own data, stop at login/CAPTCHA/payment | partial | Generic typing plus the safety gate; no CAPTCHA/login solving (by design, see §6). |
| 22 | Long-video search: find moment, pause, timecode | partial | Generic player control (`press space`) and frames; no video understanding or timecode index. |
| 23 | Live fact-check overlay while watching | partial | `search "query"` DSL and `bluemoon search "query"` run a real keyless web search (Bing HTML, DuckDuckGo fallback) and return titled URLs + snippets as feedback for the model (`crates/bluemoon-llm/src/websearch.rs`; parsers unit-tested, a live query verified on 18 Dec 2026). The always-on overlay loop that checks facts while a video plays is still missing. |
| 24 | Tutorial companion: pause, answer step questions | partial | Generic video control plus model answers; no companion loop. |
| 25 | Game companion/guide | partial | Generic clicks/keys; no game-specific logic. |

## D. Documents, sheets, slides

| # | Use case | Status | Evidence / what is missing |
|---|----------|--------|----------------------------|
| 26 | Tracker building in Sheets/Excel | partial | Generic UIA/SendInput typing; no spreadsheet automation. |
| 27 | Money plan / budget model | partial | Generic app control; no calculator tool beyond opening the calculator app. |
| 28 | Chart type change, legend, data labels | partial | Generic app control. |
| 29 | Doc formatting passes | partial | Generic app control. |
| 30 | Deck from photos/files, reorder, text after confirm | partial | Generic drag/type; no slide automation and no messaging. |
| 31 | PDF wrangling: open, find clause, highlight, screenshot | partial | Can open a PDF and screenshot; no PDF text search/highlight code. |
| 32 | Data entry from voice/photo, row-by-row confirmation | partial | Type + confirm patterns; no CRM/spreadsheet integration. |
| 33 | Dedupe contacts, batch rename files with preview | partial | Manual UIA only; no file-system API or preview list. |

## E. Design, photo, 3D

| # | Use case | Status | Evidence / what is missing |
|---|----------|--------|----------------------------|
| 34 | YouTube thumbnail in Photoshop | partial | Generic open/type/keyboard control of the app; no Photoshop-specific automation. |
| 35 | Illustrator drawing by description | partial | Generic app control. |
| 36 | Instant expert mode: describe outcome, watch, then Guide repeat | partial | Guide mode (point/circle/arrow/highlight) is implemented and tested; the mid-task steering channel and adaptive escalation exist (`Brain::with_steer`/`with_escalation`), but the "watch and learn" repeat loop is not. |
| 37 | Figma variants/mockups from spoken changes | partial | Generic app control. |
| 38 | Photo edits on copies | partial | Generic app control; no image-processing code. |
| 39 | Blender 3D from one picture | partial | Generic app control. |
| 40 | Sketch -> image/video generation pipeline | partial | Screen capture of the sketch and generic browser upload; Blue Moon itself has no generator. |
| 41 | Photo Booth / camera play | partial | Generic app control of Photo Booth; no camera device capture. |
| 42 | Diagram while talking (Excalidraw flowchart) | partial | Overlay ink (circle/arrow/highlight) is implemented; drawing into Excalidraw is generic pointer work. |

## F. Video, audio, streaming

| # | Use case | Status | Evidence / what is missing |
|---|----------|--------|----------------------------|
| 43 | Premiere/Final Cut editing by voice | partial | Generic app control; no video-editing pipeline. |
| 44 | Frame.io review with timestamped comments | partial | Generic app control. |
| 45 | Best clip moment, trim, caption, thumbnail, draft post | partial | Generic app control; no media analysis. |
| 46 | Guitar/music apps, DJ set, playlist curation | partial | Volume and media transport keys (`keys.rs`); no DJ/playlist code. |
| 47 | Screen-record a 3-second proof clip and attach | partial | `record SECONDS ["file.avi"]` DSL and `bluemoon record 3` CLI capture the desktop through the normal capture session into a motion-JPEG AVI (`crates/bluemoon-capture/src/record.rs`: in-memory AVI writer with a real idx1 index, unit-tested `avi_round_trips_its_own_index`; a live 2.2 s / 9-frame 1280x720 clip was recorded and every frame decoded as JPEG on 18 Dec 2026). Attaching the clip to a message is still generic app work. |
| 48 | Live annotation for streamers/teachers | partial | Overlay ink exists, but the overlay window is `EXCLUDEFROMCAPTURE`, so it is not composited into a stream or recording. |

## G. Coding, building, agent-driving-agent

| # | Use case | Status | Evidence / what is missing |
|---|----------|--------|----------------------------|
| 49 | Drive Claude Code/Codex/Cursor by voice | partial | `connect` registers Blue Moon's MCP server into those apps (`crates/bluemoon-core/src/connect.rs`); driving them is generic typing/keys. No dedicated loop or Stop-button logic. |
| 50 | Clone an app's UI by inspecting, building, comparing | partial | `inspect` + capture + generic build; no side-by-side compare tool. |
| 51 | Shader/creative code tweak live, capture proof | partial | Generic editor control + capture; no shader tooling. |
| 52 | QA clicking, screenshot bugs, file issues as drafts | partial | Drive-mode clicks and capture; filing issues is generic browser work. |
| 53 | DevOps GUI chores, export reports | partial | Generic app control; no API dashboards beyond MCP/`serve`. |
| 54 | Freefall-as-MCP: coding agent observes screen and clicks | implemented | `bluemoon mcp` (stdio) and `mcp --http 127.0.0.1:8766` serve 8 tools - `bluemoon_observe`, `bluemoon_run_task`, `bluemoon_task_status`, `bluemoon_tasks`, `bluemoon_act`, `bluemoon_decide`, `bluemoon_stop`, `bluemoon_set_mode` - over JSON-RPC 2.0 (`crates/bluemoon-mcp/src/lib.rs`, 10 tests). The loopback dashboard (`dashboard.rs`) exposes the same `LocalDesktop` over HTTP with bearer-token-gated mutating routes (test `mutating_routes_require_the_token`) and an embedded Companion/Studio UI. |
| 55 | Reverse-engineer an interface by using it, rebuild | partial | Generic use + capture; no specialised RE tooling. |
| 56 | Accessibility audit by voice: tab order, labels, contrast | partial | UIA tree exposes roles/names (`crates/bluemoon-uia/src/tree.rs`), screenshots exist; no contrast checker or tab-order report. |

## H. Files, system, admin

| # | Use case | Status | Evidence / what is missing |
|---|----------|--------|----------------------------|
| 57 | Explorer: group files, sort Downloads, rename patterns | partial | Manual UIA/SendInput in Explorer only; no file-system API. |
| 58 | Settings changes point-then-do | partial | `open settings` (`ms-settings:` alias) + UIA press + gate confirm. |
| 59 | Backup/export chores | partial | Generic app control. |
| 60 | Multi-app weekly job | partial | Task list (`task add/activate/done`) plus generic control; no recorded playbooks. |
| 61 | Background chores while you work elsewhere | partial | Background mode is fully implemented and tested (UIA only, pointer never moves; `executor.rs`, test `background_refuses_global_shortcuts`), but the "chores" themselves are app-specific and untested. |
| 62 | Dry-run rehearsal of a risky task before live | implemented | Dry-run is the default mode and prints the plan without injecting: `crates/bluemoon-cli/src/executor.rs`, tests `dry_run_plans_and_never_injects`, `dry_run_never_prints_typed_text`. |

## I. Learning, study, exams prep

| # | Use case | Status | Evidence / what is missing |
|---|----------|--------|----------------------------|
| 63 | Software tutor: circle, explain, quiz | partial | Guide-mode circling is implemented; the explain/quiz loop is generic model chat. |
| 64 | Lecture companion: pause, annotate, flashcards | partial | Overlay ink + generic video pause; no flashcard pipeline. |
| 65 | Language practice: speak, type/translate, correct | partial | STT/TTS and typing are implemented; translation/correction is generic model output. |
| 66 | Never: exam answering, impersonation, auto-apply, sending as you | partial | The safety gate confirms destructive/system actions and blocks global shortcuts in Background mode (`crates/bluemoon-safety/src/{gate,rules}.rs`); there is no explicit policy engine for these categories, so this rests on confirm-first defaults and human review. |

## J. Business, creator, founder ops

| # | Use case | Status | Evidence / what is missing |
|---|----------|--------|----------------------------|
| 67 | Content pipeline: idea -> script -> thumbnail -> captions -> posts -> tracker | partial | Model text + generic apps; no pipeline tooling. |
| 68 | Lead/research lists into Sheets with source links | partial | Generic browsing/typing; no scraper. |
| 69 | Invoice/expense sorting into folders + sheet | partial | Manual UIA only; no file organisation API. |
| 70 | Customer-support draft replies from help docs | partial | Generic read/type; human sends. |
| 71 | Competitor teardown: screenshots -> comparison table | partial | Capture + generic typing; no table builder. |
| 72 | Hiring ops: organise applications, draft invites | partial | Generic app control; human decides/sends. |

## K. Vaibhav-specific

| # | Use case | Status | Evidence / what is missing |
|---|----------|--------|----------------------------|
| 73 | Provenant demos: drive browser/terminal, record proof clips | partial | Browser/terminal open + generic control, plus real proof-clip recording (`record`, see #47); attaching the clip is generic app work. |
| 74 | CV tailoring workspace: JD + CV side by side, highlight gaps, draft bullets | partial | Side-by-side is reachable with two real Win32 `window left|right "App"` commands (`crates/bluemoon-core/src/winlist.rs::arrange`, E2E `window_control_arranges_the_fixture`), and gap highlighting via overlay ink; no CV-specific tailoring flow. |
| 75 | Portfolio/LinkedIn updates drafted live, approve before posting | partial | Generic app control; no posting automation (human posts). |
| 76 | Hackathon builds: voice-drive design tools, video edit, Devpost draft | partial | Generic design-tool control and proof-clip recording (`record`); real video editing is still missing (#43). |
| 77 | COMP exam revision companion, past-paper walkthroughs point-only | partial | Guide mode point-only is implemented and tested; the companion loop is not. |
| 78 | Job-search admin: tracker, deadline calendar, draft follow-ups | partial | Notes + generic apps; no calendar or tracker integration. |
| 79 | Refund/bank evidence packs, never type banking secrets | partial | Screenshot capture works; no batch folder organisation. Password fields are never read (`crates/bluemoon-uia/src/tree.rs`), Private one-app mode masks everything outside the selected app to black before frames leave the capture session (`mask_outside_rects`, test `mask_outside_keeps_only_private_app_pixels`), and risky actions go through the confirm gate, but there is no explicit bank-secret policy. |
| 80 | Freefall in the UK instead of Skydive: any model, local option | implemented | 100% BYOM: OpenAI-compatible, Anthropic, Gemini, OpenCode Zen (`opencode`/`opencode-go`, `OpenAiChatAudioStt`), Responses, ChatGPT/Codex, local OpenAI-compatible servers, live backends (`crates/bluemoon-llm/src/registry.rs`, `crates/bluemoon-core/src/config.rs`, test `resolve_stt_routes_opencode_zen_to_chat_audio`); tests `resolves_mock_without_any_config`, `local_provider_needs_no_key`, `missing_key_is_a_clear_error`; hermetic preset parsing in `crates/bluemoon-cli/tests/configs.rs`. |

---

## §6 limits (from `decode.md` §6) - honest position

| Limit | Blue Moon today |
|-------|-----------------|
| No guarantee of correctness; verify every step | Frames + six-clock trace (`crates/bluemoon-core/src/trace.rs`), the frame-diff self-check (`Brain` warns when screen pixels did not change after an action), and adaptive escalation on failed turns exist; verification is still the human's job. |
| Logins, passwords, OTPs, CAPTCHAs, payments, banking: hand back | Password fields are never read (`bluemoon-uia/src/tree.rs`); the gate confirms irreversible/system actions (`bluemoon-safety/src/{gate,rules}.rs`). There is no CAPTCHA solving by design. |
| Sending, deleting, paying, submitting: confirm first | Confirm/Block verdicts for destructive and dangerous actions; ordinary send clicks are not specially blocked, so review stays with the human. |
| Prompt injection from screen content | Untrusted context is fenced in prompts (`crates/bluemoon-cli/src/prompt.rs`) and scanned (`crates/bluemoon-safety/src/injection.rs`); this reduces, not eliminates, the risk. |
| Quota/cost burn | BYOM (no vendor subscription); `model.fallback_models` drives both resolution fallback and automatic escalation to a stronger model on failed/repeated turns; long runs are bounded by `--max-turns`. Live listening still costs provider tokens. |
| Platform limits | Native Windows-only. macOS/Linux are not supported; the MSI and exe are unsigned until an Authenticode organisation certificate exists. |
| Repetitive automation belongs in code | `bluemoon mcp` exposes the desktop to coding agents, and `serve`/CLI cover scripted use. |
| Exams, applications, messages in your name | Only confirm-first defaults; no explicit policy engine. Draft/organise, human submits. |

## How to move a row up

1. Add the missing primitive to `bluemoon-core`/`bluemoon-input` (or the app-specific flow).
2. Add a hermetic test (mock provider, fixture window, or unit test) that exercises it.
3. Re-run `cargo test --workspace -- --test-threads=1` and update this row with the test name.
