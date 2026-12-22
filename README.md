<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo-light.svg" alt="Blue Moon" width="340">
  </picture>
</h1>

<p align="center"><b>Speak to your Windows PC. Blue Moon types your words and does your tasks.</b></p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D4" alt="Windows 10 and 11, x64">
  <img src="https://img.shields.io/badge/Rust-one%20exe-4D8DFF" alt="Rust, one executable">
  <img src="https://img.shields.io/badge/speech-on%20device-6FA8FF" alt="Speech on the device">
</p>

<p align="center">
  <img src="assets/notch.gif" alt="The Blue Moon island grows, shows text, and becomes small again." width="640">
</p>

<p align="center"><a href="assets/bluemoon-demo.mp4">Watch the video (20 seconds)</a></p>

## Install in one line

Open PowerShell, and run this command:

```powershell
irm https://raw.githubusercontent.com/vaibhav4046/bluemoon/master/install.ps1 | iex
```

The [installer](install.ps1) checks the SHA-256 value, gets the speech model, and adds "Blue Moon" to the Start menu. It needs no administrator rights. Then speak a command, for example **"open Notepad"**.

## What it does

- **Dictation in all applications.** Speak, and the text goes into the field that has the focus.
- **Hands-free or hold-to-talk.** Click one icon to select the mode.
- **Live words.** The island shows your words while you speak.
- **Commands by voice.** Say "Blue Moon," and then the task.
- **Screen agent.** Blue Moon sees the screen, clicks, types, and opens applications.
- **Your models.** Use your Claude Code sign-in, a local model, or an API key.
- **The island.** A small capsule with a moon shows what Blue Moon does.

## Screenshots

| The popover | The controls |
|:---:|:---:|
| <img src="assets/popover.png" alt="The popover has a moon, three icons, and an input bar." width="300"> | <img src="assets/controls.png" alt="The controls have the mode, the model, privacy, and live conversation." width="300"> |

| Island state | Moon |
|---|---|
| Rest | A small crescent |
| Listening | A full moon with a blue glow |
| Thinking | A half moon |
| Working | A moon with a moving ring |
| New text | The island opens, and then it closes |

## Build from source

You need these items:

- Windows 10 or Windows 11, x64.
- The stable Rust MSVC toolchain.
- LLVM, for the speech engine. Set `LIBCLANG_PATH` if the build cannot find it.

Build the program:

```powershell
git clone https://github.com/vaibhav4046/bluemoon.git
```

```powershell
cd bluemoon
```

```powershell
cargo build --release --locked
```

Download the speech model (153 MB):

```powershell
.\target\release\bluemoon.exe speech-model install sherpa:whisper-base.en
```

Start Blue Moon:

```powershell
.\target\release\bluemoon.exe start
```

## Dictation

Click the wave icon for hands-free mode. Hands-free mode starts in control mode. Say **"dictation mode"** to type your words. Click the key icon for hold-to-talk mode. In hold-to-talk mode, hold the right Ctrl key while you speak.

You can also start dictation from a terminal:

```powershell
.\target\release\bluemoon.exe flow
```

```powershell
.\target\release\bluemoon.exe flow --hold
```

| Say this | Blue Moon does this |
|---|---|
| Any sentence | Types the sentence and removes "um" and "uh" |
| "New line" | Presses Shift+Enter |
| "Press enter" | Presses Enter |
| "Scratch that" | Erases the last sentence |
| "Stop listening" | Sleeps |
| "Start listening" | Wakes |
| "Blue Moon, open Notepad" | Does the task through the safety gate |
| "Blue Moon, stop" | Stops the task |
| "Blue Moon, ..." while a task runs | Changes the task |
| "Blue Moon, open Notepad and ..." | Opens Notepad while you still speak |

## Control the screen by voice

You do not need the mouse. These commands use no model.

