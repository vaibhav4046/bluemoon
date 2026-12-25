# The island

The island is the capsule at the top center of the active monitor. It is the only thing that Blue Moon shows while you use it. Code: `crates/bluemoon-overlay`.

To draw each state into PNG files without a window:

```
cargo run -p bluemoon-overlay --example island_png -- <folder>
```

## Rules

- No button. The island takes no mouse input and no keyboard input. A click goes to the window below.
- You end work by voice: "stop", "cancel", "stop it" or "Blue Moon, stop". Esc two times stays as the safety.
- A "yes" counts only if it begins 0.7 s after the whole question shows.
- The island shows the full text. It grows wider, then taller, then uses smaller text. It does not cut a text.
- It covers as little as possible. A text closes after its reading time. A small capsule stays.
- It draws at the pixel size of the monitor. It reads the scale of each monitor.
- When Windows animations are off, size, color and text change at once.

## States

| State | Text | Moon | Sign | Size in DIP |
|---|---|---|---|---|
| Rest | None | Crescent | None | 44 x 22 |
| Paused or stopped | "Stopped" for a short time | Thin crescent | None | 44 x 22 |
| Listening | None | Full moon, breathing ring | Bars | 96 x 30 |
| Heard | Your sentence, all at once | Full moon | Bars | Fits the text |
| Thinking | Your sentence, then none | Half moon, turning arc | Dots | 96 x 30 or fits the text |
| Working | Your sentence (dim), then the step | Large phase, turning arc | Chevrons | Fits the text |
| Silent for 8 s | Adds "Still working, N s. Say "stop" to end." | As before | As before | Fits the text |
| Done | The result | Full pale moon, one ring | Check | Fits the text |
| Error | The reason and the next step | Rose moon, one shake | "!" | Fits the text |
| Question | The action, the target, the reason, "Say yes or no." | Amber moon | "?" | Fits the text, amber edge 2 px |
| Wait for you | What you must do, and "Say "stop" to end." | Amber moon | "?" | Fits the text, amber edge 2 px |

## Text

- Font: Segoe UI Variable Text, 15 DIP. Quiet lines use 13 DIP. Grayscale anti-aliasing.
- Widest text: 520 DIP, then 720, then 960 at 14 DIP, then the screen width at 13 and 11 DIP.
- The island takes the first width where its height is at most 40 % of the screen.
- A question keeps its full text up to 600 characters. A longer one keeps its start and its end.
- A question about an address shows the true computer name first. A name before "@" is removed.

## Times

| Item | Time |
|---|---|
| Size change | Damped spring, about 300 ms |
| New text fades in | 140 ms |
| A text stays open | 1.2 s and 55 ms for each character, 2.4 to 14 s |
| An error stays open | 6 s or more |
| A "Say confirm" line stays open | 15 s or more |
| Your sentence stays with a result | 30 s at most, longer while the task runs |

## Colors

The colors come from `crates/bluemoon-mcp/ui/tokens.css`. A test compares them.

- Ground `#05070D`, edge `#14213D`, text `#F2F6FF`, quiet text `#B7C7E6`.
- Amber `#FFC857` means that you must act. Rose `#FF6B87` means an error.
- The sign has a different shape in each state, so color is not the only sign.

## What we took from other products

Nobody ran Skydive or Freefall. The facts are from public pages and from the Freefall source.

| Source | What it shows | What Blue Moon does |
|---|---|---|
| Skydive: [announcement](https://openai.com/index/meet-skydive/), [help](https://help.openai.com/en/articles/20001745-using-skydive-on-mac-and-windows) | A window at the top center, a text field, a Stop button, text and drawings on screen, a short pause before it sends or deletes | Keeps the top center and the drawings. Has no field and no button. Keeps a spoken yes or no before a risky action |
| Skydive: [MacStories](https://www.macstories.net/stories/openais-skydive-redefines-computer-use-again/) | A blue orb, and it listens while it works | Keeps its own dot moon. Hears "stop" while it works |
| Freefall source | A label pill with one line, a bubble with four lines at most, a confirm pill with buttons | Shows the full text. Answers by voice |

The public pages do not give the sizes, colors or motion of Skydive. So we copied none.

## Not yet seen on a real screen

- The island above full-screen programs and games.
- A move between two monitors with different scales.
- The spring and the fade at 60 frames each second.
- The CPU use while the island is open.
