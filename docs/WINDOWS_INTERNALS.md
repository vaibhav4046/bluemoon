# Windows internals

Everything here is compiled and exercised on a real Windows machine.

## DPI

`bluemoon_core::coord::init_dpi_awareness()` calls
`SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` before any window exists
(idempotent; `E_ACCESSDENIED` just means it was set earlier). Every coordinate
in Blue Moon is a physical pixel on the virtual desktop, whose origin can be
negative when a monitor sits left of or above the primary one.

## Screen capture (`bluemoon-capture`)

Two backends, one interface:

- **WGC (Windows Graphics Capture)** - `wgc.rs`:
  `D3D11CreateDevice` (BGRA) -> `CreateDirect3D11DeviceFromDXGIDevice` ->
  `GraphicsCaptureItem` via `IGraphicsCaptureItemInterop.CreateForMonitor` ->
  `Direct3D11CaptureFramePool::CreateFreeThreaded` ->
  `CreateCaptureSession` -> `StartCapture`. Frames are pulled with
  `TryGetNextFrame`, copied to a `D3D11_USAGE_STAGING` texture,
  `Map`ped, and row-copied honoring `RowPitch`. Cursor capture is off; the
  yellow border is off where Windows allows. A `ComGuard` owns the apartment.
  Monitor or window (`CreateForWindow`) targeting.
- **GDI BitBlt** - the fallback that always exists (RDP, CI, old GPUs).

The **session** (`session.rs`) runs on its own thread: grab -> crop to region
-> mask privacy rectangles to black -> 64x36 luma thumbnail -> `ChangeGate`
(send on change past threshold, or heartbeat) -> downscale to `max_edge` ->
JPEG -> bounded channel. Consumers never block capture.

Privacy masking happens here, before any frame is shared:

- `exclude_apps` lists apps whose window rectangles are painted black.
- `only_app` (Private one-app mode) keeps only the selected app's window
  rectangles; everything else on screen is painted black
  (`mask_excluded` -> `mask_outside_rects`). A unit test,
  `mask_outside_keeps_only_private_app_pixels`, asserts pixels outside the
  keep-rect stay black while inside pixels survive.
- `LocalDesktop` passes the same `exclude_apps` / `only_app` options to every
  task's `CaptureOptions` in `desktop.rs` (observe, task threads, live task).

## UI Automation (`bluemoon-uia`)

- COM lives on one MTA thread (`CoInitializeEx(MULTITHREADED)`); callers send
  `UiaRequest`s and await replies.
- One `IUIAutomationCacheRequest` carries 9 properties (including `RuntimeId`)
  and `ValuePattern` for the whole subtree, so the walk is a single cross-process
  round trip.
- **Cheap pass, then enrich**: every walked element costs only cached property
  reads; `CachedValue` runs only for value-bearing roles (`Edit`, `ComboBox`,
  `Document`, `Slider`, `Spinner`), and `CachedRuntimeId` avoids live
  `GetRuntimeId` RPCs.
- `ControlViewCondition` AND `IsOffscreen == false` prunes hidden nodes
  in-process before COM marshaling (with fallback to `ControlViewCondition`).
- `LiveFrames` caches the element table by `(hwnd, frame_seq)` (or 400 ms TTL)
  so unchanged frames never re-walk UIA.
- Acting re-walks, narrows by cheap cached identity (role, name,
  automation-id, rect), then requires an exact runtime-id match. A changed app
  yields `StaleTarget`, never a misclick. Patterns are probed only for that
  one element, at act time.
- Password fields: `IsPassword` is cached, the value is never requested, and
  `plan_act` refuses to act on them by element at all.
- In-process targets: the fixture test runs UIA on a worker thread while the
  fixture thread pumps messages - the provider answers on the window thread,
  so blocking it would deadlock.

## Input (`bluemoon-input`)

- `SendInput` with `MOUSEEVENTF_ABSOLUTE | VIRTUALDESK` and 0..65535
  normalization over the virtual screen (`normalize_absolute`, tested with
  negative monitor origins).
