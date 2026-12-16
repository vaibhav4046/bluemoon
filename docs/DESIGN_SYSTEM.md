# Design system

One visual language, two renderers: the embedded web dashboard
(`crates/windfall-mcp/ui/`) and the native Direct2D overlay
(`crates/windfall-overlay`). Tokens are the contract.

## Tokens (`ui/tokens.css`)

| Group | Tokens |
|---|---|
| Surfaces | `--bg-canvas`, `--bg-surface`, `--bg-elevated`, `--border-subtle`, `--border-strong` |
| Text | `--text-primary`, `--text-secondary`, `--text-muted` |
| States | `--accent-primary`, `--state-idle`, `--state-listening`, `--state-thinking`, `--state-working`, `--state-paused` (amber), `--state-danger` (red), `--state-done` (green) |
| Type | `--font-ui` (Segoe UI Variable stack), `--font-mono` (Cascadia Code), `--text-xs` .. `--text-2xl` |
| Space | `--space-1` .. `--space-10` (4px scale) |
| Shape | `--radius-sm/md/lg/pill`, `--shadow-1/2/3` |
| Motion | `--dur-fast`, `--dur-med`, `--ease` |

## Themes

- **Dark** (default): `:root`.
- **Light**: `[data-theme="light"]`, and automatically under
  `prefers-color-scheme: light` unless a theme is pinned.
- **Windows High Contrast**: `@media (forced-colors: active)` swaps every
  token for a system color; structure is carried by borders and outlines.

## Contrast (enforced, not aspirational)

A Rust test (`dashboard::tests::design_tokens_meet_wcag_aa_contrast_in_both_themes`)
parses `tokens.css` and computes real WCAG ratios:

- text-primary, text-secondary and text-muted >= **4.5:1** against both the
  canvas and the surface, in both themes;
- accent, strong border and the state colors >= **3:1** for UI meaning.

A change to a hex value that drops below those numbers fails the build.

## Components

`wf-card`, `wf-badge`, `wf-button` (primary / secondary / ghost / danger),
`wf-segmented` (the four modes), `wf-modal`, `wf-toast`, `wf-timeline`,
`wf-empty-state`, `wf-feed`, `wf-metric`, `wf-table`, `wf-waterfall` (six
clocks), `wf-input`.

## Layout

12-column grid (`repeat(12, minmax(0, 1fr))`):

- **>= 1024px**: bento workbench - 3 cols navigation/models/privacy,
  5 cols controls/live/replay, 4 cols feed/safety/clocks.
- **640-1023px**: 2 zones - 6/6 split, feed below.
- **320-639px**: one column, sticky top bar keeps Stop, mode and privacy
  visible; nothing ever scrolls horizontally.

## Accessibility rules

- Landmarks on every region; `aria-live="polite"` for status,
  `aria-live="assertive"` for safety events.
- Every control is a real `<button>`/`<input>`/`<dialog>` with a label.
- `:focus-visible` outlines are never removed; the segmented control and the
  nav use roving tabindex with arrow keys; the safety dialog traps focus.
- `prefers-reduced-motion: reduce` collapses every animation to an instant
  state change. The overlay mirrors this with `SPI_GETCLIENTAREAANIMATION`.
- Assistive pointer tolerance (Settings -> Safety) raises the takeover
  deadzone for head pointers and gamepads.

## Microcopy rules

- Verbs, not nouns: "Stop agent", not "Session termination".
- The privacy pill is always visible and always true:
  `Ready (nothing sent)`, `Screen -> OpenRouter (Claude)`,
  `Local only -> Ollama (Qwen2.5-VL)`, `Private: Notepad -> Ollama`,
  `Demo mode (offline)`, `Guide (points, never acts)`.
- Every error is `[what happened] + [next step]`, never a stack trace and
  never a key.

## Performance rules

- Zero external requests; everything is embedded.
- Only `transform` and `opacity` animate.
- Stream updates are batched into one `requestAnimationFrame` paint.
- The overlay draws only when ink is present (idle = 0% CPU).
