//! Shellomancy: the session ledger. It remembers which pane was running which Claude Code
//! session, so after Shellomancy restarts (an update, a crash, a reboot) the restored pane can
//! pick its conversation back up with `claude --resume`.
//!
//! A session started through a launcher of its own (an alias such as `emclau`, which picks the
//! account and permission mode) resumes through it: `emclau --resume <id>`. Otherwise the
//! command spells out what the session reported: `CLAUDE_CONFIG_DIR=… claude --resume <id>
//! --permission-mode …`.
//!
//! Entries come from the Claude plugin's OSC 777 events, and anything that prints to a terminal
//! can forge one of those. So nothing from an entry reaches a shell unchecked: the session id
//! must be a UUID whose transcript is on disk, paths must be absolute and are quoted, the
//! permission mode must be one `claude --permission-mode` takes, and a launcher must be one
//! plain word. The launcher itself comes from the pane's own command, not from an event.

mod model;

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

pub use model::SessionLedger;
use serde::{Deserialize, Serialize};

/// The ledger's file name, in the app's data dir.
pub const LEDGER_FILE_NAME: &str = "session_ledger.json";
const LEDGER_VERSION: u32 = 1;
/// The longest title an entry keeps; it only words the offer.
const MAX_TITLE_CHARS: usize = 60;
/// Permission modes worth handing back to `claude --permission-mode`. `default` needs no flag.
const RESUMABLE_PERMISSION_MODES: &[&str] = &["acceptEdits", "plan", "bypassPermissions"];

/// What resuming one pane's Claude session takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub session_id: String,
    /// Where the session started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The session's `CLAUDE_CONFIG_DIR`, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
    /// The permission mode the session started in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// The session's latest prompt, to word the offer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The launcher the session was started with, when it's one of the user's own (see
    /// [`launcher_of`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<String>,
}

#[derive(Deserialize)]
struct LedgerFile {
    #[serde(default)]
    panes: BTreeMap<String, LedgerEntry>,
}

#[derive(Serialize)]
struct LedgerFileRef<'a> {
    version: u32,
    panes: &'a BTreeMap<String, LedgerEntry>,
}

/// Reads a ledger file. A missing or unreadable one is an empty ledger.
pub fn load(path: &Path) -> BTreeMap<String, LedgerEntry> {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<LedgerFile>(&bytes).ok())
        .map(|file| file.panes)
        .unwrap_or_default()
}

/// Writes the ledger through a temp file and a rename, so a crash mid-write keeps the old one.
pub fn save(path: &Path, panes: &BTreeMap<String, LedgerEntry>) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(&LedgerFileRef {
        version: LEDGER_VERSION,
        panes,
    })?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

/// Whether `id` looks like a Claude session id: a hyphenated UUID.
pub fn is_session_id(id: &str) -> bool {
    id.len() == 36 && uuid::Uuid::try_parse(id).is_ok()
}

/// One line of a session's latest prompt, cut short, to name it in the offer.
pub fn entry_title(prompt: &str) -> Option<String> {
    let line = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let mut title: String = line.chars().take(MAX_TITLE_CHARS).collect();
    if line.chars().count() > MAX_TITLE_CHARS {
        title.push('…');
    }
    Some(title)
}

/// The paths that mean Claude's default config dir: `~/.claude`, and where it links to.
pub fn default_config_dirs(home: &Path) -> Vec<PathBuf> {
    let default = home.join(".claude");
    let mut dirs = vec![default.clone()];
    if let Ok(target) = std::fs::canonicalize(&default)
        && target != default
    {
        dirs.push(target);
    }
    dirs
}

/// Whether the entry's transcript is on disk, at `<config_dir>/projects/<project>/<id>.jsonl`.
/// A forged or deleted session has none, so it is never offered.
pub fn transcript_exists(entry: &LedgerEntry, home: &Path) -> bool {
    if !is_session_id(&entry.session_id) {
        return false;
    }
    let config_dir = entry
        .config_dir
        .as_deref()
        .map(Path::new)
        .filter(|dir| dir.is_absolute())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.join(".claude"));
    let Ok(projects) = std::fs::read_dir(config_dir.join("projects")) else {
        return false;
    };
    let file_name = format!("{}.jsonl", entry.session_id);
    projects
        .flatten()
        .any(|project| project.path().join(&file_name).is_file())
}

/// The command that resumes `entry` in a pane whose shell is in `pane_cwd`, or `None` when the
/// entry can't be trusted with a shell. A config dir in `default_config_dirs` needs no
/// `CLAUDE_CONFIG_DIR`.
pub fn resume_command(
    entry: &LedgerEntry,
    pane_cwd: Option<&Path>,
    default_config_dirs: &[PathBuf],
) -> Option<String> {
    if !is_session_id(&entry.session_id) {
        return None;
    }
    let mut command = String::new();
    if let Some(cwd) = entry.cwd.as_deref().map(Path::new)
        && pane_cwd != Some(cwd)
    {
        command.push_str(&format!("cd {} && ", quote_path(cwd)?));
    }
    // The launcher sets the session up as it was started, account and permission mode
    // included, whatever the plugin managed to report.
    if let Some(launcher) = entry
        .launcher
        .as_deref()
        .filter(|word| is_plain_launcher(word))
    {
        command.push_str(launcher);
        command.push_str(" --resume ");
        command.push_str(&entry.session_id);
        return Some(command);
    }
    if let Some(config_dir) = entry.config_dir.as_deref().map(Path::new)
        && !default_config_dirs.iter().any(|dir| dir == config_dir)
    {
        command.push_str(&format!("CLAUDE_CONFIG_DIR={} ", quote_path(config_dir)?));
    }
    command.push_str("claude --resume ");
    command.push_str(&entry.session_id);
    if let Some(mode) = entry
        .permission_mode
        .as_deref()
        .filter(|mode| RESUMABLE_PERMISSION_MODES.contains(mode))
    {
        command.push_str(" --permission-mode ");
        command.push_str(mode);
    }
    Some(command)
}

/// The launcher in the command that started a session, when resuming through it would
/// reproduce the start: one plain word other than `claude` itself, such as an alias that sets
/// `CLAUDE_CONFIG_DIR` and a permission mode. Resume arguments are set aside first, so a session
/// that was itself resumed (`emclau --resume <id>`) keeps its launcher. A command with anything
/// else in it (flags, a prompt, an environment assignment) has none.
pub fn launcher_of(command: &str) -> Option<String> {
    let mut words = shlex::split(command)?.into_iter();
    let mut kept = Vec::new();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--resume" | "-r" | "--session-id" => {
                words.next();
            }
            "--continue" | "-c" => {}
            _ if word.starts_with("--resume=") || word.starts_with("--session-id=") => {}
            _ => kept.push(word),
        }
    }
    match kept.as_slice() {
        [word] if word != "claude" && is_plain_launcher(word) => Some(word.clone()),
        _ => None,
    }
}

/// A word that names a command and can do nothing else on a command line.
fn is_plain_launcher(word: &str) -> bool {
    word.chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric() || first == '_')
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+'))
}

/// An absolute path, quoted for the shell. `None` for a relative path or one holding a control
/// character, which a typed command line could break on.
fn quote_path(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if !path.is_absolute() || text.chars().any(char::is_control) {
        return None;
    }
    shlex::try_quote(text)
        .ok()
        .map(|quoted| quoted.into_owned())
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
