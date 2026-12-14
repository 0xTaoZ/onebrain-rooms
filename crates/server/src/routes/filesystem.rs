use std::{
    path::{Component, Path, PathBuf},
    process::Command,
};

use axum::{
    Json, Router,
    extract::{Query, State},
    response::Json as ResponseJson,
    routing::{get, post},
};
use deployment::Deployment;
use serde::{Deserialize, Serialize};
use services::services::filesystem::{DirectoryEntry, DirectoryListResponse, FilesystemError};
use utils::response::ApiResponse;
use uuid::Uuid;

use crate::{DeploymentImpl, error::ApiError};

#[derive(Debug, Deserialize)]
pub struct ListDirectoryQuery {
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateDirectoryRequest {
    pub parent_path: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RenameDirectoryRequest {
    pub path: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct OpenInExplorerRequest {
    pub path: String,
    #[serde(default)]
    pub workspace_path: Option<String>,
    #[serde(default)]
    pub session_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct OpenInExplorerResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SelectDirectoryRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub initial_directory: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SelectDirectoryResponse {
    pub path: Option<String>,
    pub cancelled: bool,
}

fn open_in_explorer_response(ok: bool, error: Option<String>) -> Json<OpenInExplorerResponse> {
    Json(OpenInExplorerResponse { ok, error })
}

fn filesystem_error_message(operation: &str, error: FilesystemError) -> String {
    match error {
        FilesystemError::DirectoryDoesNotExist => "Directory does not exist".to_string(),
        FilesystemError::PathIsNotDirectory => "Path is not a directory".to_string(),
        FilesystemError::Io(error) => {
            tracing::error!("Failed to {}: {}", operation, error);
            format!("Failed to {operation}: {error}")
        }
        other => other.to_string(),
    }
}

/// Largest preview a reply's file link returns; longer files are cut here.
const WORKSPACE_FILE_PREVIEW_BYTES: usize = 1024 * 1024;

#[derive(Debug, Deserialize)]
pub struct WorkspaceFileQuery {
    pub session_id: Uuid,
    pub path: String,
    /// The workspace the reply came from, tried first. It only reorders the
    /// chat's own workspaces; a path outside them is ignored.
    #[serde(default)]
    pub workspace_path: Option<String>,
}

/// Move the workspace a reply came from to the front. Returns whether it is
/// one of the chat's workspaces, so the lookup can stay inside it.
fn prefer_workspace(
    mut workspace_paths: Vec<String>,
    preferred: Option<&str>,
) -> (Vec<String>, bool) {
    let Some(preferred) = preferred.map(str::trim).filter(|path| !path.is_empty()) else {
        return (workspace_paths, false);
    };
    if let Some(index) = workspace_paths
        .iter()
        .position(|path| path.trim() == preferred)
    {
        let path = workspace_paths.remove(index);
        workspace_paths.insert(0, path);
        return (workspace_paths, true);
    }
    (workspace_paths, false)
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct WorkspaceFileContent {
    pub path: String,
    pub content: String,
    pub truncated: bool,
    /// The file is not valid UTF-8, so `content` was changed by decoding.
    pub lossy: bool,
}

/// Where a previewed file lives: a canonical workspace root and the file's
/// path below it, after resolving `..` and symlinks.
///
/// With `pinned`, a relative path is looked up only in the first workspace
/// (the one the reply came from). Without it, a relative path found in more
/// than one workspace is refused rather than showing one copy at random.
fn resolve_workspace_file(
    path: &str,
    workspace_paths: &[String],
    pinned: bool,
) -> Result<(PathBuf, PathBuf), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Path is required".to_string());
    }
    let requested = Path::new(trimmed);
    let roots: Vec<PathBuf> = workspace_paths
        .iter()
        .map(|root| root.trim())
        .filter(|root| !root.is_empty())
        .filter_map(|root| std::fs::canonicalize(root).ok())
        .collect();
    let candidates: Vec<PathBuf> = if requested.is_absolute() {
        vec![requested.to_path_buf()]
    } else {
        validate_workspace_relative_path(requested)?;
        if pinned {
            // The first listed workspace is the reply's own. If it cannot be
            // opened, refuse instead of falling back to another workspace.
            let pinned_root = workspace_paths
                .first()
                .map(|root| root.trim())
                .and_then(|root| std::fs::canonicalize(root).ok())
                .ok_or_else(|| "The reply's workspace is no longer available".to_string())?;
            vec![pinned_root.join(requested)]
        } else {
            roots.iter().map(|root| root.join(requested)).collect()
        }
    };
    let mut found: Vec<(PathBuf, PathBuf)> = Vec::new();
    for resolved in candidates
        .iter()
        .filter_map(|candidate| std::fs::canonicalize(candidate).ok())
    {
        let hit = roots.iter().find_map(|root| {
            let relative = resolved.strip_prefix(root).ok()?;
            (!relative.as_os_str().is_empty()).then(|| (root.clone(), relative.to_path_buf()))
        });
        if let Some(hit) = hit
            && !found
                .iter()
                .any(|(root, relative)| root.join(relative) == hit.0.join(&hit.1))
        {
            found.push(hit);
        }
    }
    match found.len() {
        0 => Err("File not found in this chat's workspace".to_string()),
        1 => Ok(found.remove(0)),
        _ => Err(
            "This path exists in more than one of this chat's workspaces; open it from the reply that mentioned it"
                .to_string(),
        ),
    }
}

/// Open `relative` below the directory `root` one component at a time, each
/// opened relative to the directory before it and refusing symlinks. A
/// directory swapped for a link after the path was checked cannot redirect
/// the read outside the workspace.
#[cfg(unix)]
fn open_beneath(root: &Path, relative: &Path) -> std::io::Result<std::fs::File> {
    use std::{
        ffi::{CString, OsStr},
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::ffi::OsStrExt,
        },
    };

    use nix::libc;

    fn open_at(dir: Option<&OwnedFd>, name: &OsStr, flags: i32) -> std::io::Result<OwnedFd> {
        let name = CString::new(name.as_bytes())
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        // SAFETY: `name` is a valid C string and `dir` an open descriptor.
        let fd = unsafe {
            match dir {
                Some(dir) => libc::openat(dir.as_raw_fd(), name.as_ptr(), flags),
                None => libc::open(name.as_ptr(), flags),
            }
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `fd` was just returned by open/openat and is owned here.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let mut dir = open_at(None, root.as_os_str(), flags | libc::O_DIRECTORY)?;
    let components: Vec<_> = relative.components().collect();
    let Some((last, parents)) = components.split_last() else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    for component in parents {
        let Component::Normal(name) = component else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        dir = open_at(Some(&dir), name, flags | libc::O_DIRECTORY)?;
    }
    let Component::Normal(name) = last else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    // Non-blocking so a FIFO cannot hang the request.
    let file = open_at(Some(&dir), name, flags | libc::O_NONBLOCK)?;
    Ok(std::fs::File::from(file))
}

#[cfg(not(unix))]
fn open_beneath(root: &Path, relative: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::open(root.join(relative))
}

fn read_resolved_workspace_file(
    root: &Path,
    relative: &Path,
) -> Result<WorkspaceFileContent, String> {
    use std::io::Read as _;
    let file = open_beneath(root, relative).map_err(|_| "Could not open the file".to_string())?;
    // The type comes from the opened file itself, not from the path.
    if !file.metadata().map_err(|err| err.to_string())?.is_file() {
        return Err("Path is not a file".to_string());
    }
    let mut bytes = Vec::new();
    file.take(WORKSPACE_FILE_PREVIEW_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    let truncated = bytes.len() > WORKSPACE_FILE_PREVIEW_BYTES;
    bytes.truncate(WORKSPACE_FILE_PREVIEW_BYTES);
    if bytes.contains(&0) {
        return Err("Binary files cannot be previewed".to_string());
    }
    let content = String::from_utf8_lossy(&bytes);
    let lossy = matches!(content, std::borrow::Cow::Owned(_));
    Ok(WorkspaceFileContent {
        path: root.join(relative).to_string_lossy().into_owned(),
        content: content.into_owned(),
        truncated,
        lossy,
    })
}

#[cfg(test)]
fn read_workspace_text_file(
    path: &str,
    workspace_paths: &[String],
) -> Result<WorkspaceFileContent, String> {
    let (root, relative) = resolve_workspace_file(path, workspace_paths, false)?;
    read_resolved_workspace_file(&root, &relative)
}

/// The ways a reply could have written this file's path.
#[cfg(test)]
fn mention_candidates(requested: &str, relative: &Path) -> Vec<String> {
    mention_candidates_in(requested, relative, None)
}

/// The spellings under which the chat may have mentioned this file: as
/// requested, without `./`, relative to its workspace, and as an absolute
/// path inside that workspace.
fn mention_candidates_in(requested: &str, relative: &Path, root: Option<&Path>) -> Vec<String> {
    let mut candidates = vec![
        requested.trim().to_string(),
        requested.trim().trim_start_matches("./").to_string(),
        relative.to_string_lossy().into_owned(),
    ];
    if let Some(root) = root {
        candidates.push(root.join(relative).to_string_lossy().into_owned());
    }
    candidates.retain(|candidate| !candidate.is_empty());
    candidates.dedup();
    candidates
}

/// Characters that can continue a path, so a mention of `docs/data.md`
/// is not a mention of `data.md` or `a.md`, and `.env.example` is not `.env`.
fn is_path_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '\\' | '~')
}

/// Whether `text` names exactly `path`: every occurrence must start and end
/// at a path boundary. A trailing `.` that ends a sentence still counts.
fn mentions_exact_path(text: &str, path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    text.match_indices(path).any(|(start, _)| {
        let before_ok = text[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !is_path_char(c));
        let mut rest = text[start + path.len()..].chars();
        // Periods that end the token are punctuation (`see a.md.` or
        // `a.md...`); periods followed by more of a name (`a.md..draft`) are
        // part of a longer name.
        let after_ok = rest.find(|&c| c != '.').is_none_or(|c| !is_path_char(c));
        before_ok && after_ok
    })
}

/// Only files the chat itself mentioned (in a message, its metadata, or a
/// reported artifact) can be previewed, not every file in its workspaces.
/// The database narrows the rows; each one must then name the path exactly.
async fn file_mentioned_in_session(
    pool: &sqlx::SqlitePool,
    session_id: Uuid,
    candidates: &[String],
) -> Result<bool, sqlx::Error> {
    for candidate in candidates {
        let texts = sqlx::query_scalar::<_, String>(
            "SELECT content FROM chat_messages WHERE session_id = ?1 AND instr(content, ?2) > 0 \
             UNION ALL \
             SELECT content FROM chat_work_items WHERE session_id = ?1 AND instr(content, ?2) > 0",
        )
        .bind(session_id)
        .bind(candidate)
        .fetch_all(pool)
        .await?;
        if texts
            .iter()
            .any(|text| mentions_exact_path(text, candidate))
        {
            return Ok(true);
        }
        // Metadata is stored as JSON, where a path such as `docs\report.md`
        // is escaped. Narrow by the escaped spelling, then check the decoded
        // string values.
        let metas = sqlx::query_scalar::<_, String>(
            "SELECT CAST(meta AS TEXT) FROM chat_messages \
              WHERE session_id = ?1 AND instr(CAST(meta AS TEXT), ?2) > 0",
        )
        .bind(session_id)
        .bind(json_escaped(candidate))
        .fetch_all(pool)
        .await?;
        if metas
            .iter()
            .any(|meta| json_mentions_exact_path(meta, candidate))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `text` as it appears inside a JSON string, without the quotes.
fn json_escaped(text: &str) -> String {
    let quoted = serde_json::to_string(text).unwrap_or_default();
    quoted
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(&quoted)
        .to_string()
}

/// Whether a string value anywhere in the JSON document names exactly `path`.
fn json_mentions_exact_path(json: &str, path: &str) -> bool {
    fn walk(value: &serde_json::Value, path: &str) -> bool {
        match value {
            serde_json::Value::String(text) => mentions_exact_path(text, path),
            serde_json::Value::Array(items) => items.iter().any(|item| walk(item, path)),
            serde_json::Value::Object(map) => map.values().any(|item| walk(item, path)),
            _ => false,
        }
    }
    serde_json::from_str::<serde_json::Value>(json).is_ok_and(|value| walk(&value, path))
}

/// A relative path from a reply whose workspace is no longer one of the
/// chat's: it must not be looked up in the other workspaces instead.
fn reply_workspace_left_chat(preferred: Option<&str>, pinned: bool, path: &str) -> bool {
    let named = preferred.is_some_and(|path| !path.trim().is_empty());
    named && !pinned && !Path::new(path.trim()).is_absolute()
}

/// The checks every preview passes: the file is inside one of the chat's
/// workspaces and the chat mentioned its exact path. `Ok(Err(..))` is a
/// refusal to show the user; `Err(..)` is a server error.
async fn authorize_workspace_file(
    pool: &sqlx::SqlitePool,
    query: &WorkspaceFileQuery,
) -> Result<Result<(PathBuf, PathBuf), String>, ApiError> {
    let workspace_paths = list_open_workspace_paths(pool, query.session_id)
        .await
        .map_err(|err| ApiError::BadRequest(err.to_string()))?;
    let (workspace_paths, pinned) =
        prefer_workspace(workspace_paths, query.workspace_path.as_deref());
    if reply_workspace_left_chat(query.workspace_path.as_deref(), pinned, &query.path) {
        return Ok(Err(
            "The reply's workspace is no longer part of this chat".to_string()
        ));
    }
    let requested = query.path.clone();
    let resolved = tokio::task::spawn_blocking(move || {
        resolve_workspace_file(&requested, &workspace_paths, pinned)
    })
    .await
    .map_err(|err| ApiError::BadRequest(err.to_string()))?;
    let (root, relative) = match resolved {
        Ok(found) => found,
        Err(message) => return Ok(Err(message)),
    };
    let candidates = mention_candidates_in(&query.path, &relative, Some(&root));
    if !file_mentioned_in_session(pool, query.session_id, &candidates)
        .await
        .map_err(|err| ApiError::BadRequest(err.to_string()))?
    {
        return Ok(Err(
            "Only files mentioned in this chat can be previewed".to_string()
        ));
    }
    Ok(Ok((root, relative)))
}

pub async fn read_workspace_file(
    State(deployment): State<DeploymentImpl>,
    Query(query): Query<WorkspaceFileQuery>,
) -> Result<ResponseJson<ApiResponse<WorkspaceFileContent>>, ApiError> {
    let (root, relative) = match authorize_workspace_file(&deployment.db().pool, &query).await? {
        Ok(found) => found,
        Err(message) => return Ok(ResponseJson(ApiResponse::error(&message))),
    };
    let result =
        tokio::task::spawn_blocking(move || read_resolved_workspace_file(&root, &relative))
            .await
            .map_err(|err| ApiError::BadRequest(err.to_string()))?;
    Ok(ResponseJson(match result {
        Ok(file) => ApiResponse::success(file),
        Err(message) => ApiResponse::error(&message),
    }))
}

/// Largest image or PDF the preview serves.
const WORKSPACE_IMAGE_PREVIEW_BYTES: u64 = 20 * 1024 * 1024;

const PDF_TYPE: &str = "application/pdf";

/// The type a raw preview serves, from the file name: images and PDF.
/// Anything else is refused, so this endpoint never serves pages or scripts.
fn workspace_image_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "pdf" => PDF_TYPE,
        _ => return None,
    })
}

/// Whether the bytes really are the image type the extension claims, so a
/// renamed text or HTML file is refused rather than served as a picture.
fn image_bytes_match(content_type: &str, bytes: &[u8]) -> bool {
    let starts = |magic: &[u8]| bytes.starts_with(magic);
    let ftyp_brand = || (bytes.len() >= 12 && &bytes[4..8] == b"ftyp").then(|| &bytes[8..12]);
    match content_type {
        "image/png" => starts(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => starts(b"\xff\xd8\xff"),
        "image/gif" => starts(b"GIF87a") || starts(b"GIF89a"),
        "image/webp" => bytes.len() >= 12 && starts(b"RIFF") && &bytes[8..12] == b"WEBP",
        "image/bmp" => starts(b"BM"),
        "image/x-icon" => starts(b"\x00\x00\x01\x00"),
        "image/avif" => ftyp_brand().is_some_and(|brand| brand == b"avif" || brand == b"avis"),
        "image/heic" | "image/heif" => ftyp_brand().is_some_and(|brand| {
            matches!(
                brand,
                b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1"
            )
        }),
        PDF_TYPE => starts(b"%PDF-"),
        "image/svg+xml" => {
            let head =
                String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]).to_ascii_lowercase();
            head.trim_start_matches('\u{feff}')
                .trim_start()
                .starts_with('<')
                && head.contains("<svg")
        }
        _ => false,
    }
}

/// Enough of a file's start to check what it is (see `image_bytes_match`).
const WORKSPACE_IMAGE_HEAD_BYTES: u64 = 4096;

#[cfg(test)]
fn read_resolved_workspace_image(root: &Path, relative: &Path) -> Result<Vec<u8>, String> {
    read_workspace_image_bytes(root, relative, false)
}

/// The file's bytes, or with `head_only` just its start: a HEAD request
/// checks a file without reading all of it.
fn read_workspace_image_bytes(
    root: &Path,
    relative: &Path,
    head_only: bool,
) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let file = open_beneath(root, relative).map_err(|_| "Could not open the file".to_string())?;
    let metadata = file.metadata().map_err(|err| err.to_string())?;
    if !metadata.is_file() {
        return Err("Path is not a file".to_string());
    }
    if metadata.len() > WORKSPACE_IMAGE_PREVIEW_BYTES {
        return Err("The file is too large to preview".to_string());
    }
    let mut bytes = Vec::new();
    if head_only {
        file.take(WORKSPACE_IMAGE_HEAD_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|err| err.to_string())?;
        return Ok(bytes);
    }
    file.take(WORKSPACE_IMAGE_PREVIEW_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    if bytes.len() as u64 > WORKSPACE_IMAGE_PREVIEW_BYTES {
        return Err("The file is too large to preview".to_string());
    }
    Ok(bytes)
}

/// An image a reply mentioned, served under the same checks as text preview
/// and with the sandboxed headers used for every user or agent file.
pub async fn read_workspace_image(
    State(deployment): State<DeploymentImpl>,
    method: axum::http::Method,
    Query(query): Query<WorkspaceFileQuery>,
) -> Result<axum::response::Response, ApiError> {
    use axum::{http::StatusCode, response::IntoResponse};
    let refuse = |status: StatusCode, message: String| (status, message).into_response();
    let head_only = method == axum::http::Method::HEAD;
    let Some(content_type) = workspace_image_type(Path::new(&query.path)) else {
        return Ok(refuse(
            StatusCode::BAD_REQUEST,
            "Not an image or PDF".to_string(),
        ));
    };
    let (root, relative) = match authorize_workspace_file(&deployment.db().pool, &query).await? {
        Ok(found) => found,
        Err(message) => return Ok(refuse(StatusCode::FORBIDDEN, message)),
    };
    let name = relative
        .file_name()
        .map(|name| name.to_string_lossy().replace(['"', '\\', '\r', '\n'], "_"))
        .unwrap_or_else(|| "image".to_string());
    let bytes = tokio::task::spawn_blocking(move || {
        read_workspace_image_bytes(&root, &relative, head_only)
    })
    .await
    .map_err(|err| ApiError::BadRequest(err.to_string()))?;
    let bytes = match bytes {
        Ok(bytes) => bytes,
        Err(message) => return Ok(refuse(StatusCode::UNPROCESSABLE_ENTITY, message)),
    };
    if !image_bytes_match(content_type, &bytes) {
        return Ok(refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "The file content does not match its extension".to_string(),
        ));
    }
    pdf_or_image_response(content_type, &name, bytes)
}

