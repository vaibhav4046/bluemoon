# Blue Moon Design Direction (Canopy Glass)

Reverse-engineered from Freefall (`walidboulanouar/freefall`, MIT) and adapted natively for Windows 11 (Direct2D + Canopy Glass Web UI) in the style of OpenAI Skydive.

## Dials

- **ENERGY 2**: Focused translucent glass workspace floating over a quiet obsidian or daylight alabaster atmosphere. Canopy Coral (`#FF7246` dark / `#C83E12` light) marks only active attention, primary CTAs, and the Drop silhouette.
- **RHYTHM 2**: Asymmetric 12-column Studio (`Companion`, `History & Replay`, `Metrics`, `Compare`, `Settings`) paired with a compact 392px Skydive companion popover mode (`?view=popover`) launched from the system tray.
- **MOTION 2**: Physics-guided Direct2D flight along an upward quadratic Bézier arc with a 12-dot fading trail and 600 ms landing ripple, restrained glass specular tracking (`requestAnimationFrame`), and `@starting-style` + `overlay` + `transition-behavior: allow-discrete` top-layer modal entry/exit animations, honoring `SPI_GETCLIENTAREAANIMATION` and `prefers-reduced-motion`.

## Typography

- **Display**: `"Segoe UI Variable Display", "Segoe UI Variable", "Segoe UI", ui-sans-serif, system-ui, -apple-system, sans-serif` (`text-wrap: balance`, tight negative tracking).
- **UI Text**: `"Segoe UI Variable Text", "Segoe UI Variable", "Segoe UI", ui-sans-serif, system-ui, -apple-system, sans-serif` (`rem`-scaled, unitless `line-height: 1.5`, `text-wrap: pretty`, `min-block-size` controls).
- **Monospace**: `"Cascadia Code", "Cascadia Mono", ui-monospace, Consolas, monospace` with `font-variant-numeric: tabular-nums` on timers, clocks, and counters.

## Palette & Glass Material (WCAG 2.2 AA Audited)

### Dark Theme (`:root`, default)

- Base canvas/surfaces: `--bg-canvas: #0D1016`, `--bg-surface: #161B24`, `--bg-elevated: #1E2532`
- Borders: `--border-subtle: #2A3342`, `--border-strong: #6A768C`
- Text: `--text-primary: #F5F7FA`, `--text-secondary: #BDC6D6`, `--text-muted: #94A0B4`
- Canopy accents/states: `--accent-primary: #FF7246`, `--accent-ink: #111318`, `--state-idle: #94A0B4`, `--state-listening: #FF7246`, `--state-thinking: #7AB4FF`, `--state-working: #FF8E63`, `--state-paused: #F5B82E`, `--state-danger: #FF5978`, `--state-done: #38CC8E`
- Frosted glass layers: `--glass-bg: rgb(22 27 36 / 0.68)`, `--glass-bg-strong: rgb(26 32 43 / 0.78)`, `--glass-well: rgb(13 16 22 / 0.56)`, `backdrop-filter: blur(20px..28px) saturate(165%)`, 1px specular rim + `inset 0 1px 0 rgb(255 255 255 / 0.13)`.

### Light Theme (`[data-theme="light"]` and `prefers-color-scheme: light`)

- Base canvas/surfaces: `--bg-canvas: #ECEFF4`, `--bg-surface: #FFFFFF`, `--bg-elevated: #F8FAFC`
- Borders: `--border-subtle: #D5DCE6`, `--border-strong: #6E788A`
- Text: `--text-primary: #12161E`, `--text-secondary: #434C5C`, `--text-muted: #535D6F`
- Canopy accents/states: `--accent-primary: #C83E12`, `--accent-ink: #FFFFFF`, `--state-idle: #535D6F`, `--state-listening: #C83E12`, `--state-thinking: #2563B0`, `--state-working: #C83E12`, `--state-paused: #966300`, `--state-danger: #C71F43`, `--state-done: #13784E`
- Frosted glass layers: `--glass-bg: rgb(255 255 255 / 0.72)`, `--glass-bg-strong: rgb(255 255 255 / 0.84)`, `--glass-well: rgb(236 239 244 / 0.68)`, `backdrop-filter: blur(20px..28px) saturate(165%)`.

## Identity & Craft Rules

1. **The Drop**: A 28pt circular body (`r = 9`) with a tangent teardrop hotspot pointing to `(3, 3)` (`-135 deg`), crisp white rim, top-left specular highlight, and semantic inner glyphs (`||` when paused/waiting, `!` on error, checkmark on done).
2. **Skydive Canopy Glass Popover**: Header with DropMark, accessible icon+text status badge, Popover/Studio switch; circular Canopy mic button inside the recessed Ask well; talk-shortcut keycap hint + clickable zero-latency instant chips; Live WebSocket toggle + configured `model.live` readout; 4-segment Mode track; Answer card (Copy / Insert / Dismiss); live `Now` step timeline with `Stop` capsule; `Recent` runs list.
3. **ConfirmPill & Top-Layer Dialogs**: Hold-Amber circular countdown ring, remaining seconds, plain-language action + reason, `Cancel (Esc)` and `Now (Enter)`, pausing countdown on hover and failing closed on timeout, animated with `@starting-style` and `allow-discrete`.
4. **Guardrails**: Zero blue-purple default gradients, zero em dashes, zero invented stats, zero external CDNs or network fonts, `color-mix(in oklab, ...)` neutral mixing, full Windows `forced-colors: active` and keyboard focus support.
