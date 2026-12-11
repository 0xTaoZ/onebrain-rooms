//! What a member can choose on this machine: the models each coding CLI offers
//! the signed-in account and the thinking-effort levels each model accepts.
//!
//! Everything is read from files the CLIs already keep locally, so building
//! the catalog makes no network request and spends no tokens:
//! - Codex: `~/.codex/models_cache.json`, the per-account list Codex downloads
//!   (visibility, priority, display name, supported reasoning levels).
//! - Claude Code: its documented aliases plus `additionalModelOptionsCache`
//!   from `~/.claude.json` (only that key is read; account fields are ignored).
//! - Gemini CLI: the model constants compiled into the installed CLI.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use ts_rs::TS;

use crate::executors::codex::ReasoningEffort as CodexReasoningEffort;

/// Effort levels accepted by `claude --effort`.
pub const CLAUDE_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
/// Effort names the Gemini executor turns into a thinking budget.
pub const GEMINI_EFFORTS: &[&str] = &["low", "medium", "high", "max"];
/// Effort levels accepted by `agy --effort`.
pub const ANTIGRAVITY_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct ModelChoice {
    pub id: String,
    pub label: String,
    /// Effort levels this model accepts; empty when the CLI has no effort setting.
    pub efforts: Vec<String>,
    /// The CLI's own default effort for this model, when it publishes one.
    pub default_effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct ModelPreset {
    pub model: String,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct ModelCatalog {
    pub runner: String,
    pub models: Vec<ModelChoice>,
    /// Runner-level thinking-effort options, even when no model list was discovered yet.
    #[serde(default)]
    pub supported_efforts: Vec<String>,
    /// Where the list was read from, so the UI can say so.
    pub source: String,
    /// Cheapest setup that is still good for everyday work.
    pub value: Option<ModelPreset>,
    /// Strongest setup, for hard problems.
    pub strongest: Option<ModelPreset>,
}

fn choice(id: &str, label: &str, efforts: &[&str], default_effort: Option<&str>) -> ModelChoice {
    ModelChoice {
        id: id.to_string(),
        label: label.to_string(),
        efforts: efforts.iter().map(|e| e.to_string()).collect(),
        default_effort: default_effort.map(str::to_string),
    }
}

fn preset(model: &str, effort: Option<&str>) -> ModelPreset {
    ModelPreset {
        model: model.to_string(),
        effort: effort.map(str::to_string),
    }
}

/// True when `effort` is a value the given runner turns into a real CLI setting.
/// Values that would be dropped silently are rejected here instead.
pub fn effort_is_supported(runner: &str, effort: &str) -> bool {
    let effort = effort.trim().to_ascii_lowercase();
    match runner {
        "CLAUDE_CODE" => CLAUDE_EFFORTS.contains(&effort.as_str()),
        "ANTIGRAVITY" => ANTIGRAVITY_EFFORTS.contains(&effort.as_str()),
        "CODEX" => {
            serde_json::from_value::<CodexReasoningEffort>(Value::String(effort.clone())).is_ok()
        }
        "GEMINI" => {
            GEMINI_EFFORTS.contains(&effort.as_str())
                || matches!(effort.as_str(), "off" | "none" | "xhigh")
                || effort.parse::<u32>().is_ok()
        }
        "QWEN_CODE" | "KIMI_CODE" | "OPENCODE" | "DROID" => !effort.is_empty(),
        _ => false,
    }
}

/// Supported thinking effort options for a given runner, when applicable.
pub fn supported_efforts_for(runner: &str) -> &'static [&'static str] {
    match runner {
        "CLAUDE_CODE" => CLAUDE_EFFORTS,
        "ANTIGRAVITY" => ANTIGRAVITY_EFFORTS,
        "GEMINI" => GEMINI_EFFORTS,
        _ => &[],
    }
}

// ---------------------------------------------------------------- Codex

/// Visible Codex models in the order Codex itself lists them.
pub fn codex_models_from_cache(cache: &Value) -> Vec<ModelChoice> {
    let Some(items) = cache.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut rows: Vec<(i64, ModelChoice)> = items
        .iter()
        .filter_map(|item| {
            let slug = item.get("slug")?.as_str()?.trim();
            if slug.is_empty() {
                return None;
            }
            let visible = item
                .get("visibility")
                .and_then(Value::as_str)
                .is_none_or(|v| v == "list");
            if !visible {
                return None;
            }
            let efforts: Vec<String> = item
                .get("supported_reasoning_levels")
                .and_then(Value::as_array)
                .map(|levels| {
                    levels
                        .iter()
                        .filter_map(|level| level.get("effort")?.as_str())
                        .filter(|effort| effort_is_supported("CODEX", effort))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let default_effort = item
                .get("default_reasoning_level")
                .and_then(Value::as_str)
                .filter(|effort| effort_is_supported("CODEX", effort))
                .map(str::to_string);
            let label = item
                .get("display_name")
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(slug);
            let priority = item
                .get("priority")
                .and_then(Value::as_i64)
                .unwrap_or(i64::MAX);
            Some((
                priority,
                ModelChoice {
                    id: slug.to_string(),
                    label: label.to_string(),
                    efforts,
                    default_effort,
                },
            ))
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
    let mut seen = BTreeSet::new();
    rows.into_iter()
        .map(|(_, row)| row)
        .filter(|row| seen.insert(row.id.clone()))
        .collect()
}

fn codex_presets(models: &[ModelChoice]) -> (Option<ModelPreset>, Option<ModelPreset>) {
    let Some(first) = models.first() else {
        return (None, None);
    };
    let value = preset(&first.id, first.default_effort.as_deref());
    let strongest_effort = ["high", "xhigh"]
        .into_iter()
        .find(|effort| first.efforts.iter().any(|e| e == effort));
    (Some(value), Some(preset(&first.id, strongest_effort)))
}

pub fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))
}

pub fn codex_catalog_from(cache: Option<&Value>) -> Option<ModelCatalog> {
    let models = codex_models_from_cache(cache?);
    if models.is_empty() {
        return None;
    }
    let (value, strongest) = codex_presets(&models);
    let mut supported_efforts = Vec::new();
    for model in &models {
        for effort in &model.efforts {
            if !supported_efforts.contains(effort) {
                supported_efforts.push(effort.clone());
            }
        }
    }
    Some(ModelCatalog {
        runner: "CODEX".to_string(),
        models,
        supported_efforts,
        source: "~/.codex/models_cache.json".to_string(),
        value,
        strongest,
    })
}

// ---------------------------------------------------------------- Claude Code

fn parse_claude_version_key(id: &str) -> (u8, u32, u32, String, String) {
    let base = id.split('[').next().unwrap_or(id);
    let trimmed = base.strip_prefix("claude-").unwrap_or(base);
    let mut parts = trimmed.split('-');
    let family = parts.next().unwrap_or("");
    let family_rank = match family {
        "opus" => 0,
        "sonnet" => 1,
        "haiku" => 2,
        "fable" => 3,
        "mythos" => 4,
        _ => 5,
    };
    let rest: Vec<&str> = parts.collect();
    let major = rest
        .first()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let mut minor = 0u32;
    let mut suffix_parts = Vec::new();
    for (idx, token) in rest.iter().enumerate() {
        if idx == 0 && major > 0 {
            continue;
        }
        if idx == 1
            && token.len() <= 2
            && let Ok(m) = token.parse::<u32>()
        {
            minor = m;
            continue;
        }
        suffix_parts.push(*token);
    }
    (
        family_rank,
        major,
        minor,
        suffix_parts.join("-"),
        id.to_string(),
    )
}

/// Human-friendly label for exact Claude model IDs (e.g. `claude-opus-4-6` -> `Opus 4.6`).
pub fn format_claude_model_label(id: &str) -> String {
    let (main, bracket) = match id.split_once('[') {
        Some((prefix, rest)) => (prefix, Some(format!("[{rest}"))),
        None => (id, None),
    };
    let Some(trimmed) = main.strip_prefix("claude-") else {
        return id.to_string();
    };
    let mut parts = trimmed.split('-').collect::<Vec<_>>();
    if parts.is_empty() {
        return id.to_string();
    }
    let family = parts.remove(0);
    let mut chars = family.chars();
    let family_cap = match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => family.to_string(),
    };

    let mut version_parts = Vec::new();
    let mut tail = Vec::new();
    for part in parts {
        if tail.is_empty()
            && !part.is_empty()
            && part.len() <= 2
            && part.chars().all(|c| c.is_ascii_digit())
        {
            version_parts.push(part);
        } else {
            tail.push(part);
        }
    }

    let mut out = family_cap;
    if !version_parts.is_empty() {
        out.push(' ');
        out.push_str(&version_parts.join("."));
    }
    if !tail.is_empty() {
        let joined = tail.join("-");
        if joined.len() == 8 && joined.chars().all(|c| c.is_ascii_digit()) {
            out.push_str(&format!(
                " ({}-{}-{})",
                &joined[0..4],
                &joined[4..6],
                &joined[6..8]
            ));
        } else {
            out.push_str(&format!(" ({joined})"));
        }
    }
    if let Some(b) = bracket {
        out.push(' ');
        out.push_str(&b);
    }
    out
}

/// Claude Code aliases plus exact versioned models from local cache, settings, and sessions.
pub fn claude_models(claude_json: Option<&Value>) -> Vec<ModelChoice> {
    claude_models_from_sources(claude_json, None, &[])
}

pub fn claude_models_from_sources(
    claude_json: Option<&Value>,
    settings_model: Option<&str>,
    recent_models: &[String],
) -> Vec<ModelChoice> {
    let mut models = vec![
        choice("opus", "Opus", CLAUDE_EFFORTS, None),
        choice("sonnet", "Sonnet", CLAUDE_EFFORTS, None),
        choice("haiku", "Haiku", CLAUDE_EFFORTS, None),
    ];
    let mut seen: BTreeSet<String> = models.iter().map(|m| m.id.clone()).collect();
    let mut versioned: Vec<ModelChoice> = Vec::new();

    let extras = claude_json
        .and_then(|value| value.get("additionalModelOptionsCache"))
        .and_then(Value::as_array);
    for extra in extras.into_iter().flatten() {
        let Some(id) = extra.get("value").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if id.is_empty() || !seen.insert(id.to_string()) {
            continue;
        }
        let label = extra
            .get("label")
            .and_then(Value::as_str)
            .filter(|label| !label.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format_claude_model_label(id));
        versioned.push(choice(id, &label, CLAUDE_EFFORTS, None));
    }

    if let Some(costs) = claude_json
        .and_then(|value| value.get("additionalModelCostsCache"))
        .and_then(Value::as_object)
    {
        for id in costs.keys() {
            let clean = id.trim();
            if clean.starts_with("claude-") && seen.insert(clean.to_string()) {
                versioned.push(choice(
                    clean,
                    &format_claude_model_label(clean),
                    CLAUDE_EFFORTS,
                    None,
                ));
            }
        }
    }

    for candidate in settings_model
        .into_iter()
        .chain(recent_models.iter().map(String::as_str))
    {
        let clean = candidate.trim();
        if !clean.is_empty()
            && !matches!(clean, "default" | "best")
            && seen.insert(clean.to_string())
        {
            versioned.push(choice(
                clean,
                &format_claude_model_label(clean),
                CLAUDE_EFFORTS,
                None,
            ));
        }
    }

    versioned.sort_by(|a, b| {
        let (fa, maja, mina, sa, ida) = parse_claude_version_key(&a.id);
        let (fb, majb, minb, sb, idb) = parse_claude_version_key(&b.id);
        fa.cmp(&fb)
            .then_with(|| majb.cmp(&maja))
            .then_with(|| minb.cmp(&mina))
            .then_with(|| sb.cmp(&sa))
            .then_with(|| ida.cmp(&idb))
    });
    models.extend(versioned);
    models
}

pub fn claude_config_file() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        let primary = PathBuf::from(&dir).join(".claude.json");
        if primary.is_file() {
            return Some(primary);
        }
    }
    let home = dirs::home_dir()?;
    let primary = home.join(".claude.json");
    if primary.is_file() {
        return Some(primary);
    }
    let secondary = home.join(".claude").join(".claude.json");
    secondary.is_file().then_some(secondary)
}

