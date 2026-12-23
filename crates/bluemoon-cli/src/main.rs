//! The `bluemoon` binary: one native Windows agent with bring-your-own-model.

use bluemoon_cli::brain::{Brain, BrainConfig, DenyAll, RunStatus, TerminalConfirmer};
use bluemoon_cli::executor::Executor;
use bluemoon_core::config::BlueMoonConfig;
use bluemoon_core::Mode;
use bluemoon_safety::gate::Gate;
use bluemoon_safety::scorer::HeuristicScorer;
use clap::{Parser, Subcommand};
use std::sync::Arc;

#[derive(Parser)]
#[command(
    name = "bluemoon",
    version,
    about = "Windows-native voice + screen agent. Bring your own model."
)]
struct Cli {
    /// Config file (default: ./bluemoon.toml, then %APPDATA%\bluemoon\bluemoon.toml)
    #[arg(long, global = true)]
    config: Option<std::path::PathBuf>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run one task on this desktop
    Run(RunArgs),
    /// Scripted dry run: no key, no network, nothing touched
    Demo,
    /// Check this machine and say what to fix
    Doctor(DoctorArgs),
    /// Measure real timings on this machine
    Bench(BenchArgs),
    /// Serve Blue Moon to other agents over MCP (stdio by default)
    Mcp(McpArgs),
    /// Talk instead of typing: record one utterance, transcribe it, run it
    Voice(VoiceArgs),
    /// Dictate into any app, hands-free. Say "Blue Moon, ..." for a command
    Flow {
        /// Record only while Right Ctrl is down
        #[arg(long)]
        hold: bool,
        /// Print what you say. Do not type it or run it
        #[arg(long)]
        dry_run: bool,
        /// Start without the moon notch
        #[arg(long)]
        no_overlay: bool,
        /// Use a WAV file in place of the microphone, for tests
        #[arg(long, value_name = "WAV", conflicts_with = "hold")]
        recording: Option<std::path::PathBuf>,
    },
    /// Serve the local dashboard (web UI + JSON API) on loopback
    Serve(ServeArgs),
    /// Per-app notes: add, list, remove, clear
    Notes(NotesArgs),
    /// Print the six-clock latency table of a run
    Replay(ReplayArgs),
    /// Write a starter bluemoon.toml
    Init,
    /// Speak a sentence with the offline Windows voice (no network, no key)
    Say(SayArgs),
    /// Set a reminder that waits, then prints and speaks it
    Timer(TimerArgs),
    /// Web search and print the top results
    Search(SearchArgs),
    /// Transcribe a WAV file with the configured (or given) speech-to-text
    Transcribe(TranscribeArgs),
    /// Record the screen for a few seconds into a motion-JPEG AVI
    Record(RecordArgs),
    /// Start the single-instance system tray daemon (dashboard + optional companion overlay)
    Tray(TrayArgs),
    /// Just start: open the companion and talk, using this PC's free local model when it can
    Start(StartArgs),
    /// Register Blue Moon MCP into any installed AI app (Claude, Cursor, Windsurf, VS Code, Antigravity, Gemini CLI, OpenCode)
    Connect(ConnectArgs),
    /// Discover installed AI apps, running local AI servers, and configured BYOM cloud keys
    Discover(DiscoverArgs),
    /// Browse cached or live vision+tools model catalogs (OpenRouter, Vercel AI Gateway)
    Models(ModelsArgs),
    /// Manage Freefall-compatible local ONNX speech models (SHA-256 verified) + native SAPI status
    SpeechModel(SpeechModelArgs),
    /// Store, check, list, or delete API keys in Windows Credential Manager (never echoes secrets)
    Vault(VaultArgs),
    /// Run the optional credential-less model broker on loopback (:8090)
    Broker(BrokerArgs),
    /// Run a bearer-authenticated target controller (:8000 GUI, :8001 CDP, :8002 Terminal)
    Worker(WorkerArgs),
    /// Run isolated concurrent tasks from a manifest file
    Pool(PoolArgs),
}

#[derive(clap::Args)]
struct BrokerArgs {
    /// Loopback bind address
    #[arg(long)]
    bind: Option<String>,
    /// Bearer token for clients (default: random token printed once)
    #[arg(long)]
    token: Option<String>,
    /// Maximum estimated USD spend per task id
    #[arg(long)]
    max_usd_per_task: Option<f64>,
}

#[derive(clap::Args)]
struct WorkerArgs {
    /// Controller role: computer | cdp | terminal
    #[arg(long, default_value = "terminal")]
    role: String,
    /// Bind address (loopback only)
    #[arg(long)]
    bind: Option<String>,
    /// Bearer token for requests (default: random token printed once)
    #[arg(long)]
    token: Option<String>,
}

#[derive(clap::Args)]
struct PoolArgs {
    /// Task manifest file (YAML list, TOML [[tasks]], or JSON array)
    manifest: std::path::PathBuf,
    /// Maximum concurrent isolated workers
    #[arg(long, default_value_t = 4)]
    jobs: usize,
    /// Output directory for per-task state
    #[arg(long)]
    state_dir: Option<std::path::PathBuf>,
}

#[derive(clap::Args)]
struct ModelsArgs {
    /// Catalog vendor: `openrouter` or `vercel`
    #[arg(long, default_value = "openrouter")]
    vendor: String,
    /// Bypass the 24-hour cache and fetch live
    #[arg(long)]
    refresh: bool,
    /// Show every model instead of filtering to vision+tools
    #[arg(long)]
    all: bool,
    /// List models served on this PC (Ollama, LM Studio) with their provider spec
    #[arg(long)]
    local: bool,
    /// Machine-readable JSON output
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args)]
struct SpeechModelArgs {
    #[command(subcommand)]
    op: Option<SpeechModelOp>,
    /// Machine-readable JSON output
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand)]
enum SpeechModelOp {
    /// List available local speech models and whether their files are installed
    List,
    /// Show Windows SAPI offline speech + local speech model status
    Status,
    /// Download and SHA-256 verify a local speech model (`sherpa:whisper-base.en`, `sherpa:whisper-small`, ...)
    Install { spec: String },
    /// Delete a downloaded speech model folder
    Remove { spec: String },
}

#[derive(clap::Args)]
struct VaultArgs {
    #[command(subcommand)]
    op: Option<VaultOp>,
}

#[derive(Subcommand)]
enum VaultOp {
    /// Save a key in Windows Credential Manager (reads stdin if `--value` is omitted)
    Set {
        provider: String,
        #[arg(long)]
        value: Option<String>,
    },
    /// Check whether a provider key is set in env or Credential Manager (never prints the secret)
    Get { provider: String },
    /// Delete a key from Windows Credential Manager
    Delete { provider: String },
    /// Show key status across built-in providers (never prints secrets)
    List,
}

#[derive(clap::Args)]
struct ConnectArgs {
    /// Connect a single AI app (claude-desktop, claude-code, cursor, windsurf, antigravity, gemini-cli, vscode, opencode)
    #[arg(long)]
    client: Option<String>,
    /// Connect every detected AI app on this PC
    #[arg(long)]
    all: bool,
    /// List supported AI apps and whether they are installed/connected
    #[arg(long)]
    list: bool,
    /// Preview changes without modifying config files
    #[arg(long)]
    dry_run: bool,
    /// Machine-readable JSON output
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args)]
struct DiscoverArgs {
    /// Machine-readable JSON output
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args)]
struct TrayArgs {
    /// Loopback address for the dashboard
    #[arg(long, default_value = "127.0.0.1:8765")]
    bind: String,
    /// Bearer token for actions (default: random, printed at startup)
    #[arg(long)]
    token: Option<String>,
    /// Start without the Direct2D companion overlay
    #[arg(long)]
    no_overlay: bool,
}

