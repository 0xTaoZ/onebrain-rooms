//! Cross-platform shell command utilities

use std::{
    collections::HashSet,
    env::{join_paths, split_paths},
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use crate::tokio::block_on;

/// Returns the appropriate shell command and argument for the current platform.
///
/// Returns (shell_program, shell_arg) where:
/// - Windows: ("cmd", "/C")
/// - Unix-like: ("sh", "-c") or ("bash", "-c") if available
pub fn get_shell_command() -> (String, &'static str) {
    if cfg!(windows) {
        ("cmd".into(), "/C")
    } else {
        UnixShell::current_shell().get_shell_command()
    }
}

/// Returns the path to an interactive shell for the current platform.
/// Used for spawning PTY sessions.
///
/// On Windows, prefers PowerShell if available, falling back to cmd.exe.
/// On Unix, returns the user's configured shell from $SHELL.
pub async fn get_interactive_shell() -> PathBuf {
    if cfg!(windows) {
        // Prefer PowerShell if available, fall back to cmd.exe
        if let Some(powershell) = resolve_executable_path("powershell.exe").await {
            powershell
        } else {
            PathBuf::from("cmd.exe")
        }
    } else {
        UnixShell::current_shell().path().to_path_buf()
    }
}

/// Resolve an executable by name, falling back to a refreshed PATH if needed.
///
/// The search order is:
/// 1. Explicit paths (absolute or containing a separator).
/// 2. The current process PATH via `which`.
/// 3. A platform-specific refresh of PATH (login shell on Unix, PowerShell on Windows),
///    after which we re-run the `which` lookup and update the process PATH for future calls.
pub async fn resolve_executable_path(executable: &str) -> Option<PathBuf> {
    if executable.trim().is_empty() {
        return None;
    }

    let path = Path::new(executable);
    if path.is_absolute() && path.is_file() {
        return Some(path.to_path_buf());
    }

    if let Some(found) = which(executable).await {
        return Some(found);
    }

    if refresh_path().await
        && let Some(found) = which(executable).await
    {
        return Some(found);
    }

    None
}

pub fn resolve_executable_path_blocking(executable: &str) -> Option<PathBuf> {
    block_on(resolve_executable_path(executable))
}

/// Merge two PATH strings into a single, de-duplicated PATH.
///
/// - Keeps the order of entries from `primary`.
/// - Appends only *unseen* entries from `secondary`.
/// - Ignores empty components.
/// - Returns a platform-correct PATH string (using the OS separator).
pub fn merge_paths(primary: impl AsRef<OsStr>, secondary: impl AsRef<OsStr>) -> OsString {
    let mut seen = HashSet::<PathBuf>::new();
    let mut merged = Vec::<PathBuf>::new();

    for p in split_paths(primary.as_ref()).chain(split_paths(secondary.as_ref())) {
        if !p.as_os_str().is_empty() && seen.insert(p.clone()) {
            merged.push(p);
        }
    }

    join_paths(merged).unwrap_or_default()
}

async fn refresh_path() -> bool {
    const REFRESH_COOLDOWN: Duration = Duration::from_secs(30);
    static LAST_REFRESH: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
    let lock = LAST_REFRESH.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = lock.lock()
        && let Some(last) = *guard
        && last.elapsed() < REFRESH_COOLDOWN
    {
        return false;
    }

    let refreshed = get_fresh_path().await;
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(Instant::now());
    }
    let Some(refreshed) = refreshed else {
        return false;
    };
    let existing = std::env::var_os("PATH").unwrap_or_default();
    let refreshed_os = OsString::from(&refreshed);
    let merged = merge_paths(&existing, refreshed_os);
    if merged == existing {
        return false;
    }
    unsafe {
        std::env::set_var("PATH", &merged);
    }
    true
}

async fn which(executable: &str) -> Option<PathBuf> {
    let executable = executable.to_string();
    tokio::task::spawn_blocking(move || which::which(executable))
        .await
        .ok()
        .and_then(|result| result.ok())
}

#[derive(Debug, Clone, PartialEq)]
pub enum UnixShell {
    Zsh(PathBuf),
    Bash(PathBuf),
    Sh(PathBuf),
    Other(PathBuf),
}

