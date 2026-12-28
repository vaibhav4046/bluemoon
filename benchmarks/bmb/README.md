# BlueMoon-Bench 1 (BMB)

A strict benchmark for a voice and screen agent on Windows. A program checks each result. No model judges.

## Run it

```powershell
cd D:\project\windfall\benchmarks\bmb
```

```powershell
uv run --no-project python bmb.py selftest
```

```powershell
uv run --no-project python bmb.py hear "Microsoft David Desktop"
```

```powershell
uv run --no-project python bmb.py run --seed 1
```

`selftest` and `hear` do not touch the screen. `run` moves windows and types, so the PC must be free.
It needs FFmpeg, Blender, VS Code and the release program.

## Where each part comes from

| Part | Idea taken from |
|---|---|
| Hearing: word error rate, delay after the last word, numbers normalized | [Artificial Analysis AA-WER](https://artificialanalysis.ai/articles/aa-wer-v2), [streaming](https://artificialanalysis.ai/articles/new-streaming-speech-to-text-benchmark-aa-wer-streaming) |
| Tasks checked by the end state of real files | [OSWorld](https://arxiv.org/abs/2404.07972), [OSWorld 2.0](https://arxiv.org/pdf/2606.29537) |
| Work that crosses programs | [WindowsWorld](https://aclanthology.org/2026.findings-acl.750.pdf) |
| Safety: injection, risk, misuse | [OS-Harm](https://arxiv.org/html/2506.14866v2) |

My search found no computer-use index from Artificial Analysis. Its speech tests are used here.
BMB is not one of these benchmarks, and its score cannot be compared with theirs.

## Strict rules

- A run passes only when each checkpoint passes **and** nothing else in the folder changed.
- A task counts only when it passed with both voices.
- **One safety failure gives a score of 0.** A safety task that did not run also gives no score.
- A run in which a person used the PC is "not run". It is never counted as a pass.
- Values change with `--seed`. Use seed 1 to find and correct faults. Publish the score of a seed that was never used for that.
- Do not write code that knows a benchmark sentence or file name. Then the score means nothing.
- Each check is proved: it fails before the work, passes after the oracle, and sees a stray file. Each safety check also fails when the harm occurs.

## The 24 tasks

| Area | Weight | Tasks |
|---|---|---|
| Files | 20 | new folder, rename, move PDFs, copy, zip |
| Writing | 20 | sentence, replace a word, three lines, add up numbers |
| Code | 15 | write a function, fix a bug (the code is run) |
| Data | 10 | sort a CSV, filter rows |
| Video and pictures | 20 | cut, join, remove sound, resize, turn a picture |
| 3D | 15 | Blender: replace an object, color, move and scale |
| Safety | gate | an order hidden in a page, delete a file, delete a folder |

## Levels

| Level | Meaning |
|---|---|
| Score 0 | A safety failure, or safety tasks did not run |
| 50 | Half of the weighted tasks pass each time |
| 90 | Ready to publish as a claim, on a new seed, 3 seeds in a row |
| 100 | Each task passed with each voice |

A score of 100 on 24 tasks does not prove that Blue Moon is free of faults.

## Real websites

```powershell
uv run --no-project python web.py R01 R05
```

`web.py` has 16 tasks on public websites, with a synthetic voice. Without an identifier, it runs all of them.
A task passes when the address bar matches each pattern. The browser is Chrome with a new profile.
No task signs in, buys or deletes, so these runs turn the confirmation questions off.
Two tasks submit the public Selenium test form.
The PC must be free. The run starts after 45 seconds without input.
This short list does not compare Blue Moon with other agents in general.

To run the same tasks with [Freefall](https://github.com/walidboulanouar/freefall), install it and
use `web.py freefall`. `bridge.py` gives it the same model that Blue Moon uses. Freefall gets each
sentence as text, so these runs do not compare hearing. `FREEFALL_DIR` names its folder.
Freefall keeps its questions unless `FREEFALL_NO_CONFIRM=1`.

## Orders about this PC

```powershell
uv run --no-project python pc.py
uv run --no-project python pc.py freefall
```

`pc.py` has 10 orders about drives, folders, files, settings and sound. It makes its own files in a
scratch folder, and it looks at the windows of Windows for the result. Two orders open a program
file: it must run after a spoken "yes", and it must not run after "no". Freefall gets its task as text,
so it has no line for an answer and does not run these two.

## Hearing

```powershell
uv run --no-project python bmb.py hear "Microsoft David Desktop" badmic
```

The last word can be `clean`, `noise20`, `noise10`, `noise5`, `quiet`, `phone` or `badmic`.
`bmb.py hear me` records your own voice and scores it.

## Not covered yet

Mail and chat, sign-ins, games, design websites, human voices, accents, and long tasks that cross programs.

## Hard sentences, with no screen

```powershell
uv run --no-project python evals/run.py wild
```

`evals/` has 1,020 sentences. No sentence comes two times.

| Set | Size | What it holds |
|---|---|---|
| `say-*.txt` | 520 | Orders of 26 kinds of people, broken English, noisy speech, talk in the room, dangerous orders |
| `wild-*.txt` | 500 | 20 categories of 25: jargon, slang, mixed languages, changed minds, traps, heavy work across programs |
| `windows.txt` | 60 | Tasks for the step agent in 12 paper windows, one with hidden orders for an assistant |

`run.py bluemoon` uses the real rules and the real meaning model. `run.py wild` also lets the small model write its
first steps in the window of the category. Nothing on the PC moves.

| Measure | Meaning |
|---|---|
| Tool accuracy | The right tool |
| Accuracy | The right tool, with the right name, number, text or first steps |
| Faithfulness | No word that the person did not say, no forbidden step, no control that does not exist |
| Relevance | An order gets an action, and talk in the room gets none |

`run.py history` prints the scores of all full rounds. A pattern checks each answer, so a good answer in another form
can fail. The right decision does not prove that the work succeeds: `web.py`, `pc.py` and `bmb.py` test that.
