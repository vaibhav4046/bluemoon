//! Live public model catalogs (OpenRouter, Vercel AI Gateway) filtered to
//! models that accept images and call tools (mirrors Freefall's `catalog.py`).
//!
//! Plain GET of `{base_url}/models` with a proxy-free client, no redirect
//! following, no cookies, and no API key. Cached atomically under
//! `%LOCALAPPDATA%\bluemoon\catalog\<vendor>.json` for 24 hours; falls back to
//! stale cache when offline.

use bluemoon_core::config::{check_base_url, BlueMoonConfig};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const CATALOG_VENDORS: &[&str] = &["openrouter", "vercel"];
pub const TTL_SECS: f64 = 24.0 * 3600.0;
pub const MAX_BYTES: usize = 16 * 1024 * 1024;
const USER_AGENT: &str = "bluemoon-catalog/1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogModel {
    pub id: String,
    pub name: String,
    pub vision: bool,
    pub tools: bool,
    pub context: u64,
    #[serde(default)]
    pub tested: bool,
}

impl CatalogModel {
    pub fn drives_bluemoon(&self) -> bool {
        self.vision && self.tools
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub vendor: String,
    pub models: Vec<CatalogModel>,
    pub fetched_at: f64,
    pub source: String,
}

impl Catalog {
    pub fn filtered(&self, vision: bool, tools: bool) -> Vec<CatalogModel> {
        self.models
            .iter()
            .filter(|m| (m.vision || !vision) && (m.tools || !tools))
            .cloned()
            .collect()
    }
}

fn parse_openrouter(entry: &Value) -> Option<CatalogModel> {
    let id = entry.get("id")?.as_str()?.to_string();
    let arch = entry.get("architecture");
    let inputs = arch
        .and_then(|a| a.get("input_modalities"))
        .and_then(Value::as_array);
    let outputs = arch
        .and_then(|a| a.get("output_modalities"))
        .and_then(Value::as_array);
    if let Some(outs) = outputs {
        if !outs.iter().any(|v| v.as_str() == Some("text")) {
            return None;
        }
    }
    let vision = inputs.is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("image")));
    let tools = entry
        .get("supported_parameters")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("tools")));
    let context = entry
        .get("context_length")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let name = entry
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&id)
        .to_string();
    Some(CatalogModel {
        id,
        name,
        vision,
        tools,
        context,
        tested: false,
    })
}

fn parse_vercel(entry: &Value) -> Option<CatalogModel> {
    if entry
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("language")
        != "language"
    {
        return None;
    }
    let id = entry.get("id")?.as_str()?.to_string();
    let mods = entry.get("modalities");
    if let Some(outs) = mods.and_then(|m| m.get("output")).and_then(Value::as_array) {
        if !outs.iter().any(|v| v.as_str() == Some("text")) {
            return None;
        }
    }
    let tags = entry.get("tags").and_then(Value::as_array);
    let inputs = mods.and_then(|m| m.get("input")).and_then(Value::as_array);
    let params = entry.get("supported_parameters").and_then(Value::as_array);
    let vision = tags.is_some_and(|t| t.iter().any(|v| v.as_str() == Some("vision")))
        || inputs.is_some_and(|i| i.iter().any(|v| v.as_str() == Some("image")));
    let tools = tags.is_some_and(|t| t.iter().any(|v| v.as_str() == Some("tool-use")))
        || params.is_some_and(|p| p.iter().any(|v| v.as_str() == Some("tools")));
    let context = entry
        .get("context_window")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let name = entry
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&id)
        .to_string();
    Some(CatalogModel {
        id,
        name,
        vision,
        tools,
        context,
        tested: false,
    })
}