impl UnixShell {
    pub fn path(&self) -> &Path {
        match self {
            UnixShell::Zsh(p) | UnixShell::Bash(p) | UnixShell::Sh(p) | UnixShell::Other(p) => p,
        }
    }
    pub fn login(&self) -> bool {
        matches!(self, UnixShell::Zsh(_) | UnixShell::Bash(_))
    }
    pub fn config_file(&self) -> Option<PathBuf> {
        let home = dirs::home_dir()?;
        let config_file = match self {
            UnixShell::Zsh(_) => Some(home.join(".zshrc")),
            UnixShell::Bash(_) => Some(home.join(".bashrc")),
            UnixShell::Sh(_) | UnixShell::Other(_) => None,
        };
        config_file.filter(|p| p.is_file())
    }

    pub fn source_command(&self) -> Option<String> {
        if let Some(source_file) = self.config_file()
            && let Ok(escaped_source_file) =
                shlex::try_quote(source_file.to_string_lossy().as_ref())
        {
            Some(format!("source {escaped_source_file}"))
        } else {
            None
        }
    }
    pub fn current_shell() -> UnixShell {
        if let Ok(shell) = std::env::var("SHELL")
            && let Some(shell) = UnixShell::from_path(Path::new(&shell))
        {
            return shell;
        }
        UnixShell::Sh(PathBuf::from("/bin/sh"))
    }
    pub fn from_path(path: &Path) -> Option<UnixShell> {
        if path.is_absolute() && path.is_file() {
            let path_buf = path.to_path_buf();
            if path.file_name() == Some(OsStr::new("zsh")) {
                Some(UnixShell::Zsh(path_buf))
            } else if path.file_name() == Some(OsStr::new("bash")) {
                Some(UnixShell::Bash(path_buf))
            } else if path.file_name() == Some(OsStr::new("sh")) {
                Some(UnixShell::Sh(path_buf))
            } else {
                Some(UnixShell::Other(path_buf))
            }
        } else {
            None
        }
    }
    pub fn get_shell_command(&self) -> (String, &'static str) {
        (self.path().to_string_lossy().into_owned(), "-c")
    }
}

#[cfg(not(windows))]
const PATH_MARKER_START: &str = "__ONEBRAIN_PATH_START__";
#[cfg(not(windows))]
const PATH_MARKER_END: &str = "__ONEBRAIN_PATH_END__";

#[cfg(not(windows))]
fn extract_marked_path(stdout: &str) -> Option<String> {
    let start = stdout.rfind(PATH_MARKER_START)?;
    let rest = &stdout[start + PATH_MARKER_START.len()..];
    let end = rest.find(PATH_MARKER_END)?;
    let extracted = rest[..end].trim();
    if extracted.is_empty() {
        None
    } else {
        Some(extracted.to_string())
    }
}

#[cfg(not(windows))]
fn parse_semver_tuple(name: &str) -> (u64, u64, u64) {
    let trimmed = name.trim().trim_start_matches(['v', 'V']);
    let mut parts = trimmed
        .split(['.', '-', '+'])
        .take(3)
        .map(|part| part.parse::<u64>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

#[cfg(not(windows))]
fn resolve_nvm_alias(nvm_dir: &Path, alias: &str, depth: usize) -> Option<String> {
    if depth > 6 {
        return None;
    }
    let clean = alias.trim();
    if clean.is_empty() {
        return None;
    }
    let alias_file = nvm_dir.join("alias").join(clean);
    if alias_file.is_file()
        && let Ok(next) = std::fs::read_to_string(&alias_file)
    {
        let next = next.trim();
        if !next.is_empty() && next != clean {
            if let Some(resolved) = resolve_nvm_alias(nvm_dir, next, depth + 1) {
                return Some(resolved);
            }
            return Some(next.to_string());
        }
    }
    Some(clean.to_string())
}

#[cfg(not(windows))]
fn discover_nvm_node_bins(nvm_dir: &Path) -> Vec<PathBuf> {
    let versions_dir = nvm_dir.join("versions").join("node");
    let Ok(entries) = std::fs::read_dir(&versions_dir) else {
        return Vec::new();
    };
    let mut versions: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let bin = entry.path().join("bin");
            bin.is_dir().then_some((name, bin))
        })
        .collect();
    versions.sort_by(|(a, _), (b, _)| {
        parse_semver_tuple(b)
            .cmp(&parse_semver_tuple(a))
            .then_with(|| b.cmp(a))
    });

    let mut ordered = Vec::new();
    if let Some(default_spec) = resolve_nvm_alias(nvm_dir, "default", 0) {
        let normalized = default_spec.trim_start_matches(['v', 'V']);
        if let Some((_, bin)) = versions.iter().find(|(name, _)| {
            let clean_name = name.trim_start_matches(['v', 'V']);
            clean_name == normalized || clean_name.starts_with(&format!("{normalized}."))
        }) {
            ordered.push(bin.clone());
        }
    }
    for (_, bin) in versions {
        if !ordered.contains(&bin) {
            ordered.push(bin);
        }
    }
    ordered
}