/// Images get the sandboxed policy used for every user or agent file. A PDF
/// cannot: browsers refuse to run their PDF viewer in a sandboxed document,
/// so it gets nosniff, may only be framed by this app, and nothing else; the
/// viewer keeps a PDF's own scripts away from this origin.
fn pdf_or_image_response(
    content_type: &str,
    name: &str,
    bytes: Vec<u8>,
) -> Result<axum::response::Response, ApiError> {
    use axum::http::header;
    let builder = if content_type == PDF_TYPE {
        axum::response::Response::builder()
            .header(header::CONTENT_TYPE, PDF_TYPE)
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(header::CONTENT_SECURITY_POLICY, "frame-ancestors 'self'")
            .header(
                header::CONTENT_DISPOSITION,
                format!("inline; filename=\"{name}\""),
            )
    } else {
        let serve = crate::routes::untrusted_file::serve_as(Some(content_type));
        crate::routes::untrusted_file::apply(axum::response::Response::builder(), &serve).header(
            header::CONTENT_DISPOSITION,
            crate::routes::untrusted_file::disposition(&serve, name),
        )
    };
    builder
        .header(header::CACHE_CONTROL, "no-store")
        .body(axum::body::Body::from(bytes))
        .map_err(|err| ApiError::BadRequest(err.to_string()))
}