#[derive(clap::Args)]
struct StartArgs {
    /// Listen at once, hands-free. Then no key or mouse is necessary.
    #[arg(long)]
    voice: bool,
    /// Loopback address for the dashboard
    #[arg(long, default_value = "127.0.0.1:8765")]
    bind: String,
    /// Bearer token for actions (default: random, printed at startup)
    #[arg(long)]
    token: Option<String>,
    /// Start without the Direct2D companion overlay
    #[arg(long)]
    no_overlay: bool,
}

#[derive(clap::Args)]
struct ServeArgs {
    /// Loopback address for the dashboard
    #[arg(long, default_value = "127.0.0.1:8765")]
    bind: String,
    /// Bearer token for actions (default: random, printed at startup)
    #[arg(long)]
    token: Option<String>,
    /// Do not open the dashboard in the browser
    #[arg(long)]
    no_open: bool,
}

#[derive(clap::Args)]
struct NotesArgs {
    #[command(subcommand)]
    op: Option<NotesOp>,
    /// Machine-readable output
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand)]
enum NotesOp {
    /// Add a note for an app (up to 5 per app)
    Add { app: String, text: String },
    /// Remove every note for an app
    Remove { app: String },
    /// Remove all notes
    Clear,
}

#[derive(clap::Args)]
struct DoctorArgs {
    /// Emit sanitized diagnostic report and write readiness.json
    #[arg(long)]
    report: bool,
    /// Machine-readable JSON output
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args)]
struct ReplayArgs {
    /// A run directory or the runs root (default: the runs root)
    dir: Option<std::path::PathBuf>,
    /// Machine-readable output
    #[arg(long)]
    json: bool,
    /// Replay recorded command lines through the safety gate in Dry-run mode
    #[arg(long)]
    dry_run: bool,
}

#[derive(clap::Args)]
struct SayArgs {
    /// List installed Windows offline SAPI voices
    #[arg(long)]
    list_voices: bool,
    /// Substring of voice name to select
    #[arg(long)]
    voice: Option<String>,
    /// Speaking rate adjustment (-10..=10)
    #[arg(long, default_value_t = 0)]
    rate: i32,
    /// The sentence to speak
    text: Option<String>,
}

#[derive(clap::Args)]
struct VoiceArgs {
    /// dry-run (default), background, drive or guide
    #[arg(long, default_value = "dry-run")]
    mode: String,
    /// provider:model for the planner
    #[arg(long)]
    provider: Option<String>,
    /// Longest recording, in seconds
    #[arg(long, default_value_t = 30)]
    max_seconds: u64,
    /// Bind to one app's windows (exe name)
    #[arg(long)]
    target_app: Option<String>,
    /// Do not capture the screen while planning
    #[arg(long)]
    no_capture: bool,
}

#[derive(clap::Args)]
struct TimerArgs {
    /// How long to wait: 90s, 5m, 1h30m
    duration: String,
    /// What to remind you about
    label: Vec<String>,
}

#[derive(clap::Args)]
struct SearchArgs {
    /// What to search for
    query: Vec<String>,
    /// How many results to show
    #[arg(short = 'n', long, default_value_t = 5)]
    limit: usize,
}

#[derive(clap::Args)]
struct TranscribeArgs {
    /// WAV file to transcribe
    file: std::path::PathBuf,
    /// STT spec override (default: model.stt, else native Windows SAPI)
    #[arg(long)]
    stt: Option<String>,
    /// Language hint (ISO 639-1)
    #[arg(long)]
    language: Option<String>,
}

#[derive(clap::Args)]
struct RecordArgs {
    /// Seconds to record (0.5 to 600)
    seconds: f64,
    /// Output file (default: Videos\bluemoon-clip-<stamp>.avi)
    #[arg(long)]
    out: Option<std::path::PathBuf>,
}

#[derive(clap::Args)]
struct RunArgs {
    /// What to do, in plain words
    task: String,
    /// dry-run (default), background, drive or guide
    #[arg(long, default_value = "dry-run")]
    mode: String,
    /// provider:model for the planner, e.g. openrouter:anthropic/claude-sonnet-4.6
    #[arg(long)]
    provider: Option<String>,
    /// provider:model for fast decisions (default: offline heuristics)
    #[arg(long)]
    decider: Option<String>,
    /// provider:model for visual element grounding when UIA misses
    #[arg(long)]
    grounder: Option<String>,
    /// Dexter pointer lane (`dexter` or `dexter:ws://host:port/ws`)
    #[arg(long)]
    pointer: Option<String>,
    /// Bind to one app's windows (exe name, e.g. notepad)
    #[arg(long)]
    target_app: Option<String>,
    /// Never capture these apps' windows (exe name, repeatable)
    #[arg(long)]
    exclude_app: Vec<String>,
    /// Turn budget
    #[arg(long, default_value_t = 6)]
    max_turns: u32,
    /// Auto-approve risky actions (never blocks, never asks)
    #[arg(long)]
    yes: bool,
    /// Do not capture the screen (plan from text only)
    #[arg(long)]
    no_capture: bool,
    /// Speak the outcome out loud with the offline Windows voice
    #[arg(long)]
    speak: bool,
    /// Show the Direct2D companion overlay and confirm risky actions on-screen
    #[arg(long)]
    overlay: bool,
    /// Connect a realtime WebSocket backend (Gemini Live or OpenAI Realtime)
    #[arg(long)]
    live: bool,
}

#[derive(clap::Args)]
struct BenchArgs {
    /// Repetitions per benchmark
    #[arg(short = 'n', long, default_value_t = 10)]
    n: u32,
    /// Run full Suite A + B and write raw JSON
    #[arg(long)]
    all: bool,
    /// Output path for raw JSON report
    #[arg(long)]
    json_out: Option<std::path::PathBuf>,
    /// Render markdown report to this path (e.g. docs/BENCHMARKS.md)
    #[arg(long)]
    render: Option<std::path::PathBuf>,
}

#[derive(clap::Args)]
struct McpArgs {
    /// Serve streamable HTTP on this loopback address instead of stdio
    #[arg(long)]
    http: Option<String>,
    /// Bearer token for HTTP (default: a random one, printed)
    #[arg(long)]
    token: Option<String>,
}

fn load_config(path: Option<&std::path::Path>) -> BlueMoonConfig {
    match path {
        Some(p) => match std::fs::read_to_string(p) {
            Ok(text) => BlueMoonConfig::parse(&text).unwrap_or_else(|e| {
                eprintln!("invalid config {}: {e}", p.display());
                std::process::exit(2);
            }),
            Err(e) => {
                eprintln!("cannot read config {}: {e}", p.display());
                std::process::exit(2);
            }
        },
        None => BlueMoonConfig::load().0,
    }
}