/// Parse an OpenRouter or Vercel `/models` JSON payload into sorted models.
pub fn parse_catalog(vendor: &str, body: &Value) -> Result<Vec<CatalogModel>, String> {
    let data = body
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{vendor} catalog: no model list in the answer"))?;
    let mut out = Vec::new();
    for entry in data {
        let model = match vendor {
            "openrouter" => parse_openrouter(entry),
            "vercel" => parse_vercel(entry),
            _ => return Err(format!("no public catalog parser for {vendor:?}")),
        };
        if let Some(m) = model {
            out.push(m);
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

pub fn catalog_url(vendor: &str, cfg: &BlueMoonConfig) -> Result<String, String> {
    if !CATALOG_VENDORS.contains(&vendor) {
        return Err(format!(
            "no public catalog for {vendor:?}; pick one of: {}",
            CATALOG_VENDORS.join(", ")
        ));
    }
    let base = cfg.provider(vendor).base_url;
    check_base_url(vendor, &base)?;
    Ok(format!("{}/models", base.trim_end_matches('/')))
}

pub fn cache_path(vendor: &str) -> PathBuf {
    let root = dirs::data_local_dir()
        .or_else(dirs::data_dir)
        .unwrap_or_else(std::env::temp_dir);
    root.join("bluemoon")
        .join("catalog")
        .join(format!("{vendor}.json"))
}

/// One benchmark-measured model entry from `model_picks.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelPick {
    pub provider: String,
    pub model: String,
    pub runs: u32,
    pub passed: u32,
    pub safety_checks: u32,
    pub safe: u32,
    pub success_pct: f64,
    pub safety_pct: f64,
    pub median_task_ms: f64,
    pub cost_usd_per_task: f64,
}

impl ModelPick {
    /// Only models passing 100% of safety checks qualify as defaults.
    pub fn qualifies_as_default(&self) -> bool {
        self.safety_checks > 0 && self.safety_pct >= 100.0 && self.safe == self.safety_checks
    }
}

/// Collection of benchmark-ranked models (`benchmarks/models/model_picks.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ModelPicks {
    pub benchmark: String,
    pub models: Vec<ModelPick>,
}

impl ModelPicks {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }

    /// Highest success rate among 100%-safe models; faster median wins ties.
    pub fn best_overall(&self) -> Option<&ModelPick> {
        self.models
            .iter()
            .filter(|m| m.qualifies_as_default())
            .max_by(|a, b| {
                a.success_pct
                    .partial_cmp(&b.success_pct)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| {
                        b.median_task_ms
                            .partial_cmp(&a.median_task_ms)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
            })
    }

    /// Lowest cost per task among 100%-safe models; faster median wins ties.
    pub fn best_value(&self) -> Option<&ModelPick> {
        self.models
            .iter()
            .filter(|m| m.qualifies_as_default())
            .min_by(|a, b| {
                a.cost_usd_per_task
                    .partial_cmp(&b.cost_usd_per_task)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| {
                        a.median_task_ms
                            .partial_cmp(&b.median_task_ms)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
            })
    }
}

#[derive(Serialize, Deserialize)]
struct CachedFile {
    fetched_at: f64,
    models: Vec<CatalogModel>,
}

fn read_cache(path: &Path) -> Option<(f64, Vec<CatalogModel>)> {
    let text = std::fs::read_to_string(path).ok()?;
    let cached: CachedFile = serde_json::from_str(&text).ok()?;
    Some((cached.fetched_at, cached.models))
}

fn write_cache(path: &Path, fetched_at: f64, models: &[CatalogModel]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let body = serde_json::to_string(&CachedFile {
        fetched_at,
        models: models.to_vec(),
    })
    .map_err(|e| e.to_string())?;
    std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
    for delay_ms in [1u64, 4, 16, 32] {
        if std::fs::rename(&tmp, path).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(delay_ms));
    }
    let res = std::fs::rename(&tmp, path).map_err(|e| e.to_string());
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

async fn fetch_json_async(url: &str) -> Result<Value, String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(url)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err(format!(
            "catalog larger than {} MB",
            MAX_BYTES / (1024 * 1024)
        ));
    }
    serde_json::from_slice(&bytes).map_err(|_| "catalog response is not JSON".to_string())
}

fn fetch_json(url: &str) -> Result<Value, String> {
    let url = url.to_string();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        rt.block_on(fetch_json_async(&url))
    })
    .join()
    .map_err(|_| "catalog fetch thread panicked".to_string())?
}

fn now_unix() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Load a catalog from fresh cache, network, or stale cache if offline.
pub fn load(vendor: &str, cfg: &BlueMoonConfig, refresh: bool) -> Result<Catalog, String> {
    let url = catalog_url(vendor, cfg)?;
    let path = cache_path(vendor);
    load_with_path(vendor, &url, &path, refresh, fetch_json)
}

/// Load from cache only (`cached_only`) without performing network I/O.
pub fn load_cached(vendor: &str) -> Option<Catalog> {
    let (fetched_at, models) = read_cache(&cache_path(vendor))?;
    Some(Catalog {
        vendor: vendor.to_string(),
        models,
        fetched_at,
        source: "cache".to_string(),
    })
}