fn filesystem_error_response<T>(
    operation: &str,
    error: FilesystemError,
) -> ResponseJson<ApiResponse<T>> {
    ResponseJson(ApiResponse::error(&filesystem_error_message(
        operation, error,
    )))
}

fn clean_optional_string(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn selected_path_from_output(
    output: std::process::Output,
    cancelled_status_codes: &[i32],
) -> Result<Option<String>, String> {
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if output.status.success() {
        return Ok((!stdout.is_empty()).then_some(stdout));
    }

    let code = output.status.code();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if stdout.is_empty()
        && code
            .map(|code| cancelled_status_codes.contains(&code))
            .unwrap_or(false)
    {
        return Ok(None);
    }
    if stderr.to_lowercase().contains("user canceled") {
        return Ok(None);
    }

    Err(if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("Directory picker exited with status {}", output.status)
    })
}

#[cfg(target_os = "windows")]
fn select_directory_native(
    title: Option<String>,
    initial_directory: Option<String>,
) -> Result<Option<String>, String> {
    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms
$dialog = New-Object System.Windows.Forms.FolderBrowserDialog
$dialog.ShowNewFolderButton = $true
$title = [Environment]::GetEnvironmentVariable('OPENTEAMS_PICKER_TITLE')
if (![string]::IsNullOrWhiteSpace($title)) {
  $dialog.Description = $title
}
$initial = [Environment]::GetEnvironmentVariable('OPENTEAMS_PICKER_INITIAL')
if (![string]::IsNullOrWhiteSpace($initial) -and [System.IO.Directory]::Exists($initial)) {
  $dialog.SelectedPath = $initial
}
$result = $dialog.ShowDialog()
if ($result -eq [System.Windows.Forms.DialogResult]::OK) {
  [Console]::WriteLine($dialog.SelectedPath)
}
"#;

    let mut command = Command::new("powershell.exe");
    command.args([
        "-NoProfile",
        "-STA",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        script,
    ]);
    if let Some(title) = title {
        command.env("OPENTEAMS_PICKER_TITLE", title);
    }
    if let Some(initial_directory) = initial_directory {
        command.env("OPENTEAMS_PICKER_INITIAL", initial_directory);
    }

    let output = command
        .output()
        .map_err(|err| format!("Failed to open directory picker: {err}"))?;
    selected_path_from_output(output, &[])
}

