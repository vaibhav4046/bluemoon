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
- **Screen agent.** Blue Moon reads the real buttons and fields of a window. It fills them in and then examines each change. It uses a picture only when a window has no readable controls.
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

Download the speech model (640 MB):

```powershell
.\target\release\bluemoon.exe speech-model install sherpa:parakeet-v3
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
| "Yes" or "No" | Answers each question of Blue Moon |
| "What is 48 times 17?", then "Type the answer" | Calculates with no model, and then writes the result |
| "Click the first video", "Select the cheapest flight" | Reads the window and finds it |
| "How high is this mountain?" | Answers from the page in front |
| "Find the capital of Australia on Wikipedia and write it in Notepad" | Works in more than one application |
| "Confirm" | Presses a button that sends, deletes, pays, or has no name. Say it within 10 seconds. |
| "Dictation mode" | Types your words |
| "Go type in ChatGPT" | Opens ChatGPT, then types your next sentences |
| "Go to ChatGPT and type hello" | Opens ChatGPT and types "hello" |
| "Ask ChatGPT what is Rust" | Types the question and presses Enter |
| "Open Notepad and type buy milk" | Types in a new document |
| "Take my cursor to the plus sign", then "Press" | Moves the pointer to a control, then clicks it |
| "Open Claude app", "Open Claude website" | Selects the application or the website. The application is first. |
| "Close three of the tabs" | Closes them at once |
| "Close Notepad", then "Confirm" | Closes the window. The application can still offer to save. |
| "Open Chrome, go to YouTube and search for lofi" | Does each part while you still speak, in that browser |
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
| "Move the PDF files into a folder called Bills", "Compress the folder photos", "Cut the first 5 seconds off the video trip" | Works on the files of the folder in front. It never replaces a file. |
| "I meant open Claude" | Does that, and learns what the last sentence meant |
| "Save this as morning", then "Start my morning" | Saves your last commands, then does them in a row |
| "When I say my street, write 12 Moon Street" | Writes that text for you, in dictation too |
| "Remember that I use Brave for work" | Tells the screen agent a fact about you |
| "Check for updates" | Asks GitHub for the newest version number. It downloads nothing. |
| "Update Blue Moon", then "Yes" | Installs the newest release with the [installer](install.ps1), which checks its SHA-256 value |
| "Start with Windows", "Do not start with Windows" | Switches the start at login on or off. It is off at the start. |
| "What do you remember?", "Forget that", "Forget morning" | Shows or removes what Blue Moon learned |
| "Yes", after "Say yes to start" | Starts a long task that Blue Moon was not sure about |
| Your own words, for example "It is a bit too loud" | A fast model selects the command. A long task goes to the screen agent. |

### Your PC, with no model

Blue Moon looks on your PC first, not on a website. You can use other words for the same order.

| Say this | Blue Moon does this |
|---|---|
| "Go to D drive", "Open my downloads folder" | Opens it in File Explorer |
| "Find the file holiday in D drive and play it" | Looks in all folders of that drive, then plays the best hit |
| "Open the folder taxes", "Open the file budget" | Finds it by its name, also when a word was misheard |
| "Set the volume to 30 percent", "It is too loud" | Changes the sound |
| "Make the screen brighter", "This is too bright" | Changes the light of a built-in screen |
| "Turn on Bluetooth", "Turn off Wi-Fi", "Turn on dark mode" | Switches it |
| "Open the display settings" | Opens that page of the Windows settings |
| "What time is it?", "How much battery is left?", "How much space is on D drive?" | Shows the answer in the island |
| "Set a timer for 10 minutes", "Wake me at 7" | Rings and shows a note. Blue Moon must stay open. |
| "Go back 30 seconds", "Next song", "Full screen" | Controls the player in front |
| "Find the word budget on this page" | Searches in the browser or the document |
| "Lock the PC" | Locks it |
| "Shut down the PC", "Restart the PC", "Put the PC to sleep", "Empty the recycle bin", "Close all tabs" | Asks first. Say "yes" or "no". |

A file that can run a program also asks first.

In dictation mode, say "Blue Moon" before these commands. To listen from the start, run `bluemoon start --voice`.

Blue Moon pastes the text, and then it puts your previous clipboard text back. It cannot restore a copied image or file.

> **Caution:** Hands-free mode types all the speech that the microphone hears. This includes speech from a video or from another person. Use hold-to-talk mode in a noisy room.

## Talk in the room

Blue Moon listens for commands. When you did not give a command for 45 seconds, only known commands and "Blue Moon, ..." work. Other talk stays on this PC. It goes to no model, and the record does not contain its words.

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

## The microphone

A quiet microphone is the most usual reason for wrong words. When the volume in Windows is below 60 %, Blue Moon asks to make it louder. Blue Moon uses the standard microphone of Windows. To use another one, write a part of its name in `bluemoon.toml`:

```toml
[voice]
microphone = "headset"
```

## Speech models

| Model | Size | Use it | Setting |
|---|---|---|---|
| Parakeet V3 | 640 MB | The default | none |
| Whisper base (English) | 153 MB | A small PC. Set `$env:BLUEMOON_SMALL_SPEECH = 1` before the install line. | `stt = "sherpa:whisper-base.en"` |
| Silero voice detector | 2 MB | Tells speech from noise | on when installed |

```powershell
.\bluemoon.exe speech-model install sherpa:silero-vad
```

Speech is not always clear. Blue Moon knows its commands, so it takes the command that sounds most like the words: "crawl down" becomes "scroll down", and "open cloud" becomes "open Claude". It never guesses a command that closes, deletes, sends or confirms.

We gave 40 commands with two Indian-English computer voices to both models, on 22 December 2026:

| | Clear sound | Poor microphone and noise | Time |
|---|---|---|---|
| Whisper base | 36 of 40 | 13 of 40 | 180 ms |
| Parakeet V3 | 37 of 40 | 23 of 40 | 90 ms |
| Parakeet V3 with the correction | 40 of 40 | 31 of 40 | 90 ms |

## Memory between sessions

Blue Moon can keep memory on a [Hindsight](https://github.com/vectorize-io/hindsight) server. It is off by default. Add this to `bluemoon.toml`:

```toml
[memory]
url = "http://127.0.0.1:8888"
```

Blue Moon stores each request and its status. It does not store the reply or dictated text. It skips requests about passwords, cards, or deletion, but a word filter cannot find every secret.

## Connect your AI

Right-click the moon in the taskbar, and then click **Connect your AI**. On this page you can do these things:

- **Sign in** to ChatGPT, Claude or Hermes. The sign-in opens in the program of that company. Blue Moon never sees your password.
- **Use a key.** Click "Get a key", copy the key, and paste it. Blue Moon examines the key first. Windows keeps it encrypted on this PC.
- **Use your own server.** Type its address and the name of a model. A key goes to its own address only.
- **Connect other AI apps**, so that they can control this PC through Blue Moon.

Blue Moon asks each new model one short question before it uses the model. Your selection stays after a restart. You can also set the model in `bluemoon.toml`:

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
| ChatGPT plan (Codex) | `chatgpt` | Sign-in not tested in this version |
| Nous account (Hermes) | `hermes:default` | Sign-in not tested in this version |
| Your own server | Use the page | Tested with a test server |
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
| Last word to the end of "Open Notepad and type buy milk and eggs" | 0.85 s |
| Silence that ends a sentence | 400 ms |
| First dictated word on the screen | 1.3 s |
| Text behind your voice after that | 0.4 s to 1.0 s |
| Your own words to a command, with a hosted model | 0.6 s to 1.2 s |
| First word from Claude Haiku through Claude Code | approximately 3 s |

Blue Moon answers simple commands, such as "scroll down", with no model call.

## Safety

- A rule gate examines each agent command before Blue Moon does it.
- Blue Moon asks you before it presses a button that sends, deletes, pays, signs, or signs in. It also asks before it writes in a card, code or sign-in field.
- It knows a button by its name. A picture of a button, for example in a game, has no name, so Blue Moon cannot ask there.
- Blue Moon does not read password fields.
- Press Esc two times to stop all tasks.
- Move the mouse or press a key, and a task on your screen stops. The PC is yours again. Blue Moon asks if it can go on.
- It asks before it opens a web address that you did not say, because an address can carry data.
- It asks before Enter, except in a search field.
- Password fields are black in each picture that goes to a model.
- A task stays in the window where it started. When another window comes to the front, the task stops.
- Versions 0.14.0 and older did not react to Esc or to the mouse during a task. Install a newer version.
- Preview mode shows the plan of a task and changes nothing.
- The local server accepts connections from this PC only.

Dictation types your words directly. The safety gate does not examine dictation. In a terminal, "press enter" runs the text that you dictated.

Claude Code runs with no tools. It returns text only, and the Blue Moon safety gate still applies.

## Work done by voice only

On 23 December 2026, a computer voice gave these tasks to version 0.18.0, three times each. A script read the real result in the window. There was no mouse and no keyboard. All 24 runs were correct.

| Task | Runs correct | Typical time with the voice |
|---|---|---|
| Write a mail to Sam, do not send it | 3 of 3 | 20 s |
| Select the cheapest flight with no stops | 3 of 3 | 19 s |
| Add an event on Thursday at three | 3 of 3 | 21 s |
| Which month had the highest income? | 3 of 3 | 18 s |
| Change three settings | 3 of 3 | 20 s |
| One umbrella and two hats in the cart, do not pay | 3 of 3 | 19 s |
| Fill in an expense form with the total, do not submit it | 3 of 3 | 22 s |
| Open a chat and pin it | 3 of 3 | 18 s |

The times include the start of the program and the spoken sentence. The pages are our own test pages. A human voice, a loud room and difficult websites give more errors.

## What leaves your PC

| What | Where it goes |
|---|---|
| Your voice | Nowhere, when a speech model is on your PC. The installer gets one. |
| A common command | Nowhere. It uses no model. |
| Other wording | The sentence goes to your model. |
| A long task | The text of the window in front, the task, your facts and your notes for that application go to your model. Some tasks also send a picture. |

Before a task sends your screen to a company for the first time, Blue Moon names the company and asks you. No answer means no.

The command line and the MCP server do not ask this question, because you start them yourself. There, a button that pays or sends is refused, not asked.

To hide an application, add its name to `exclude_apps` in `bluemoon.toml`. Blue Moon starts no task there, and masks that window in pictures:

```toml
[capture]
exclude_apps = ["keepassxc.exe", "signal.exe"]
```

A model on your PC, for example with Ollama, keeps everything on your PC. There is no telemetry.

At each start, Blue Moon asks GitHub for the newest version number. To switch this off, set `tell_updates = false` in the `[voice]` part of `bluemoon.toml`.

## Use Blue Moon from other AI agents

Blue Moon is also an MCP server. The agent can see the screen, start tasks and stop them, through the same safety gate. For Claude Code:

```powershell
claude mcp add --scope user bluemoon -- "$env:LOCALAPPDATA\Programs\BlueMoon\bluemoon.exe" mcp
```

For other applications, use the page **Connect your AI**.

## Blue Moon, Skydive, and Freefall

| | OpenAI Skydive | Freefall | Blue Moon |
|---|---|---|---|
| Source code | Closed | Open, MIT | Open, MIT |
| Main platform | macOS and Windows | macOS. Windows and Linux are previews. | Windows |
| Models | OpenAI | Many | Many |
| Price | A ChatGPT plan | Free, you pay for models | Free, you pay for models |
| Acts while you speak | Yes | Yes | Yes |
| Commands with no model | Not stated | Yes | Yes |
| Speech on your computer | Not stated | An option | The standard |
| Always-on video and voice model | Yes | Preview | Preview |
| Other AI agents can use it (MCP) | Not stated | Yes | Yes |
| Learns your words and habits | Not stated | Notes for each application | Words, habits, facts and notes |

The Skydive data comes from [OpenAI, December 2026](https://openai.com/index/meet-skydive/). The Freefall data comes from [the Freefall repository](https://github.com/walidboulanouar/freefall). We did not measure Skydive. On one PC, Blue Moon was faster than Freefall, and Freefall finished more of the website tasks: see [the measurement](docs/BENCHMARKS.md).

## Limits

- The hold-to-talk key is the right Ctrl key. You can change it with `push_to_talk` in `bluemoon.toml`.
- Voice commands are in English, with a few in Spanish. The default speech model also writes other European languages. For Hindi, install `sherpa:whisper-base`.
- The island on a second monitor is not tested.
- The program has no code signature, so Windows can show a warning.
- Windows does not let Blue Moon control administrator windows, the lock screen or permission prompts.

## Why Rust

All the code is Rust. Anthropic released the Rattle language in December 2026. Rattle currently supports only x86-64 Linux, so it cannot make a Windows application.

## Development

```powershell
cargo test --workspace -- --test-threads=1
```

The tests run on GitHub for each change.

- [Architecture](docs/ARCHITECTURE.md)
- [Windows internals](docs/WINDOWS_INTERNALS.md)
- [Security policy](SECURITY.md)
- [Contributing](CONTRIBUTING.md)

## License

MIT. See [LICENSE](LICENSE). The architecture follows ideas from [Freefall](https://github.com/walidboulanouar/freefall) (MIT). See [NOTICE](NOTICE). This project has no connection with OpenAI, Anthropic, or the Freefall maintainers.