fn main() {
    let cli = Cli::parse();
    bluemoon_core::coord::init_dpi_awareness();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();
    let config = cli.config;
    // The dashboard must save to the file that --config names.
    if let Some(file) = &config {
        std::env::set_var("BLUEMOON_CONFIG", file);
    }
    let Some(cmd) = cli.cmd else {
        welcome();
        return;
    };
    let code = match cmd {
        Cmd::Tray(args) => {
            let cfg = load_config(config.as_deref());
            bluemoon_cli::tray::run_tray(
                bluemoon_cli::tray::TrayOptions {
                    bind: args.bind,
                    token: args.token,
                    overlay: !args.no_overlay,
                    voice: false,
                },
                cfg,
            )
        }
        Cmd::Start(args) => {
            let mut cfg = load_config(config.as_deref());
            // No settings yet: offer a model that is ready on this PC.
            let settings = bluemoon_cli::memory::folder();
            let is_new = config.is_none()
                && settings
                    .as_ref()
                    .is_some_and(|d| !d.join("bluemoon.toml").exists());
            if is_new {
                let has_key = |p: &str| matches!(bluemoon_llm::key_for(&cfg, p), Ok(Some(_)));
                let has_claude = bluemoon_llm::claude_code::find_claude().is_some();
                if let Some(spec) = bluemoon_cli::start::suggest(&has_key, has_claude) {
                    if bluemoon_cli::start::ask_to_use(spec) {
                        cfg.model.planner = spec.to_string();
                    }
                    if let Some(Err(e)) = settings
                        .as_ref()
                        .map(|d| bluemoon_cli::start::save_choice(d, &cfg.model.planner))
                    {
                        eprintln!("cannot save the settings: {e}");
                    }
                }
            }
            let provider = cfg.model.planner.split(':').next().unwrap_or("");
            let keyed = matches!(bluemoon_llm::key_for(&cfg, provider), Ok(Some(_)));
            // Ollama starts only when it is the choice: it needs much memory.
            let local = if provider == "ollama" {
                bluemoon_cli::start::ensure_ollama(&cfg.provider("ollama").base_url)
            } else {
                Vec::new()
            };
            match bluemoon_cli::start::choose(&cfg.model.planner, keyed, &local) {
                bluemoon_cli::start::Pick::Local(spec) => {
                    println!("Using the free local model {spec} on this PC (no key needed).");
                    cfg.model.planner = spec;
                    cfg.model.decider = "local".into();
                    cfg.model.routing = bluemoon_core::config::RoutingMode::Single;
                }
                bluemoon_cli::start::Pick::Configured(spec) => {
                    println!("Using the configured model {spec}.");
                }
                bluemoon_cli::start::Pick::None => {
                    println!("No model found yet. Free option: `ollama pull gemma3:4b`. Or add a key: `bluemoon vault set openai`.");
                    println!("Starting anyway: the dashboard and instant commands still work.");
                }
            }
            if let Some(stt) = bluemoon_cli::start::choose_stt(
                &cfg.model.stt,
                bluemoon_voice::LocalOnnxStt::available(),
            ) {
                println!("Using the in-process ONNX speech model for voice.");
                cfg.model.stt = stt.to_string();
            }
            bluemoon_cli::tray::run_tray(
                bluemoon_cli::tray::TrayOptions {
                    bind: args.bind,
                    token: args.token,
                    overlay: !args.no_overlay,
                    voice: args.voice,
                },
                cfg,
            )
        }
        Cmd::Flow {
            hold,
            dry_run,
            no_overlay,
            recording,
        } => bluemoon_cli::flow::run(
            bluemoon_cli::flow::FlowOptions {
                hold,
                dry_run,
                overlay: !no_overlay,
                recording,
            },
            load_config(config.as_deref()),
        ),
        other => {
            let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
            let fut: std::pin::Pin<Box<dyn std::future::Future<Output = i32>>> = match other {
                Cmd::Run(args) => Box::pin(run(args, config)),
                Cmd::Demo => Box::pin(demo()),
                Cmd::Doctor(args) => Box::pin(async move { doctor(config, args) }),
                Cmd::Bench(args) => Box::pin(async move { bench(args) }),
                Cmd::Mcp(args) => Box::pin(mcp(args, config)),
                Cmd::Voice(args) => Box::pin(voice(args, config)),
                Cmd::Serve(args) => Box::pin(serve(args, config)),
                Cmd::Notes(args) => Box::pin(async move { notes(args) }),
                Cmd::Replay(args) => Box::pin(async move { replay(args) }),
                Cmd::Say(args) => Box::pin(async move { say(args) }),
                Cmd::Timer(args) => Box::pin(async move { timer(args).await }),
                Cmd::Search(args) => Box::pin(async move { search(args).await }),
                Cmd::Transcribe(args) => Box::pin(transcribe(args, config)),
                Cmd::Record(args) => Box::pin(async move { record(args).await }),
                Cmd::Init => Box::pin(async move { init(config) }),
                Cmd::Connect(args) => Box::pin(async move { connect_cmd(args) }),
                Cmd::Discover(args) => Box::pin(async move { discover_cmd(args) }),
                Cmd::Models(args) => Box::pin(async move { models_cmd(args, config) }),
                Cmd::SpeechModel(args) => Box::pin(speech_model_cmd(args)),
                Cmd::Vault(args) => Box::pin(async move { vault_cmd(args, config) }),
                Cmd::Broker(args) => Box::pin(broker_cmd(args, config)),
                Cmd::Worker(args) => Box::pin(worker_cmd(args, config)),
                Cmd::Pool(args) => Box::pin(pool_cmd(args)),
                Cmd::Tray(_) | Cmd::Start(_) | Cmd::Flow { .. } => unreachable!(),
            };
            rt.block_on(fut)
        }
    };
    std::process::exit(code);
}

/// What a person sees when they just type `bluemoon`.
fn welcome() {
    println!("Blue Moon: your computer, by voice or text.\n");
    let local = bluemoon_cli::start::ollama_models("http://127.0.0.1:11434");
    match bluemoon_cli::start::best_local(&local) {
        Some(model) => println!(
            "Good news: a free local model is ready on this PC ({model}). No API key needed."
        ),
        None => println!(
            "Tip: a free local model needs no key. Install Ollama, then run: ollama pull gemma3:4b"
        ),
    }
    if bluemoon_voice::LocalOnnxStt::available() {
        println!("Voice: in-process ONNX speech is ready (no key, no server).");
    }
    println!("\nTry one of these:");
    println!("  bluemoon start     open the companion and just talk");
    println!("  bluemoon voice     say one thing and it runs");
    println!("  bluemoon demo      watch it work with no model and no key");
    println!("\nEvery other command is in `bluemoon --help`.");
}