#[cfg(target_os = "macos")]
fn select_directory_native(
    title: Option<String>,
    initial_directory: Option<String>,
) -> Result<Option<String>, String> {
    let script = r#"
on run argv
  set promptText to "Select directory"
  if (count of argv) >= 1 and item 1 of argv is not "" then
    set promptText to item 1 of argv
  end if
  if (count of argv) >= 2 and item 2 of argv is not "" then
    set chosenFolder to choose folder with prompt promptText default location (POSIX file (item 2 of argv))
  else
    set chosenFolder to choose folder with prompt promptText
  end if
  return POSIX path of chosenFolder
end run
"#;
    let mut command = Command::new("osascript");
    command.args(["-e", script, "--"]);
    command.arg(title.unwrap_or_else(|| "Select directory".to_string()));
    if let Some(initial_directory) =
        initial_directory.filter(|path| Path::new(path.as_str()).is_dir())
    {
        command.arg(initial_directory);
    }

    let output = command
        .output()
        .map_err(|err| format!("Failed to open directory picker: {err}"))?;
    selected_path_from_output(output, &[1])
}

#[cfg(all(unix, not(target_os = "macos")))]
fn select_directory_native(
    title: Option<String>,
    initial_directory: Option<String>,
) -> Result<Option<String>, String> {
    let title = title.unwrap_or_else(|| "Select directory".to_string());
    let initial_directory = initial_directory.filter(|path| Path::new(path.as_str()).is_dir());

    let mut zenity = Command::new("zenity");
    zenity
        .args(["--file-selection", "--directory", "--title"])
        .arg(&title);
    if let Some(initial_directory) = initial_directory.as_deref() {
        zenity.arg("--filename").arg(initial_directory);
    }
    match zenity.output() {
        Ok(output) => return selected_path_from_output(output, &[1]),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(format!("Failed to open directory picker: {err}")),
    }

    let mut kdialog = Command::new("kdialog");
    kdialog.args(["--title", &title, "--getexistingdirectory"]);
    if let Some(initial_directory) = initial_directory.as_deref() {
        kdialog.arg(initial_directory);
    }
    match kdialog.output() {
        Ok(output) => selected_path_from_output(output, &[1]),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Err("No native directory picker is available (tried zenity and kdialog).".to_string())
        }
        Err(err) => Err(format!("Failed to open directory picker: {err}")),
    }
}

fn validate_workspace_relative_path(path: &Path) -> Result<(), String> {
    for component in path.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("Path must stay within workspace".to_string());
            }
        }
    }

    Ok(())
}

fn resolve_open_target_path(payload: &OpenInExplorerRequest) -> Result<PathBuf, String> {
    let trimmed_path = payload.path.trim();
    if trimmed_path.is_empty() {
        return Err("Path is required".to_string());
    }

    let requested_path = Path::new(trimmed_path);
    if requested_path.is_absolute() {
        return Ok(requested_path.to_path_buf());
    }

    let Some(workspace_path) = payload.workspace_path.as_deref().map(str::trim) else {
        return Ok(PathBuf::from(trimmed_path));
    };
    if workspace_path.is_empty() {
        return Ok(PathBuf::from(trimmed_path));
    }

    validate_workspace_relative_path(requested_path)?;

    Ok(Path::new(workspace_path).join(requested_path))
}

fn resolve_relative_target_in_workspaces(
    requested_path: &Path,
    workspace_paths: &[String],
) -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = workspace_paths
        .iter()
        .map(|path| path.trim())
        .filter(|path| !path.is_empty())
        .map(|workspace_path| Path::new(workspace_path).join(requested_path))
        .collect();

    candidates
        .iter()
        .find(|candidate| candidate.exists())
        .cloned()
        .or_else(|| candidates.into_iter().next())
}

async fn list_open_workspace_paths(
    pool: &sqlx::SqlitePool,
    session_id: Uuid,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        r#"
        SELECT workspace_path
        FROM (
            SELECT sessions.default_workspace_path AS workspace_path,
                   0 AS priority
            FROM chat_sessions sessions
            WHERE sessions.id = ?1
              AND sessions.default_workspace_path IS NOT NULL
              AND trim(sessions.default_workspace_path) != ''

            UNION

            SELECT session_agents.workspace_path AS workspace_path,
                   1 AS priority
            FROM chat_session_agents session_agents
            WHERE session_agents.session_id = ?1
              AND session_agents.workspace_path IS NOT NULL
              AND trim(session_agents.workspace_path) != ''

            UNION

            SELECT runs.workspace_path AS workspace_path,
                   2 AS priority
            FROM chat_runs runs
            WHERE runs.session_id = ?1
              AND runs.workspace_path IS NOT NULL
              AND trim(runs.workspace_path) != ''
        ) workspaces
        GROUP BY workspace_path
        ORDER BY MIN(priority) ASC, lower(workspace_path) ASC
        "#,
    )
    .bind(session_id)
    .fetch_all(pool)
    .await
}

async fn resolve_open_target_path_for_open(
    pool: &sqlx::SqlitePool,
    payload: &OpenInExplorerRequest,
) -> Result<PathBuf, String> {
    let resolved = resolve_open_target_path(payload)?;
    if resolved.is_absolute()
        || payload
            .workspace_path
            .as_deref()
            .is_some_and(|path| !path.trim().is_empty())
    {
        return Ok(resolved);
    }

    let Some(session_id) = payload.session_id else {
        return Ok(resolved);
    };

    validate_workspace_relative_path(&resolved)?;

    let workspace_paths = list_open_workspace_paths(pool, session_id)
        .await
        .map_err(|err| err.to_string())?;
    Ok(resolve_relative_target_in_workspaces(&resolved, &workspace_paths).unwrap_or(resolved))
}

fn spawn_detached_command(command: &mut Command) -> Result<(), std::io::Error> {
    command.current_dir(safe_detached_command_cwd());
    let _child = command.spawn()?;
    Ok(())
}

fn safe_detached_command_cwd() -> std::path::PathBuf {
    std::env::temp_dir()
}

fn absolute_open_target_path(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        return path;
    }

    match std::env::current_dir() {
        Ok(cwd) => cwd.join(&path),
        Err(_) => path,
    }
}

#[cfg(target_os = "macos")]
fn spawn_open_in_explorer(path: &Path, is_directory: bool) -> Result<(), std::io::Error> {
    let mut command = Command::new("open");
    if is_directory {
        command.args(["-a", "Finder"]).arg(path);
    } else {
        command.arg("-R").arg(path);
    }
    spawn_detached_command(&mut command)?;

    let mut activate = Command::new("osascript");
    activate.args(["-e", "tell application \"Finder\" to activate"]);
    let _ = spawn_detached_command(&mut activate);
    Ok(())
}