| Say this | Blue Moon does this |
|---|---|
| "Control mode" | Runs commands with no wake words. Other speech does nothing. |
| "Click Save" | Presses the control with that name |
| "Show numbers", then "Click 5" | Presses the control with that number |
| "Double click report" or "Right click report" | Does that click |
| "Scroll down", "Next tab", "Switch to Chrome" | Does that action |
| "Confirm" | Presses a button that sends, deletes, pays, or has no name. Say it within 10 seconds. |
| "Dictation mode" | Types your words |
| "Go type in ChatGPT" | Opens ChatGPT, then types your next sentences |
| "Go to ChatGPT and type hello" | Opens ChatGPT and types "hello" |
| "Ask ChatGPT what is Rust" | Types the question and presses Enter |
| "Open Notepad and type buy milk" | Types in a new document |
| "Close Notepad", then "Confirm" | Closes the window. The application can still offer to save. |
| "Open Android Studio" | Opens each application that is in your Start menu. Small speech errors are permitted. |
| "Open Chrome and Notepad" | Opens both |
| "Scroll down", "Again", "Go back" | Moves in the window in front |
| "Go left three words", "Go to end" | Moves the text cursor |
| "Select line", "Delete word", "Undo" | Edits the text |
| "New tab", "Mute", "Volume up", "Copy" | Does the shortcut |
| "Where is Save?" | Marks the control. It does not press it. |
| "Show me how to sort files by date" | Explains and marks the place. It does not press it. |
| "Start captions", "Stop captions" | Shows the words of the sound that the PC plays |
| "Translate this to Hindi" | Shows the sound as text in that language |
| "New folder called Taxes", "Rename this to Report" | Works in File Explorer |
| "I meant open Claude" | Does that, and learns what the last sentence meant |
| "Save this as morning", then "Start my morning" | Saves your last commands, then does them in a row |
| "When I say my street, write 12 Moon Street" | Writes that text for you, in dictation too |
| "Remember that I use Brave for work" | Tells the screen agent a fact about you |
| "What do you remember?", "Forget that", "Forget morning" | Shows or removes what Blue Moon learned |
| "Yes", after "Say yes to start" | Starts a long task that Blue Moon was not sure about |
| Your own words, for example "It is a bit too loud" | A fast model selects the command. A long task goes to the screen agent. |

In dictation mode, say "Blue Moon" before these commands. To listen from the start, run `bluemoon start --voice`.

Blue Moon pastes the text, and then it puts your previous clipboard text back. It cannot restore a copied image or file.

> **Caution:** Hands-free mode types all the speech that the microphone hears. This includes speech from a video or from another person. Use hold-to-talk mode in a noisy room.

## Safety from played sound

A video or a call cannot give commands. While this PC plays sound, only "pause", "play", "mute", "volume up", "volume down", the track commands and the caption commands work hands-free. If the video also speaks, say "Blue Moon, pause". Hold the right Ctrl key to give a command then. If you always use headphones, set `guard_played_audio = false` under `[voice]`.

## The same result with different models

Blue Moon does most of the work, so a small model is enough for commands:

1. Rules on your PC do the common commands. They use no model.
2. For other wording, a model selects one command from a fixed list. It cannot send or confirm.
3. A reply that is not in the list gets one more try.
4. If the model needs more than 0.9 s, the first model in `fallback_models` also starts. The first good answer wins.
5. A wording that worked is saved on your PC. The next time it needs no model.

We gave 22 new sentences to 8 models on 22 December 2026:

| Model | Correct | Median time |
|---|---|---|
| gemini-3.8-flash | 22 of 22 | 2.2 s |
| glm-5.3-flash | 22 of 22 | 1.4 s |
| gemini-3.5-flash-lite | 21 of 22 | 0.7 s |
| gpt-6-luna | 21 of 22 | 0.7 s |
| deepseek-v4.1-flash | 21 of 22 | 1.6 s |
| gpt-5.4-nano | 20 of 22 | 0.5 s |
| claude-haiku-5-5 | 19 of 22 | 0.6 s |
| qwen3.8-flash | 18 of 22 | 3.3 s |

This is a test of single commands. Long tasks in the screen agent still depend on the model.

## Record of commands

Blue Moon writes what it heard and what it did to `%APPDATA%\bluemoon\heard.log` on this PC. Use it to find why a command was wrong. The record does not contain dictated text, only its length. You can delete the file.

## Speech models

| Model | Size | Use it | Setting |
|---|---|---|---|
| Whisper base (English) | 153 MB | The default | none |
| Parakeet V3 | 640 MB | A quiet room, many languages | `stt = "sherpa:parakeet-v3"` |
| Silero voice detector | 2 MB | Tells speech from noise | on when installed |

```powershell
.\bluemoon.exe speech-model install sherpa:silero-vad
```

On test recordings, Parakeet made 1 word error in 59, and Whisper made 9. With a second voice in the room, Whisper had 12 of 14 sentences exact, and Parakeet had 8. These were computer voices.

## Memory between sessions