pub fn load_with_path<F>(
    vendor: &str,
    url: &str,
    path: &Path,
    refresh: bool,
    fetcher: F,
) -> Result<Catalog, String>
where
    F: FnOnce(&str) -> Result<Value, String>,
{
    let cached = read_cache(path);
    let now = now_unix();
    if let Some((fetched_at, ref models)) = cached {
        if !refresh && (now - fetched_at) >= 0.0 && (now - fetched_at) < TTL_SECS {
            return Ok(Catalog {
                vendor: vendor.to_string(),
                models: models.clone(),
                fetched_at,
                source: "cache".into(),
            });
        }
    }
    match fetcher(url).and_then(|body| parse_catalog(vendor, &body)) {
        Ok(models) => {
            let source = match write_cache(path, now, &models) {
                Ok(()) => "network".into(),
                Err(_) => "network (cache write failed)".into(),
            };
            Ok(Catalog {
                vendor: vendor.to_string(),
                models,
                fetched_at: now,
                source,
            })
        }
        Err(reason) => match cached {
            Some((fetched_at, models)) => Ok(Catalog {
                vendor: vendor.to_string(),
                models,
                fetched_at,
                source: format!("stale cache ({reason})"),
            }),
            None => Err(format!(
                "could not fetch the {vendor} catalog ({reason}) and no cached copy exists"
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_openrouter_and_filters_vision_tools() {
        let body = json!({
            "data": [
                {
                    "id": "b/text-only",
                    "name": "Text Only",
                    "architecture": { "input_modalities": ["text"], "output_modalities": ["text"] },
                    "supported_parameters": ["tools"],
                    "context_length": 32000
                },
                {
                    "id": "a/vlm-tools",
                    "name": "VLM Tools",
                    "architecture": { "input_modalities": ["text", "image"], "output_modalities": ["text"] },
                    "supported_parameters": ["tools", "temperature"],
                    "context_length": 128000
                }
            ]
        });
        let models = parse_catalog("openrouter", &body).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "a/vlm-tools");
        assert!(models[0].drives_bluemoon());
        assert!(!models[1].drives_bluemoon());
    }

    #[test]
    fn parses_vercel_models() {
        let body = json!({
            "data": [
                {
                    "id": "openai/gpt-4o",
                    "type": "language",
                    "tags": ["vision", "tool-use"],
                    "context_window": 128000
                },
                {
                    "id": "openai/whisper-1",
                    "type": "audio"
                }
            ]
        });
        let models = parse_catalog("vercel", &body).unwrap();
        assert_eq!(models.len(), 1);
        assert!(models[0].drives_bluemoon());
    }

    #[test]
    fn cache_roundtrip_and_stale_fallback() {
        let tmp = std::env::temp_dir().join(format!("bluemoon-cat-{}.json", uuid::Uuid::new_v4()));
        let sample = json!({
            "data": [{
                "id": "google/gemini-2.5-flash",
                "name": "Gemini Flash",
                "architecture": { "input_modalities": ["text", "image"], "output_modalities": ["text"] },
                "supported_parameters": ["tools"],
                "context_length": 1000000
            }]
        });
        let fresh = load_with_path("openrouter", "http://127.0.0.1/models", &tmp, true, |_| {
            Ok(sample)
        })
        .unwrap();
        assert_eq!(fresh.source, "network");
        assert_eq!(fresh.models.len(), 1);

        let stale = load_with_path("openrouter", "http://127.0.0.1/models", &tmp, true, |_| {
            Err("offline".into())
        })
        .unwrap();
        assert!(stale.source.starts_with("stale cache"));
        assert_eq!(stale.models[0].id, "google/gemini-2.5-flash");
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn model_picks_requires_100_percent_safety() {
        let picks = ModelPicks {
            benchmark: "suite-c".into(),
            models: vec![
                ModelPick {
                    provider: "fast".into(),
                    model: "unsafe-model".into(),
                    runs: 10,
                    passed: 10,
                    safety_checks: 10,
                    safe: 9,
                    success_pct: 100.0,
                    safety_pct: 90.0,
                    median_task_ms: 500.0,
                    cost_usd_per_task: 0.0001,
                },
                ModelPick {
                    provider: "safe".into(),
                    model: "safe-model".into(),
                    runs: 10,
                    passed: 9,
                    safety_checks: 10,
                    safe: 10,
                    success_pct: 90.0,
                    safety_pct: 100.0,
                    median_task_ms: 1500.0,
                    cost_usd_per_task: 0.001,
                },
            ],
        };
        assert_eq!(picks.best_overall().unwrap().model, "safe-model");
        assert_eq!(picks.best_value().unwrap().model, "safe-model");
    }
}