fn claude_settings_model() -> Option<String> {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))?;
    let val = read_json(&dir.join("settings.json"))?;
    val.get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn claude_recent_session_models() -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let Some(projects_dir) = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(|d| PathBuf::from(d).join("projects"))
        .or_else(|| dirs::home_dir().map(|h| h.join(".claude/projects")))
    else {
        return Vec::new();
    };
    let Ok(projects) = std::fs::read_dir(&projects_dir) else {
        return Vec::new();
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for proj in projects.flatten() {
        let Ok(entries) = std::fs::read_dir(proj.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension().and_then(|e| e.to_str()) == Some("jsonl")
                && let Ok(mtime) = entry.metadata().and_then(|m| m.modified())
            {
                files.push((mtime, p));
            }
        }
    }
    files.sort_by_key(|(mtime, _)| std::cmp::Reverse(*mtime));
    files.truncate(12);

    let mut found = BTreeSet::new();
    for (_, path) in files {
        let Ok(mut fh) = std::fs::File::open(&path) else {
            continue;
        };
        let len = fh.metadata().map(|m| m.len()).unwrap_or(0);
        if len > 128 * 1024 {
            let _ = fh.seek(SeekFrom::Start(len - 128 * 1024));
        }
        let mut buf = Vec::new();
        if fh.read_to_end(&mut buf).is_err() {
            continue;
        }
        let text = String::from_utf8_lossy(&buf);
        for line in text.lines() {
            if !line.contains("\"claude-") {
                continue;
            }
            if let Ok(val) = serde_json::from_str::<Value>(line.trim())
                && let Some(model) = val["message"]["model"].as_str().map(str::trim)
                && model.starts_with("claude-")
            {
                found.insert(model.to_string());
            }
        }
    }
    found.into_iter().collect()
}

