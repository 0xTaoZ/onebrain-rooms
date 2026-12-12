//! Local memory & session history distillation into OneBrain's Git-backed Team Brain.
//!
//! Uses a two-channel zero-token scanner:
//! 1. Native vendor memory files (`~/.claude/projects/*/memory/*.md`, `~/.codex/AGENTS.md`,
//!    `~/.gemini/GEMINI.md`).
//! 2. Local CLI transcripts (Claude Code `.jsonl` skipping `subagents/`, Codex `sessions/*.jsonl`,
//!    Gemini `tmp/*/chats/*.json`), extracting project state, imperative user rules, and final
//!    conclusions without invoking any LLM call.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use super::{
    brain::{self, BrainError},
    brain_redact,
};

const MAX_TRANSCRIPT_FILES_PER_SOURCE: usize = 20;
const MAX_GEMINI_CHAT_FILES: usize = 15;
const MAX_JSONL_SCAN_BYTES: u64 = 512 * 1024;
const MAX_NATIVE_MD_BYTES: u64 = 128 * 1024;
const MAX_RULES_PER_PROJECT: usize = 8;
const MAX_CONCLUSION_CHARS: usize = 1200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum BrainImportSource {
    ClaudeCode,
    Codex,
    Gemini,
}

impl BrainImportSource {
    fn slug(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
        }
    }

    fn folder(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
        }
    }

    fn display_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Gemini => "Gemini CLI",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum BrainImportKind {
    MemoryFile,
    Project,
    Rule,
    Decision,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct BrainImportCandidate {
    pub id: String,
    pub source: BrainImportSource,
    pub kind: BrainImportKind,
    pub project_name: String,
    pub target_path: String,
    pub title: String,
    pub summary: String,
    pub markdown_body: String,
    pub source_path: String,
    pub updated_at: String,
    #[ts(type = "number")]
    pub estimated_tokens: usize,
    pub already_in_brain: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct BrainImportItem {
    pub target_path: String,
    pub title: String,
    pub summary: String,
    pub markdown_body: String,
    pub source: BrainImportSource,
}

#[derive(Debug, Clone, Serialize, TS)]
pub struct BrainImportScanResponse {
    pub candidates: Vec<BrainImportCandidate>,
    pub scanned_sources: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, TS)]
pub struct BrainImportApplyRequest {
    pub items: Vec<BrainImportItem>,
}

#[derive(Debug, Clone, Serialize, TS)]
pub struct BrainImportApplyResponse {
    pub imported_paths: Vec<String>,
    pub skipped_paths: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, TS)]
pub struct AdoptDecisionRequest {
    pub title: String,
    pub winner_agent: String,
    pub winner_model: Option<String>,
    pub question: String,
    pub answer: String,
    pub alternatives: Vec<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
pub struct AdoptDecisionResponse {
    pub path: String,
    pub summary: String,
}

pub fn scan_local_sources(brain_dir: &Path) -> BrainImportScanResponse {
    let home = dirs::home_dir();
    let claude_root = home.as_ref().map(|h| h.join(".claude"));
    let codex_root = home.as_ref().map(|h| h.join(".codex"));
    let gemini_root = home.as_ref().map(|h| h.join(".gemini"));
    scan_sources_from_roots(
        brain_dir,
        claude_root.as_deref(),
        codex_root.as_deref(),
        gemini_root.as_deref(),
    )
}

pub fn scan_sources_from_roots(
    brain_dir: &Path,
    claude_root: Option<&Path>,
    codex_root: Option<&Path>,
    gemini_root: Option<&Path>,
) -> BrainImportScanResponse {
    let mut candidates = Vec::new();
    let mut scanned_sources = Vec::new();

    if let Some(root) = claude_root.filter(|p| p.exists()) {
        scanned_sources.push("claude_code".to_string());
        collect_claude_native_memories(brain_dir, root, &mut candidates);
        collect_claude_transcripts(brain_dir, root, &mut candidates);
    }
    if let Some(root) = codex_root.filter(|p| p.exists()) {
        scanned_sources.push("codex".to_string());
        collect_codex_native_instructions(brain_dir, root, &mut candidates);
        collect_codex_transcripts(brain_dir, root, &mut candidates);
    }
    if let Some(root) = gemini_root.filter(|p| p.exists()) {
        scanned_sources.push("gemini".to_string());
        collect_gemini_native_instructions(brain_dir, root, &mut candidates);
        collect_gemini_transcripts(brain_dir, root, &mut candidates);
    }

    // Deduplicate by target_path keeping the first (native files come before transcripts).
    let mut seen_targets = HashSet::new();
    candidates.retain(|c| seen_targets.insert(c.target_path.clone()));

    // Sort native memory/rule files first, then newest updated_at descending.
    candidates.sort_by(|a, b| {
        let a_native = matches!(a.kind, BrainImportKind::MemoryFile | BrainImportKind::Rule);
        let b_native = matches!(b.kind, BrainImportKind::MemoryFile | BrainImportKind::Rule);
        b_native
            .cmp(&a_native)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.title.cmp(&b.title))
    });

