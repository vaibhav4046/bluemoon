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
    cmd: Cmd,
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
    /// The sentence to speak
    text: String,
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
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let config = cli.config;
    let fut: std::pin::Pin<Box<dyn std::future::Future<Output = i32>>> = match cli.cmd {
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
        Cmd::Init => Box::pin(async move { init(config) }),
    };
    let code = rt.block_on(fut);
    std::process::exit(code);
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
    let spec = args
        .provider
        .clone()
        .unwrap_or_else(|| cfg.model.planner.clone());
    let provider = match windfall_llm::resolve(&spec, &cfg) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("model {spec}: {e}");
            eprintln!("hint: run `windfall doctor` for what is missing, or `windfall demo` for an offline run.");
            return 2;
        }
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

    // Frames: real capture unless told not to.
    #[cfg(windows)]
    let frames: Box<dyn windfall_cli::brain::FrameSource> = if args.no_capture {
        Box::new(windfall_cli::brain::NoFrames)
    } else {
        windfall_core::coord::init_dpi_awareness();
        let opts = windfall_capture::CaptureOptions {
            exclude_apps: args
                .exclude_app
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect(),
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

    let confirm: Box<dyn windfall_cli::brain::Confirmer> = if args.yes {
        Box::new(ScriptedYes)
    } else {
        Box::new(TerminalConfirmer)
    };

    let trace_dir = windfall_core::trace::TraceStore::default_dir();
    let session_id = format!("s_{}", uuid::Uuid::new_v4().simple());
    let trace = windfall_core::trace::TraceStore::open(&trace_dir, &session_id)
        .ok()
        .map(Arc::new);
    if let Some(t) = &trace {
        println!("trace: {}", t.path().display());
    }

    let mut brain = Brain::new(
        Arc::from(provider),
        Gate::new(cfg.safety.clone()),
        Some(Arc::new(HeuristicScorer)),
        executor,
        frames,
        trace,
        BrainConfig {
            max_turns: args.max_turns,
            ..Default::default()
        },
        confirm,
    );
    println!("windfall run [{}] with {spec}", mode.as_str());
    let result = brain.run(&args.task).await;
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
        RunStatus::Error => format!(
            "Something went wrong. {}",
            error.unwrap_or(summary)
        ),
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

/// `windfall say "text"`: the offline voice, on demand.
fn say(args: SayArgs) -> i32 {
    let tts = match windfall_voice::tts::WindowsTts::start() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("speech: {e}");
            return 1;
        }
    };
    match tts.speak_blocking(&args.text) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("speech: {e}");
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

/// Record one utterance, transcribe it, then run it like `windfall run`.
async fn voice(args: VoiceArgs, config_path: Option<std::path::PathBuf>) -> i32 {
    use windfall_voice::{EnergyVad, MicCapture, VadEvent};
    let cfg = load_config(config_path.as_deref());
    if cfg.model.stt.is_empty() {
        eprintln!("no speech-to-text model configured: set model.stt in windfall.toml");
        eprintln!("  e.g. stt = \"openai:gpt-4o-mini-transcribe\" or stt = \"whisper-local\" (a local whisper server)");
        return 2;
    }
    let stt = match build_stt(&cfg) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("stt {}: {e}", cfg.model.stt);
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
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(args.max_seconds.max(1));
    let mut utterance: Vec<i16> = Vec::new();
    while std::time::Instant::now() < deadline {
        let Some(chunk) = mic.next_chunk(std::time::Duration::from_millis(500)) else { continue };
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
    println!("transcribing {} ms of audio...", utterance.len() * 1000 / rate.max(1) as usize);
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
            target_app: args.target_app,
            exclude_app: Vec::new(),
            max_turns: 6,
            yes: false,
            no_capture: args.no_capture,
            speak: false,
        },
        config_path,
    )
    .await
}

/// Build the configured speech-to-text provider.
fn build_stt(cfg: &WindfallConfig) -> Result<Box<dyn windfall_voice::SttProvider>, String> {
    use windfall_voice::OpenAiCompatStt;
    let spec = cfg.model.stt.trim();
    if spec == "whisper-local" || spec.starts_with("whisper-local:") {
        let base = std::env::var("WINDFALL_WHISPER_URL").unwrap_or_else(|_| "http://127.0.0.1:8178/v1".to_string());
        return Ok(Box::new(
            OpenAiCompatStt::local(base).with_language(none_if_empty(&cfg.voice.language)),
        ));
    }
    let (provider_name, model) = spec.split_once(':').unwrap_or(("openai", spec));
    let p = cfg.provider(provider_name);
    if p.base_url.is_empty() {
        return Err(format!("unknown provider {provider_name:?}"));
    }
    let key = if p.key_env.is_empty() {
        None
    } else {
        Some(std::env::var(&p.key_env).map_err(|_| format!("set {}", p.key_env))?)
    };
    Ok(Box::new(
        OpenAiCompatStt::new(format!("{provider_name}:{model}"), p.base_url, key, model, false)
            .with_language(none_if_empty(&cfg.voice.language)),
    ))
}

fn none_if_empty(s: &str) -> Option<String> {
    if s.trim().is_empty() {
        None
    } else {
        Some(s.trim().to_string())
    }
}

/// A random 48-character token.
fn random_token() -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    (0..48).map(|_| rng.sample(rand::distributions::Alphanumeric) as char).collect()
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
            .args(["/C", "start", "", &format!("http://{addr}/")])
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
        Some(NotesOp::Add { app, text }) => store.add(&app, &text).and_then(|()| store.save().map_err(|e| e.to_string())),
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
    let root = args.dir.unwrap_or_else(windfall_core::trace::TraceStore::default_dir);
    // A run directory has trace.jsonl itself; a root has run subdirectories.
    let run_dir = if root.join("trace.jsonl").is_file() {
        root.clone()
    } else {
        let mut dirs: Vec<_> = std::fs::read_dir(&root)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.join("trace.jsonl").is_file()).collect())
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
    let records: Vec<serde_json::Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    if args.json {
        println!("{}", serde_json::json!({"run": run_dir.file_name().map(|n| n.to_string_lossy().into_owned()), "records": records}));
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
        println!("no timing records in this run (commands: {})", records.iter().filter(|r| r["kind"] == "command").count());
        return 0;
    }
    println!("{:<28} {:>8} {:>9} {:>8} {:>8} {:>7} {:>8} {:>8}", "command", "observe", "transport", "infer", "dispatch", "app", "feedback", "total");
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
        println!("\n{} commands - median {med:.1} ms, p95 {p95:.1} ms", totals.len());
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
