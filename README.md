<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo-light.svg" alt="Blue Moon" width="340">
  </picture>
</h1>

<p align="center"><b>Speak to your Windows PC. Blue Moon types your words and does your tasks.</b></p>

<p align="center">
  <a href="https://github.com/vaibhav4046/bluemoon/actions/workflows/ci.yml"><img src="https://github.com/vaibhav4046/bluemoon/actions/workflows/ci.yml/badge.svg?branch=master" alt="CI status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D4" alt="Windows 10 and 11, x64">
</p>

<p align="center">
  <img src="assets/notch.gif" alt="The Blue Moon island grows, shows text, and becomes small again." width="640">
</p>

<p align="center"><a href="assets/bluemoon-demo.mp4">Watch the video (20 seconds)</a></p>

## The problem

Some people cannot use a mouse and a keyboard all day. Some have pain in their hands. Some want their hands free.
Dictation types words, but it does not press the buttons. An AI agent can press buttons, but it can also press the wrong one.

Blue Moon is a Windows program in Rust that does both by voice, with these rules:

- Speech becomes text on your PC, when a speech model is installed.
- A common command uses no AI model. It is a rule in the code.
- Code, not the model, decides which actions need your "yes".

**Status:** one author. No other person has tested it yet. See [Test it and tell us](#test-it-and-tell-us).

[What works](#what-works) · [Try it](#install-in-one-line) · [Results](#measured-results) · [Safety](#safety-in-short) · [Limits](#limits) · [Learn how it works](LEARN.md)

## What works

| You can | How it was checked |
|---|---|
| Dictate into the field that has the focus | Automatic tests of the logic. Times measured by hand. |
| Give common commands with no model ("scroll down", "open Notepad") | Automatic tests of the rules |
| Press a control by its name or its number | Automatic tests, one with a real test window |
| Give a longer task in one window (needs a model) | Automatic tests with a mock model. [Hand runs](#work-done-by-voice-only) on our own test pages. |
| Get a question before a button that sends, pays or deletes | [Automatic tests](crates/bluemoon-cli/tests/security_suite.rs) |
| Let another AI application use it through MCP | Automatic tests |
| Talk in a live conversation (preview, sends your voice to the provider) | Not measured |

## Install in one line

Open PowerShell, and run this command:

```powershell
irm https://raw.githubusercontent.com/vaibhav4046/bluemoon/master/install.ps1 | iex
```

The [installer](install.ps1) checks the SHA-256 value, gets the speech model, and adds "Blue Moon" to the Start menu. It needs no administrator rights. Then speak a command, for example **"open Notepad"**.

To read the script before you run it, open [install.ps1](install.ps1).

### Try the safety gate on any computer

You do not need Windows, a microphone or a key. You need Git and the stable Rust toolchain.

```bash
git clone https://github.com/vaibhav4046/bluemoon.git && cd bluemoon && cargo test -p bluemoon-core -p bluemoon-safety
```

This runs the tests of the command language and of the rules that ask or refuse.

## Test it and tell us

If you use Blue Moon, [tell us what happened](https://github.com/vaibhav4046/bluemoon/issues/new?template=feedback.yml). The issue is public.
To test it with another person, use the [15-minute test sheet](docs/TEST_SHEET.md).
Real answers go into the [feedback log](docs/FEEDBACK_LOG.md). The log is empty today.

## Measured results

These come from [one CI run](https://github.com/vaibhav4046/bluemoon/actions/runs/52386717736) on a GitHub Windows runner: commit `e0124e3`, 28 December 2026. The commands are in [ci.yml](.github/workflows/ci.yml). GitHub deletes old logs after some time.

| Command | Result |
|---|---|
| `cargo test --workspace -- --test-threads=1` | 776 passed, 0 failed, 18 ignored (the ignored tests need a real PC, a signed-in model or sound files) |
| `cargo clippy --workspace --all-targets -- -D warnings` | Passed with no warning |
| `cargo audit` | Passed, 364 dependencies |

The same run did `cargo run --release -p bluemoon-cli -- bench -n 3`:

| Step in our code | Time |
|---|---|
| Read and parse 5 command lines | 0.031 ms |
| Safety rules, 3 commands | 2.408 ms |
| Capture the screen, one frame | 41.5 ms |
| Read the controls of a window (13 controls) | 35.4 ms |

**These times do not include speech or a model**, which take most of the time. Three repeats is a small number. A run with 30 repeats on a laptop is in [docs/BENCHMARKS.md](docs/BENCHMARKS.md), with its [raw data](benchmarks/raw/suite-ab.json).

On Linux, the parts that do not need Windows or a sound library pass 251 tests, with 1 ignored:

```bash
cargo test -p bluemoon-core -p bluemoon-safety -p bluemoon-llm -p bluemoon-input -p bluemoon-cdp -p bluemoon-term -p bluemoon-broker -p bluemoon-worker
```

The other numbers in this page are **hand measurements**. No command in this repository repeats them, so do not treat them as proof. A [benchmark with real tasks](benchmarks/bmb/README.md) is in the repository, but no score from it is published here.

## Safety in short

- Code rules examine each command of an agent. A send, a payment or a deletion needs your "yes", or is refused.
- Press Esc two times to stop all tasks.
- Blue Moon does not read password fields.
- Dictation is **not** examined. It types what it hears.

Read [all safety rules](#safety), [what leaves your PC](#what-leaves-your-pc) and the [security policy](SECURITY.md).

## Limits

**Proof**

- No person except the author has tested Blue Moon.
- The speed and accuracy tables are from one laptop, with computer voices where voices were used.

**Safety**

- The model is not a security boundary. Text on a screen can try to give it orders.
- The agent that reads pictures puts screen text inside marked blocks. The usual agent for a task in one window does not yet: it has one rule in its instructions, and the code gate.
- The gate knows a button by its name. A button with a wrong or missing name can pass.
- `safety.confirm_risky = false` switches the questions off.
- The installer compares the file with the SHA-256 value of the same GitHub release. This finds a damaged download. It does not protect you from a changed release.
- The program has no code signature, so Windows can show a warning.

**Platform**

- Windows 10 or 11, x64, only.
- Windows does not let Blue Moon control administrator windows, the lock screen or permission prompts.
- Voice commands are in English, with a few in Spanish. The default speech model also writes other European languages. For Hindi, install `sherpa:whisper-base`.
- The hold-to-talk key is the right Ctrl key. You can change it with `push_to_talk` in `bluemoon.toml`.
- The island on a second monitor is not tested.

## Screenshots

| The popover | The controls |
|:---:|:---:|
| <img src="assets/popover.png" alt="The popover has a moon, three icons, and an input bar." width="300"> | |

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
| "Start with Windows", "Do not start with Windows" | Switches the start at login on or off. It is off at the start. |
| "What do you remember?", "Forget that", "Forget morning" | Shows or removes what Blue Moon learned |
| "Yes", after "Say yes to start" | Starts a long task that Blue Moon was not sure about |
| Your own words, for example "It is a bit too loud" | A fast model selects the command. A long task goes to the screen agent. |

In dictation mode, say "Blue Moon" before these commands. To listen from the start, run `bluemoon start --voice`.

Blue Moon pastes the text, and then it puts your previous clipboard text back. It cannot restore a copied image or file.

> **Caution:** Hands-free mode types all the speech that the microphone hears. This includes speech from a video or from another person. Use hold-to-talk mode in a noisy room.

## Talk in the room

Blue Moon listens for commands. When you did not give a command for 45 seconds, only known commands and "Blue Moon, ..." work. Other talk stays on this PC. It goes to no model, and the record does not contain its words.

## Safety from played sound

A video or a call cannot give commands. While this PC plays sound, only "pause", "play", "mute", "volume up", "volume down", the track commands and the caption commands work hands-free. If the video also speaks, say "Blue Moon, pause". To stop a task, say "Blue Moon, stop". Hold the right Ctrl key to give a command then. If you always use headphones, set `guard_played_audio = false` under `[voice]`.

## The same result with different models

Blue Moon does most of the work, so a small model is enough for commands:

1. Rules on your PC do the common commands. They use no model.
2. For other wording, a model selects one command from a fixed list. It cannot send or confirm.
3. A reply that is not in the list gets one more try.
4. If the model needs more than 0.9 s, the first model in `fallback_models` also starts. The first good answer wins.
5. A wording that worked is saved on your PC. The next time it needs no model.

This is a hand measurement. We gave 22 new sentences to 8 models on 22 December 2026:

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

This is a hand measurement. We gave 40 commands with two Indian-English computer voices to both models, on 22 December 2026:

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

These are hand measurements. No command in this repository repeats them.


These values come from one laptop with Windows 11. Your values will be different.

| Step | Measured value |
|---|---|
| Speech to text, on device, after a pause | 135 ms to 290 ms |
| Last word to the command, for a known command | about 0.6 s |
| Last word to the end of "Open Notepad and type buy milk and eggs" | 0.85 s |
| Silence that ends a sentence | 0.55 s to 1.1 s |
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
- Move the mouse or press a key, and a task on your screen stops. The PC is yours again.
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

This is a hand measurement. The script and the test pages of these runs are not in this repository.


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
| A live conversation, when you start one | Your voice goes to the live provider. |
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

## Use Blue Moon from other AI agents

Blue Moon is also an MCP server. The agent can see the screen, start tasks and stop them, through the same safety gate. For Claude Code:

```powershell
claude mcp add --scope user bluemoon -- "$env:LOCALAPPDATA\Programs\BlueMoon\bluemoon.exe" mcp
```

For other applications, use the page **Connect your AI**.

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
