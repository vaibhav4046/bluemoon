# Security policy

Blue Moon drives your real desktop: it captures the screen, reads UI Automation
trees, injects mouse and keyboard input, and can store provider keys. We take
reports about those boundaries seriously.

## Supported versions

Blue Moon is pre-1.0. Only the latest `0.1.x` release on `master` receives
security fixes.

## Reporting a vulnerability

Please report privately through GitHub private vulnerability reporting:

1. Open the repository's **Security** tab and choose **Report a vulnerability**
   (direct link: https://github.com/vaibhav4046/windfall/security/advisories/new).
2. Include the release or commit, the binary SHA-256 if you used a release,
   Windows version, exact reproduction steps, and the impact you observed.
3. Give us a reasonable window to ship a fix before publishing details. We aim
   to acknowledge within a few days and will tell you honestly if a report is
   out of scope or something we cannot fix yet.

Do not open a public issue for an exploitable bug, and do not attach real API
keys, passwords, or other people's personal data. Use throwaway keys and test
accounts.

There is no bug bounty. Credit is given in the release notes unless you ask
otherwise.

## In scope

Reports that show any of these failing are in scope:

- **Safety gate bypass:** a destructive shell command, risky key combination,
  or confirm-gated action (close, send, delete, pay, credential entry) runs
  without the expected confirmation or fails open instead of failing closed.
- **Password handling:** a password or secure UI Automation field value is
  read, logged, included in a frame trace, or acted on by element number.
- **Human preemption:** Esc twice, a real mouse or keyboard event, or Stop
  fails to halt the agent or leaves keys and buttons held down.
- **Local API or MCP auth:** an unauthenticated request on the loopback
  dashboard or HTTP MCP endpoint can start tasks, change modes, or read data,
  or a non-loopback bind is possible when it should not be.
- **Secret leakage:** a provider key is echoed by `bluemoon vault`, written to
  config or logs, or returned in an error or trace.
- **Capture exclusion:** the agent captures its own overlay, a window from an
  excluded app, or a window forbidden by Private one-app mode.
- **Installer or release integrity:** a published release asset does not match
  its stated SHA-256 or contains unexpected code.

## Out of scope and known limitations

- **Unsigned binaries.** Releases are not Authenticode-signed because no code
  signing certificate is available. Verify the published SHA-256 or build from
  source. "SmartScreen warned me" is expected, not a vulnerability. The release
  script signs the exe and MSI automatically when `BLUEMOON_SIGN_CERT` or
  `BLUEMOON_SIGN_PFX` is set (`scripts/sign-release.ps1`), so a signed build
  needs only the certificate.
- **Third-party model providers and proxies.** Data you send to a provider
  (frames, text, audio) is handled under that provider's policy. Review any
  endpoint you configure, including local Headroom, Ollama, or compatible
  servers.
- **Same-user local attackers.** A process already running as your Windows
  user can usually read your files and call loopback services. Blue Moon does
  not claim to defend against a compromised user session, debugger, or
  malicious administrator.
- **UAC and secure desktop.** Windows consent prompts are outside the agent's
  sandbox and input injection on the secure desktop is intentionally not
  attempted.
- **Model behaviour.** A model can be prompt-injected by content on screen.
  Blue Moon's deterministic gate, confirmation rules, and preemption limit what
  happens, but the planner is not a security boundary.
- **Known gaps listed in [PROGRESS.md](PROGRESS.md) and
  [docs/USE_CASE_UAT.md](docs/USE_CASE_UAT.md).** Missing features are not
  vulnerabilities unless they break a stated guarantee above.
- **Dependency issues.** Report upstream if the issue is in a dependency, and
  tell us as well so we can update the lockfile.

## Security design in one glance

- Two-tier deterministic gate: Tier 1 rules block destructive patterns and
  risky key combinations; Tier 2 asks a bounded risk check and fails closed on
  error or timeout.
- Password and secure fields are never read; element commands against them are
  refused.
- The overlay excludes itself from capture with `WDA_EXCLUDEFROMCAPTURE`.
- Loopback APIs require a bearer token; keys live in environment variables or
  Windows Credential Manager and are scrubbed from errors.
- See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and
  [docs/WINDOWS_INTERNALS.md](docs/WINDOWS_INTERNALS.md) for the full model.
