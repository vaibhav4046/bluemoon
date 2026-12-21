# Contributing to Blue Moon

Blue Moon is a Rust workspace for Windows. Issues and pull requests are welcome.

## Setup

You need these items:

- Windows 10 or 11, x64.
- The stable Rust MSVC toolchain.
- LLVM, for the speech engine. Set `LIBCLANG_PATH` if the build cannot find it.
- Optional: WiX v4, to make an MSI.

```powershell
git clone https://github.com/vaibhav4046/windfall.git bluemoon
cd bluemoon
cargo build --release --locked
```

## Checks before a pull request

Run these commands from the repository root. Put the real output in the pull request.

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace -- --test-threads=1
```

For a change to the release path, also run `.\scripts\build-release.ps1`.

## Test rules

- Do not use the network in a test.
- Do not read real API keys in a test.
- Do not read or write the real Windows Credential Manager in a test.
- Do not move the real pointer or send real input in a test.
- Use `--test-threads=1` for the full workspace.

## Code rules

- Keep the safety gate closed on failure.
- Keep the confirmation for risky actions.
- Do not read password fields.
- Release all held keys when a task stops.
- Add a test for each change to these paths.
- Do not leave `todo!(` or `unimplemented!(` in `crates/`.
- Do not add external requests to the interface in `crates/bluemoon-mcp/ui/`.
- Keep the contrast test for `tokens.css` passing.
- `bluemoon.example.toml` presets have a parse test. Do not add prose comment lines inside a preset block.

## Documents and prose

- Change the documents when the behavior changes.
- Write in ASD-STE100 Simplified Technical English.
- Do not give a number without a source.

## Pull requests

- Keep each change small.
- Tell what you ran.
- Add screenshots for a change to the interface.
- Tell the limits that stay.
- Your contribution has the MIT license.

## Security

Do not report a vulnerability in a public issue. See [SECURITY.md](SECURITY.md).
