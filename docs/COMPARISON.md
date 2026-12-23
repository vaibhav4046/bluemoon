# Blue Moon, Skydive, Freefall, and NVIDIA NOCA

| Capability | OpenAI Skydive | NVIDIA NOCA | Freefall v0.3.0 | Blue Moon v1.0 (this branch) |
|---|---|---|---|---|
| Source code | Closed | Open | Open, MIT | Open, MIT |
| Primary platform | macOS / Windows | Linux + VMs | macOS (Windows/Linux previews) | Windows 10/11 x64 |
| Runtime | ChatGPT desktop | Go CLI + Python + OpenShell | Swift + Python `.venv` | Single Rust executable |
| Models | OpenAI | Many | Many | Many |
| Price | ChatGPT plan | Free, pay for models | Free, pay for models | Free, pay for models |
| Instant no-model commands | Not stated | No | Yes | Yes (English + Spanish) |
| On-device speech default | Not stated | No | Optional | Yes (Parakeet V3 + Silero VAD) |
| UIA / DOM / Shell lanes | Pixel-first | `:8000` / `:8001` / `:8002` | AX `#N` | UIA for voice tasks. A browser tool for MCP clients, off at the start. No terminal for voice. |
| Credential-less model broker | Cloud | Yes (`:8090`) | No | Optional `bluemoon broker` (`:8090/v1`) |
| Parallel isolated runner | Single desktop | Yes (multi-VM) | No | Optional `bluemoon pool` (`local` / `wsl2` / `ssh-byovm` stubs) |
| Busy-screen dirty-grid gate | Continuous video | N/A | Yes | Yes (8x8 `DirtyGridGate`) |
| 6-clock telemetry + dry-run replay | Internal | Partial | Yes | Yes (`ActionTelemetry` + `bluemoon replay --dry-run`) |
| Multi-monitor island + clipped ink | Yes | N/A | Yes | Yes (`monitors.rs` + `ink.rs`) |

## Evidence & measurement status

- Blue Moon offline Suite A and Suite B raw results are committed under `benchmarks/raw/` and rendered into [BENCHMARKS.md](BENCHMARKS.md).
- Skydive facts come from public OpenAI launch documentation (`openai.com/index/meet-skydive/`).
- Freefall facts come from local source inspection of `D:\project\freefall` (`v0.3.0`).
- NOCA facts come from public documentation (`github.com/NVIDIA/NOCA`).
- **We did not measure Blue Moon head-to-head against Skydive, Freefall, or NOCA on live cloud tasks or human speech.** Do not claim faster or better live task performance without committed raw JSON.