#[cfg(not(windows))]
fn discover_fnm_node_bins(fnm_dir: &Path) -> Vec<PathBuf> {
    let mut bins = Vec::new();
    let default_bin = fnm_dir.join("aliases").join("default").join("bin");
    if default_bin.is_dir() {
        bins.push(default_bin);
    }
    let versions_dir = fnm_dir.join("node-versions");
    if let Ok(entries) = std::fs::read_dir(&versions_dir) {
        let mut versions: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let bin = entry.path().join("installation").join("bin");
                bin.is_dir().then_some((name, bin))
            })
            .collect();
        versions.sort_by(|(a, _), (b, _)| {
            parse_semver_tuple(b)
                .cmp(&parse_semver_tuple(a))
                .then_with(|| b.cmp(a))
        });
        for (_, bin) in versions {
            if !bins.contains(&bin) {
                bins.push(bin);
            }
        }
    }
    bins
}

#[cfg(not(windows))]
fn well_known_unix_tool_paths(home: Option<&Path>, nvm_dir_env: Option<&Path>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    if let Some(home) = home {
        candidates.push(home.join(".local").join("bin"));
        candidates.push(home.join(".claude").join("local"));
        candidates.push(home.join(".npm-global").join("bin"));
        candidates.push(home.join(".volta").join("bin"));
        candidates.push(home.join(".bun").join("bin"));
        candidates.push(home.join(".yarn").join("bin"));
        candidates.push(
            home.join(".config")
                .join("yarn")
                .join("global")
                .join("node_modules")
                .join(".bin"),
        );
        candidates.push(home.join("Library").join("pnpm"));
        candidates.push(home.join(".local").join("share").join("pnpm"));
        candidates.push(home.join(".n").join("bin"));
        candidates.push(home.join(".nodenv").join("shims"));
        candidates.push(home.join(".asdf").join("shims"));
        candidates.push(home.join(".local").join("share").join("mise").join("shims"));
        candidates.push(home.join(".pyenv").join("shims"));
        candidates.push(home.join(".conda").join("bin"));
        candidates.push(home.join("miniconda3").join("bin"));
        candidates.push(home.join("anaconda3").join("bin"));
        candidates.push(home.join(".cargo").join("bin"));
        candidates.push(home.join("bin"));

        let nvm_dir = nvm_dir_env
            .map(Path::to_path_buf)
            .unwrap_or_else(|| home.join(".nvm"));
        candidates.extend(discover_nvm_node_bins(&nvm_dir));

        for fnm_root in [
            home.join(".fnm"),
            home.join("Library").join("Application Support").join("fnm"),
            home.join(".local").join("share").join("fnm"),
        ] {
            candidates.extend(discover_fnm_node_bins(&fnm_root));
        }
    } else if let Some(nvm_dir) = nvm_dir_env {
        candidates.extend(discover_nvm_node_bins(nvm_dir));
    }

    for system_dir in [
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/opt/homebrew/anaconda3/bin",
        "/usr/local/bin",
        "/usr/local/sbin",
        "/opt/local/bin",
    ] {
        candidates.push(PathBuf::from(system_dir));
    }

    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter(|path| path.is_dir() && seen.insert(path.clone()))
        .collect()
}