async fn run(args: RunArgs, config_path: Option<std::path::PathBuf>) -> i32 {
    let cfg = load_config(config_path.as_deref());
    let mode: Mode = match args.mode.parse() {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let spec = if args.live {
        args.provider
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| cfg.model.live.clone())
    } else {
        args.provider
            .clone()
            .unwrap_or_else(|| cfg.model.planner.clone())
    };
    if args.live && spec.trim().is_empty() {
        eprintln!("no live model configured: set model.live in bluemoon.toml or pass --provider gemini-live:gemini-2.5-flash / openai-realtime:gpt-4o-realtime-preview");
        return 2;
    }
    let provider: Box<dyn bluemoon_llm::ModelProvider> = if args.live {
        Box::new(bluemoon_llm::mock::MockProvider::demo())
    } else {
        match bluemoon_llm::resolve_with_fallbacks(&spec, &cfg) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("model {spec}: {e}");
                eprintln!("hint: run `bluemoon doctor` for what is missing, or `bluemoon demo` for an offline run.");
                return 2;
            }
        }
    };
    let mut live_backend = if args.live {
        let sys = bluemoon_cli::prompt::system_prompt(mode, "windows");
        let tools = bluemoon_llm::live::default_live_tools();
        match bluemoon_llm::resolve_live(&spec, &cfg, &sys, &tools) {
            Ok(b) => Some(b),
            Err(e) => {
                eprintln!("live {spec}: {e}");
                return 2;
            }
        }
    } else {
        None
    };

    // Bind to a target window: --target-app, else whatever is in front.
    #[cfg(windows)]
    let bound = {
        if let Some(app) = &args.target_app {
            match bluemoon_core::winlist::topmost_app(app) {
                Some(w) => Some(w),
                None => {
                    eprintln!("no running window for app {app:?}");
                    return 2;
                }
            }
        } else {
            bluemoon_core::winlist::foreground()
        }
    };
    #[cfg(not(windows))]
    let bound: Option<bluemoon_core::winlist::WindowInfo> = None;

    // Executor.
    let mut executor =
        Executor::new(mode).with_max_actions_per_second(cfg.safety.max_actions_per_second);
    if mode == Mode::Background {
        executor = executor.with_uia();
    }
    if let Some(w) = &bound {
        executor.hwnd = Some(w.hwnd);
        println!("bound to {} (pid {})", w.exe, w.pid);
    }

    // Frames: real capture unless told not to, adaptively tuned per device.
    let hw = bluemoon_core::hardware::HardwareProfile::detect();
    let default_cap = bluemoon_core::config::CaptureConfig::default();
    let tuned_edge = if cfg.capture.max_edge == default_cap.max_edge {
        hw.tuning.max_edge
    } else {
        cfg.capture.max_edge
    };
    let tuned_quality = if cfg.capture.jpeg_quality == default_cap.jpeg_quality {
        hw.tuning.jpeg_quality
    } else {
        cfg.capture.jpeg_quality
    };
    #[cfg(windows)]
    let frames: Box<dyn bluemoon_cli::brain::FrameSource> = if args.no_capture {
        Box::new(bluemoon_cli::brain::NoFrames)
    } else {
        bluemoon_core::coord::init_dpi_awareness();
        let mut excludes: Vec<String> = cfg
            .capture
            .exclude_apps
            .iter()
            .chain(args.exclude_app.iter())
            .map(|s| s.to_ascii_lowercase())
            .collect();
        excludes.sort();
        excludes.dedup();
        let opts = bluemoon_capture::CaptureOptions {
            fps: hw.tuning.fps,
            max_edge: tuned_edge,
            jpeg_quality: tuned_quality,
            change_threshold: cfg.capture.change_threshold,
            heartbeat_ms: cfg.capture.heartbeat_ms,
            exclude_apps: excludes.clone(),
            ..Default::default()
        };
        match bluemoon_capture::CaptureSession::start(opts) {
            Ok(session) => {
                let uia = bluemoon_uia::engine::UiaEngine::spawn().ok();
                let frames = bluemoon_cli::brain::LiveFrames::new(
                    session,
                    uia,
                    bound.as_ref().map(|w| w.hwnd),
                )
                .with_exclude_apps(excludes.clone())
                .with_mask_labeled_secrets(cfg.capture.mask_labeled_secrets);
                Box::new(if bound.is_none() {
                    frames.follow_front(excludes)
                } else {
                    frames
                })
            }
            Err(e) => {
                eprintln!("capture failed: {e}");
                return 2;
            }
        }
    };
    #[cfg(not(windows))]
    let frames: Box<dyn bluemoon_cli::brain::FrameSource> = Box::new(bluemoon_cli::brain::NoFrames);

    #[cfg(windows)]
    let overlay_handle: Option<Arc<bluemoon_overlay::Overlay>> = if args.overlay {
        match bluemoon_overlay::Overlay::start() {
            Ok(ov) => Some(Arc::new(ov)),
            Err(e) => {
                eprintln!("overlay failed to start (falling back to terminal confirm): {e}");
                None
            }
        }
    } else {
        None
    };

    let confirm: Box<dyn bluemoon_cli::brain::Confirmer> = if args.yes {
        Box::new(ScriptedYes)
    } else {
        #[cfg(windows)]
        {
            if let Some(ov) = &overlay_handle {
                Box::new(bluemoon_cli::brain::OverlayConfirmer(ov.clone()))
            } else {
                Box::new(TerminalConfirmer)
            }
        }
        #[cfg(not(windows))]
        {
            Box::new(TerminalConfirmer)
        }
    };

    let trace_dir = bluemoon_core::trace::TraceStore::default_dir();
    let session_id = format!("s_{}", uuid::Uuid::new_v4().simple());
    let trace = bluemoon_core::trace::TraceStore::open(&trace_dir, &session_id)
        .ok()
        .map(Arc::new);
    if let Some(t) = &trace {
        println!("trace: {}", t.path().display());
    }

    let decider_spec = args
        .decider
        .clone()
        .unwrap_or_else(|| cfg.model.decider.clone());
    let decider: Option<Arc<dyn bluemoon_llm::Decider>> =
        match bluemoon_llm::resolve_decider(&decider_spec, &cfg) {
            Ok(d) => Some(Arc::from(d)),
            Err(e) => {
                eprintln!("decider {decider_spec}: {e} (falling back to local heuristics)");
                None
            }
        };
    let scorer: Arc<dyn bluemoon_safety::scorer::RiskScorer> = match &decider {
        Some(d) if !d.is_local() => Arc::new(bluemoon_cli::brain::DeciderRiskScorer::new(
            d.clone(),
            cfg.safety.risk_timeout_ms,
        )),
        _ => Arc::new(HeuristicScorer),
    };

    let grounder_spec = args
        .grounder
        .clone()
        .unwrap_or_else(|| cfg.model.grounder.clone());
    let grounder = if grounder_spec.trim().is_empty() {
        None
    } else {
        match bluemoon_llm::resolve(&grounder_spec, &cfg) {
            Ok(g) => Some(Arc::from(g)),
            Err(e) => {
                eprintln!("grounder {grounder_spec}: {e}");
                return 2;
            }
        }
    };

    let ptr_spec = args
        .pointer
        .clone()
        .unwrap_or_else(|| cfg.model.pointer.clone());
    let pointer = match bluemoon_llm::dexter::configured_url(
        &ptr_spec,
        &cfg.model.dexter_url,
        cfg.model.dexter_allow_cleartext,
    ) {
        Ok(Some(url)) => {
            let key = bluemoon_llm::key_for(&cfg, "dexter").ok().flatten();
            match bluemoon_llm::dexter::DexterPointer::new(&url, key) {
                Ok(p) => Some(Arc::new(p)),
                Err(e) => {
                    eprintln!("pointer: {e}");
                    return 2;
                }
            }
        }
        Ok(None) => None,
        Err(e) => {
            eprintln!("pointer: {e}");
            return 2;
        }
    };

    let mut brain = Brain::new(
        Arc::from(provider),
        Gate::new(cfg.safety.clone()),
        Some(scorer),
        executor,
        frames,
        trace,
        BrainConfig {
            max_turns: args.max_turns,
            ..Default::default()
        },
        confirm,
    );
    if let Some(d) = decider {
        brain = brain.with_decider(d);
    }
    if let Some(g) = grounder {
        brain = brain.with_grounder(g);
    }
    if let Some(p) = pointer {
        brain = brain.with_pointer(p);
    }
    if args.live {
        if let Some(player) = bluemoon_voice::AudioPlayer::start() {
            brain = brain.with_audio_out(Arc::new(player));
        }
    }
    #[cfg(windows)]
    if let Some(ov) = overlay_handle {
        brain = brain.with_overlay(ov);
    }
    if let Some(w) = &bound {
        brain = brain.with_app_name(w.exe.clone());
    }
    println!("bluemoon run [{}] with {spec}", mode.as_str());
    let result = if let Some(mut live) = live_backend.take() {
        // Full-duplex voice: stream the microphone alongside the live session.
        // Without a usable input device the session still runs text-only.
        match bluemoon_voice::MicCapture::start() {
            Ok(mic) => brain = brain.with_mic(mic),
            Err(e) => eprintln!("microphone unavailable ({e}); continuing text-only"),
        }
        if let Err(e) = live.send_text(&args.task) {
            eprintln!("live send error: {e}");
            return 1;
        }
        brain.run_live(live.as_mut()).await
    } else {
        brain.run(&args.task).await
    };
    println!(
        "\n{}: {} ({} turn(s))",
        status_word(result.status),
        result.summary,
        result.turns
    );
    if args.speak {
        speak_outcome(result.status, &result.summary, result.error.as_deref());
    }
    match result.status {
        RunStatus::Done => 0,
        RunStatus::Error => 1,
        _ => 3,
    }
}

