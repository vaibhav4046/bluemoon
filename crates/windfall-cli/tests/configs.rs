//! Guard tests for the two configs we ship: the starter template written by
//! `windfall init` and the annotated example with its five ready presets.
//!
//! Pure string parsing through the real `WindfallConfig::parse`: no filesystem,
//! no environment, no network.

use windfall_core::config::{RoutingMode, WindfallConfig};

const TEMPLATE: &str = include_str!("../windfall.template.toml");
const EXAMPLE: &str = include_str!("../../../windfall.example.toml");

#[test]
fn template_parses_with_current_defaults() {
    let cfg = WindfallConfig::parse(TEMPLATE).expect("windfall.template.toml must parse");
    assert_eq!(cfg.model.planner, "ollama:qwen2.5-vl");
    assert_eq!(cfg.model.decider, "local");
    assert_eq!(cfg.model.stt, "native");
    assert_eq!(cfg.model.routing, RoutingMode::Dual);
    assert!(cfg.safety.confirm_risky);
    assert!(cfg.safety.block_destructive);
    assert_eq!(cfg.capture.max_edge, 1280);
    assert_eq!(cfg.server.bind, "127.0.0.1:8765");
}

#[test]
fn example_config_parses_with_current_fields() {
    let cfg = WindfallConfig::parse(EXAMPLE).expect("windfall.example.toml must parse");
    assert_eq!(cfg.model.planner, "ollama:qwen2.5-vl");
    assert_eq!(cfg.model.decider, "local");
    assert_eq!(cfg.model.stt, "native");
    assert_eq!(cfg.model.routing, RoutingMode::Dual);
    assert_eq!(cfg.model.coordinate_space, "auto");
    assert_eq!(cfg.model.codex_effort, "low");
    assert!(!cfg.model.dexter_allow_cleartext);
    assert!(cfg.safety.confirm_risky);
    assert_eq!(cfg.capture.max_edge, 1280);
    assert_eq!(cfg.voice.push_to_talk, "ctrl+space");
    assert_eq!(cfg.provider("openrouter").key_env, "OPENROUTER_API_KEY");
}

/// Uncomment every `# PRESET ...` block so each can be parsed on its own.
fn preset_blocks(example: &str) -> Vec<(String, String)> {
    let mut blocks = Vec::new();
    let mut name: Option<String> = None;
    let mut body = String::new();
    for line in example.lines() {
        if let Some(rest) = line.strip_prefix("# PRESET ") {
            if let Some(prev) = name.take() {
                blocks.push((prev, std::mem::take(&mut body)));
            }
            name = Some(rest.trim().to_string());
        } else if name.is_some() {
            if line.starts_with("# ----") {
                blocks.push((name.take().unwrap(), std::mem::take(&mut body)));
            } else if let Some(rest) = line.strip_prefix("# ") {
                body.push_str(rest);
                body.push('\n');
            } else if line == "#" {
                body.push('\n');
            }
        }
    }
    if let Some(prev) = name.take() {
        blocks.push((prev, body));
    }
    blocks
}

#[test]
fn every_example_preset_parses() {
    let blocks = preset_blocks(EXAMPLE);
    assert_eq!(
        blocks.len(),
        6,
        "expected six presets in windfall.example.toml, got {:?}",
        blocks.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>()
    );

    let expected = [
        ("openrouter:anthropic/claude-sonnet-4.6", RoutingMode::Dual),
        ("llama-cpp:qwen2.5-vl-7b", RoutingMode::Single),
        ("ollama:qwen2.5-vl", RoutingMode::HybridLocal),
        ("fake:demo", RoutingMode::Single),
        ("headroom:anthropic/claude-sonnet-4.6", RoutingMode::Single),
        ("ollama:gemma3:4b", RoutingMode::Single),
    ];
    for ((name, body), (planner, routing)) in blocks.iter().zip(expected) {
        let cfg = WindfallConfig::parse(body)
            .unwrap_or_else(|e| panic!("preset {name} failed to parse: {e}\n{body}"));
        assert_eq!(cfg.model.planner, planner, "preset {name}");
        assert_eq!(cfg.model.routing, routing, "preset {name}");
        // Presets inherit the safe defaults for capture and safety.
        assert!(cfg.safety.confirm_risky, "preset {name}");
        assert_eq!(cfg.capture.max_edge, 1280, "preset {name}");
    }

    // Spot-check the role wiring the presets are documented to deliver.
    assert!(blocks[0].1.contains(r#"decider = "openai:gpt-4.1-mini""#));
    assert!(blocks[1].1.contains("max_tokens = 512"));
    assert!(blocks[2]
        .1
        .contains(r#"fallback_models = ["openrouter:anthropic/claude-sonnet-4.6"]"#));
    assert!(blocks[3].1.contains(r#"planner = "fake:demo""#));
    assert!(blocks[4]
        .1
        .contains(r#"planner = "headroom:anthropic/claude-sonnet-4.6""#));
    assert!(blocks[5].1.contains(r#"planner = "ollama:gemma3:4b""#));
}
