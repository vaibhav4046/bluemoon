# Windows internals

Everything here is compiled and exercised on a real Windows machine.

## DPI

`windfall_core::coord::init_dpi_awareness()` calls
`SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` before any window exists
(idempotent; `E_ACCESSDENIED` just means it was set earlier). Every coordinate
in Windfall is a physical pixel on the virtual desktop, whose origin can be
negative when a monitor sits left of or above the primary one.

## Screen capture (`windfall-capture`)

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
-> mask excluded apps' window rectangles to black -> 64x36 luma thumbnail ->
`ChangeGate` (send on change past threshold, or heartbeat) -> downscale to
`max_edge` -> JPEG -> bounded channel. Consumers never block capture.

## UI Automation (`windfall-uia`)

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

## Input (`windfall-input`)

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

## Overlay (`windfall-overlay`)

`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW |
WS_EX_NOACTIVATE` popup the size of the virtual desktop, black color-keyed
transparent, excluded from capture with
`SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` so the agent never sees its
own drawings. Drawing is Direct2D on an `ID2D1HwndRenderTarget` (casting to the
base `ID2D1RenderTarget` for brushes and primitives), DirectWrite for labels.
Ink lives in a shared mutex; a private `WM_APP` message wakes the pump.

## System tray & single instance (`windfall-cli/src/tray.rs`)

`windfall tray` acquires a named Win32 mutex (`Local\WindfallSingleInstance` via
`CreateMutexW` + `ERROR_ALREADY_EXISTS`), starts the loopback dashboard server
and optional Direct2D companion overlay, and registers a notification-area icon
via `Shell_NotifyIconW` on a hidden `HWND_MESSAGE` window (`WM_APP + 1`
callback, `TrackPopupMenu` with `TPM_RETURNCMD`).

## Window and process identity (`windfall-core/src/winlist.rs`)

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
| UIA tree + press | fixture window test: WM_COMMAND fired, cursor still |
| Password privacy | fixture test scans the whole table |
| Overlay | test opens, draws, clears, closes |
| Hooks | doctor installs and unhooks them |
| SendInput | planned and unit-tested; Drive mode injects for real via `backend.rs`, so tests stay on planning |
