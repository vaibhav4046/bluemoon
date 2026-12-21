# Windows internals

## Screen coordinates

Blue Moon sets per-monitor DPI awareness (version 2). All coordinates are physical pixels on the virtual desktop.

## Capture

- Windows Graphics Capture is the primary method. GDI is the fallback.
- Blue Moon paints excluded applications black before a frame leaves the capture session.
- In one-application mode, all other pixels are black.

## UI Automation

- One COM thread does all UI Automation work.
- Blue Moon reads the element tree with a cache request.
- Blue Moon does not read the value of a password field.
- An old element reference causes an error, not a click.

## Input

- Blue Moon uses `SendInput`. Typing uses Unicode events.
- Each event has a Blue Moon tag, so the hooks can find human input.
- Esc two times in 1 second stops all tasks.
- Your mouse or keyboard input takes control back.

## Island overlay

- The window is layered, topmost, and does not take the focus.
- Clicks go through the window, except on the island and the confirmation window.
- The window is not in screen captures (`WDA_EXCLUDEFROMCAPTURE`).
- Direct2D draws the island, the moon, the ink, and the confirmation window.

## Hold-to-talk

Blue Moon reads the state of the right Ctrl key with `GetAsyncKeyState`.

## Claude Code process

Blue Moon looks for `claude.exe` only in set install folders. It does not look in the current folder. It starts the process without a console window.

## Tray

`bluemoon tray` permits only one instance. It starts the local server, the overlay, and a tray icon.