/// Auto-approve for `--yes`.
struct ScriptedYes;

impl bluemoon_cli::brain::Confirmer for ScriptedYes {
    fn confirm(&mut self, command: &str, reason: &str, _countdown_s: u64) -> bool {
        println!("auto-approved: {command} ({reason})");
        true
    }
}

fn status_word(s: RunStatus) -> &'static str {
    match s {
        RunStatus::Done => "done",
        RunStatus::MaxTurns => "max turns",
        RunStatus::Timeout => "timeout",
        RunStatus::Stopped => "stopped",
        RunStatus::Stuck => "stuck",
        RunStatus::Error => "error",
    }
}

/// Speak the outcome out loud. Best effort: a machine with no voice prints a
/// one-line note and the exit code is unaffected.
fn speak_outcome(status: RunStatus, summary: &str, error: Option<&str>) {
    let sentence = match status {
        RunStatus::Done => format!("Done. {summary}"),
        RunStatus::Error => format!("Something went wrong. {}", error.unwrap_or(summary)),
        RunStatus::Stopped => "Stopped.".to_string(),
        _ => format!("{}: {summary}", status_word(status)),
    };
    match bluemoon_voice::tts::WindowsTts::start() {
        Ok(tts) => {
            if let Err(e) = tts.speak_blocking(&sentence) {
                eprintln!("speech: {e}");
            }
        }
        Err(e) => eprintln!("speech: {e}"),
    }
}

/// `bluemoon say`: the offline Windows SAPI voice, on demand.
fn say(args: SayArgs) -> i32 {
    if args.list_voices {
        let voices = bluemoon_voice::list_voices();
        if voices.is_empty() {
            println!("no Windows SAPI voices installed");
        } else {
            for v in voices {
                println!("{v}");
            }
        }
        return 0;
    }
    let Some(text) = args.text else {
        eprintln!("provide text to speak or pass --list-voices");
        return 2;
    };
    let tts = match bluemoon_voice::tts::WindowsTts::start_with_options(args.voice, args.rate) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("speech: {e}");
            return 1;
        }
    };
    match tts.speak_blocking(&text) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("speech: {e}");
            1
        }
    }
}

/// `bluemoon timer 5m "tea"`: wait, then print and speak the reminder.
async fn timer(args: TimerArgs) -> i32 {
    let ms = match bluemoon_core::timer::parse_duration(&args.duration) {
        Ok(ms) => ms,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let label = if args.label.is_empty() {
        "timer".to_string()
    } else {
        args.label.join(" ")
    };
    println!(
        "timer set: {} ({label})",
        bluemoon_core::timer::describe_duration(ms)
    );
    tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
    println!("timer done: {label}");
    match bluemoon_voice::tts::WindowsTts::start() {
        Ok(tts) => {
            if let Err(e) = tts.speak_blocking(&format!("Reminder. {label}")) {
                eprintln!("speech: {e}");
            }
        }
        Err(e) => eprintln!("speech: {e}"),
    }
    0
}

/// `bluemoon search "query"`: real web results, printed.
async fn search(args: SearchArgs) -> i32 {
    let query = args.query.join(" ");
    if query.trim().is_empty() {
        eprintln!("usage: bluemoon search \"query\"");
        return 2;
    }
    match bluemoon_llm::websearch::search(&query, args.limit.clamp(1, 20)).await {
        Ok(hits) => {
            for (i, hit) in hits.iter().enumerate() {
                println!("{}. {}", i + 1, hit.title);
                println!("   {}", hit.url);
                if !hit.snippet.is_empty() {
                    println!("   {}", hit.snippet);
                }
            }
            0
        }
        Err(e) => {
            eprintln!("search failed: {e}");
            1
        }
    }
}

/// `bluemoon transcribe clip.wav`: speech to text through the configured STT.
async fn transcribe(args: TranscribeArgs, config_path: Option<std::path::PathBuf>) -> i32 {
    let mut cfg = load_config(config_path.as_deref());
    if let Some(language) = &args.language {
        cfg.voice.language = language.clone();
    }
    let (samples, rate) = match bluemoon_voice::read_wav(&args.file) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("cannot read {}: {e}", args.file.display());
            return 2;
        }
    };
    let spec = args.stt.clone().unwrap_or_else(|| {
        if cfg.model.stt.is_empty() {
            "native".to_string()
        } else {
            cfg.model.stt.clone()
        }
    });
    let stt = match bluemoon_voice::resolve_stt(&spec, &cfg) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("stt {spec:?}: {e}");
            return 2;
        }
    };
    println!("# {} on {} samples at {rate} Hz", stt.name(), samples.len());
    match stt.transcribe(&samples, rate).await {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(e) => {
            eprintln!("transcription failed: {e}");
            1
        }
    }
}

/// `bluemoon record 3`: a proof clip of the screen as a motion-JPEG AVI.
async fn record(args: RecordArgs) -> i32 {
    let path = args
        .out
        .unwrap_or_else(bluemoon_capture::record::default_clip_path);
    let seconds = args.seconds;
    let outcome = tokio::task::spawn_blocking(move || {
        bluemoon_capture::record::record_screen(
            path,
            std::time::Duration::from_secs_f64(seconds),
            bluemoon_capture::record::RecordOptions::default(),
        )
    })
    .await;
    match outcome {
        Ok(Ok(rep)) => {
            println!(
                "recorded {} frames ({:.1} s, {} fps) to {} ({} bytes)",
                rep.frames,
                rep.seconds,
                rep.fps,
                rep.path.display(),
                rep.bytes
            );
            0
        }
        Ok(Err(e)) => {
            eprintln!("record failed: {e}");
            1
        }
        Err(e) => {
            eprintln!("record task failed: {e}");
            1
        }
    }
}

async fn demo() -> i32 {
    let provider = bluemoon_llm::mock::MockProvider::demo();
    let mut brain = Brain::new(
        Arc::new(provider),
        Gate::new(Default::default()),
        Some(Arc::new(HeuristicScorer)),
        Executor::new(Mode::DryRun),
        Box::new(bluemoon_cli::brain::NoFrames),
        None,
        BrainConfig::default(),
        Box::new(DenyAll),
    );
    println!("bluemoon demo: scripted model, dry run, nothing is touched\n");
    let result = brain.run("show me a dry run").await;
    println!(
        "\ndemo {}: {} ({} turn(s))",
        status_word(result.status),
        result.summary,
        result.turns
    );
    if result.status == RunStatus::Done {
        0
    } else {
        1
    }
}