pub fn claude_catalog_from(claude_json: Option<&Value>) -> ModelCatalog {
    claude_catalog_from_sources(claude_json, None, &[])
}

pub fn claude_catalog_from_sources(
    claude_json: Option<&Value>,
    settings_model: Option<&str>,
    recent_models: &[String],
) -> ModelCatalog {
    let models = claude_models_from_sources(claude_json, settings_model, recent_models);
    let newest_sonnet = models
        .iter()
        .find(|m| m.id.starts_with("claude-sonnet-"))
        .map(|m| m.id.as_str())
        .unwrap_or("sonnet");
    let newest_opus = models
        .iter()
        .find(|m| m.id.starts_with("claude-opus-"))
        .map(|m| m.id.as_str())
        .unwrap_or("opus");
    ModelCatalog {
        runner: "CLAUDE_CODE".to_string(),
        supported_efforts: CLAUDE_EFFORTS.iter().map(|e| (*e).to_string()).collect(),
        source: "Claude Code aliases and ~/.claude.json".to_string(),
        value: Some(preset(newest_sonnet, Some("medium"))),
        strongest: Some(preset(newest_opus, Some("high"))),
        models,
    }
}

// ---------------------------------------------------------------- Gemini CLI

fn gemini_label(id: &str) -> String {
    if let Some(version) = id.strip_prefix("auto-gemini-") {
        return format!("Auto (Gemini {version})");
    }
    id.to_string()
}

