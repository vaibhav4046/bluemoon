# Contributing to Blue Moon

Blue Moon is a Windows-native Rust workspace. Issues and pull requests are
welcome; this page covers the checks a change has to pass and the rules that
keep the safety gate trustworthy.

## Setup

You need:

- Windows 10 or 11 x64.
- A stable Rust MSVC toolchain (`rustup target list --installed` includes
  `x86_64-pc-windows-msvc`).
- LLVM for the speech bindings (bindgen needs `libclang`; set `LIBCLANG_PATH`
  if it is not found automatically).
- Optional: WiX v4 (`dotnet tool install --global wix`) for the MSI.

```powershell
git clone https://github.com/vaibhav4046/windfall.git
cd bluemoon
cargo build --release --locked
.\target\release\bluemoon.exe --help
```

## Checks before opening a PR

Run these from the repository root and paste real output in the PR:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace -- --test-threads=1
cargo test -p bluemoon-cli --test configs
```

Known build noise: debug test links print `LNK4098` because the prebuilt
sherpa-onnx archive is release-CRT. The release link is clean. Do not try to
"fix" it with `+crt-static`; rustc crashes on this workspace with that flag.

For a release-path change, also run `.\scripts\build-release.ps1` (locked
release build, the cross-process E2E test against the built exe, SHA-256
printout, MSI when WiX is installed, and Authenticode signing when
`BLUEMOON_SIGN_CERT` or `BLUEMOON_SIGN_PFX` is set). To run just the E2E test
against an existing binary:

```powershell
$env:BLUEMOON_RELEASE_BIN = (Resolve-Path .\target\release\bluemoon.exe).Path
cargo test -p bluemoon-cli --test e2e_fixture
```

## Test rules

- Tests are hermetic and offline. They must not touch the network, must not
  read real API keys from the environment, and must not read or write the real
  Windows Credential Manager vault. Use the in-memory vault and loopback mock
  servers the existing tests use.
- Tests must never move the real pointer or inject real input. Desktop E2E
  tests drive fixture windows that the test itself creates.
- Use `--test-threads=1` for the full workspace run; some Windows fixtures are
  single-instance.
- Do not leave `todo!(` or `unimplemented!(` in `crates/`.

## Code rules

- **Safety invariants are load-bearing.** The safety gate fails closed, risky
  actions stay confirm-gated, password and secure fields are never read,
  preemption releases held keys, and loopback APIs keep bearer auth. Add a
  test for every change that touches these paths.
- **Docs match code.** If behaviour changes, update the relevant file under
  `docs/`, plus `PROGRESS.md` or `README.md` when they describe it. The UAT
  matrix in `docs/USE_CASE_UAT.md` must stay honest: partial stays partial
  until a dedicated test exists.
- **Numbers need a source.** Benchmark tables only change from real
  `bluemoon bench -n 10` output, with the machine, Rust version, and binary
  SHA-256 recorded. Never copy a figure from another machine or estimate one.
- **Embedded UI only.** The UI in `crates/bluemoon-mcp/ui/` must make zero
  external requests (no CDNs, fonts, or scripts). Tokens live in `tokens.css`
  and must keep passing the WCAG contrast test in both themes. Keep the
  `[hidden] { display: none !important; }` rule: visible-authority display
  rules on cards otherwise override the `hidden` attribute.
- **Configs stay parse-tested.** `bluemoon.example.toml` presets are parsed by
  `crates/bluemoon-cli/tests/configs.rs`. Preset blocks use `# PRESET N - ...`
  followed immediately by `# [model]`; do not add prose comment lines inside a
  block.
- **Prose style.** Short, direct sentences. No em dashes in authored docs, no
  invented features, no secret values in examples.

## Pull requests

- Keep changes focused and explain what you ran, not only what you changed.
- UI changes need before/after screenshots in both dark and light themes.
- Note any user-visible limitation you are leaving in place.
- By contributing you agree your work is licensed under the repository's MIT
  license. There is no CLA.

## Security

Do not report vulnerabilities in public issues. Follow
[SECURITY.md](SECURITY.md).