#[cfg(not(windows))]
async fn get_fresh_path() -> Option<String> {
    use std::{process::Stdio, time::Duration};

    use tokio::process::Command;

    // Heavy profiles (oh-my-zsh with many plugins, conda, nvm) were measured
    // at 6-7 seconds; every probe runs in parallel, so this is the total wait.
    const PATH_REFRESH_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

    /// How a probe reads the user's profile.
    #[derive(Clone, Copy, Debug)]
    enum Probe {
        /// Login shell that sources the rc file itself. An EXIT trap prints
        /// PATH, so a profile that calls `exit` still reports what it set.
        SourceRc,
        /// Interactive login shell, so rc files that return early for
        /// non-interactive shells (`[[ -o interactive ]] || return`) run.
        Interactive,
    }

    async fn run(shell: UnixShell, probe: Probe) -> Option<String> {
        let mut cmd = Command::new(shell.path());
        let is_fish = shell
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("fish"));
        let print_path = format!("printf '{PATH_MARKER_START}%s{PATH_MARKER_END}' \"$PATH\"");

        if matches!(probe, Probe::Interactive) {
            cmd.arg("-i");
        }
        if shell.login() || is_fish {
            cmd.arg("-l");
        }
        if is_fish {
            cmd.arg("-c").arg(format!(
                "printf '{PATH_MARKER_START}%s{PATH_MARKER_END}' (string join ':' $PATH)"
            ));
        } else {
            match (probe, shell.source_command()) {
                (Probe::SourceRc, Some(source_command)) => {
                    // fd 3 keeps the real stdout: the rc file's own output is
                    // discarded, and an `exit` inside it fires the trap there.
                    // A background job the rc file starts may inherit fd 3;
                    // the reader stops at the end marker, so that is harmless.
                    cmd.arg("-c").arg(format!(
                        "exec 3>&1; trap {} EXIT; {{ {source_command} >/dev/null 2>&1 || true; }}",
                        shlex::try_quote(&format!("{print_path} >&3")).ok()?
                    ));
                }
                _ => {
                    cmd.arg("-c").arg(&print_path);
                }
            }
        }
        // No terminal: profiles that prompt get EOF, and an interactive shell
        // in its own process group cannot take over a controlling terminal.
        // ONEBRAIN_SHELL_PATH_PROBE lets a profile skip tmux or prompts.
        cmd.env("TERM", "dumb")
            .env("ONEBRAIN_SHELL_PATH_PROBE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true);

        let mut child = cmd.spawn().ok()?;
        let mut stdout = child.stdout.take()?;
        // Stop at the end marker instead of waiting for EOF: a background job
        // started by the profile keeps the pipe open after the shell exits.
        let read_path = async {
            use tokio::io::AsyncReadExt;
            let mut captured = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let read = stdout.read(&mut chunk).await?;
                if read == 0 {
                    break;
                }
                captured.extend_from_slice(&chunk[..read]);
                let text = String::from_utf8_lossy(&captured);
                if let Some(path) = extract_marked_path(&text) {
                    return Ok(Some(path));
                }
            }
            Ok::<_, std::io::Error>(extract_marked_path(&String::from_utf8_lossy(&captured)))
        };
        match tokio::time::timeout(PATH_REFRESH_COMMAND_TIMEOUT, read_path).await {
            Ok(Ok(path)) => path,
            Ok(Err(err)) => {
                tracing::debug!(
                    shell = %shell.path().display(),
                    ?probe,
                    ?err,
                    "Failed to retrieve PATH from login shell"
                );
                None
            }
            Err(_) => {
                tracing::warn!(
                    shell = %shell.path().display(),
                    ?probe,
                    timeout_secs = PATH_REFRESH_COMMAND_TIMEOUT.as_secs(),
                    "Timed out retrieving PATH from login shell"
                );
                None
            }
        }
    }

    let current_shell = UnixShell::current_shell();
    let mut probes = vec![
        (current_shell.clone(), Probe::SourceRc),
        (current_shell.clone(), Probe::Interactive),
    ];
    probes.extend(
        ["/bin/zsh", "/bin/bash", "/bin/sh"]
            .into_iter()
            .filter_map(|p| UnixShell::from_path(Path::new(p)))
            .filter(|shell| *shell != current_shell)
            .map(|shell| (shell, Probe::SourceRc)),
    );
    let mut paths: Vec<String> =
        futures::future::join_all(probes.into_iter().map(|(shell, probe)| run(shell, probe)))
            .await
            .into_iter()
            .flatten()
            .collect();

    let nvm_dir_env = std::env::var_os("NVM_DIR").map(PathBuf::from);
    let fallback_dirs =
        well_known_unix_tool_paths(dirs::home_dir().as_deref(), nvm_dir_env.as_deref());
    if let Ok(joined) = join_paths(&fallback_dirs)
        && !joined.is_empty()
    {
        paths.push(joined.to_string_lossy().into_owned());
    }

    if paths.is_empty() {
        return None;
    }

    paths
        .into_iter()
        .map(OsString::from)
        .reduce(|a, b| merge_paths(&a, &b))
        .map(|merged| merged.to_string_lossy().into_owned())
}

#[cfg(windows)]
async fn get_fresh_path() -> Option<String> {
    tokio::task::spawn_blocking(get_fresh_path_blocking)
        .await
        .ok()
        .flatten()
}

