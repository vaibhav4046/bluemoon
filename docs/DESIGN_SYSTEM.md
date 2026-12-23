# Design system

Two renderers use the design: the web interface (`crates/bluemoon-mcp/ui/`) and the Direct2D overlay (`crates/bluemoon-overlay`). The web tokens are in `ui/tokens.css`. The overlay has copies of the dark colors in `src/tokens.rs`. A test compares them with `tokens.css`.

## Themes

- Dark is the default. It is AMOLED black with moonlight blue.
- Light applies with `data-theme="light"`, or with the system light preference.
- Windows High Contrast replaces the tokens with system colors.

## Contrast

A test reads `tokens.css` and computes WCAG contrast in the two themes:

- Text colors: 4.5:1 or more on the canvas and the surface.
- Accent, strong border, and state colors: 3:1 or more.

## Accessibility

- Use real buttons and inputs with labels.
- Keep the focus outline visible.
- Obey the reduced-motion setting.

## Text

- Name a control with a verb.
- An error tells what happened and the next step.
- Do not show a key in a message.