Blue Moon can keep memory on a [Hindsight](https://github.com/vectorize-io/hindsight) server. It is off by default. Add this to `bluemoon.toml`:

```toml
[memory]
url = "http://127.0.0.1:8888"
```

Blue Moon stores each request and its status. It does not store the reply or dictated text. It skips requests about passwords, cards, or deletion, but a word filter cannot find every secret.

## Connect your AI

Open the controls, and then select a model in the list. You can also set the model in `bluemoon.toml`:

```toml
[model]
planner = "claude-code:haiku"   # uses your Claude Code sign-in, with no API key
decider = "local"               # or "jev", with TYPESAFE_API_KEY set
stt = "local"                   # speech on this PC
```

| What you have | Setting | Status on the test PC |
|---|---|---|
| Claude Code | `claude-code:haiku` or `claude-code:sonnet` | Tested with a live call |
| Ollama or LM Studio | `ollama:<model>` or `lmstudio:<model>` | Tested with Ollama before the rename |
| Codex CLI | `chatgpt:` | Not tested in this version |
| OpenCode Zen key | `opencode-zen:<model>` | Tested with a live call |
| Gemini key (Google models) | `gemini:<model>` | Tested with a live call |
| OpenAI or OpenRouter key | `<provider>:<model>` | Not tested in this version |
| Jev (TypeSafe) | `decider = "jev"` | Request format tested, no live key |

To let other AI applications control Blue Moon through MCP, run this command:

```powershell
.\target\release\bluemoon.exe connect --all
```

This command supports Claude, Cursor, Windsurf, VS Code, Antigravity, Gemini CLI, and OpenCode.

## It learns from you

Blue Moon keeps one file on your PC: `%APPDATA%\bluemoon\memory.json`. No server gets it. You can read it, change it or delete it.

- **It learns from a second try.** If a sentence fails and you say it in other words, it learns the first sentence.
- **It learns from "I meant ...".** A correction is stronger than a rule.
- **It sees habits.** After you do the same row of commands three times, it offers to save the row.
- **It does not learn some things.** It does not learn to send or to confirm. It does not keep passwords, codes or typed text in the history.

Facts from "Remember that ..." go to your model together with a long task.

## Speed

These values come from one laptop with Windows 11. Your values will be different.

| Step | Measured value |
|---|---|
| Speech to text, on device, after a pause | 135 ms to 290 ms |
| Last word to the action, for a known command | 270 ms |
| Silence that ends a sentence | 400 ms |
| First dictated word on the screen | 1.3 s |
| Text behind your voice after that | 0.4 s to 1.0 s |
| Your own words to a command, with a hosted model | 0.6 s to 1.2 s |
| First word from Claude Haiku through Claude Code | approximately 3 s |

Blue Moon answers simple commands, such as "scroll down", with no model call.

## Safety

- A rule gate examines each agent command before Blue Moon does it.
- Blue Moon asks you before it sends, deletes, or pays.
- Blue Moon does not read password fields.
- Press Esc two times to stop all tasks.
- Preview mode shows the plan of a task and changes nothing.
- The local server accepts connections from this PC only.

Dictation types your words directly. The safety gate does not examine dictation. In a terminal, "press enter" runs the text that you dictated.

Claude Code runs with no tools. It returns text only, and the Blue Moon safety gate still applies.

## Blue Moon, Skydive, and Freefall

| | OpenAI Skydive | Freefall | Blue Moon |
|---|---|---|---|
| Source code | Closed | Open, MIT | Open, MIT |
| Main platform | macOS and Windows | macOS. Windows and Linux are previews. | Windows |
| Models | OpenAI | Many | Many |
| Price | A ChatGPT plan | Free, you pay for models | Free, you pay for models |

The Skydive data comes from [OpenAI, December 2026](https://openai.com/index/meet-skydive/). The Freefall data comes from [the Freefall repository](https://github.com/walidboulanouar/freefall). We did not measure the speed of Skydive or Freefall against Blue Moon.

## Limits

- The hold-to-talk key is the right Ctrl key. You can change it with `push_to_talk` in `bluemoon.toml`.
- The default speech model understands English only. Install `sherpa:whisper-base` for other languages.
- The island appears on the primary monitor only.
- The program has no code signature, so Windows can show a warning.
- Windows does not let Blue Moon control administrator windows, the lock screen or permission prompts.

## Why Rust

All the code is Rust. Anthropic released the Rattle language in December 2026. Rattle currently supports only x86-64 Linux, so it cannot make a Windows application.

## Development

```powershell
cargo test --workspace -- --test-threads=1
```

The last run on the test PC had 423 tests passed, 0 failed, and 2 ignored.

- [Architecture](docs/ARCHITECTURE.md)
- [Windows internals](docs/WINDOWS_INTERNALS.md)
- [Security policy](SECURITY.md)
- [Contributing](CONTRIBUTING.md)

## License

MIT. See [LICENSE](LICENSE). The architecture follows ideas from [Freefall](https://github.com/walidboulanouar/freefall) (MIT). See [NOTICE](NOTICE). This project has no connection with OpenAI, Anthropic, or the Freefall maintainers.
