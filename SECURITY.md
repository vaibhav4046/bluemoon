# Security policy

Blue Moon controls your desktop. It reads the screen, hears the microphone, sends mouse and keyboard input, and can store provider keys.

## Supported versions

Only the latest release and the latest code on `master` get security fixes.

## Report a vulnerability

Report in private.

1. Open https://github.com/vaibhav4046/bluemoon/security/advisories/new.
2. Give the commit, the Windows version, the steps, and the effect.
3. Give us time to make a fix before you publish the details.

Do not open a public issue for a vulnerability. Do not attach real keys, passwords, or personal data. There is no bug bounty.

## In scope

- A risky action runs without a confirmation.
- Blue Moon reads or records a password field.
- Esc two times, your own input, or Stop does not stop the agent.
- A request without the token can start a task or change a setting on the local server.
- The local server accepts a connection from another computer.
- A provider key appears in output, configuration, logs, or errors.
- A screen capture contains an excluded application or the Blue Moon overlay.

## Known limits

- **Dictation has no safety gate.** It types into the field that has the focus. In a terminal, "press enter" runs the text.
- **Hands-free mode hears all speech.** This includes speech from a video or from another person.
- **Speech can leave the PC.** Dictation uses the local speech model when it is installed. If it is not installed, dictation uses the engine in `model.stt`, or Windows speech.
- **Models get your data.** A cloud provider receives the screen images and text that Blue Moon sends. This includes Claude Code and Jev.
- **A model can obey text on the screen.** The model is not a security boundary. The picture agent marks screen text as untrusted data. The step agent for one window does not yet: it has one rule in its instructions, and the code gate.
- **Local attackers.** A process that runs as your Windows user can read your files and connect to local services.
- **Status routes are open on this PC.** Action routes and `/api/frame` need the token. Most read routes do not.
- **No code signature.** Windows can show a warning. `scripts/sign-release.ps1` signs a build when you give a certificate.
- **Windows security prompts.** Blue Moon does not control the secure desktop.

## Design

- A rule gate examines each agent command. It blocks or asks for confirmation.
- Blue Moon does not read password fields.
- The overlay is not in screen captures (`WDA_EXCLUDEFROMCAPTURE`).
- The `claude-code:` provider runs the CLI with no tools and no MCP servers. It returns text only.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
