# Blue Moon design

This document gives the design direction. The token values are in `crates/bluemoon-mcp/ui/tokens.css`. That file is the source of truth.

## Look

- The dark theme is the default. It uses AMOLED black and moonlight blue.
- The light theme uses a pale blue background and a dark blue accent.
- The fonts are the Segoe UI Variable and Cascadia Code families. The interface loads no network fonts.

| Token | Dark | Light |
|---|---|---|
| `--bg-canvas` | `#000000` | `#EAF0FB` |
| `--bg-surface` | `#05070D` | `#FFFFFF` |
| `--text-primary` | `#F2F6FF` | `#0B1430` |
| `--accent-primary` | `#6FA8FF` | `#1D4ED8` |

## The island

The overlay is a floating capsule below the top edge of the screen (`crates/bluemoon-overlay`). It grows and shrinks with a damped spring. The capsule uses the dark colors.

| State | Moon |
|---|---|
| Rest | A crescent |
| Paused | A thin crescent |
| Thinking | A half moon |
| Working | A moon that is more than half, with a moving ring |
| Listening, done, error | A full moon |

New text opens the island for a short time. The island has no button: you stop and answer by voice. See [docs/ISLAND.md](docs/ISLAND.md) for each state.

## Popover

The popover has a moon, three task icons, and one input bar. The input bar has the microphone, hands-free, hold-to-talk, and send buttons. The controls have the mode, the model, privacy, and live conversation.

See [docs/DESIGN_SYSTEM.md](docs/DESIGN_SYSTEM.md) for the rules for components and accessibility.
