//! Shell completion generation for `warpctrl`.
use std::ffi::OsString;
use std::path::PathBuf;

use clap_complete::aot::{Shell, generate};
use local_control::protocol::{ControlError, ErrorCode};

use crate::local_control::ControlArgs;

pub(super) fn run_completions(
    shell: Option<Shell>,
    install: bool,
    dir: Option<PathBuf>,
) -> Result<(), ControlError> {
    let shell = shell.or_else(Shell::from_env).ok_or_else(|| {
        ControlError::new(
            ErrorCode::InvalidParams,
            "could not determine shell from environment; provide a shell argument",
        )
    })?;
    let bin_name = crate::binary_name().unwrap_or_else(|| "warpctrl".to_owned());
    if install {
        return install_completions(shell, &bin_name, dir);
    }
    let mut cmd = ControlArgs::clap_command();
    generate(shell, &mut cmd, bin_name, &mut std::io::stdout());
    Ok(())
}

/// Shellomancy: `completions --install` writes a loader where the shell autoloads completions,
/// rather than the script itself. The loader asks the installed CLI for the script the first time
/// you complete in each shell, so commands added by an update complete without reinstalling.
fn install_completions(
    shell: Shell,
    bin_name: &str,
    dir: Option<PathBuf>,
) -> Result<(), ControlError> {
    let env = |name: &str| std::env::var_os(name);
    let file_name = completion_file_name(shell, bin_name)?;
    let contents = completion_loader(shell, bin_name)?;
    let candidates = match dir {
        Some(dir) => vec![InstallDir {
            path: dir,
            must_exist: false,
            note: None,
        }],
        None => install_dirs(shell, &env)?,
    };
    let mut failures = Vec::new();
    for candidate in candidates {
        if candidate.must_exist && !candidate.path.is_dir() {
            continue;
        }
        let path = candidate.path.join(&file_name);
        match std::fs::create_dir_all(&candidate.path)
            .and_then(|()| std::fs::write(&path, &contents))
        {
            Ok(()) => {
                println!(
                    "Installed {bin_name} completions for {shell} at {}",
                    path.display()
                );
                if let Some(note) = candidate.note {
                    println!("{note}");
                }
                println!("{}", after_install_note(shell));
                return Ok(());
            }
            Err(err) => failures.push(format!("{}: {err}", path.display())),
        }
    }
    Err(ControlError::with_details(
        ErrorCode::Internal,
        "could not write the completions anywhere; pass --dir",
        failures.join("; "),
    ))
}

/// A directory `--install` may write to, in order of preference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstallDir {
    pub(crate) path: PathBuf,
    /// Only used if it already exists: a system directory the shell is known to read, which
    /// `--install` shouldn't create.
    pub(crate) must_exist: bool,
    /// What the user still has to do for the shell to read this directory.
    pub(crate) note: Option<String>,
}

pub(crate) fn completion_file_name(shell: Shell, bin_name: &str) -> Result<String, ControlError> {
    match shell {
        Shell::Zsh => Ok(format!("_{bin_name}")),
        Shell::Bash => Ok(bin_name.to_owned()),
        Shell::Fish => Ok(format!("{bin_name}.fish")),
        _ => Err(unsupported_install(shell, bin_name)),
    }
}