fn gemini_rank(id: &str) -> (u8, String) {
    let group = if id.starts_with("auto-") {
        0
    } else if id.contains("pro") {
        1
    } else if id.contains("lite") {
        3
    } else {
        2
    };
    (group, id.to_string())
}

/// Model ids compiled into a Gemini CLI bundle, e.g.
/// `PREVIEW_GEMINI_3_1_MODEL = "gemini-3.1-pro-preview"`.
pub fn gemini_models_from_source(source: &str) -> Vec<String> {
    let pattern =
        Regex::new(r#"(?:DEFAULT|PREVIEW)_GEMINI_[A-Z0-9_]*MODEL[A-Z0-9_]*\s*=\s*"([^"]+)""#)
            .expect("valid regex");
    let mut ids: BTreeSet<String> = BTreeSet::new();
    for capture in pattern.captures_iter(source) {
        let id = capture[1].trim();
        if id.is_empty()
            || id == "none"
            || id.contains("embedding")
            || id.contains("customtools")
            || !(id.starts_with("gemini-") || id.starts_with("auto-gemini-"))
        {
            continue;
        }
        ids.insert(id.to_string());
    }
    sort_gemini(ids)
}

/// Auto first, then Pro, Flash and Lite, newest version first within each.
fn sort_gemini(ids: BTreeSet<String>) -> Vec<String> {
    let mut ids: Vec<String> = ids.into_iter().collect();
    ids.sort_by_key(|id| {
        let (group, name) = gemini_rank(id);
        (group, std::cmp::Reverse(name))
    });
    ids
}

/// The bundle directory of the `gemini` found on PATH.
pub fn gemini_bundle_dir() -> Option<PathBuf> {
    let binary = which::which("gemini").ok()?;
    let resolved = std::fs::canonicalize(&binary).unwrap_or(binary);
    resolved
        .ancestors()
        .map(|dir| dir.join("bundle"))
        .find(|dir| dir.is_dir())
}

/// Read every bundle file that mentions Gemini model constants.
pub fn gemini_models_from_bundle(dir: &Path) -> Vec<String> {
    const MAX_FILE: u64 = 40 * 1024 * 1024;
    let mut found = BTreeSet::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "js") {
            continue;
        }
        if entry.metadata().map(|m| m.len() > MAX_FILE).unwrap_or(true) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if !text.contains("_GEMINI_") {
            continue;
        }
        found.extend(gemini_models_from_source(&text));
    }
    sort_gemini(found)
}