#[cfg(windows)]
fn get_fresh_path_blocking() -> Option<String> {
    use std::{
        ffi::{OsStr, OsString},
        os::windows::ffi::{OsStrExt, OsStringExt},
    };

    use winreg::{HKEY, RegKey, enums::*};

    // Expand %VARS% for registry PATH entries
    fn expand_env_vars(input: &OsStr) -> OsString {
        use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;

        let wide: Vec<u16> = input.encode_wide().chain(Some(0)).collect();
        unsafe {
            let needed = ExpandEnvironmentStringsW(wide.as_ptr(), std::ptr::null_mut(), 0);
            if needed == 0 {
                return input.to_os_string();
            }
            let mut buf = vec![0u16; needed as usize];
            let written = ExpandEnvironmentStringsW(wide.as_ptr(), buf.as_mut_ptr(), needed);
            if written == 0 {
                return input.to_os_string();
            }
            // written includes the trailing NUL when it fits
            OsString::from_wide(&buf[..(written as usize).saturating_sub(1)])
        }
    }

    fn read_registry_path(root: HKEY, subkey: &str) -> Option<OsString> {
        let key = RegKey::predef(root)
            .open_subkey_with_flags(subkey, KEY_READ)
            .ok()?;
        key.get_value::<String, _>("Path").ok().map(OsString::from)
    }

    let mut paths: Vec<OsString> = Vec::new();

    if let Some(user_path) = read_registry_path(HKEY_CURRENT_USER, "Environment") {
        paths.push(expand_env_vars(&user_path));
    }

    if let Some(machine_path) = read_registry_path(
        HKEY_LOCAL_MACHINE,
        r"System\CurrentControlSet\Control\Session Manager\Environment",
    ) {
        paths.push(expand_env_vars(&machine_path));
    }

    if paths.is_empty() {
        return None;
    }

    paths
        .into_iter()
        .reduce(|a, b| merge_paths(&a, &b))
        .map(|merged| merged.to_string_lossy().into_owned())
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn extract_marked_path_ignores_shell_banner_output() {
        let noisy = "Welcome to Oh My Zsh!\nWarning: something\n__ONEBRAIN_PATH_START__/Users/ming/.nvm/versions/node/v22.22.2/bin:/Users/ming/.local/bin:/usr/bin__ONEBRAIN_PATH_END__\n";
        assert_eq!(
            extract_marked_path(noisy).as_deref(),
            Some("/Users/ming/.nvm/versions/node/v22.22.2/bin:/Users/ming/.local/bin:/usr/bin")
        );
        assert_eq!(extract_marked_path("no markers here"), None);
    }

    fn make_temp_dir(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("onebrain-shell-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn discover_nvm_node_bins_prefers_default_alias_then_descending_semver() {
        let nvm = make_temp_dir("nvm");
        std::fs::create_dir_all(nvm.join("alias")).expect("alias dir");
        std::fs::write(nvm.join("alias").join("default"), "20\n").expect("default alias");

        for ver in ["v18.19.0", "v20.18.1", "v22.22.2"] {
            std::fs::create_dir_all(nvm.join("versions").join("node").join(ver).join("bin"))
                .expect("version bin");
        }

        let bins = discover_nvm_node_bins(&nvm);
        let names: Vec<String> = bins
            .iter()
            .filter_map(|p| {
                p.parent()
                    .and_then(|v| v.file_name())
                    .and_then(|n| n.to_str())
                    .map(String::from)
            })
            .collect();
        let _ = std::fs::remove_dir_all(&nvm);
        assert_eq!(names, vec!["v20.18.1", "v22.22.2", "v18.19.0"]);
    }

    #[test]
    fn well_known_unix_tool_paths_discovers_local_bin_and_nvm() {
        let home = make_temp_dir("home");
        let local_bin = home.join(".local").join("bin");
        let nvm_bin = home
            .join(".nvm")
            .join("versions")
            .join("node")
            .join("v22.22.2")
            .join("bin");
        std::fs::create_dir_all(&local_bin).expect("local bin");
        std::fs::create_dir_all(&nvm_bin).expect("nvm bin");

        let discovered = well_known_unix_tool_paths(Some(&home), None);
        let _ = std::fs::remove_dir_all(&home);
        assert!(discovered.contains(&local_bin));
        assert!(discovered.contains(&nvm_bin));
    }
}
