//! Conversations started in a terminal with Claude Code or Codex, so a chat
//! member can pick one up and continue it (`--resume` / `thread/resume`).
//!
//! Only the start of each transcript is read, for its id, working directory
//! and first request; nothing is imported or copied.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::SystemTime,
};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

/// Maximum number of matching conversations returned for one workspace.
const MAX_SESSIONS: usize = 30;
/// How much of each transcript to read for its header and first request.
const HEAD_BYTES: u64 = 256 * 1024;
const TITLE_CHARS: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliSessionSource {
    ClaudeCode,
    Codex,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliSession {
    pub source: CliSessionSource,
    /// The id the CLI resumes by.
    pub id: String,
    /// The directory the conversation ran in, when the transcript says.
    pub cwd: Option<String>,
    /// The first thing the user asked, shortened.
    pub title: String,
    pub updated_at: String,
}

fn newest_files(root: &Path, depth: usize, keep: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, keep: &dyn Fn(&Path) -> bool, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if depth > 0 && path.file_name().is_some_and(|name| name != "subagents") {
                    walk(&path, depth - 1, keep, out);
                }
            } else if kind.is_file() && keep(&path) {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(root, depth, keep, &mut files);
    files.sort_by_cached_key(|path| {
        std::cmp::Reverse(
            fs::metadata(path)
                .and_then(|meta| meta.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH),
        )
    });
    files
}

fn head_lines(path: &Path) -> Vec<Value> {
    let mut bytes = Vec::new();
    if fs::File::open(path)
        .and_then(|file| file.take(HEAD_BYTES).read_to_end(&mut bytes))
        .is_err()
    {
        return Vec::new();
    }
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn modified(path: &Path) -> String {
    let at = fs::metadata(path)
        .and_then(|meta| meta.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    DateTime::<Utc>::from(at).to_rfc3339()
}

/// A request the user typed, not a tool result, command echo or injected
/// context (those start with `<`).
fn typed_text(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.starts_with('<') {
        return None;
    }
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut title: String = one_line.chars().take(TITLE_CHARS).collect();
    if one_line.chars().count() > TITLE_CHARS {
        title.push('…');
    }
    Some(title)
}

fn text_of(content: &Value) -> Option<String> {
    match content {
        Value::String(text) => typed_text(text),
        Value::Array(parts) => parts.iter().find_map(|part| {
            let kind = part.get("type").and_then(Value::as_str)?;
            if kind == "text" || kind == "input_text" {
                typed_text(part.get("text")?.as_str()?)
            } else {
                None
            }
        }),
        _ => None,
    }
}

fn claude_session(path: &Path) -> Option<CliSession> {
    let id = path.file_stem()?.to_str()?.to_string();
    uuid::Uuid::parse_str(&id).ok()?;
    let lines = head_lines(path);
    let cwd = lines
        .iter()
        .find_map(|line| line.get("cwd")?.as_str().map(str::to_string));
    let title = lines.iter().find_map(|line| {
        if line.get("type")?.as_str()? != "user" {
            return None;
        }
        text_of(line.get("message")?.get("content")?)
    })?;
    Some(CliSession {
        source: CliSessionSource::ClaudeCode,
        id,
        cwd,
        title,
        updated_at: modified(path),
    })
}

fn codex_session(path: &Path) -> Option<CliSession> {
    let lines = head_lines(path);
    let meta = lines.iter().find_map(|line| {
        (line.get("type")?.as_str()? == "session_meta").then(|| line.get("payload"))?
    })?;
    let id = meta.get("id")?.as_str()?.to_string();
    let cwd = meta.get("cwd").and_then(Value::as_str).map(str::to_string);
    let title = lines.iter().find_map(|line| {
        let payload = line.get("payload")?;
        match (line.get("type")?.as_str()?, payload.get("type")?.as_str()?) {
            ("event_msg", "user_message") => typed_text(payload.get("message")?.as_str()?),
            ("response_item", "message") if payload.get("role")?.as_str()? == "user" => {
                text_of(payload.get("content")?)
            }
            _ => None,
        }
    })?;
    Some(CliSession {
        source: CliSessionSource::Codex,
        id,
        cwd,
        title,
        updated_at: modified(path),
    })
}

/// Recent Claude Code conversations under `claude_root` (usually `~/.claude`).
fn list_claude_sessions(claude_root: &Path) -> impl Iterator<Item = CliSession> + use<> {
    newest_files(&claude_root.join("projects"), 1, &|path| {
        path.extension().is_some_and(|ext| ext == "jsonl")
    })
    .into_iter()
    .filter_map(|path| claude_session(&path))
}

/// Recent Codex conversations under `codex_root` (usually `~/.codex`).
fn list_codex_sessions(codex_root: &Path) -> impl Iterator<Item = CliSession> + use<> {
    newest_files(&codex_root.join("sessions"), 4, &|path| {
        path.extension().is_some_and(|ext| ext == "jsonl")
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("rollout-"))
    })
    .into_iter()
    .filter_map(|path| codex_session(&path))
}

/// The user's recent conversations for `source`, from their home directory.
pub fn list_local_sessions(source: CliSessionSource, workspace: &Path) -> Vec<CliSession> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    sessions_in_workspace(source, &home, workspace)
}

fn sessions_in_workspace(
    source: CliSessionSource,
    home: &Path,
    workspace: &Path,
) -> Vec<CliSession> {
    let Ok(workspace) = fs::canonicalize(workspace) else {
        return Vec::new();
    };
    let matches_workspace = |session: &CliSession| {
        session
            .cwd
            .as_ref()
            .and_then(|cwd| fs::canonicalize(cwd).ok())
            .as_ref()
            == Some(&workspace)
    };
    match source {
        CliSessionSource::ClaudeCode => list_claude_sessions(&home.join(".claude"))
            .filter(matches_workspace)
            .take(MAX_SESSIONS)
            .collect(),
        CliSessionSource::Codex => list_codex_sessions(&home.join(".codex"))
            .filter(matches_workspace)
            .take(MAX_SESSIONS)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn write_lines(path: &Path, lines: &[Value]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(path, text + "\n").unwrap();
    }

    #[test]
    fn lists_claude_sessions_with_their_directory_and_first_request() {
        let root = tempfile::tempdir().unwrap();
        let id = "0b6f4a1e-2c1d-4a37-9a3e-1f2d3c4b5a69";
        write_lines(
            &root
                .path()
                .join("projects/-Users-me-app")
                .join(format!("{id}.jsonl")),
            &[
                json!({"type": "summary", "summary": "x"}),
                json!({"type": "user", "cwd": "/Users/me/app", "message": {"role": "user", "content": "<command-name>/clear</command-name>"}}),
                json!({"type": "user", "cwd": "/Users/me/app", "message": {"role": "user", "content": [{"type": "text", "text": "Fix the login\n bug"}]}}),
            ],
        );
        // Subagent transcripts and non-uuid files are not conversations to resume.
        write_lines(
            &root
                .path()
                .join("projects/-Users-me-app/subagents/agent-1.jsonl"),
            &[json!({"type": "user", "message": {"content": "sub"}})],
        );
        write_lines(
            &root.path().join("projects/-Users-me-app/notes.jsonl"),
            &[json!({"type": "user", "message": {"content": "notes"}})],
        );

        let sessions: Vec<_> = list_claude_sessions(root.path()).collect();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, id);
        assert_eq!(sessions[0].cwd.as_deref(), Some("/Users/me/app"));
        assert_eq!(sessions[0].title, "Fix the login bug");
        assert_eq!(sessions[0].source, CliSessionSource::ClaudeCode);
    }

    #[test]
    fn lists_codex_sessions_skipping_injected_context() {
        let root = tempfile::tempdir().unwrap();
        write_lines(
            &root
                .path()
                .join("sessions/2026/12/12/rollout-2026-12-12T10-00-00-abc.jsonl"),
            &[
                json!({"type": "session_meta", "payload": {"id": "thread-1", "cwd": "/Users/me/app"}}),
                json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<environment_context>...</environment_context>"}]}}),
                json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Add a QR code"}]}}),
            ],
        );
        write_lines(
            &root.path().join("sessions/2026/12/12/other.jsonl"),
            &[json!({"type": "session_meta", "payload": {"id": "nope"}})],
        );

        let sessions: Vec<_> = list_codex_sessions(root.path()).collect();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "thread-1");
        assert_eq!(sessions[0].title, "Add a QR code");
        assert_eq!(sessions[0].source, CliSessionSource::Codex);
    }

    #[test]
    fn newer_sessions_in_another_workspace_do_not_displace_matching_sessions() {
        let home = tempfile::tempdir().unwrap();
        let wanted = home.path().join("project-a");
        let other = home.path().join("project-b");
        fs::create_dir(&wanted).unwrap();
        fs::create_dir(&other).unwrap();
        for source in [CliSessionSource::ClaudeCode, CliSessionSource::Codex] {
            for i in 0..=2 * MAX_SESSIONS {
                let cwd = if i <= MAX_SESSIONS { &wanted } else { &other };
                let id = uuid::Uuid::from_u128(i as u128).to_string();
                let (path, lines) = match source {
                    CliSessionSource::ClaudeCode => (
                        home.path()
                            .join(".claude/projects/project")
                            .join(format!("{id}.jsonl")),
                        vec![json!({"type":"user","cwd":cwd,"message":{"content":"test"}})],
                    ),
                    CliSessionSource::Codex => (
                        home.path()
                            .join(".codex/sessions")
                            .join(format!("rollout-{id}.jsonl")),
                        vec![
                            json!({"type":"session_meta","payload":{"id":id,"cwd":cwd}}),
                            json!({"type":"event_msg","payload":{"type":"user_message","message":"test"}}),
                        ],
                    ),
                };
                write_lines(&path, &lines);
                fs::File::options()
                    .write(true)
                    .open(path)
                    .unwrap()
                    .set_modified(
                        SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1000 + i as u64),
                    )
                    .unwrap();
            }
            let ids: Vec<_> = sessions_in_workspace(source, home.path(), &wanted)
                .into_iter()
                .map(|session| session.id)
                .collect();
            let expected: Vec<_> = (1..=MAX_SESSIONS)
                .rev()
                .map(|i| uuid::Uuid::from_u128(i as u128).to_string())
                .collect();
            assert_eq!(ids, expected);
        }
    }

    #[test]
    fn long_requests_are_shortened_to_one_line() {
        let text = "word ".repeat(100);
        let title = typed_text(&text).unwrap();
        assert!(title.ends_with('…'));
        assert_eq!(title.chars().count(), TITLE_CHARS + 1);
        assert!(typed_text("  ").is_none());
    }
}