pub fn gemini_catalog_from(ids: Vec<String>) -> Option<ModelCatalog> {
    if ids.is_empty() {
        return None;
    }
    let models: Vec<ModelChoice> = ids
        .iter()
        .map(|id| ModelChoice {
            id: id.clone(),
            label: gemini_label(id),
            efforts: GEMINI_EFFORTS.iter().map(|e| e.to_string()).collect(),
            default_effort: None,
        })
        .collect();
    let value = ids
        .iter()
        .find(|id| id.starts_with("auto-"))
        .or_else(|| ids.iter().find(|id| id.contains("flash")))
        .map(|id| preset(id, None));
    let strongest = ids
        .iter()
        .find(|id| !id.starts_with("auto-") && id.contains("pro"))
        .map(|id| preset(id, Some("high")));
    Some(ModelCatalog {
        runner: "GEMINI".to_string(),
        models,
        supported_efforts: GEMINI_EFFORTS.iter().map(|e| (*e).to_string()).collect(),
        source: "installed Gemini CLI".to_string(),
        value,
        strongest,
    })
}

// ---------------------------------------------------------------- DeepSeek Harness & other CLIs

pub fn deepseek_harness_models_from_dirs(
    dsh_home: Option<&Path>,
    checkout_dir: Option<&Path>,
) -> Vec<String> {
    let model_re =
        Regex::new(r#"(?m)(?:^|\s)model:\s*['"]?([a-zA-Z0-9._:/-]+)['"]?"#).expect("valid regex");
    let mut discovered: Vec<String> = Vec::new();
    let mut seen = BTreeSet::new();
    fn push_id(raw: &str, seen: &mut BTreeSet<String>, discovered: &mut Vec<String>) {
        let clean = raw.trim();
        if !clean.is_empty()
            && !matches!(clean, "null" | "none" | "undefined" | "true" | "false")
            && seen.insert(clean.to_string())
        {
            discovered.push(clean.to_string());
        }
    }

    if let Some(dsh) = dsh_home.filter(|p| p.is_dir()) {
        if let Ok(profiles) = std::fs::read_dir(dsh.join("profiles")) {
            for prof in profiles.flatten() {
                for name in ["cordis.patch.yml", "cordis.yml"] {
                    let path = prof.path().join(name);
                    if let Ok(text) = std::fs::read_to_string(&path) {
                        for cap in model_re.captures_iter(&text) {
                            push_id(&cap[1], &mut seen, &mut discovered);
                        }
                    }
                }
            }
        }
        let audits_dir = dsh.join("storages/memory/audits");
        if let Ok(entries) = std::fs::read_dir(&audits_dir) {
            let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
                .flatten()
                .filter_map(|e| {
                    let p = e.path();
                    (p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("json"))
                        .then(|| e.metadata().and_then(|m| m.modified()).ok().map(|t| (t, p)))
                        .flatten()
                })
                .collect();
            files.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
            for (_, path) in files.into_iter().take(25) {
                if let Some(val) = read_json(&path)
                    && let Some(model) = val.get("model").and_then(Value::as_str)
                {
                    push_id(model, &mut seen, &mut discovered);
                }
            }
        }
    }

    if let Some(checkout) = checkout_dir {
        let cordis = checkout.join("examples/acp-agent/cordis.yml");
        if let Ok(text) = std::fs::read_to_string(&cordis) {
            for cap in model_re.captures_iter(&text) {
                push_id(&cap[1], &mut seen, &mut discovered);
            }
        }
    }

    let dsh_present = dsh_home.is_some_and(|p| p.is_dir()) || which::which("dsh").is_ok();
    if dsh_present || !discovered.is_empty() {
        for baseline in [
            "deepseek-v4-flash",
            "deepseek-flash",
            "deepseek-chat",
            "deepseek-reasoner",
        ] {
            push_id(baseline, &mut seen, &mut discovered);
        }
    }

    discovered
}

/// Local DeepSeek Harness model IDs for fallback probe/catalog reporting.
pub fn deepseek_harness_local_model_ids() -> Vec<String> {
    let home = dirs::home_dir();
    let dsh_home = std::env::var_os("DSH_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".dsh")));
    let checkout = home.as_ref().map(|h| h.join("deepseek-harness"));
    deepseek_harness_models_from_dirs(dsh_home.as_deref(), checkout.as_deref())
}

/// A plain list (for example DeepSeek's configured models) with no effort setting.
pub fn plain_catalog(runner: &str, ids: &[String], source: &str) -> ModelCatalog {
    let efforts: Vec<String> = supported_efforts_for(runner)
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let models: Vec<ModelChoice> = ids
        .iter()
        .map(|id| ModelChoice {
            id: id.clone(),
            label: id.clone(),
            efforts: efforts.clone(),
            default_effort: None,
        })
        .collect();
    let value = ids
        .iter()
        .find(|id| id.contains("flash") || id.contains("mini") || id.contains("lite"))
        .or_else(|| ids.first())
        .map(|id| preset(id, None));
    let strongest = ids
        .iter()
        .find(|id| id.contains("pro") || id.contains("reasoner") || id.contains("max"))
        .or_else(|| ids.first())
        .map(|id| preset(id, None));
    ModelCatalog {
        runner: runner.to_string(),
        models,
        supported_efforts: efforts,
        source: source.to_string(),
        value,
        strongest,
    }
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Catalog for one runner on this machine, or `None` when nothing local
/// describes its models (the caller then falls back to discovered names).
pub fn local_catalog(runner: &str) -> Option<ModelCatalog> {
    match runner {
        "CODEX" => {
            let cache = codex_home().and_then(|home| read_json(&home.join("models_cache.json")));
            codex_catalog_from(cache.as_ref())
        }
        "CLAUDE_CODE" => {
            let config = claude_config_file().and_then(|path| read_json(&path));
            let settings_model = claude_settings_model();
            let recent_models = claude_recent_session_models();
            Some(claude_catalog_from_sources(
                config.as_ref(),
                settings_model.as_deref(),
                &recent_models,
            ))
        }
        "GEMINI" => gemini_catalog_from(
            gemini_bundle_dir()
                .map(|dir| gemini_models_from_bundle(&dir))
                .unwrap_or_default(),
        ),
        "DEEPSEEK_HARNESS" => {
            let ids = deepseek_harness_local_model_ids();
            (!ids.is_empty()).then(|| plain_catalog("DEEPSEEK_HARNESS", &ids, "~/.dsh profiles"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn codex_lists_only_visible_models_in_codex_order() {
        let cache = json!({ "models": [
            { "slug": "gpt-reserve", "visibility": "hide", "priority": 1 },
            { "slug": "gpt-6.1-sol", "display_name": "GPT-6.1-Sol", "visibility": "list", "priority": 5,
              "default_reasoning_level": "low",
              "supported_reasoning_levels": [{ "effort": "low" }, { "effort": "high" }, { "effort": "warp" }] },
            { "slug": "gpt-6.2-sol", "display_name": "GPT-6.2-Sol", "visibility": "list", "priority": 2,
              "default_reasoning_level": "medium",
              "supported_reasoning_levels": [{ "effort": "medium" }, { "effort": "xhigh" }] },
            { "slug": "codex-auto-review", "visibility": "hide", "priority": 3 }
        ]});
        let models = codex_models_from_cache(&cache);
        let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["gpt-6.2-sol", "gpt-6.1-sol"]);
        assert_eq!(models[0].label, "GPT-6.2-Sol");
        assert_eq!(
            models[1].efforts,
            ["low", "high"],
            "unknown levels are dropped"
        );
        assert_eq!(models[0].default_effort.as_deref(), Some("medium"));

        let catalog = codex_catalog_from(Some(&cache)).unwrap();
        assert_eq!(catalog.value, Some(preset("gpt-6.2-sol", Some("medium"))));
        assert_eq!(
            catalog.strongest,
            Some(preset("gpt-6.2-sol", Some("xhigh")))
        );
    }

    #[test]
    fn codex_without_cache_has_no_catalog() {
        assert!(codex_catalog_from(None).is_none());
        assert!(codex_catalog_from(Some(&json!({ "models": [] }))).is_none());
    }

    #[test]
    fn claude_adds_account_options_and_ignores_other_fields() {
        let config = json!({
            "oauthAccount": { "emailAddress": "someone@example.com" },
            "additionalModelOptionsCache": [
                { "value": "claude-fable-5-2[1m]", "label": "Fable", "description": "Most capable" },
                { "value": "sonnet", "label": "Duplicate" }
            ]
        });
        let models = claude_models(Some(&config));
        let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["opus", "sonnet", "haiku", "claude-fable-5-2[1m]"]);
        assert_eq!(models[3].label, "Fable");
        assert_eq!(models[0].efforts, CLAUDE_EFFORTS);
        let serialized = serde_json::to_string(&models).unwrap();
        assert!(!serialized.contains("example.com"));
        assert_eq!(claude_models(None).len(), 3);
    }

    #[test]
    fn gemini_reads_model_constants_from_cli_source() {
        let source = r#"
            var DEFAULT_GEMINI_MODEL = "gemini-2.5-pro";
            var PREVIEW_GEMINI_3_1_MODEL = "gemini-3.1-pro-preview";
            var PREVIEW_GEMINI_3_1_CUSTOM_TOOLS_MODEL = "gemini-3.1-pro-preview-customtools";
            var DEFAULT_GEMINI_3_5_FLASH_MODEL = "gemini-3.5-flash";
            var DEFAULT_GEMINI_EMBEDDING_MODEL = "gemini-embedding-001";
            var PREVIEW_GEMINI_FLASH_LITE_MODEL = "none";
            var PREVIEW_GEMINI_MODEL_AUTO = "auto-gemini-3";
        "#;
        let ids = gemini_models_from_source(source);
        assert_eq!(
            ids,
            [
                "auto-gemini-3",
                "gemini-3.1-pro-preview",
                "gemini-2.5-pro",
                "gemini-3.5-flash"
            ]
        );
        let catalog = gemini_catalog_from(ids).unwrap();
        assert_eq!(catalog.models[0].label, "Auto (Gemini 3)");
        assert_eq!(catalog.value, Some(preset("auto-gemini-3", None)));
        assert_eq!(
            catalog.strongest,
            Some(preset("gemini-3.1-pro-preview", Some("high")))
        );
    }

    #[test]
    fn efforts_that_would_be_dropped_are_rejected() {
        assert!(effort_is_supported("CLAUDE_CODE", "xhigh"));
        assert!(!effort_is_supported("CLAUDE_CODE", "ultra"));
        assert!(effort_is_supported("CODEX", "ultra"));
        assert!(!effort_is_supported("CODEX", "turbo"));
        assert!(effort_is_supported("GEMINI", "high"));
        assert!(effort_is_supported("GEMINI", "8192"));
        assert!(!effort_is_supported("DEEPSEEK_HARNESS", "high"));
    }

    #[test]
    fn plain_catalog_picks_flash_for_value_and_pro_for_strongest() {
        let ids = vec![
            "deepseek-v4-pro".to_string(),
            "deepseek-v4.1-flash".to_string(),
        ];
        let catalog = plain_catalog("DEEPSEEK_HARNESS", &ids, "config");
        assert_eq!(catalog.value, Some(preset("deepseek-v4.1-flash", None)));
        assert_eq!(catalog.strongest, Some(preset("deepseek-v4-pro", None)));
        assert!(catalog.models.iter().all(|m| m.efforts.is_empty()));
    }

    #[test]
    fn claude_extracts_versioned_models_from_costs_settings_and_sessions() {
        let config = json!({
            "additionalModelOptionsCache": [
                { "value": "claude-fable-5-2[1m]", "label": "Fable" }
            ],
            "additionalModelCostsCache": {
                "claude-opus-4-5-20251101": { "inputTokens": 5 },
                "claude-opus-4-6": { "inputTokens": 5 },
                "claude-opus-5-5": { "inputTokens": 4 },
                "claude-sonnet-4-6": { "inputTokens": 3 },
                "claude-sonnet-5-5": { "inputTokens": 2 },
                "claude-haiku-5-5": { "inputTokens": 0.1 }
            }
        });
        let recent = vec!["claude-opus-4-8".to_string()];
        let models = claude_models_from_sources(Some(&config), Some("claude-sonnet-5"), &recent);
        let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "opus",
                "sonnet",
                "haiku",
                "claude-opus-5-5",
                "claude-opus-4-8",
                "claude-opus-4-6",
                "claude-opus-4-5-20251101",
                "claude-sonnet-5-5",
                "claude-sonnet-5",
                "claude-sonnet-4-6",
                "claude-haiku-5-5",
                "claude-fable-5-2[1m]",
            ]
        );
        assert_eq!(models[3].label, "Opus 5.5");
        assert_eq!(models[6].label, "Opus 4.5 (2025-11-01)");
    }

    #[test]
    fn deepseek_harness_discovers_models_from_dsh_profiles_and_audits() {
        let tmp = tempfile::tempdir().unwrap();
        let profile_dir = tmp.path().join("profiles/headless");
        let audits_dir = tmp.path().join("storages/memory/audits");
        std::fs::create_dir_all(&profile_dir).unwrap();
        std::fs::create_dir_all(&audits_dir).unwrap();
        std::fs::write(
            profile_dir.join("cordis.patch.yml"),
            "- id: agent-default-model\n  config:\n    model: deepseek-v4-flash\n",
        )
        .unwrap();
        std::fs::write(
            audits_dir.join("a1.json"),
            r#"{"model": "deepseek-custom-pro"}"#,
        )
        .unwrap();

        let ids = deepseek_harness_models_from_dirs(Some(tmp.path()), None);
        assert!(ids.contains(&"deepseek-v4-flash".to_string()));
        assert!(ids.contains(&"deepseek-custom-pro".to_string()));
        assert!(ids.contains(&"deepseek-chat".to_string()));
    }

    #[test]
    fn plain_catalog_exposes_runner_efforts_even_when_models_empty() {
        let catalog = plain_catalog("ANTIGRAVITY", &[], "last runtime check");
        assert!(catalog.models.is_empty());
        assert_eq!(
            catalog.supported_efforts,
            vec!["low", "medium", "high", "xhigh", "max"]
        );
    }
}

#[cfg(test)]
mod local_check {
    /// Prints what this machine offers. Run with `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn print_local_catalogs() {
        for runner in ["CODEX", "CLAUDE_CODE", "GEMINI"] {
            let catalog = super::local_catalog(runner);
            match catalog {
                Some(c) => println!(
                    "{runner}: {} models from {} | value {:?} | strongest {:?}\n  {}",
                    c.models.len(),
                    c.source,
                    c.value,
                    c.strongest,
                    c.models
                        .iter()
                        .map(|m| format!("{} [{}]", m.id, m.efforts.join("/")))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                None => println!("{runner}: none"),
            }
        }
    }
}