    BrainImportScanResponse {
        candidates,
        scanned_sources,
    }
}

pub fn apply_import(
    brain_dir: &Path,
    items: Vec<BrainImportItem>,
) -> Result<BrainImportApplyResponse, BrainError> {
    brain::ensure_brain(brain_dir)?;
    let mut imported_paths = Vec::new();
    let mut skipped_paths = Vec::new();
    // One commit per source, in the order the sources first appear.
    let mut batches: Vec<(BrainImportSource, Vec<String>, Vec<brain::NewEntry>)> = Vec::new();

    for item in items {
        let trimmed = item.markdown_body.trim();
        if trimmed.is_empty() {
            skipped_paths.push(item.target_path);
            continue;
        }
        let (redacted_trimmed, _) = brain_redact::redact(trimmed);
        let (redacted_summary, _) = brain_redact::redact(&item.summary);
        let body = ensure_frontmatter(&redacted_trimmed, &format!("import:{}", item.source.slug()));
        let index = match batches
            .iter()
            .position(|(source, ..)| *source == item.source)
        {
            Some(index) => index,
            None => {
                batches.push((item.source, Vec::new(), Vec::new()));
                batches.len() - 1
            }
        };
        let (_, titles, entries) = &mut batches[index];
        titles.push(item.title);
        entries.push(brain::NewEntry {
            rel_path: item.target_path,
            content: body,
            summary_line: redacted_summary,
        });
    }

    for (source, titles, entries) in batches {
        let commit_msg = match titles.as_slice() {
            [title] => format!("import({}): {title}", source.folder()),
            _ => format!(
                "import({}): {} entries\n\n{}",
                source.folder(),
                titles.len(),
                titles
                    .iter()
                    .map(|title| format!("- {title}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
        };
        let author = format!("import:{}", source.slug());
        brain::write_entries(brain_dir, &entries, &author, &commit_msg)?;
        imported_paths.extend(entries.into_iter().map(|entry| entry.rel_path));
    }

    Ok(BrainImportApplyResponse {
        imported_paths,
        skipped_paths,
    })
}

pub fn adopt_decision(
    brain_dir: &Path,
    req: AdoptDecisionRequest,
) -> Result<AdoptDecisionResponse, BrainError> {
    brain::ensure_brain(brain_dir)?;
    let now = Utc::now();
    let base_title = if req.title.trim().is_empty() {
        first_line_or_words(&req.question, 60)
    } else {
        req.title.trim().to_string()
    };
    let mut slug = slugify(&base_title, 44);
    if slug == "entry" {
        slug = format!("decision-{}", now.format("%Y%m%d-%H%M%S"));
    }
    // The slug keeps only ASCII, so different titles can share one (a
    // Chinese question adopted from @claude is just "claude"). Never replace
    // an earlier decision: add the time, then a number, until the path is
    // free.
    let mut path = format!("decisions/{slug}.md");
    if brain::read(brain_dir, &path).is_ok() {
        let stamped = format!("{slug}-{}", now.format("%Y%m%d-%H%M%S"));
        path = format!("decisions/{stamped}.md");
        let mut n = 2;
        while brain::read(brain_dir, &path).is_ok() {
            path = format!("decisions/{stamped}-{n}.md");
            n += 1;
        }
    }
    let model_line = req
        .winner_model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| format!("model: {m}\n"))
        .unwrap_or_default();
    let alternatives_section = if req.alternatives.is_empty() {
        String::new()
    } else {
        format!(
            "\n## Compared Agents\n{}\n",
            req.alternatives
                .iter()
                .map(|a| format!("- {a}"))
                .collect::<Vec<_>>()
                .join("\n")
        )
    };
    let raw_content = format!(
        "---\nsource: compare_adopt\nwinner: {}\n{model_line}status: active\nupdated_at: {}\n---\n# {}\n\n## Question\n{}\n\n## Adopted Decision ({})\n{}\n{alternatives_section}",
        req.winner_agent.trim(),
        now.to_rfc3339(),
        base_title,
        req.question.trim(),
        req.winner_agent.trim(),
        req.answer.trim(),
    );
    let (content, _) = brain_redact::redact(&raw_content);
    let summary = format!("{} (adopted from {})", base_title, req.winner_agent.trim());
    brain::write_entry(
        brain_dir,
        &path,
        &content,
        &summary,
        "you",
        &format!("adopt: {} ({})", base_title, req.winner_agent.trim()),
    )?;
    Ok(AdoptDecisionResponse { path, summary })
}

fn collect_claude_native_memories(
    brain_dir: &Path,
    claude_root: &Path,
    out: &mut Vec<BrainImportCandidate>,
) {
    let projects_dir = claude_root.join("projects");
    let Ok(project_entries) = fs::read_dir(&projects_dir) else {
        return;
    };
    for entry in project_entries.flatten() {
        let project_path = entry.path();
        if !project_path.is_dir() {
            continue;
        }
        let project_folder = entry.file_name().to_string_lossy().to_string();
        let project_name = clean_claude_project_name(&project_folder);
        let memory_dir = project_path.join("memory");
        if !memory_dir.is_dir() {
            continue;
        }
        let Ok(mem_entries) = fs::read_dir(&memory_dir) else {
            continue;
        };
        for mem_entry in mem_entries.flatten() {
            let mem_path = mem_entry.path();
            if mem_path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let stem = mem_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("memory");
            let Ok(raw) = read_bounded_utf8(&mem_path, MAX_NATIVE_MD_BYTES) else {
                continue;
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() || is_empty_claude_memory_index(stem, trimmed) {
                continue;
            }
            let updated_at = file_mtime_rfc3339(&mem_path);
            let target_slug = slugify(&format!("{project_name}-{stem}"), 48);
            let target_path = format!("imported/claude/{target_slug}.md");
            let title = extract_markdown_heading(trimmed)
                .unwrap_or_else(|| format!("{project_name}: {stem}"));
            let summary = format!("[Claude Code] {title}");
            let body = wrap_imported_markdown(
                trimmed,
                BrainImportSource::ClaudeCode,
                &mem_path,
                &updated_at,
            );
            out.push(make_candidate(
                format!("claude_code:memory:{target_slug}"),
                BrainImportSource::ClaudeCode,
                BrainImportKind::MemoryFile,
                project_name.clone(),
                target_path,
                title,
                summary,
                body,
                display_source_path(&mem_path),
                updated_at,
                brain_dir,
            ));
        }
    }
}

fn collect_claude_transcripts(
    brain_dir: &Path,
    claude_root: &Path,
    out: &mut Vec<BrainImportCandidate>,
) {
    let projects_dir = claude_root.join("projects");
    let mut files = Vec::new();
    collect_files_matching(&projects_dir, &mut files, 2, &|path| {
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            return false;
        }
        !path
            .components()
            .any(|c| c.as_os_str().to_string_lossy() == "subagents")
    });
    sort_newest_first(&mut files, MAX_TRANSCRIPT_FILES_PER_SOURCE);

    let mut grouped: HashMap<String, ProjectDistill> = HashMap::new();
    for path in files {
        let Ok(raw) = read_tail_bounded_utf8(&path, MAX_JSONL_SCAN_BYTES) else {
            continue;
        };
        let mut cwd: Option<String> = None;
        let mut user_texts = Vec::new();
        let mut assistant_texts = Vec::new();

        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || !trimmed.starts_with('{') {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if cwd.is_none()
                && let Some(c) = val.get("cwd").and_then(Value::as_str)
            {
                cwd = Some(c.to_string());
            }
            let kind = val.get("type").and_then(Value::as_str).unwrap_or("");
            if kind == "user" && !val.get("isMeta").and_then(Value::as_bool).unwrap_or(false) {
                if let Some(text) = extract_claude_message_text(&val["message"], false) {
                    user_texts.push(text);
                }
            } else if kind == "assistant"
                && let Some(text) = extract_claude_message_text(&val["message"], true)
            {
                assistant_texts.push(text);
            }
        }

        if user_texts.is_empty() && assistant_texts.is_empty() {
            continue;
        }
        let project_name = cwd
            .as_deref()
            .and_then(|p| Path::new(p).file_name())
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| {
                path.parent()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .map(clean_claude_project_name)
                    .unwrap_or_else(|| "claude-project".to_string())
            });
        let updated_at = file_mtime_rfc3339(&path);
        merge_project_distill(
            &mut grouped,
            project_name,
            cwd,
            path,
            updated_at,
            &user_texts,
            &assistant_texts,
        );
    }

    push_distilled_candidates(brain_dir, BrainImportSource::ClaudeCode, grouped, out);
}

fn collect_codex_native_instructions(
    brain_dir: &Path,
    codex_root: &Path,
    out: &mut Vec<BrainImportCandidate>,
) {
    let agents_path = codex_root.join("AGENTS.md");
    let Ok(raw) = read_bounded_utf8(&agents_path, MAX_NATIVE_MD_BYTES) else {
        return;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let updated_at = file_mtime_rfc3339(&agents_path);
    let body = wrap_imported_markdown(trimmed, BrainImportSource::Codex, &agents_path, &updated_at);
    out.push(make_candidate(
        "codex:native:agents-md".to_string(),
        BrainImportSource::Codex,
        BrainImportKind::Rule,
        "Global Codex Rules".to_string(),
        "imported/codex/agents-instructions.md".to_string(),
        "Codex AGENTS.md Rules".to_string(),
        "[Codex] Global AGENTS.md instructions".to_string(),
        body,
        display_source_path(&agents_path),
        updated_at,
        brain_dir,
    ));
}

fn collect_codex_transcripts(
    brain_dir: &Path,
    codex_root: &Path,
    out: &mut Vec<BrainImportCandidate>,
) {
    let sessions_dir = codex_root.join("sessions");
    let mut files = Vec::new();
    collect_files_matching(&sessions_dir, &mut files, 5, &|path| {
        path.extension().and_then(|e| e.to_str()) == Some("jsonl")
    });
    sort_newest_first(&mut files, MAX_TRANSCRIPT_FILES_PER_SOURCE);

    let mut grouped: HashMap<String, ProjectDistill> = HashMap::new();
    for path in files {
        let Ok(raw) = read_tail_bounded_utf8(&path, MAX_JSONL_SCAN_BYTES) else {
            continue;
        };
        let mut cwd: Option<String> = None;
        let mut user_texts = Vec::new();
        let mut assistant_texts = Vec::new();

        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || !trimmed.starts_with('{') {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            let kind = val.get("type").and_then(Value::as_str).unwrap_or("");
            match kind {
                "session_meta" => {
                    if cwd.is_none()
                        && let Some(c) = val["payload"]["cwd"].as_str()
                    {
                        cwd = Some(c.to_string());
                    }
                }
                "event_msg" => {
                    let msg_type = val["payload"]["type"].as_str().unwrap_or("");
                    if msg_type == "user_message"
                        && let Some(msg) = val["payload"]["message"].as_str()
                    {
                        let cleaned = clean_transcript_text(msg);
                        if !cleaned.is_empty() {
                            user_texts.push(cleaned);
                        }
                    } else if msg_type == "agent_message"
                        && let Some(msg) = val["payload"]["message"].as_str()
                    {
                        let cleaned = clean_transcript_text(msg);
                        if !cleaned.is_empty() {
                            assistant_texts.push(cleaned);
                        }
                    }
                }
                "response_item" if val["payload"]["type"].as_str() == Some("message") => {
                    let role = val["payload"]["role"].as_str().unwrap_or("");
                    if let Some(text) = extract_content_array_text(&val["payload"]["content"]) {
                        if role == "user" {
                            user_texts.push(text);
                        } else if role == "assistant" {
                            assistant_texts.push(text);
                        }
                    }
                }
                _ => {}
            }
        }

        if user_texts.is_empty() && assistant_texts.is_empty() {
            continue;
        }
        let project_name = cwd
            .as_deref()
            .and_then(|p| Path::new(p).file_name())
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| "codex-workspace".to_string());
        let updated_at = file_mtime_rfc3339(&path);
        merge_project_distill(
            &mut grouped,
            project_name,
            cwd,
            path,
            updated_at,
            &user_texts,
            &assistant_texts,
        );
    }

    push_distilled_candidates(brain_dir, BrainImportSource::Codex, grouped, out);
}

fn collect_gemini_native_instructions(
    brain_dir: &Path,
    gemini_root: &Path,
    out: &mut Vec<BrainImportCandidate>,
) {
    let gemini_md = gemini_root.join("GEMINI.md");
    let Ok(raw) = read_bounded_utf8(&gemini_md, MAX_NATIVE_MD_BYTES) else {
        return;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let updated_at = file_mtime_rfc3339(&gemini_md);
    let body = wrap_imported_markdown(trimmed, BrainImportSource::Gemini, &gemini_md, &updated_at);
    out.push(make_candidate(
        "gemini:native:gemini-md".to_string(),
        BrainImportSource::Gemini,
        BrainImportKind::Rule,
        "Global Gemini Rules".to_string(),
        "imported/gemini/gemini-instructions.md".to_string(),
        "Gemini GEMINI.md Rules".to_string(),
        "[Gemini CLI] Global GEMINI.md instructions".to_string(),
        body,
        display_source_path(&gemini_md),
        updated_at,
        brain_dir,
    ));
}

fn collect_gemini_transcripts(
    brain_dir: &Path,
    gemini_root: &Path,
    out: &mut Vec<BrainImportCandidate>,
) {
    let tmp_dir = gemini_root.join("tmp");
    let mut files = Vec::new();
    collect_files_matching(&tmp_dir, &mut files, 4, &|path| {
        path.extension().and_then(|e| e.to_str()) == Some("json")
            && path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                == Some("chats")
    });
    sort_newest_first(&mut files, MAX_GEMINI_CHAT_FILES);

    let mut grouped: HashMap<String, ProjectDistill> = HashMap::new();
    for path in files {
        let Ok(raw) = read_bounded_utf8(&path, MAX_JSONL_SCAN_BYTES) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(messages) = val.get("messages").and_then(Value::as_array) else {
            continue;
        };
        let mut user_texts = Vec::new();
        let mut assistant_texts = Vec::new();
        for msg in messages {
            let role = msg
                .get("type")
                .or_else(|| msg.get("role"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let text = msg
                .get("content")
                .and_then(|c| {
                    c.as_str()
                        .map(clean_transcript_text)
                        .or_else(|| extract_content_array_text(c))
                })
                .unwrap_or_default();
            if text.is_empty() {
                continue;
            }
            if role == "user" {
                user_texts.push(text);
            } else if role == "gemini" || role == "model" || role == "assistant" {
                assistant_texts.push(text);
            }
        }
        if user_texts.is_empty() && assistant_texts.is_empty() {
            continue;
        }
        let project_name = path
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| "gemini-session".to_string());
        let updated_at = file_mtime_rfc3339(&path);
        merge_project_distill(
            &mut grouped,
            project_name,
            None,
            path,
            updated_at,
            &user_texts,
            &assistant_texts,
        );
    }

    push_distilled_candidates(brain_dir, BrainImportSource::Gemini, grouped, out);
}

#[derive(Debug)]
struct ProjectDistill {
    project_name: String,
    cwd: Option<String>,
    latest_path: PathBuf,
    updated_at: String,
    rules: Vec<String>,
    conclusions: Vec<String>,
    recent_asks: Vec<String>,
    session_count: usize,
}

fn merge_project_distill(
    grouped: &mut HashMap<String, ProjectDistill>,
    project_name: String,
    cwd: Option<String>,
    path: PathBuf,
    updated_at: String,
    user_texts: &[String],
    assistant_texts: &[String],
) {
    let key = slugify(&project_name, 40);
    let entry = grouped.entry(key).or_insert_with(|| ProjectDistill {
        project_name: project_name.clone(),
        cwd: cwd.clone(),
        latest_path: path.clone(),
        updated_at: updated_at.clone(),
        rules: Vec::new(),
        conclusions: Vec::new(),
        recent_asks: Vec::new(),
        session_count: 0,
    });
    entry.session_count += 1;
    if updated_at > entry.updated_at {
        entry.updated_at = updated_at;
        entry.latest_path = path;
        if cwd.is_some() {
            entry.cwd = cwd;
        }
    }

    for prompt in user_texts {
        if looks_like_rule_or_preference(prompt) && entry.rules.len() < MAX_RULES_PER_PROJECT {
            let compact = compact_line(prompt, 180);
            if !entry.rules.contains(&compact) {
                entry.rules.push(compact);
            }
        }
        if entry.recent_asks.len() < 4 {
            let compact = compact_line(prompt, 140);
            if compact.len() >= 12 && !entry.recent_asks.contains(&compact) {
                entry.recent_asks.push(compact);
            }
        }
    }

    if let Some(last_answer) = assistant_texts.iter().rev().find(|s| s.trim().len() >= 40)
        && entry.conclusions.len() < 2
    {
        entry
            .conclusions
            .push(truncate_chars(last_answer.trim(), MAX_CONCLUSION_CHARS));
    }
}

fn push_distilled_candidates(
    brain_dir: &Path,
    source: BrainImportSource,
    grouped: HashMap<String, ProjectDistill>,
    out: &mut Vec<BrainImportCandidate>,
) {
    for (slug, distill) in grouped {
        if distill.rules.is_empty()
            && distill.conclusions.is_empty()
            && distill.recent_asks.is_empty()
        {
            continue;
        }
        let target_path = format!("imported/{}/{slug}.md", source.folder());
        let title = format!("{} ({})", distill.project_name, source.display_name());
        let summary = format!(
            "[{}] {} ({} sessions distilled)",
            source.display_name(),
            distill.project_name,
            distill.session_count
        );

        let mut sections = Vec::new();
        sections.push(format!("# {}", distill.project_name));
        if let Some(cwd) = &distill.cwd {
            sections.push(format!("- Workspace: `{cwd}`"));
        }
        sections.push(format!("- Source: {}", source.display_name()));
        sections.push(format!("- Distilled sessions: {}", distill.session_count));

        if !distill.rules.is_empty() {
            sections.push(format!(
                "\n## User Rules & Constraints\n{}",
                distill
                    .rules
                    .iter()
                    .map(|r| format!("- {r}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        if !distill.recent_asks.is_empty() {
            sections.push(format!(
                "\n## Recent Focus\n{}",
                distill
                    .recent_asks
                    .iter()
                    .map(|a| format!("- {a}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        if !distill.conclusions.is_empty() {
            sections.push(format!(
                "\n## Latest Distilled Outcome\n{}",
                distill.conclusions.join("\n\n---\n\n")
            ));
        }

        let body = wrap_imported_markdown(
            &sections.join("\n"),
            source,
            &distill.latest_path,
            &distill.updated_at,
        );
        out.push(make_candidate(
            format!("{}:project:{slug}", source.slug()),
            source,
            BrainImportKind::Project,
            distill.project_name,
            target_path,
            title,
            summary,
            body,
            display_source_path(&distill.latest_path),
            distill.updated_at,
            brain_dir,
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn make_candidate(
    id: String,
    source: BrainImportSource,
    kind: BrainImportKind,
    project_name: String,
    target_path: String,
    title: String,
    summary: String,
    markdown_body: String,
    source_path: String,
    updated_at: String,
    brain_dir: &Path,
) -> BrainImportCandidate {
    let estimated_tokens = brain::estimate_tokens(&markdown_body);
    let already_in_brain = brain_dir.join(&target_path).exists();
    BrainImportCandidate {
        id,
        source,
        kind,
        project_name,
        target_path,
        title,
        summary,
        markdown_body,
        source_path,
        updated_at,
        estimated_tokens,
        already_in_brain,
    }
}

fn wrap_imported_markdown(
    body: &str,
    source: BrainImportSource,
    source_path: &Path,
    updated_at: &str,
) -> String {
    let trimmed = body.trim();
    if trimmed.starts_with("---\n") || trimmed.starts_with("---\r\n") {
        return format!("{trimmed}\n");
    }
    format!(
        "---\nsource: import:{}\nimported_from: {}\nstatus: active\nupdated_at: {updated_at}\n---\n{trimmed}\n",
        source.slug(),
        display_source_path(source_path),
    )
}

fn ensure_frontmatter(body: &str, source_value: &str) -> String {
    let trimmed = body.trim();
    if trimmed.starts_with("---\n") || trimmed.starts_with("---\r\n") {
        return format!("{trimmed}\n");
    }
    format!(
        "---\nsource: {source_value}\nstatus: active\nupdated_at: {}\n---\n{trimmed}\n",
        Utc::now().to_rfc3339()
    )
}

fn extract_claude_message_text(message: &Value, is_assistant: bool) -> Option<String> {
    if let Some(s) = message.get("content").and_then(Value::as_str) {
        let cleaned = clean_transcript_text(s);
        return (!cleaned.is_empty()).then_some(cleaned);
    }
    let blocks = message.get("content").and_then(Value::as_array)?;
    let mut parts = Vec::new();
    for block in blocks {
        let btype = block.get("type").and_then(Value::as_str).unwrap_or("");
        if btype == "text"
            && let Some(text) = block.get("text").and_then(Value::as_str)
        {
            let cleaned = clean_transcript_text(text);
            if !cleaned.is_empty() {
                parts.push(cleaned);
            }
        } else if !is_assistant && btype == "tool_result" {
            continue;
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

fn extract_content_array_text(content: &Value) -> Option<String> {
    if let Some(s) = content.as_str() {
        let cleaned = clean_transcript_text(s);
        return (!cleaned.is_empty()).then_some(cleaned);
    }
    let arr = content.as_array()?;
    let mut parts = Vec::new();
    for item in arr {
        if let Some(text) = item.get("text").and_then(Value::as_str) {
            let cleaned = clean_transcript_text(text);
            if !cleaned.is_empty() {
                parts.push(cleaned);
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn clean_transcript_text(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Skip XML-wrapped command/system scaffolding blocks commonly stored in transcripts.
    if trimmed.starts_with("<command-")
        || trimmed.starts_with("<local-command")
        || trimmed.starts_with("<system-reminder")
        || trimmed.starts_with("<environment_context")
    {
        return String::new();
    }
    trimmed.to_string()
}

fn looks_like_rule_or_preference(text: &str) -> bool {
    let lower = text.to_lowercase();
    const CUES: &[&str] = &[
        "always ",
        "never ",
        "don't ",
        "do not ",
        "must ",
        "prefer ",
        "remember ",
        "不要",
        "必须",
        "一定",
        "禁止",
        "默认",
        "记住",
        "规范",
        "规则",
    ];
    CUES.iter().any(|cue| lower.contains(cue))
}

fn is_empty_claude_memory_index(stem: &str, content: &str) -> bool {
    if !stem.eq_ignore_ascii_case("MEMORY") {
        return false;
    }
    content.lines().filter(|l| !l.trim().is_empty()).count() <= 1
}

fn extract_markdown_heading(content: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("# ") {
            let clean = heading.trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

fn clean_claude_project_name(folder: &str) -> String {
    let trimmed = folder.trim_start_matches('-');
    trimmed
        .rsplit('-')
        .find(|part| !part.is_empty())
        .unwrap_or("project")
        .to_string()
}

fn collect_files_matching(
    dir: &Path,
    out: &mut Vec<PathBuf>,
    depth_left: usize,
    predicate: &dyn Fn(&Path) -> bool,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth_left > 0 {
                collect_files_matching(&path, out, depth_left - 1, predicate);
            }
        } else if path.is_file() && predicate(&path) {
            out.push(path);
        }
    }
}

fn sort_newest_first(files: &mut Vec<PathBuf>, limit: usize) {
    files.sort_by_key(|p| {
        std::cmp::Reverse(
            fs::metadata(p)
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH),
        )
    });
    files.truncate(limit);
}

fn read_bounded_utf8(path: &Path, max_bytes: u64) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut buf = Vec::with_capacity(max_bytes.min(65_536) as usize);
    let mut handle = (&mut file).take(max_bytes);
    handle.read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn read_tail_bounded_utf8(path: &Path, max_bytes: u64) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    if len > max_bytes {
        file.seek(SeekFrom::Start(len - max_bytes))?;
    }
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    if len > max_bytes {
        // Drop potentially split leading line when seeking mid-file.
        if let Some((_, rest)) = text.split_once('\n') {
            return Ok(rest.to_string());
        }
    }
    Ok(text)
}

fn file_mtime_rfc3339(path: &Path) -> String {
    let modified = fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    DateTime::<Utc>::from(modified).to_rfc3339()
}

fn display_source_path(path: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(rel) = path.strip_prefix(&home)
    {
        return format!("~/{}", rel.to_string_lossy().replace('\\', "/"));
    }
    path.to_string_lossy().replace('\\', "/")
}

fn slugify(raw: &str, max_len: usize) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= max_len {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "entry".to_string()
    } else {
        trimmed
    }
}

fn compact_line(text: &str, max_chars: usize) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&single, max_chars)
}

fn first_line_or_words(text: &str, max_chars: usize) -> String {
    let first = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Decision");
    compact_line(first, max_chars)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let prefix: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{prefix}...")
    } else {
        prefix
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_claude_codex_and_gemini_fixtures_and_skips_subagents() {
        let tmp = tempfile::tempdir().unwrap();
        let brain_dir = tmp.path().join("brain");
        brain::ensure_brain(&brain_dir).unwrap();

        // 1. Claude native memory + JSONL + subagents JSONL (must be skipped)
        let claude_proj = tmp.path().join("claude/projects/-Users-dev-alpha");
        fs::create_dir_all(claude_proj.join("memory")).unwrap();
        fs::create_dir_all(claude_proj.join("session-1/subagents")).unwrap();
        fs::write(
            claude_proj.join("memory/architecture.md"),
            "# Architecture Notes\nAlways use SQLite WAL mode.\n",
        )
        .unwrap();
        fs::write(
            claude_proj.join("session-1.jsonl"),
            concat!(
                "{\"type\":\"user\",\"cwd\":\"/Users/dev/alpha\",\"message\":{\"role\":\"user\",\"content\":\"必须默认使用中文回复，并且保持最小改动\"}}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"thinking\",\"text\":\"hidden thought\"},{\"type\":\"text\",\"text\":\"已完成 Rust quota 状态机与前端 UI 的对接，所有单元测试均已通过验证。\"}]}}\n"
            ),
        )
        .unwrap();
        fs::write(
            claude_proj.join("session-1/subagents/agent-1.jsonl"),
            "{\"type\":\"user\",\"cwd\":\"/Users/dev/secret-subagent\",\"message\":{\"role\":\"user\",\"content\":\"SUBAGENT_SHOULD_NOT_APPEAR\"}}\n",
        )
        .unwrap();

        // 2. Codex AGENTS.md + sessions JSONL
        let codex_dir = tmp.path().join("codex");
        fs::create_dir_all(codex_dir.join("sessions/2026/12/04")).unwrap();
        fs::write(
            codex_dir.join("AGENTS.md"),
            "# Codex Rules\nNever force push.\n",
        )
        .unwrap();
        fs::write(
            codex_dir.join("sessions/2026/12/04/rollout-1.jsonl"),
            concat!(
                "{\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/Users/dev/beta\"}}\n",
                "{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"Always run clippy before commit\"}}\n",
                "{\"type\":\"event_msg\",\"payload\":{\"type\":\"agent_message\",\"message\":\"Added runtime_quota_state migration and verified all 109 db tests pass cleanly.\"}}\n"
            ),
        )
        .unwrap();

        // 3. Gemini JSON chat
        let gemini_chats = tmp.path().join("gemini/tmp/gamma/chats");
        fs::create_dir_all(&gemini_chats).unwrap();
        fs::write(
            gemini_chats.join("chat-1.json"),
            r#"{"messages":[{"type":"user","content":"不要修改 docs/comparison.md"},{"type":"gemini","content":"Confirmed docs/comparison.md stays untouched while adding the local history importer and provenance view."}]}"#,
        )
        .unwrap();

        let res = scan_sources_from_roots(
            &brain_dir,
            Some(&tmp.path().join("claude")),
            Some(&codex_dir),
            Some(&tmp.path().join("gemini")),
        );

        assert_eq!(res.scanned_sources.len(), 3);
        assert!(
            res.candidates
                .iter()
                .any(|c| c.target_path == "imported/claude/alpha-architecture.md")
        );
        assert!(
            res.candidates
                .iter()
                .any(|c| c.target_path == "imported/claude/alpha.md"
                    && c.markdown_body.contains("必须默认使用中文回复"))
        );
        assert!(
            !res.candidates
                .iter()
                .any(|c| c.markdown_body.contains("SUBAGENT_SHOULD_NOT_APPEAR"))
        );
        assert!(
            !res.candidates
                .iter()
                .any(|c| c.markdown_body.contains("hidden thought"))
        );
        assert!(
            res.candidates
                .iter()
                .any(|c| c.target_path == "imported/codex/agents-instructions.md")
        );
        assert!(
            res.candidates
                .iter()
                .any(|c| c.target_path == "imported/codex/beta.md")
        );
        assert!(
            res.candidates
                .iter()
                .any(|c| c.target_path == "imported/gemini/gamma.md")
        );

        // Apply first two candidates into Team Brain and verify git + MEMORY.md
        let apply_res = apply_import(
            &brain_dir,
            res.candidates
                .iter()
                .take(2)
                .map(|c| BrainImportItem {
                    target_path: c.target_path.clone(),
                    title: c.title.clone(),
                    summary: c.summary.clone(),
                    markdown_body: c.markdown_body.clone(),
                    source: c.source,
                })
                .collect(),
        )
        .unwrap();
        assert_eq!(apply_res.imported_paths.len(), 2);
        let overview = brain::overview(&brain_dir).unwrap();
        assert!(
            overview
                .recent
                .iter()
                .any(|c| c.message.starts_with("import("))
        );
    }

    #[test]
    fn an_import_commits_once_per_source() {
        let tmp = tempfile::tempdir().unwrap();
        let brain_dir = tmp.path().join("brain");
        let item = |path: &str, title: &str, source| BrainImportItem {
            target_path: path.to_string(),
            title: title.to_string(),
            summary: format!("{title} summary"),
            markdown_body: format!("# {title}\n\nbody"),
            source,
        };
        brain::ensure_brain(&brain_dir).unwrap();
        let commits_before = git_commit_count(&brain_dir);
        let res = apply_import(
            &brain_dir,
            vec![
                item("imported/claude/a.md", "A", BrainImportSource::ClaudeCode),
                item("imported/codex/b.md", "B", BrainImportSource::Codex),
                item("imported/claude/c.md", "C", BrainImportSource::ClaudeCode),
                BrainImportItem {
                    markdown_body: "   ".to_string(),
                    ..item(
                        "imported/claude/empty.md",
                        "E",
                        BrainImportSource::ClaudeCode,
                    )
                },
            ],
        )
        .unwrap();
        assert_eq!(res.skipped_paths, vec!["imported/claude/empty.md"]);
        assert_eq!(res.imported_paths.len(), 3);
        // Two sources, two commits.
        assert_eq!(git_commit_count(&brain_dir) - commits_before, 2);
        let index = brain::read(&brain_dir, "MEMORY.md").unwrap();
        for title in ["A", "B", "C"] {
            assert!(
                index.contains(&format!("{title} summary")),
                "{title} indexed"
            );
        }
        let claude_commit = std::process::Command::new("git")
            .args([
                "log",
                "--format=%an%n%B",
                "-1",
                "--",
                "imported/claude/a.md",
            ])
            .current_dir(&brain_dir)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&claude_commit.stdout);
        assert!(
            text.starts_with("import:claude_code\nimport(claude): 2 entries"),
            "{text}"
        );
        assert!(text.contains("- A") && text.contains("- C"), "{text}");
    }

    fn git_commit_count(dir: &Path) -> usize {
        if !dir.join(".git").exists() {
            return 0;
        }
        let out = std::process::Command::new("git")
            .args(["rev-list", "--count", "HEAD"])
            .current_dir(dir)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap_or(0)
    }

    #[test]
    fn adopt_decision_writes_decision_markdown_and_updates_memory_index() {
        let tmp = tempfile::tempdir().unwrap();
        let brain_dir = tmp.path().join("brain");
        let resp = adopt_decision(
            &brain_dir,
            AdoptDecisionRequest {
                title: "WebSocket Reconnect Policy".to_string(),
                winner_agent: "@claude".to_string(),
                winner_model: Some("claude-sonnet-4".to_string()),
                question: "How should mobile Tailscale resume handle sleeping sockets?".to_string(),
                answer: "Reset backoff immediately on visibilitychange and pageshow.".to_string(),
                alternatives: vec!["@codex".to_string()],
            },
        )
        .unwrap();
        assert_eq!(resp.path, "decisions/websocket-reconnect-policy.md");
        let saved = brain::read(&brain_dir, &resp.path).unwrap();
        assert!(saved.contains("source: compare_adopt"));
        assert!(saved.contains("winner: @claude"));
        assert!(
            brain::read(&brain_dir, "MEMORY.md")
                .unwrap()
                .contains(&resp.path)
        );
    }

    #[test]
    fn adopt_decision_never_replaces_an_earlier_decision_with_the_same_slug() {
        let tmp = tempfile::tempdir().unwrap();
        let brain_dir = tmp.path().join("brain");
        let adopt = |question: &str, answer: &str| {
            adopt_decision(
                &brain_dir,
                AdoptDecisionRequest {
                    // Only "(claude)" survives slugify: every one is "claude".
                    title: format!("{question} (claude)"),
                    winner_agent: "@claude".to_string(),
                    winner_model: None,
                    question: question.to_string(),
                    answer: answer.to_string(),
                    alternatives: vec![],
                },
            )
            .unwrap()
        };
        let first = adopt("要不要打包？", "先打包");
        let second = adopt("字型怎麼選？", "用 PingFang");
        let third = adopt("第三個問題", "第三個答案");
        assert_eq!(first.path, "decisions/claude.md");
        assert_ne!(second.path, first.path);
        assert_ne!(third.path, second.path);
        assert_ne!(third.path, first.path);
        assert!(
            brain::read(&brain_dir, &first.path)
                .unwrap()
                .contains("先打包")
        );
        assert!(
            brain::read(&brain_dir, &second.path)
                .unwrap()
                .contains("用 PingFang")
        );
        assert!(
            brain::read(&brain_dir, &third.path)
                .unwrap()
                .contains("第三個答案")
        );
    }
}