- Every event carries `dwExtraInfo = OUR_TAG (0x05C7D1FE)` so the hooks can
  tell agent input from human input.
- Typing uses `KEYEVENTF_UNICODE` per UTF-16 unit (layout-independent).
- Extended keys (`arrows`, `Delete`, `Home`, ...) get `KEYEVENTF_EXTENDEDKEY`.
- Holds are tracked (`Held`): `release all` emits button-ups first, then keys
  in reverse press order.
- Hooks (`hooks.rs`) run listen-only on their own thread:
  `Esc` twice within 1 s stops everything; a pointer move past the deadzone or
  any key/button press is a takeover. Injected events are ignored twice over:
  the injected flag and our tag.

## Overlay (`bluemoon-overlay`)

`WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`
popup covering the virtual desktop, black color-keyed transparent.
`WM_NCHITTEST` returns `HTTRANSPARENT` for every non-widget pixel, so only the
status pill and the safety modal are interactive. It is excluded from capture
with `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` so the agent never sees
its own drawings. Drawing is Direct2D on an `ID2D1HwndRenderTarget` (casting to
the base `ID2D1RenderTarget` for brushes and primitives), DirectWrite for
labels. Ink, the Drop flight/outline, click ripple, type-on speech bubble,
status pill and modal live in a shared mutex; a private `WM_APP + 1` message
wakes the pump, and a 16 ms timer (`ANIM_INTERVAL_MS`) drives the orb animation
only while it is moving.

## System tray & single instance (`bluemoon-cli/src/tray.rs`)

`bluemoon tray` acquires a named Win32 mutex (`Local\BlueMoonSingleInstance` via
`CreateMutexW` + `ERROR_ALREADY_EXISTS`), starts the loopback dashboard server
and optional Direct2D companion overlay, and registers a notification-area icon
via `Shell_NotifyIconW` on a hidden `HWND_MESSAGE` window (`WM_APP + 1`
callback, `TrackPopupMenu` with `TPM_RETURNCMD`).

## Window and process identity (`bluemoon-core/src/winlist.rs`)

`EnumWindows` with `IsWindowVisible`, `IsIconic` and `DWMWA_CLOAKED` filtering,
`DWMWA_EXTENDED_FRAME_BOUNDS` (with full `size_of::<RECT>()` buffer) for what
the user actually sees, and process identity as (pid, creation time) from
`OpenProcess` + `GetProcessTimes` so a recycled pid is never mistaken for the
same app.

## What has run for real on this machine

| Subsystem | Evidence |
|---|---|
| WGC first frame | test captures the primary monitor |
| GDI grab | test grabs a 64x48 region |
| Capture session | test receives a gated frame |
| Privacy mask | `mask_outside_keeps_only_private_app_pixels` (outside the keep-rect black, inside survives) |
| UIA tree + press | fixture window test: WM_COMMAND fired, cursor still |
| Password privacy | fixture test scans the whole table |
| Overlay ink | `overlay_shows_ink_and_clears` |
| Overlay pill + modal | `pill_click_toggles_detail_in_the_real_window`, `modal_confirm_and_cancel_clicks_are_honoured`, `modal_times_out_fail_closed_and_ignores_clicks_inside_the_card` |
| Hooks | `esc_twice_through_the_real_hooks_stops_the_brain`; doctor installs and unhooks them |
| Real fixture E2E | `fixture_window_end_to_end_background_run` - real WGC/UIA/safety/executor against a loopback model |
| Real binary press | `the_real_binary_presses_the_fixture_button` (4/4 E2E passed with `BLUEMOON_RELEASE_BIN`) |
| Window control | `window_control_arranges_the_fixture` via Win32 `winlist` activate/arrange/close |
| Self-check + escalation | `adaptive_escalation_and_visual_check_trigger_on_failure` |
| Steering | `mid_task_steering_reaches_brain_turn_context` |
| Dashboard auth | `mutating_routes_require_the_token` |
| SendInput | planned and unit-tested; Drive mode injects for real via `backend.rs`, so tests stay on planning |