/// Where each shell autoloads completions from. zsh's are fpath directories it reads without any
/// setup (Homebrew's, then the system's), falling back to `~/.zfunc`, which needs an fpath line.
pub(crate) fn install_dirs(
    shell: Shell,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Vec<InstallDir>, ControlError> {
    let home = env("HOME").map(PathBuf::from).ok_or_else(|| {
        ControlError::new(
            ErrorCode::InvalidParams,
            "HOME is not set; pass --dir to say where to install",
        )
    })?;
    let env_dir = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let user_dir = |path: PathBuf| InstallDir {
        path,
        must_exist: false,
        note: None,
    };
    match shell {
        Shell::Zsh => {
            let mut dirs = Vec::new();
            let mut system_dir = |path: PathBuf| {
                if !dirs.iter().any(|dir: &InstallDir| dir.path == path) {
                    dirs.push(InstallDir {
                        path,
                        must_exist: true,
                        note: None,
                    });
                }
            };
            if let Some(prefix) = env_dir("HOMEBREW_PREFIX") {
                system_dir(prefix.join("share/zsh/site-functions"));
            }
            system_dir(PathBuf::from("/opt/homebrew/share/zsh/site-functions"));
            system_dir(PathBuf::from("/usr/local/share/zsh/site-functions"));
            let zdotdir = env_dir("ZDOTDIR").unwrap_or(home);
            dirs.push(InstallDir {
                path: zdotdir.join(".zfunc"),
                must_exist: false,
                note: Some(
                    "Add `fpath=(~/.zfunc $fpath)` to ~/.zshrc, before compinit runs.".to_owned(),
                ),
            });
            Ok(dirs)
        }
        Shell::Bash => {
            let dir = env_dir("BASH_COMPLETION_USER_DIR").unwrap_or_else(|| {
                env_dir("XDG_DATA_HOME")
                    .unwrap_or_else(|| home.join(".local/share"))
                    .join("bash-completion")
            });
            Ok(vec![user_dir(dir.join("completions"))])
        }
        Shell::Fish => {
            let config = env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
            Ok(vec![user_dir(config.join("fish/completions"))])
        }
        _ => Err(unsupported_install(shell, "the CLI")),
    }
}

/// The file `--install` writes: it loads the script from the CLI on first use, so it never goes
/// stale. A CLI that has gone missing completes nothing rather than printing errors.
pub(crate) fn completion_loader(shell: Shell, bin_name: &str) -> Result<String, ControlError> {
    let header = "Installed by `completions --install`. It asks the CLI for its completions on \
                  first use, so new commands complete without reinstalling.";
    match shell {
        // The generated script defines `_bin`, replacing this autoloaded stub, and the stub then
        // runs it for the completion that loaded it. An empty script returns first: calling
        // `_bin` then would call this stub again.
        Shell::Zsh => Ok(format!(
            "#compdef {bin_name}\n# {header}\n\
             local script\n\
             script=\"$(command {bin_name} completions zsh 2>/dev/null)\" && [[ -n $script ]] || return 1\n\
             eval \"$script\"\n\
             _{bin_name} \"$@\"\n"
        )),
        // bash-completion sources this on first use, then retries with what it registered.
        Shell::Bash => Ok(format!(
            "# {header}\n\
             command -v {bin_name} >/dev/null 2>&1 && \
             source <(command {bin_name} completions bash 2>/dev/null)\n"
        )),
        Shell::Fish => Ok(format!(
            "# {header}\n\
             command -q {bin_name}; and command {bin_name} completions fish 2>/dev/null | source\n"
        )),
        _ => Err(unsupported_install(shell, bin_name)),
    }
}

fn after_install_note(shell: Shell) -> &'static str {
    match shell {
        Shell::Zsh => {
            "Open a new tab to use them. zsh reads them only where compinit runs, and Shellomancy \
             sets TERM_PROGRAM=WarpTerminal: a ~/.zshrc that skips compinit for Warp skips it \
             here too."
        }
        Shell::Bash => "Open a new tab to use them. bash reads them through bash-completion 2.",
        _ => "Open a new tab to use them.",
    }
}

fn unsupported_install(shell: Shell, bin_name: &str) -> ControlError {
    ControlError::new(
        ErrorCode::InvalidParams,
        format!(
            "--install supports zsh, bash and fish; for {shell}, see `{bin_name} completions --help`"
        ),
    )
}

#[cfg(test)]
pub(crate) fn generate_completion_string(shell: Shell) -> Result<String, ControlError> {
    let mut cmd = ControlArgs::clap_command();
    let mut output = Vec::new();
    generate(shell, &mut cmd, "warpctrl", &mut output);
    String::from_utf8(output).map_err(|err| {
        ControlError::with_details(
            ErrorCode::Internal,
            "failed to render local-control completions",
            err.to_string(),
        )
    })
}
