# 20-second demo script

Screen recording, 16:9, no talking head: the desktop and a terminal.

| t | On screen | Do | Say (optional VO) |
|---|---|---|---|
| 0 s | Desktop with Notepad open | Type in the terminal: `bluemoon run "open notepad and type a haiku" --provider ollama:qwen2.5-vl` | "One binary. Your model. Your Windows desktop." |
| 3 s | Blue Moon prints `bound to notepad.exe` and the plan lines stream in | Let the lines appear one by one: `click 400 300`, `type "..."` | "It plans in command lines - and each line runs the moment it's written." |
| 8 s | Notepad receives the text while the cursor stays where it is | Wiggle the real mouse in another window to prove it never moved | "Background mode: it works inside the app while your pointer stays yours." |
| 12 s | Terminal: `bluemoon mcp` | | "Every capability is also an MCP tool, so Claude, Codex or Cursor can drive it." |
| 15 s | `bluemoon bench` table | | "Native Rust: capture, UIA trees and safety checks measured in milliseconds." |
| 18 s | Logo over a dark frame | | "Blue Moon. Bring your own model. Own your desktop." |

Beats that must be visible: the streamed command lines, the pointer staying
put while the app changes, and the bench table with real numbers.

Do not show: typed text in logs (it is redacted on purpose), any password
field, or numbers from another machine.