#[cfg(target_os = "windows")]
fn spawn_open_in_explorer(path: &Path, is_directory: bool) -> Result<(), std::io::Error> {
    if !is_directory {
        match windows_select_file_in_explorer(path) {
            Ok(()) => return Ok(()),
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "Failed to select file through Windows Shell API, falling back to explorer.exe"
                );
            }
        }
    }

    let mut command = Command::new("explorer");
    for arg in windows_explorer_args(path, is_directory) {
        command.arg(arg);
    }
    spawn_detached_command(&mut command)
}

#[cfg(target_os = "windows")]
fn windows_explorer_args(path: &Path, is_directory: bool) -> Vec<std::ffi::OsString> {
    if is_directory {
        return vec![windows_normalized_shell_path(path)];
    }

    vec![
        std::ffi::OsString::from("/select,"),
        windows_normalized_shell_path(path),
    ]
}

#[cfg(target_os = "windows")]
fn windows_normalized_shell_path(path: &Path) -> std::ffi::OsString {
    std::ffi::OsString::from(path.to_string_lossy().replace('/', "\\"))
}

#[cfg(target_os = "windows")]
fn windows_select_file_in_explorer(path: &Path) -> Result<(), std::io::Error> {
    let path = path.to_path_buf();
    std::thread::spawn(move || windows_select_file_in_explorer_on_current_thread(&path))
        .join()
        .map_err(|_| std::io::Error::other("Windows Shell API thread panicked"))?
}

#[cfg(target_os = "windows")]
fn windows_select_file_in_explorer_on_current_thread(path: &Path) -> Result<(), std::io::Error> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::{
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems},
    };

    const S_OK: i32 = 0;
    const S_FALSE: i32 = 1;
    const RPC_E_CHANGED_MODE: i32 = 0x80010106u32 as i32;

    let shell_path = windows_normalized_shell_path(path);
    let wide_path: Vec<u16> = shell_path.encode_wide().chain(std::iter::once(0)).collect();

    unsafe {
        let init_result = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let should_uninitialize = init_result == S_OK || init_result == S_FALSE;
        if init_result < 0 && init_result != RPC_E_CHANGED_MODE {
            return Err(hresult_error("CoInitializeEx", init_result));
        }

        let pidl = ILCreateFromPathW(wide_path.as_ptr());
        if pidl.is_null() {
            if should_uninitialize {
                CoUninitialize();
            }
            return Err(std::io::Error::other(
                "ILCreateFromPathW failed to create a shell item",
            ));
        }

        let select_result = SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0);
        ILFree(pidl);
        if should_uninitialize {
            CoUninitialize();
        }

        if select_result >= 0 {
            Ok(())
        } else {
            Err(hresult_error("SHOpenFolderAndSelectItems", select_result))
        }
    }
}