fn doctor(config_path: Option<std::path::PathBuf>, args: DoctorArgs) -> i32 {
    let cfg = load_config(config_path.as_deref());
    let checks = bluemoon_cli::doctor::run_checks(&cfg);
    if args.report {
        let _ = bluemoon_cli::doctor::write_readiness(&cfg, &checks);
    }
    if args.report || args.json {
        let report = bluemoon_cli::doctor::diagnostic_report(&cfg, &checks);
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        );
    } else {
        print!("{}", bluemoon_cli::doctor::render(&checks));
    }
    if checks.iter().all(|c| c.ok) {
        0
    } else {
        1
    }
}

/// Record one utterance, transcribe it (defaulting to offline Windows SAPI), then run it.
async fn voice(args: VoiceArgs, config_path: Option<std::path::PathBuf>) -> i32 {
    use bluemoon_voice::{EnergyVad, MicCapture, VadEvent};
    let cfg = load_config(config_path.as_deref());
    let stt_spec = if cfg.model.stt.trim().is_empty() {
        "native"
    } else {
        cfg.model.stt.trim()
    };
    let stt = match bluemoon_voice::resolve_stt(stt_spec, &cfg) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("stt {stt_spec}: {e}");
            return 2;
        }
    };
    let mic = match MicCapture::start() {
        Ok(m) => m,
        Err(e) => {
            eprintln!("microphone: {e}");
            return 2;
        }
    };
    println!("listening... speak now (up to {} s)", args.max_seconds);
    let rate = mic.rate();
    let mut vad = EnergyVad::new(rate);
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(args.max_seconds.max(1));
    let mut utterance: Vec<i16> = Vec::new();
    while std::time::Instant::now() < deadline {
        let Some(chunk) = mic.next_chunk(std::time::Duration::from_millis(500)) else {
            continue;
        };
        match vad.push(&chunk) {
            VadEvent::Start => {}
            VadEvent::Speech(u) => utterance = u,
            VadEvent::End(u) => {
                utterance = u;
                break;
            }
            VadEvent::Idle => {}
        }
    }
    if utterance.is_empty() {
        if let Some(u) = vad.flush() {
            utterance = u;
        }
    }
    if utterance.is_empty() {
        eprintln!("heard nothing");
        return 1;
    }
    println!(
        "transcribing {} ms of audio...",
        utterance.len() * 1000 / rate.max(1) as usize
    );
    let transcript = match stt.transcribe(&utterance, rate).await {
        Ok(t) => t,
        Err(e) => {
            eprintln!("stt failed: {e}");
            return 1;
        }
    };
    if transcript.trim().is_empty() {
        eprintln!("empty transcript");
        return 1;
    }
    println!("heard: {transcript:?}");
    // The spoken request becomes an ordinary run.
    run(
        RunArgs {
            task: transcript,
            mode: args.mode,
            provider: args.provider,
            decider: None,
            grounder: None,
            pointer: None,
            target_app: args.target_app,
            exclude_app: Vec::new(),
            max_turns: 6,
            yes: false,
            no_capture: args.no_capture,
            speak: false,
            overlay: false,
            live: false,
        },
        config_path,
    )
    .await
}

fn models_cmd(args: ModelsArgs, config_path: Option<std::path::PathBuf>) -> i32 {
    let cfg = load_config(config_path.as_deref());
    if args.local {
        let local = bluemoon_core::connect::list_local_models();
        if args.json {
            println!("{}", serde_json::json!({ "models": local }));
        } else if local.is_empty() {
            println!("No local AI server answered.");
            println!("Start Ollama (ollama serve) or LM Studio, then run this again.");
        } else {
            println!("Models available on this PC:");
            for m in &local {
                println!("  {:<42} {} ({})", m.spec, m.server_name, m.base_url);
            }
            println!("\nUse one with: bluemoon run \"...\" --provider <spec>");
        }
        return 0;
    }
    match bluemoon_llm::catalog::load(&args.vendor, &cfg, args.refresh) {
        Ok(cat) => {
            let list = if args.all {
                cat.models.clone()
            } else {
                cat.filtered(true, true)
            };
            if args.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "vendor": cat.vendor,
                        "source": cat.source,
                        "count": list.len(),
                        "models": list,
                    })
                );
            } else {
                println!(
                    "{} catalog ({}): {} of {} models{}",
                    cat.vendor,
                    cat.source,
                    list.len(),
                    cat.models.len(),
                    if args.all { "" } else { " [vision + tools]" }
                );
                for m in list.iter().take(40) {
                    println!(
                        "  {:<44} ctx={:<8} vision={} tools={}",
                        format!("{}:{}", cat.vendor, m.id),
                        m.context,
                        m.vision,
                        m.tools
                    );
                }
            }
            0
        }
        Err(e) => {
            eprintln!("models: {e}");
            1
        }
    }
}

async fn speech_model_cmd(args: SpeechModelArgs) -> i32 {
    use bluemoon_voice::local_speech;
    match args.op.unwrap_or(SpeechModelOp::List) {
        SpeechModelOp::List | SpeechModelOp::Status => {
            let native = bluemoon_voice::recognizer_available();
            let voices = bluemoon_voice::list_voices();
            let models = local_speech::list_models();
            if args.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "native_stt": native.clone().ok(),
                        "native_stt_error": native.err(),
                        "voices": voices,
                        "models": models,
                    })
                );
            } else {
                println!(
                    "Windows native offline SAPI STT: {}",
                    native
                        .as_deref()
                        .unwrap_or("not installed (install a Windows Speech pack)")
                );
                println!("Windows offline SAPI TTS voices: {}", voices.len());
                println!(
                    "\nPinned Freefall ONNX Speech Models ({}):",
                    local_speech::models_root().display()
                );
                for m in models {
                    let st = if m.installed {
                        "installed"
                    } else {
                        "not installed"
                    };
                    println!(
                        "  {:<20} {:>6.0} MB  [{}]  {:<14} {}",
                        m.spec, m.total_mb, st, m.kind, m.engine
                    );
                }
                println!(
                    "\nin-process = the built-in ONNX engine loads it; whisper-local servers still work with their own models."
                );
            }
            0
        }
        SpeechModelOp::Install { spec } => {
            println!("downloading and SHA-256 verifying {spec}...");
            match local_speech::install(&spec, |p| {
                eprint!("\r  progress: {:.0}%", p * 100.0);
            })
            .await
            {
                Ok(dir) => {
                    eprintln!();
                    println!("installed {spec} into {}", dir.display());
                    0
                }
                Err(e) => {
                    eprintln!();
                    eprintln!("speech-model install failed: {e}");
                    1
                }
            }
        }
        SpeechModelOp::Remove { spec } => match local_speech::remove(&spec) {
            Ok(()) => {
                println!("removed {spec}");
                0
            }
            Err(e) => {
                eprintln!("speech-model remove failed: {e}");
                1
            }
        },
    }
}

