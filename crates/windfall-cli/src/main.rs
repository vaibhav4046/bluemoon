//! The `windfall` binary: one native Windows agent with bring-your-own-model.

use clap::{Parser, Subcommand};
use std::sync::Arc;
use windfall_cli::brain::{Brain, BrainConfig, DenyAll, RunStatus, TerminalConfirmer};
use windfall_cli::executor::Executor;
use windfall_core::config::WindfallConfig;
use windfall_core::Mode;
use windfall_safety::gate::Gate;
use windfall_safety::scorer::HeuristicScorer;

#[derive(Parser)]
#[command(
    name = "windfall",
    version,
    about = "Windows-native voice + screen agent. Bring your own model."
)]
struct Cli {
    /// Config file (default: ./windfall.toml, then %APPDATA%\windfall\windfall.toml)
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
    Doctor,
    /// Measure real timings on this machine
    Bench(BenchArgs),
    /// Serve Windfall to other agents over MCP (stdio by default)
    Mcp(McpArgs),
    /// Talk instead of typing: record one utterance, transcribe it, run it
    Voice(VoiceArgs),
    /// Serve the local dashboard (web UI + JSON API) on loopback
    Serve(ServeArgs),
    /// Per-app notes: add, list, remove, clear
    Notes(NotesArgs),
    /// Print the six-clock latency table of a run
    Replay(ReplayArgs),
    /// Write a starter windfall.toml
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
    /// Register Windfall MCP into any installed AI app (Claude, Cursor, Windsurf, VS Code, Antigravity, Gemini CLI, OpenCode)
    Connect(ConnectArgs),
    /// Discover installed AI apps, running local AI servers, and configured BYOM cloud keys
    Discover(DiscoverArgs),
    /// Browse cached or live vision+tools model catalogs (OpenRouter, Vercel AI Gateway)
    Models(ModelsArgs),
    /// Manage Freefall-compatible local ONNX speech models (SHA-256 verified) + native SAPI status
    SpeechModel(SpeechModelArgs),
    /// Store, check, list, or delete API keys in Windows Credential Manager (never echoes secrets)
    Vault(VaultArgs),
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
struct ReplayArgs {
    /// A run directory or the runs root (default: the runs root)
    dir: Option<std::path::PathBuf>,
    /// Machine-readable output
    #[arg(long)]
    json: bool,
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
    /// Output file (default: Videos\windfall-clip-<stamp>.avi)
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

fn load_config(path: Option<&std::path::Path>) -> WindfallConfig {
    match path {
        Some(p) => match std::fs::read_to_string(p) {
            Ok(text) => WindfallConfig::parse(&text).unwrap_or_else(|e| {
                eprintln!("invalid config {}: {e}", p.display());
                std::process::exit(2);
            }),
            Err(e) => {
                eprintln!("cannot read config {}: {e}", p.display());
                std::process::exit(2);
            }
        },
        None => WindfallConfig::load().0,
    }
}

fn main() {
    let cli = Cli::parse();
    windfall_core::coord::init_dpi_awareness();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();
    let config = cli.config;
    let Some(cmd) = cli.cmd else {
        welcome();
        return;
    };
    let code = match cmd {
        Cmd::Tray(args) => {
            let cfg = load_config(config.as_deref());
            windfall_cli::tray::run_tray(
                windfall_cli::tray::TrayOptions {
                    bind: args.bind,
                    token: args.token,
                    overlay: !args.no_overlay,
                },
                cfg,
            )
        }
        Cmd::Start(args) => {
            let mut cfg = load_config(config.as_deref());
            let local = windfall_cli::start::ensure_ollama(&cfg.provider("ollama").base_url);
            let provider = cfg.model.planner.split(':').next().unwrap_or("");
            let keyed = matches!(windfall_llm::key_for(&cfg, provider), Ok(Some(_)));
            match windfall_cli::start::choose(&cfg.model.planner, keyed, &local) {
                windfall_cli::start::Pick::Local(spec) => {
                    println!("Using the free local model {spec} on this PC (no key needed).");
                    cfg.model.planner = spec;
                    cfg.model.decider = "local".into();
                    cfg.model.routing = windfall_core::config::RoutingMode::Single;
                }
                windfall_cli::start::Pick::Configured(spec) => {
                    println!("Using the configured model {spec}.");
                }
                windfall_cli::start::Pick::None => {
                    println!("No model found yet. Free option: `ollama pull gemma3:4b`. Or add a key: `windfall vault set openai`.");
                    println!("Starting anyway: the dashboard and instant commands still work.");
                }
            }
            if let Some(stt) = windfall_cli::start::choose_stt(
                &cfg.model.stt,
                windfall_voice::LocalOnnxStt::available(),
            ) {
                println!("Using the in-process ONNX speech model for voice.");
                cfg.model.stt = stt.to_string();
            }
            windfall_cli::tray::run_tray(
                windfall_cli::tray::TrayOptions {
                    bind: args.bind,
                    token: args.token,
                    overlay: !args.no_overlay,
                },
                cfg,
            )
        }
        other => {
            let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
            let fut: std::pin::Pin<Box<dyn std::future::Future<Output = i32>>> = match other {
                Cmd::Run(args) => Box::pin(run(args, config)),
                Cmd::Demo => Box::pin(demo()),
                Cmd::Doctor => Box::pin(async move { doctor(config) }),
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
                Cmd::Tray(_) | Cmd::Start(_) => unreachable!(),
            };
            rt.block_on(fut)
        }
    };
    std::process::exit(code);
}

/// What a person sees when they just type `windfall`.
fn welcome() {
    println!("Windfall: your computer, by voice or text.\n");
    let local = windfall_cli::start::ollama_models("http://127.0.0.1:11434");
    match windfall_cli::start::best_local(&local) {
        Some(model) => println!(
            "Good news: a free local model is ready on this PC ({model}). No API key needed."
        ),
        None => println!(
            "Tip: a free local model needs no key. Install Ollama, then run: ollama pull gemma3:4b"
        ),
    }
    if windfall_voice::LocalOnnxStt::available() {
        println!("Voice: in-process ONNX speech is ready (no key, no server).");
    }
    println!("\nTry one of these:");
    println!("  windfall start     open the companion and just talk");
    println!("  windfall voice     say one thing and it runs");
    println!("  windfall demo      watch it work with no model and no key");
    println!("\nEvery other command is in `windfall --help`.");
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
        eprintln!("no live model configured: set model.live in windfall.toml or pass --provider gemini-live:gemini-2.5-flash / openai-realtime:gpt-4o-realtime-preview");
        return 2;
    }
    let provider: Box<dyn windfall_llm::ModelProvider> = if args.live {
        Box::new(windfall_llm::mock::MockProvider::demo())
    } else {
        match windfall_llm::resolve_with_fallbacks(&spec, &cfg) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("model {spec}: {e}");
                eprintln!("hint: run `windfall doctor` for what is missing, or `windfall demo` for an offline run.");
                return 2;
            }
        }
    };
    let mut live_backend = if args.live {
        let sys = windfall_cli::prompt::system_prompt(mode, "windows");
        let tools = windfall_llm::live::default_live_tools();
        match windfall_llm::resolve_live(&spec, &cfg, &sys, &tools) {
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
            match windfall_core::winlist::topmost_app(app) {
                Some(w) => Some(w),
                None => {
                    eprintln!("no running window for app {app:?}");
                    return 2;
                }
            }
        } else {
            windfall_core::winlist::foreground()
        }
    };
    #[cfg(not(windows))]
    let bound: Option<windfall_core::winlist::WindowInfo> = None;

    // Executor.
    let mut executor = Executor::new(mode);
    if mode == Mode::Background {
        executor = executor.with_uia();
    }
    if let Some(w) = &bound {
        executor.hwnd = Some(w.hwnd);
        println!("bound to {} (pid {})", w.exe, w.pid);
    }

    // Frames: real capture unless told not to, adaptively tuned per device.
    let hw = windfall_core::hardware::HardwareProfile::detect();
    let default_cap = windfall_core::config::CaptureConfig::default();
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
    let frames: Box<dyn windfall_cli::brain::FrameSource> = if args.no_capture {
        Box::new(windfall_cli::brain::NoFrames)
    } else {
        windfall_core::coord::init_dpi_awareness();
        let mut excludes: Vec<String> = cfg
            .capture
            .exclude_apps
            .iter()
            .chain(args.exclude_app.iter())
            .map(|s| s.to_ascii_lowercase())
            .collect();
        excludes.sort();
        excludes.dedup();
        let opts = windfall_capture::CaptureOptions {
            fps: hw.tuning.fps,
            max_edge: tuned_edge,
            jpeg_quality: tuned_quality,
            change_threshold: cfg.capture.change_threshold,
            heartbeat_ms: cfg.capture.heartbeat_ms,
            exclude_apps: excludes,
            ..Default::default()
        };
        match windfall_capture::CaptureSession::start(opts) {
            Ok(session) => {
                let uia = windfall_uia::engine::UiaEngine::spawn().ok();
                Box::new(windfall_cli::brain::LiveFrames::new(
                    session,
                    uia,
                    bound.as_ref().map(|w| w.hwnd),
                ))
            }
            Err(e) => {
                eprintln!("capture failed: {e}");
                return 2;
            }
        }
    };
    #[cfg(not(windows))]
    let frames: Box<dyn windfall_cli::brain::FrameSource> = Box::new(windfall_cli::brain::NoFrames);

    #[cfg(windows)]
    let overlay_handle: Option<Arc<windfall_overlay::Overlay>> = if args.overlay {
        match windfall_overlay::Overlay::start() {
            Ok(ov) => Some(Arc::new(ov)),
            Err(e) => {
                eprintln!("overlay failed to start (falling back to terminal confirm): {e}");
                None
            }
        }
    } else {
        None
    };

    let confirm: Box<dyn windfall_cli::brain::Confirmer> = if args.yes {
        Box::new(ScriptedYes)
    } else {
        #[cfg(windows)]
        {
            if let Some(ov) = &overlay_handle {
                Box::new(windfall_cli::brain::OverlayConfirmer(ov.clone()))
            } else {
                Box::new(TerminalConfirmer)
            }
        }
        #[cfg(not(windows))]
        {
            Box::new(TerminalConfirmer)
        }
    };

    let trace_dir = windfall_core::trace::TraceStore::default_dir();
    let session_id = format!("s_{}", uuid::Uuid::new_v4().simple());
    let trace = windfall_core::trace::TraceStore::open(&trace_dir, &session_id)
        .ok()
        .map(Arc::new);
    if let Some(t) = &trace {
        println!("trace: {}", t.path().display());
    }

    let decider_spec = args
        .decider
        .clone()
        .unwrap_or_else(|| cfg.model.decider.clone());
    let decider: Option<Arc<dyn windfall_llm::Decider>> =
        match windfall_llm::resolve_decider(&decider_spec, &cfg) {
            Ok(d) => Some(Arc::from(d)),
            Err(e) => {
                eprintln!("decider {decider_spec}: {e} (falling back to local heuristics)");
                None
            }
        };
    let scorer: Arc<dyn windfall_safety::scorer::RiskScorer> = match &decider {
        Some(d) if !d.is_local() => Arc::new(windfall_cli::brain::DeciderRiskScorer::new(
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
        match windfall_llm::resolve(&grounder_spec, &cfg) {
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
    let pointer = match windfall_llm::dexter::configured_url(
        &ptr_spec,
        &cfg.model.dexter_url,
        cfg.model.dexter_allow_cleartext,
    ) {
        Ok(Some(url)) => {
            let key = windfall_llm::key_for(&cfg, "dexter").ok().flatten();
            match windfall_llm::dexter::DexterPointer::new(&url, key) {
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
        if let Some(player) = windfall_voice::AudioPlayer::start() {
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
    println!("windfall run [{}] with {spec}", mode.as_str());
    let result = if let Some(mut live) = live_backend.take() {
        // Full-duplex voice: stream the microphone alongside the live session.
        // Without a usable input device the session still runs text-only.
        match windfall_voice::MicCapture::start() {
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

impl windfall_cli::brain::Confirmer for ScriptedYes {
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
    match windfall_voice::tts::WindowsTts::start() {
        Ok(tts) => {
            if let Err(e) = tts.speak_blocking(&sentence) {
                eprintln!("speech: {e}");
            }
        }
        Err(e) => eprintln!("speech: {e}"),
    }
}

/// `windfall say`: the offline Windows SAPI voice, on demand.
fn say(args: SayArgs) -> i32 {
    if args.list_voices {
        let voices = windfall_voice::list_voices();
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
    let tts = match windfall_voice::tts::WindowsTts::start_with_options(args.voice, args.rate) {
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

/// `windfall timer 5m "tea"`: wait, then print and speak the reminder.
async fn timer(args: TimerArgs) -> i32 {
    let ms = match windfall_core::timer::parse_duration(&args.duration) {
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
        windfall_core::timer::describe_duration(ms)
    );
    tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
    println!("timer done: {label}");
    match windfall_voice::tts::WindowsTts::start() {
        Ok(tts) => {
            if let Err(e) = tts.speak_blocking(&format!("Reminder. {label}")) {
                eprintln!("speech: {e}");
            }
        }
        Err(e) => eprintln!("speech: {e}"),
    }
    0
}

/// `windfall search "query"`: real web results, printed.
async fn search(args: SearchArgs) -> i32 {
    let query = args.query.join(" ");
    if query.trim().is_empty() {
        eprintln!("usage: windfall search \"query\"");
        return 2;
    }
    match windfall_llm::websearch::search(&query, args.limit.clamp(1, 20)).await {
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

/// `windfall transcribe clip.wav`: speech to text through the configured STT.
async fn transcribe(args: TranscribeArgs, config_path: Option<std::path::PathBuf>) -> i32 {
    let mut cfg = load_config(config_path.as_deref());
    if let Some(language) = &args.language {
        cfg.voice.language = language.clone();
    }
    let (samples, rate) = match windfall_voice::read_wav(&args.file) {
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
    let stt = match windfall_voice::resolve_stt(&spec, &cfg) {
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

/// `windfall record 3`: a proof clip of the screen as a motion-JPEG AVI.
async fn record(args: RecordArgs) -> i32 {
    let path = args
        .out
        .unwrap_or_else(windfall_capture::record::default_clip_path);
    let seconds = args.seconds;
    let outcome = tokio::task::spawn_blocking(move || {
        windfall_capture::record::record_screen(
            path,
            std::time::Duration::from_secs_f64(seconds),
            windfall_capture::record::RecordOptions::default(),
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
    let provider = windfall_llm::mock::MockProvider::demo();
    let mut brain = Brain::new(
        Arc::new(provider),
        Gate::new(Default::default()),
        Some(Arc::new(HeuristicScorer)),
        Executor::new(Mode::DryRun),
        Box::new(windfall_cli::brain::NoFrames),
        None,
        BrainConfig::default(),
        Box::new(DenyAll),
    );
    println!("windfall demo: scripted model, dry run, nothing is touched\n");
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

fn doctor(config_path: Option<std::path::PathBuf>) -> i32 {
    let cfg = load_config(config_path.as_deref());
    let checks = windfall_cli::doctor::run_checks(&cfg);
    print!("{}", windfall_cli::doctor::render(&checks));
    if checks.iter().all(|c| c.ok) {
        0
    } else {
        1
    }
}

/// Record one utterance, transcribe it (defaulting to offline Windows SAPI), then run it.
async fn voice(args: VoiceArgs, config_path: Option<std::path::PathBuf>) -> i32 {
    use windfall_voice::{EnergyVad, MicCapture, VadEvent};
    let cfg = load_config(config_path.as_deref());
    let stt_spec = if cfg.model.stt.trim().is_empty() {
        "native"
    } else {
        cfg.model.stt.trim()
    };
    let stt = match windfall_voice::resolve_stt(stt_spec, &cfg) {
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
        let local = windfall_core::connect::list_local_models();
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
            println!("\nUse one with: windfall run \"...\" --provider <spec>");
        }
        return 0;
    }
    match windfall_llm::catalog::load(&args.vendor, &cfg, args.refresh) {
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
    use windfall_voice::local_speech;
    match args.op.unwrap_or(SpeechModelOp::List) {
        SpeechModelOp::List | SpeechModelOp::Status => {
            let native = windfall_voice::recognizer_available();
            let voices = windfall_voice::list_voices();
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
            match windfall_core::secrets::set_key(&provider, &secret) {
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
        VaultOp::Get { provider } => match windfall_llm::key_for(&cfg, &provider) {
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
        VaultOp::Delete { provider } => match windfall_core::secrets::delete_key(&provider) {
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
                let status = match windfall_llm::key_for(&cfg, provider) {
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
    let desktop = Arc::new(windfall_cli::desktop::LocalDesktop::new(cfg.clone()));
    let token = args.token.unwrap_or_else(random_token);
    let state = Arc::new(windfall_mcp::dashboard::DashboardState {
        desktop,
        token: token.clone(),
        runs_dir: windfall_core::trace::TraceStore::default_dir(),
        cfg,
    });
    let app = windfall_mcp::dashboard::router(state);
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on {addr}: {e}");
            return 2;
        }
    };
    eprintln!("Windfall dashboard: http://{addr}/");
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

/// `windfall notes [add|remove|clear]`.
fn notes(args: NotesArgs) -> i32 {
    let store = windfall_core::notes::AppNotes::open();
    let result: Result<(), String> = match args.op {
        None => {
            let all = store.all();
            if args.json {
                println!("{}", serde_json::json!({"apps": all}));
            } else if all.is_empty() {
                println!("no notes yet: windfall notes add <app> \"<text>\"");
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

/// `windfall replay [dir]`: the six-clock table of the newest run.
fn replay(args: ReplayArgs) -> i32 {
    let root = args
        .dir
        .unwrap_or_else(windfall_core::trace::TraceStore::default_dir);
    // A run directory has trace.jsonl itself; a root has run subdirectories.
    let run_dir = if root.join("trace.jsonl").is_file() {
        root.clone()
    } else {
        let mut dirs: Vec<_> = std::fs::read_dir(&root)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.join("trace.jsonl").is_file())
                    .collect()
            })
            .unwrap_or_default();
        dirs.sort();
        match dirs.pop() {
            Some(d) => d,
            None => {
                eprintln!("no runs under {}", root.display());
                return 1;
            }
        }
    };
    let Ok(text) = std::fs::read_to_string(run_dir.join("trace.jsonl")) else {
        eprintln!("cannot read {}", run_dir.join("trace.jsonl").display());
        return 1;
    };
    let records: Vec<serde_json::Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    if args.json {
        println!(
            "{}",
            serde_json::json!({"run": run_dir.file_name().map(|n| n.to_string_lossy().into_owned()), "records": records})
        );
        return 0;
    }
    println!("run: {}\n", run_dir.display());
    let mut rows = Vec::new();
    for rec in &records {
        if rec["kind"] == "timing" {
            let cmd = rec["cmd"].as_str().unwrap_or("?");
            let clocks = &rec["clocks"];
            rows.push((
                cmd.to_string(),
                clocks["observe"].as_f64(),
                clocks["transport"].as_f64(),
                clocks["infer"].as_f64(),
                clocks["dispatch"].as_f64(),
                clocks["app_response"].as_f64(),
                clocks["feedback"].as_f64(),
                rec["total_ms"].as_f64(),
            ));
        }
    }
    if rows.is_empty() {
        println!(
            "no timing records in this run (commands: {})",
            records.iter().filter(|r| r["kind"] == "command").count()
        );
        return 0;
    }
    println!(
        "{:<28} {:>8} {:>9} {:>8} {:>8} {:>7} {:>8} {:>8}",
        "command", "observe", "transport", "infer", "dispatch", "app", "feedback", "total"
    );
    for r in &rows {
        let cell = |v: Option<f64>| v.map(|x| format!("{x:.1}")).unwrap_or_else(|| "-".into());
        println!(
            "{:<28} {:>8} {:>9} {:>8} {:>8} {:>7} {:>8} {:>8}",
            truncate(&r.0, 28),
            cell(r.1),
            cell(r.2),
            cell(r.3),
            cell(r.4),
            cell(r.5),
            cell(r.6),
            cell(r.7)
        );
    }
    let mut totals: Vec<f64> = rows.iter().filter_map(|r| r.7).collect();
    if !totals.is_empty() {
        totals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let med = totals[totals.len() / 2];
        let p95 = totals[((totals.len() as f64 - 1.0) * 0.95).round() as usize % totals.len()];
        println!(
            "\n{} commands - median {med:.1} ms, p95 {p95:.1} ms",
            totals.len()
        );
    }
    0
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n - 1).collect::<String>() + "…"
    }
}

fn bench(args: BenchArgs) -> i32 {
    println!(
        "windfall bench on {} - real measurements, n = {}\n",
        std::env::consts::OS,
        args.n
    );
    let rows = windfall_cli::bench::run(args.n.max(1));
    print!("{}", windfall_cli::bench::render(&rows));
    0
}

/// Serve MCP: stdio, or HTTP on loopback with a bearer token.
async fn mcp(args: McpArgs, config_path: Option<std::path::PathBuf>) -> i32 {
    let cfg = load_config(config_path.as_deref());
    let desktop = Arc::new(windfall_cli::desktop::LocalDesktop::new(cfg));
    let server = windfall_mcp::Mcp::new(desktop);
    match args.http {
        None => match windfall_mcp::stdio::serve(server).await {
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
            match windfall_mcp::http::serve(Arc::new(server), addr, token).await {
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
    let path = config_path.unwrap_or_else(|| std::path::PathBuf::from("windfall.toml"));
    if path.exists() {
        eprintln!("{} already exists; not overwriting", path.display());
        return 1;
    }
    let template = include_str!("../windfall.template.toml");
    match std::fs::write(&path, template) {
        Ok(()) => {
            println!("wrote {}", path.display());
            println!("next: put a key in your environment (or point planner at Ollama), then `windfall doctor`");
            0
        }
        Err(e) => {
            eprintln!("cannot write {}: {e}", path.display());
            1
        }
    }
}

fn connect_cmd(args: ConnectArgs) -> i32 {
    let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("windfall.exe"));
    if args.list || (!args.all && args.client.is_none()) {
        let clients = windfall_core::connect::detect_clients();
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
        vec![windfall_core::connect::connect_client(
            id,
            &exe,
            args.dry_run,
        )]
    } else {
        windfall_core::connect::connect_detected_clients(&exe, args.dry_run)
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
    let hardware = windfall_core::hardware::HardwareProfile::detect();
    let clients = windfall_core::connect::detect_clients();
    let local_servers = windfall_core::connect::discover_local_servers();
    let cloud_providers = windfall_core::connect::discover_cloud_providers();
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