#[cfg(target_os = "windows")]
fn hresult_error(context: &str, hresult: i32) -> std::io::Error {
    std::io::Error::other(format!(
        "{context} failed with HRESULT 0x{:08X}",
        hresult as u32
    ))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn spawn_open_in_explorer(path: &Path, is_directory: bool) -> Result<(), std::io::Error> {
    let mut command = Command::new("xdg-open");
    if is_directory {
        command.arg(path);
        return spawn_detached_command(&mut command);
    }

    if try_show_item_via_freedesktop_file_manager(path).unwrap_or(false) {
        return Ok(());
    }

    if try_show_item_via_linux_file_manager(path).unwrap_or(false) {
        return Ok(());
    }

    command.arg(path.parent().unwrap_or(path));
    spawn_detached_command(&mut command)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn try_show_item_via_freedesktop_file_manager(path: &Path) -> Result<bool, std::io::Error> {
    let Some(uri) = file_uri_for_path(path) else {
        return Ok(false);
    };

    let mut command = Command::new("dbus-send");
    command.args(freedesktop_file_manager_show_items_args(&uri));

    match command.status() {
        Ok(status) => Ok(status.success()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn file_uri_for_path(path: &Path) -> Option<String> {
    url::Url::from_file_path(path)
        .ok()
        .map(|url| url.to_string())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn freedesktop_file_manager_show_items_args(uri: &str) -> Vec<std::ffi::OsString> {
    vec![
        std::ffi::OsString::from("--session"),
        std::ffi::OsString::from("--dest=org.freedesktop.FileManager1"),
        std::ffi::OsString::from("--type=method_call"),
        std::ffi::OsString::from("/org/freedesktop/FileManager1"),
        std::ffi::OsString::from("org.freedesktop.FileManager1.ShowItems"),
        std::ffi::OsString::from(format!("array:string:{uri}")),
        std::ffi::OsString::from("string:"),
    ]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn try_show_item_via_linux_file_manager(path: &Path) -> Result<bool, std::io::Error> {
    for (program, args) in linux_file_manager_select_commands(path) {
        let mut command = Command::new(program);
        command.args(args);
        match spawn_detached_command(&mut command) {
            Ok(()) => return Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }

    Ok(false)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn linux_file_manager_select_commands(path: &Path) -> Vec<(&'static str, Vec<std::ffi::OsString>)> {
    let select_arg = path.as_os_str().to_os_string();
    vec![
        (
            "nautilus",
            vec![std::ffi::OsString::from("--select"), select_arg.clone()],
        ),
        (
            "dolphin",
            vec![std::ffi::OsString::from("--select"), select_arg.clone()],
        ),
        (
            "caja",
            vec![std::ffi::OsString::from("--select"), select_arg.clone()],
        ),
        (
            "thunar",
            vec![std::ffi::OsString::from("--select"), select_arg],
        ),
    ]
}

pub async fn open_in_explorer(
    State(deployment): State<DeploymentImpl>,
    Json(payload): Json<OpenInExplorerRequest>,
) -> Result<Json<OpenInExplorerResponse>, ApiError> {
    let target_path = match resolve_open_target_path_for_open(&deployment.db().pool, &payload).await
    {
        Ok(path) => path,
        Err(err) => return Ok(open_in_explorer_response(false, Some(err))),
    };
    let target_path = absolute_open_target_path(target_path);

    let metadata = match tokio::fs::metadata(&target_path).await {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(open_in_explorer_response(
                false,
                Some("Path does not exist".to_string()),
            ));
        }
        Err(err) => {
            return Ok(open_in_explorer_response(false, Some(err.to_string())));
        }
    };

    if !metadata.is_dir() && !metadata.is_file() {
        return Ok(open_in_explorer_response(
            false,
            Some("Path is not a file or directory".to_string()),
        ));
    }

    match spawn_open_in_explorer(&target_path, metadata.is_dir()) {
        Ok(()) => Ok(open_in_explorer_response(true, None)),
        Err(err) => Ok(open_in_explorer_response(false, Some(err.to_string()))),
    }
}

pub async fn list_directory(
    State(deployment): State<DeploymentImpl>,
    Query(query): Query<ListDirectoryQuery>,
) -> Result<ResponseJson<ApiResponse<DirectoryListResponse>>, ApiError> {
    match deployment.filesystem().list_directory(query.path).await {
        Ok(response) => Ok(ResponseJson(ApiResponse::success(response))),
        Err(error) => Ok(filesystem_error_response("read directory", error)),
    }
}

pub async fn create_directory(
    State(deployment): State<DeploymentImpl>,
    Json(payload): Json<CreateDirectoryRequest>,
) -> Result<ResponseJson<ApiResponse<DirectoryEntry>>, ApiError> {
    match deployment
        .filesystem()
        .create_directory(payload.parent_path, payload.name)
        .await
    {
        Ok(response) => Ok(ResponseJson(ApiResponse::success(response))),
        Err(error) => Ok(filesystem_error_response("create directory", error)),
    }
}

pub async fn rename_directory(
    State(deployment): State<DeploymentImpl>,
    Json(payload): Json<RenameDirectoryRequest>,
) -> Result<ResponseJson<ApiResponse<DirectoryEntry>>, ApiError> {
    match deployment
        .filesystem()
        .rename_directory(payload.path, payload.name)
        .await
    {
        Ok(response) => Ok(ResponseJson(ApiResponse::success(response))),
        Err(error) => Ok(filesystem_error_response("rename directory", error)),
    }
}

pub async fn list_roots(
    State(deployment): State<DeploymentImpl>,
) -> Result<ResponseJson<ApiResponse<Vec<DirectoryEntry>>>, ApiError> {
    Ok(ResponseJson(ApiResponse::success(
        deployment.filesystem().list_roots(),
    )))
}

pub async fn list_git_repos(
    State(deployment): State<DeploymentImpl>,
    Query(query): Query<ListDirectoryQuery>,
) -> Result<ResponseJson<ApiResponse<Vec<DirectoryEntry>>>, ApiError> {
    let res = if let Some(ref path) = query.path {
        deployment
            .filesystem()
            .list_git_repos(Some(path.clone()), 800, 1200, Some(3))
            .await
    } else {
        deployment
            .filesystem()
            .list_common_git_repos(800, 1200, Some(4))
            .await
    };
    match res {
        Ok(response) => Ok(ResponseJson(ApiResponse::success(response))),
        Err(error) => Ok(filesystem_error_response("read directory", error)),
    }
}

pub async fn select_directory(
    Json(payload): Json<SelectDirectoryRequest>,
) -> Result<ResponseJson<ApiResponse<SelectDirectoryResponse>>, ApiError> {
    let title = clean_optional_string(payload.title);
    let initial_directory = clean_optional_string(payload.initial_directory);
    match tokio::task::spawn_blocking(move || select_directory_native(title, initial_directory))
        .await
    {
        Ok(Ok(path)) => Ok(ResponseJson(ApiResponse::success(
            SelectDirectoryResponse {
                cancelled: path.is_none(),
                path,
            },
        ))),
        Ok(Err(error)) => Ok(ResponseJson(ApiResponse::error(&error))),
        Err(error) => Ok(ResponseJson(ApiResponse::error(&format!(
            "Directory picker task failed: {error}"
        )))),
    }
}

pub fn router() -> Router<DeploymentImpl> {
    Router::new()
        .route("/filesystem/roots", get(list_roots))
        .route(
            "/filesystem/directory",
            get(list_directory)
                .post(create_directory)
                .put(rename_directory),
        )
        .route("/filesystem/git-repos", get(list_git_repos))
        .route("/filesystem/select-directory", post(select_directory))
        .route("/filesystem/open-in-explorer", post(open_in_explorer))
        .route("/filesystem/workspace-file", get(read_workspace_file))
        .route("/filesystem/workspace-image", get(read_workspace_image))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefer_workspace_only_reorders_known_workspaces() {
        let paths = vec!["/a".to_string(), "/b".to_string()];
        assert_eq!(
            prefer_workspace(paths.clone(), Some("/b")),
            (vec!["/b".to_string(), "/a".to_string()], true)
        );
        assert_eq!(
            prefer_workspace(paths.clone(), Some("/etc")),
            (paths.clone(), false)
        );
        assert_eq!(prefer_workspace(paths.clone(), None), (paths, false));
    }

    #[test]
    fn a_path_in_two_workspaces_needs_the_reply_workspace() {
        let first = tempfile::tempdir().expect("first");
        let second = tempfile::tempdir().expect("second");
        for (dir, text) in [(&first, "first"), (&second, "second")] {
            std::fs::create_dir_all(dir.path().join("docs")).unwrap();
            std::fs::write(dir.path().join("docs/report.md"), text).unwrap();
        }
        std::fs::write(second.path().join("only.md"), "only").unwrap();
        let roots = vec![
            first.path().to_string_lossy().to_string(),
            second.path().to_string_lossy().to_string(),
        ];

        assert!(resolve_workspace_file("docs/report.md", &roots, false).is_err());
        assert!(resolve_workspace_file("only.md", &roots, false).is_ok());

        let (pinned_roots, pinned) = prefer_workspace(roots.clone(), Some(&roots[1]));
        assert!(pinned);
        let (root, _) = resolve_workspace_file("docs/report.md", &pinned_roots, pinned).unwrap();
        assert_eq!(root, std::fs::canonicalize(second.path()).unwrap());

        let (pinned_roots, pinned) = prefer_workspace(roots.clone(), Some(&roots[0]));
        assert!(resolve_workspace_file("only.md", &pinned_roots, pinned).is_err());
    }

    #[test]
    fn a_reply_workspace_that_left_the_chat_is_refused() {
        let roots = vec!["/a".to_string(), "/b".to_string()];
        let (_, pinned) = prefer_workspace(roots.clone(), Some("/removed"));
        assert!(!pinned);
        assert!(reply_workspace_left_chat(
            Some("/removed"),
            pinned,
            "docs/report.md"
        ));
        // An absolute path is still checked against the chat's workspaces.
        assert!(!reply_workspace_left_chat(
            Some("/removed"),
            pinned,
            "/b/docs/report.md"
        ));
        // Without a reply workspace, the unique-match search applies.
        assert!(!reply_workspace_left_chat(None, false, "docs/report.md"));
        assert!(!reply_workspace_left_chat(
            Some("  "),
            false,
            "docs/report.md"
        ));
        let (_, pinned) = prefer_workspace(roots, Some("/a"));
        assert!(!reply_workspace_left_chat(
            Some("/a"),
            pinned,
            "docs/report.md"
        ));
    }

    #[test]
    fn a_pinned_workspace_that_is_gone_is_refused() {
        let kept = tempfile::tempdir().expect("kept");
        std::fs::create_dir_all(kept.path().join("docs")).unwrap();
        std::fs::write(kept.path().join("docs/report.md"), "kept").unwrap();
        let gone = kept.path().join("deleted-workspace");
        let roots = vec![
            gone.to_string_lossy().to_string(),
            kept.path().to_string_lossy().to_string(),
        ];

        let (pinned_roots, pinned) = prefer_workspace(roots.clone(), Some(&roots[0]));
        assert!(pinned);
        assert!(resolve_workspace_file("docs/report.md", &pinned_roots, pinned).is_err());
    }

    #[test]
    fn text_that_is_not_utf8_is_marked_lossy() {
        let workspace = tempfile::tempdir().expect("workspace");
        std::fs::write(workspace.path().join("utf8.txt"), "caf\u{e9}\n").unwrap();
        std::fs::write(workspace.path().join("latin1.txt"), b"caf\xe9\n").unwrap();
        let roots = vec![workspace.path().to_string_lossy().to_string()];

        let utf8 = read_workspace_text_file("utf8.txt", &roots).unwrap();
        assert!(!utf8.lossy);
        let latin1 = read_workspace_text_file("latin1.txt", &roots).unwrap();
        assert!(latin1.lossy);
        assert!(!latin1.truncated);
    }

    #[test]
    fn read_workspace_text_file_stays_inside_the_workspace() {
        let workspace = tempfile::tempdir().expect("workspace");
        let outside = tempfile::tempdir().expect("outside");
        std::fs::create_dir_all(workspace.path().join("docs")).unwrap();
        std::fs::write(workspace.path().join("docs/report.md"), "# 報告").unwrap();
        std::fs::write(outside.path().join("secret.txt"), "no").unwrap();
        let roots = vec![workspace.path().to_string_lossy().to_string()];

        let file = read_workspace_text_file("docs/report.md", &roots).expect("read");
        assert_eq!(file.content, "# 報告");
        assert!(!file.truncated);

        let absolute = workspace.path().join("docs/report.md");
        assert!(read_workspace_text_file(&absolute.to_string_lossy(), &roots).is_ok());

        let escape = outside.path().join("secret.txt");
        assert!(read_workspace_text_file(&escape.to_string_lossy(), &roots).is_err());
        assert!(read_workspace_text_file("../secret.txt", &roots).is_err());
        assert!(read_workspace_text_file("docs", &roots).is_err());
        assert!(read_workspace_text_file("docs/report.md", &[]).is_err());

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&escape, workspace.path().join("link.txt")).unwrap();
            assert!(read_workspace_text_file("link.txt", &roots).is_err());
        }

        std::fs::write(workspace.path().join("blob.bin"), [1u8, 0, 2]).unwrap();
        assert!(read_workspace_text_file("blob.bin", &roots).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn open_beneath_refuses_a_directory_swapped_for_a_link() {
        let workspace = tempfile::tempdir().expect("workspace");
        let outside = tempfile::tempdir().expect("outside");
        std::fs::write(outside.path().join("report.md"), "outside").unwrap();
        let root = std::fs::canonicalize(workspace.path()).unwrap();
        // "docs" passed the check as a directory, then became a link out.
        std::os::unix::fs::symlink(outside.path(), root.join("docs")).unwrap();
        assert!(read_resolved_workspace_file(&root, Path::new("docs/report.md")).is_err());
        std::os::unix::fs::symlink(outside.path().join("report.md"), root.join("x.md")).unwrap();
        assert!(read_resolved_workspace_file(&root, Path::new("x.md")).is_err());
    }

    #[tokio::test]
    async fn only_files_the_chat_mentioned_pass() {
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::query("CREATE TABLE chat_messages (session_id BLOB, content TEXT, meta TEXT)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE chat_work_items (session_id BLOB, content TEXT)")
            .execute(&pool)
            .await
            .unwrap();
        let session = Uuid::new_v4();
        let other = Uuid::new_v4();
        sqlx::query("INSERT INTO chat_messages VALUES (?1, ?2, '{}'), (?3, ?4, '{}')")
            .bind(session)
            .bind(r#"[{"type":"artifact","content":["docs/report.md"]}]"#)
            .bind(other)
            .bind("see .env")
            .execute(&pool)
            .await
            .unwrap();
        let seen = |path: &str| mention_candidates(path, Path::new(path));
        assert!(
            file_mentioned_in_session(&pool, session, &seen("docs/report.md"))
                .await
                .unwrap()
        );
        sqlx::query("INSERT INTO chat_work_items VALUES (?1, ?2)")
            .bind(session)
            .bind(r#"["src/lib.rs"]"#)
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            file_mentioned_in_session(&pool, session, &seen("src/lib.rs"))
                .await
                .unwrap()
        );
        assert!(
            !file_mentioned_in_session(&pool, session, &seen(".env"))
                .await
                .unwrap()
        );
        // A longer name that merely contains the path is not a mention.
        sqlx::query("INSERT INTO chat_messages VALUES (?1, ?2, '{}')")
            .bind(session)
            .bind("see docs/data.md and config/.env.example")
            .execute(&pool)
            .await
            .unwrap();
        for unmentioned in ["a.md", "data.md", ".env", "config/.env"] {
            assert!(
                !file_mentioned_in_session(&pool, session, &seen(unmentioned))
                    .await
                    .unwrap(),
                "{unmentioned}"
            );
        }
        assert!(
            file_mentioned_in_session(&pool, session, &seen("docs/data.md"))
                .await
                .unwrap()
        );
    }

    #[test]
    fn only_image_files_are_served_as_images() {
        assert_eq!(
            workspace_image_type(Path::new("shots/a.PNG")),
            Some("image/png")
        );
        assert_eq!(
            workspace_image_type(Path::new("a.jpeg")),
            Some("image/jpeg")
        );
        assert_eq!(
            workspace_image_type(Path::new("logo.svg")),
            Some("image/svg+xml")
        );
        assert_eq!(
            workspace_image_type(Path::new("report.PDF")),
            Some(PDF_TYPE)
        );
        assert_eq!(workspace_image_type(Path::new("page.html")), None);
        assert_eq!(workspace_image_type(Path::new(".env")), None);
        assert_eq!(workspace_image_type(Path::new("noext")), None);
    }

    #[test]
    fn pdf_is_served_inline_without_the_sandbox_and_images_keep_it() {
        let pdf = pdf_or_image_response(PDF_TYPE, "r.pdf", b"%PDF-1.7".to_vec()).unwrap();
        let headers = pdf.headers();
        assert_eq!(headers["content-type"], PDF_TYPE);
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(headers["content-security-policy"], "frame-ancestors 'self'");
        assert!(
            headers["content-disposition"]
                .to_str()
                .unwrap()
                .starts_with("inline")
        );
        let png = pdf_or_image_response("image/png", "a.png", vec![]).unwrap();
        assert!(
            png.headers()["content-security-policy"]
                .to_str()
                .unwrap()
                .starts_with("sandbox")
        );
    }

    #[test]
    fn image_bytes_must_match_the_extension() {
        assert!(image_bytes_match("image/png", b"\x89PNG\r\n\x1a\nrest"));
        assert!(image_bytes_match("image/jpeg", b"\xff\xd8\xff\xe0"));
        assert!(image_bytes_match("image/gif", b"GIF89a..."));
        assert!(image_bytes_match(
            "image/webp",
            b"RIFF\x00\x00\x00\x00WEBPVP8 "
        ));
        assert!(image_bytes_match("image/avif", b"\x00\x00\x00\x1cftypavif"));
        assert!(image_bytes_match(
            "image/svg+xml",
            b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>"
        ));
        // A renamed HTML page, an empty file or a truncated header is refused.
        assert!(!image_bytes_match(
            "image/png",
            b"<html><script>alert(1)</script>"
        ));
        assert!(!image_bytes_match("image/png", b""));
        assert!(!image_bytes_match("image/webp", b"RIFF"));
        assert!(!image_bytes_match(
            "image/svg+xml",
            b"<html><body>not svg</body></html>"
        ));
        assert!(!image_bytes_match("image/jpeg", b"\x89PNG\r\n\x1a\n"));
        assert!(image_bytes_match(PDF_TYPE, b"%PDF-1.7\n"));
        assert!(!image_bytes_match(PDF_TYPE, b"<html>%PDF-</html>"));
    }

    #[test]
    fn image_reads_stay_beneath_the_workspace_and_under_the_limit() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.png"), [0x89, b'P', b'N', b'G', 0]).unwrap();
        assert_eq!(
            read_resolved_workspace_image(root.path(), Path::new("a.png")).unwrap(),
            vec![0x89, b'P', b'N', b'G', 0]
        );
        assert!(read_resolved_workspace_image(root.path(), Path::new("missing.png")).is_err());
        let big = std::fs::File::create(root.path().join("big.png")).unwrap();
        big.set_len(WORKSPACE_IMAGE_PREVIEW_BYTES + 1).unwrap();
        assert!(read_resolved_workspace_image(root.path(), Path::new("big.png")).is_err());
    }

    #[test]
    fn a_head_check_reads_only_the_start_but_keeps_every_refusal() {
        let root = tempfile::tempdir().unwrap();
        let mut pdf = b"%PDF-1.7\n".to_vec();
        pdf.resize(1_000_000, b' ');
        std::fs::write(root.path().join("a.pdf"), &pdf).unwrap();
        let head = read_workspace_image_bytes(root.path(), Path::new("a.pdf"), true).unwrap();
        assert_eq!(head.len() as u64, WORKSPACE_IMAGE_HEAD_BYTES);
        assert!(image_bytes_match(PDF_TYPE, &head));
        std::fs::write(root.path().join("fake.pdf"), b"<html></html>").unwrap();
        let fake = read_workspace_image_bytes(root.path(), Path::new("fake.pdf"), true).unwrap();
        assert!(!image_bytes_match(PDF_TYPE, &fake));
        let big = std::fs::File::create(root.path().join("big.pdf")).unwrap();
        big.set_len(WORKSPACE_IMAGE_PREVIEW_BYTES + 1).unwrap();
        assert!(read_workspace_image_bytes(root.path(), Path::new("big.pdf"), true).is_err());
        assert!(read_workspace_image_bytes(root.path(), Path::new("../x.pdf"), true).is_err());
    }

    #[test]
    fn exact_path_mentions_respect_boundaries() {
        assert!(mentions_exact_path("see `docs/a.md`.", "docs/a.md"));
        assert!(mentions_exact_path("docs/a.md:12 has it", "docs/a.md"));
        assert!(mentions_exact_path(r#"["docs/a.md"]"#, "docs/a.md"));
        assert!(mentions_exact_path("(docs/a.md)", "docs/a.md"));
        assert!(!mentions_exact_path("docs/a.md.bak", "docs/a.md"));
        assert!(!mentions_exact_path("old/docs/a.md", "docs/a.md"));
        assert!(!mentions_exact_path("mydocs/a.md", "docs/a.md"));
        assert!(!mentions_exact_path(".env.local", ".env"));
        assert!(mentions_exact_path(
            "old/docs/a.md and docs/a.md",
            "docs/a.md"
        ));
        assert!(!mentions_exact_path("anything", ""));
        assert!(mentions_exact_path("see report.md...", "report.md"));
        assert!(!mentions_exact_path("report.md..draft", "report.md"));
        assert!(!mentions_exact_path("report.md...draft", "report.md"));
    }

    #[test]
    fn metadata_mentions_match_decoded_json_strings() {
        let path = r"docs\report.md";
        let meta = serde_json::json!({ "artifacts": [{ "path": path }] }).to_string();
        assert!(!meta.contains(path));
        assert!(meta.contains(&json_escaped(path)));
        assert!(json_mentions_exact_path(&meta, path));
        assert!(!json_mentions_exact_path(&meta, r"docs\report"));
        assert!(!json_mentions_exact_path("not json", path));
    }

    #[test]
    fn mention_candidates_cover_relative_and_dotted_forms() {
        assert_eq!(
            mention_candidates("./docs/a.md", Path::new("docs/a.md")),
            vec!["./docs/a.md", "docs/a.md"]
        );
    }

    #[test]
    fn resolve_open_target_path_keeps_absolute_path() {
        let tempdir = tempfile::tempdir().expect("create temp directory");
        let absolute_path = tempdir.path().join("file.rs");
        let request = OpenInExplorerRequest {
            path: absolute_path.to_string_lossy().to_string(),
            workspace_path: Some("/workspace/root".to_string()),
            session_id: None,
        };

        let resolved = resolve_open_target_path(&request).expect("resolve absolute path");
        assert_eq!(resolved, absolute_path);
    }

    #[test]
    fn resolve_open_target_path_joins_workspace_and_relative_path() {
        let request = OpenInExplorerRequest {
            path: "src/main.ts".to_string(),
            workspace_path: Some("/workspace/root".to_string()),
            session_id: None,
        };

        let resolved = resolve_open_target_path(&request).expect("resolve relative path");
        assert_eq!(
            resolved,
            PathBuf::from("/workspace/root").join("src/main.ts")
        );
    }

    #[test]
    fn resolve_open_target_path_rejects_parent_escape() {
        let request = OpenInExplorerRequest {
            path: "../secret.txt".to_string(),
            workspace_path: Some("/workspace/root".to_string()),
            session_id: None,
        };

        let error = resolve_open_target_path(&request).expect_err("reject parent escape");
        assert_eq!(error, "Path must stay within workspace");
    }

    #[test]
    fn resolve_relative_target_in_workspaces_uses_existing_workspace_file() {
        let first_workspace = tempfile::tempdir().expect("create first workspace");
        let second_workspace = tempfile::tempdir().expect("create second workspace");
        let nested_dir = second_workspace.path().join("src");
        std::fs::create_dir_all(&nested_dir).expect("create nested dir");
        std::fs::write(nested_dir.join("main.rs"), "").expect("write file");
        let workspaces = vec![
            first_workspace.path().to_string_lossy().to_string(),
            second_workspace.path().to_string_lossy().to_string(),
        ];

        let resolved = resolve_relative_target_in_workspaces(Path::new("src/main.rs"), &workspaces)
            .expect("resolve workspace relative path");

        assert_eq!(resolved, second_workspace.path().join("src/main.rs"));
    }

    #[test]
    fn resolve_relative_target_in_workspaces_falls_back_to_first_workspace() {
        let workspace = tempfile::tempdir().expect("create workspace");
        let workspaces = vec![workspace.path().to_string_lossy().to_string()];

        let resolved = resolve_relative_target_in_workspaces(Path::new("missing.txt"), &workspaces)
            .expect("resolve missing workspace relative path");

        assert_eq!(resolved, workspace.path().join("missing.txt"));
    }

    #[test]
    fn absolute_open_target_path_makes_relative_paths_absolute() {
        let relative = PathBuf::from("src/main.rs");
        let resolved = absolute_open_target_path(relative.clone());

        assert!(resolved.is_absolute());
        assert!(resolved.ends_with(relative));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_explorer_args_passes_select_switch_and_path_separately() {
        let path = PathBuf::from(r"C:\workspace\project with spaces\src\main.rs");
        let args = windows_explorer_args(&path, false);

        assert_eq!(
            args,
            vec![std::ffi::OsString::from("/select,"), path.into()]
        );
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn freedesktop_file_manager_args_use_show_items() {
        let args = freedesktop_file_manager_show_items_args("file:///tmp/project/src/main.rs");

        assert_eq!(
            args,
            vec![
                std::ffi::OsString::from("--session"),
                std::ffi::OsString::from("--dest=org.freedesktop.FileManager1"),
                std::ffi::OsString::from("--type=method_call"),
                std::ffi::OsString::from("/org/freedesktop/FileManager1"),
                std::ffi::OsString::from("org.freedesktop.FileManager1.ShowItems"),
                std::ffi::OsString::from("array:string:file:///tmp/project/src/main.rs"),
                std::ffi::OsString::from("string:"),
            ]
        );
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_file_manager_select_commands_cover_common_file_managers() {
        let path = PathBuf::from("/tmp/project/src/main.rs");
        let commands = linux_file_manager_select_commands(&path);

        assert_eq!(
            commands
                .iter()
                .map(|(program, _)| *program)
                .collect::<Vec<_>>(),
            vec!["nautilus", "dolphin", "caja", "thunar"]
        );
        assert!(commands.iter().all(|(_, args)| args.len() == 2));
        assert!(
            commands
                .iter()
                .all(|(_, args)| args[1].as_os_str() == path.as_os_str())
        );
    }
}