fn vault_cmd(args: VaultArgs, config_path: Option<std::path::PathBuf>) -> i32 {
    let cfg = load_config(config_path.as_deref());
    match args.op.unwrap_or(VaultOp::List) {
        VaultOp::Set { provider, value } => {
            let secret = match value {
                Some(v) => v,
                None => {
                    eprint!("Paste key for {provider}: ");
                    let mut line = String::new();
                    if std::io::stdin().read_line(&mut line).is_err() {
                        eprintln!("failed to read secret from stdin");
                        return 1;
                    }
                    line.trim().to_string()
                }
            };
            if secret.is_empty() {
                eprintln!("refusing empty secret");
                return 2;
            }
            match bluemoon_core::secrets::set_key(&provider, &secret) {
                Ok(()) => {
                    println!("stored key for {provider} in Windows Credential Manager (never stored in TOML)");
                    0
                }
                Err(e) => {
                    eprintln!("vault set failed: {e}");
                    1
                }
            }
        }
        VaultOp::Get { provider } => match bluemoon_llm::key_for(&cfg, &provider) {
            Ok(Some(_)) => {
                println!("{provider}: set (hidden)");
                0
            }
            Ok(None) => {
                println!("{provider}: no key required (local)");
                0
            }
            Err(_) => {
                println!("{provider}: not set");
                1
            }
        },
        VaultOp::Delete { provider } => match bluemoon_core::secrets::delete_key(&provider) {
            Ok(()) => {
                println!("deleted Credential Manager entry for {provider}");
                0
            }
            Err(e) => {
                eprintln!("vault delete failed: {e}");
                1
            }
        },
        VaultOp::List => {
            for provider in [
                "opencode",
                "gemini",
                "openai",
                "anthropic",
                "openrouter",
                "groq",
                "deepseek",
                "xai",
                "qwen",
                "vercel",
                "dexter",
            ] {
                let status = match bluemoon_llm::key_for(&cfg, provider) {
                    Ok(Some(_)) => "set (hidden)",
                    Ok(None) => "local",
                    Err(_) => "not set",
                };
                println!("{:<14} {}", provider, status);
            }
            0
        }
    }
}

/// A random 48-character token.
fn random_token() -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    (0..48)
        .map(|_| rng.sample(rand::distributions::Alphanumeric) as char)
        .collect()
}

/// Serve the dashboard: the embedded web UI plus the JSON API.
async fn serve(args: ServeArgs, config_path: Option<std::path::PathBuf>) -> i32 {
    let cfg = load_config(config_path.as_deref());
    let addr: std::net::SocketAddr = match args.bind.parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("bad address {:?}: {e}", args.bind);
            return 2;
        }
    };
    if !addr.ip().is_loopback() {
        eprintln!("refusing to serve on non-loopback {addr}: the desktop behind this is powerful");
        return 2;
    }
    let desktop = Arc::new(bluemoon_cli::desktop::LocalDesktop::new(cfg.clone()));
    let token = args.token.unwrap_or_else(random_token);
    let state = Arc::new(bluemoon_mcp::dashboard::DashboardState {
        desktop,
        token: token.clone(),
        runs_dir: bluemoon_core::trace::TraceStore::default_dir(),
        cfg,
    });
    let app = bluemoon_mcp::dashboard::router(state);
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on {addr}: {e}");
            return 2;
        }
    };
    eprintln!("Blue Moon dashboard: http://{addr}/");
    eprintln!("token for actions (paste it in Settings): {token}");
    if !args.no_open {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", &format!("http://{addr}/#token={token}")])
            .spawn();
    }
    match axum::serve(listener, app).await {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("serve: {e}");
            1
        }
    }
}

/// `bluemoon notes [add|remove|clear]`.
fn notes(args: NotesArgs) -> i32 {
    let store = bluemoon_core::notes::AppNotes::open();
    let result: Result<(), String> = match args.op {
        None => {
            let all = store.all();
            if args.json {
                println!("{}", serde_json::json!({"apps": all}));
            } else if all.is_empty() {
                println!("no notes yet: bluemoon notes add <app> \"<text>\"");
            } else {
                for (app, lines) in all {
                    println!("{app}:");
                    for l in lines {
                        println!("  - {l}");
                    }
                }
            }
            Ok(())
        }
        Some(NotesOp::Add { app, text }) => store
            .add(&app, &text)
            .and_then(|()| store.save().map_err(|e| e.to_string())),
        Some(NotesOp::Remove { app }) => {
            let had = store.remove(&app);
            store.save().map_err(|e| e.to_string()).map(|()| {
                if had {
                    println!("removed notes for {app}");
                }
            })
        }
        Some(NotesOp::Clear) => {
            store.clear();
            store.save().map_err(|e| e.to_string())
        }
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `bluemoon replay [dir]`: the six-clock table of the newest run.
fn replay(args: ReplayArgs) -> i32 {
    let root = args
        .dir
        .unwrap_or_else(bluemoon_core::trace::TraceStore::default_dir);
    let path = match bluemoon_cli::replay::resolve_trace_path(&root) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let records = match bluemoon_cli::replay::load_records(&path) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    if args.dry_run {
        let steps = bluemoon_cli::replay::dry_run_replay(
            &records,
            &bluemoon_core::config::SafetyConfig::default(),
        );
        if args.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&steps).unwrap_or_default()
            );
        } else {
            for s in &steps {
                println!("[{}] {} -> {}", s.verdict, s.line, s.outcome);
            }
        }
        return 0;
    }
    if args.json {
        let run_name = path
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        println!("{}", bluemoon_cli::replay::summary_json(run_name, &records));
        return 0;
    }
    println!("run: {}\n", path.display());
    let rows = bluemoon_cli::replay::extract_timings(&records);
    let cmd_count = records.iter().filter(|r| r["kind"] == "command").count();
    print!("{}", bluemoon_cli::replay::render_table(&rows, cmd_count));
    0
}

async fn broker_cmd(args: BrokerArgs, config_path: Option<std::path::PathBuf>) -> i32 {
    let cfg = load_config(config_path.as_deref());
    let bind = args.bind.unwrap_or_else(|| cfg.broker.bind.clone());
    if !bluemoon_broker::is_loopback_bind(&bind) {
        eprintln!("refusing non-loopback broker bind: {bind}");
        return 1;
    }
    let token = args
        .token
        .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
    let max_usd = args.max_usd_per_task.unwrap_or(cfg.broker.max_usd_per_task);
    let mut keys = std::collections::HashMap::new();
    if let Ok(Some(k)) = bluemoon_llm::key_for(&cfg, "openrouter") {
        keys.insert("openrouter".to_string(), k);
    }
    let aliases = bluemoon_broker::BrokerState::default_aliases(
        &cfg.model.planner,
        "http://127.0.0.1:11434/v1",
    );
    let state = Arc::new(bluemoon_broker::BrokerState::new(
        token.clone(),
        max_usd,
        aliases,
        keys,
    ));
    let Ok(listener) = tokio::net::TcpListener::bind(&bind).await else {
        eprintln!("cannot bind broker on {bind}");
        return 1;
    };
    eprintln!("bluemoon broker listening on http://{bind}/v1 (bearer token generated)");
    let _ = axum::serve(listener, bluemoon_broker::router(state)).await;
    0
}

async fn worker_cmd(args: WorkerArgs, config_path: Option<std::path::PathBuf>) -> i32 {
    let cfg = load_config(config_path.as_deref());
    let default_bind = match args.role.as_str() {
        "computer" => "127.0.0.1:8000",
        "cdp" => "127.0.0.1:8001",
        _ => "127.0.0.1:8002",
    };
    let bind = args.bind.unwrap_or_else(|| default_bind.to_string());
    if let Err(e) = bluemoon_worker::validate_bind(&bind, false) {
        eprintln!("{e}");
        return 1;
    }
    let token = args
        .token
        .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
    let allow_dirs: Vec<std::path::PathBuf> = cfg
        .terminal
        .allow_dirs
        .iter()
        .map(std::path::PathBuf::from)
        .collect();
    let state = Arc::new(bluemoon_worker::WorkerState::new(
        token,
        cfg.browser.cdp_enabled,
        cfg.browser.cdp_url.clone(),
        bluemoon_term::TermController::new(cfg.terminal.enabled, allow_dirs),
    ));
    let app = match args.role.as_str() {
        "computer" => bluemoon_worker::computer_router(state),
        "cdp" => bluemoon_worker::cdp_router(state),
        _ => bluemoon_worker::term_router(state),
    };
    let Ok(listener) = tokio::net::TcpListener::bind(&bind).await else {
        eprintln!("cannot bind worker on {bind}");
        return 1;
    };
    eprintln!("bluemoon worker ({}) listening on http://{bind}", args.role);
    let _ = axum::serve(listener, app).await;
    0
}

async fn pool_cmd(args: PoolArgs) -> i32 {
    let Ok(text) = std::fs::read_to_string(&args.manifest) else {
        eprintln!("cannot read manifest {}", args.manifest.display());
        return 1;
    };
    let tasks = match bluemoon_cli::pool::parse_tasks(&text) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("bad manifest: {e}");
            return 1;
        }
    };
    let root = args
        .state_dir
        .unwrap_or_else(|| bluemoon_core::trace::TraceStore::default_dir().join("pool"));
    let results = bluemoon_cli::pool::run_pool(tasks, root, args.jobs).await;
    println!(
        "{}",
        serde_json::to_string_pretty(&results).unwrap_or_default()
    );
    if results.iter().all(|r| r.ok) {
        0
    } else {
        1
    }
}

fn bench(args: BenchArgs) -> i32 {
    if args.all || args.json_out.is_some() || args.render.is_some() {
        let report = bluemoon_cli::bench::run_all(args.n.max(1));
        let json_label = args
            .json_out
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "stdout".to_string());
        if let Some(path) = &args.json_out {
            if let Err(e) = bluemoon_cli::bench::write_raw_json(&report, path) {
                eprintln!("bench write failed: {e}");
                return 1;
            }
            eprintln!("wrote {}", path.display());
        }
        let md = bluemoon_cli::bench::render_markdown(&report, &json_label);
        if let Some(path) = &args.render {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(e) = std::fs::write(path, &md) {
                eprintln!("bench render failed: {e}");
                return 1;
            }
            eprintln!("rendered {}", path.display());
        }
        print!("{md}");
        return 0;
    }
    println!(
        "bluemoon bench on {} - real measurements, n = {}\n",
        std::env::consts::OS,
        args.n
    );
    let rows = bluemoon_cli::bench::run(args.n.max(1));
    print!("{}", bluemoon_cli::bench::render(&rows));
    0
}

/// Serve MCP: stdio, or HTTP on loopback with a bearer token.
async fn mcp(args: McpArgs, config_path: Option<std::path::PathBuf>) -> i32 {
    let cfg = load_config(config_path.as_deref());
    let desktop = Arc::new(bluemoon_cli::desktop::LocalDesktop::new(cfg));
    let server = bluemoon_mcp::Mcp::new(desktop);
    match args.http {
        None => match bluemoon_mcp::stdio::serve(server).await {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("mcp stdio: {e}");
                1
            }
        },
        Some(addr) => {
            let addr: std::net::SocketAddr = match addr.parse() {
                Ok(a) => a,
                Err(e) => {
                    eprintln!("bad address {addr:?}: {e}");
                    return 2;
                }
            };
            let token = args.token.unwrap_or_else(|| {
                use rand::Rng;
                let mut rng = rand::thread_rng();
                (0..48)
                    .map(|_| rng.sample(rand::distributions::Alphanumeric) as char)
                    .collect()
            });
            eprintln!("token: {token}");
            eprintln!("send: Authorization: Bearer <token> to http://{addr}/mcp");
            match bluemoon_mcp::http::serve(Arc::new(server), addr, token).await {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("mcp http: {e}");
                    1
                }
            }
        }
    }
}

fn init(config_path: Option<std::path::PathBuf>) -> i32 {
    let path = config_path.unwrap_or_else(|| std::path::PathBuf::from("bluemoon.toml"));
    if path.exists() {
        eprintln!("{} already exists; not overwriting", path.display());
        return 1;
    }
    let template = include_str!("../bluemoon.template.toml");
    match std::fs::write(&path, template) {
        Ok(()) => {
            println!("wrote {}", path.display());
            println!("next: put a key in your environment (or point planner at Ollama), then `bluemoon doctor`");
            0
        }
        Err(e) => {
            eprintln!("cannot write {}: {e}", path.display());
            1
        }
    }
}

fn connect_cmd(args: ConnectArgs) -> i32 {
    let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("bluemoon.exe"));
    if args.list || (!args.all && args.client.is_none()) {
        let clients = bluemoon_core::connect::detect_clients();
        if args.json {
            println!("{}", serde_json::json!({"clients": clients}));
            return 0;
        }
        for c in clients {
            let status = if c.connected {
                "connected"
            } else if c.detected {
                "installed"
            } else {
                "not found"
            };
            println!("{:<16} {:<11} {}", c.id, status, c.config_path);
        }
        return 0;
    }

    let results = if let Some(id) = args.client.as_deref() {
        vec![bluemoon_core::connect::connect_client(
            id,
            &exe,
            args.dry_run,
        )]
    } else {
        bluemoon_core::connect::connect_detected_clients(&exe, args.dry_run)
    };
    let mut outcomes = Vec::new();
    let mut had_err = false;
    for r in results {
        match r {
            Ok(o) => outcomes.push(o),
            Err(e) => {
                had_err = true;
                eprintln!("connect error: {e}");
            }
        }
    }
    if args.json {
        println!("{}", serde_json::json!({"outcomes": outcomes}));
    } else if outcomes.is_empty() && !had_err {
        println!("no installed AI clients detected; pass --client <id> to create a config");
    } else {
        for o in &outcomes {
            println!("{}: {} ({})", o.client, o.message, o.config_path);
        }
    }
    if had_err {
        1
    } else {
        0
    }
}

fn discover_cmd(args: DiscoverArgs) -> i32 {
    let hardware = bluemoon_core::hardware::HardwareProfile::detect();
    let clients = bluemoon_core::connect::detect_clients();
    let local_servers = bluemoon_core::connect::discover_local_servers();
    let cloud_providers = bluemoon_core::connect::discover_cloud_providers();
    if args.json {
        println!(
            "{}",
            serde_json::json!({
                "hardware": hardware,
                "clients": clients,
                "local_servers": local_servers,
                "cloud_providers": cloud_providers,
            })
        );
        return 0;
    }
    println!("Hardware: {}\n", hardware.summary());
    println!("AI Apps (MCP):");
    for c in &clients {
        let st = if c.connected {
            "connected"
        } else if c.detected {
            "installed"
        } else {
            "-"
        };
        println!("  {:<16} {:<10} {}", c.id, st, c.display_name);
    }
    println!("\nLocal Inference Servers:");
    for s in &local_servers {
        let st = if s.running { "running" } else { "offline" };
        println!("  {:<16} {:<8} {}", s.display_name, st, s.example_spec);
    }
    println!("\nCloud BYOM Providers:");
    for p in &cloud_providers {
        let st = if p.configured { "ready" } else { "no key" };
        println!("  {:<16} {:<8} ({})", p.id, st, p.key_env);
    }
    0
}
