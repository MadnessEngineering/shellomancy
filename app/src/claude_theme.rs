//! Shellomancy: keeps a Claude Code theme matched to Shellomancy's own. Claude Code loads
//! `<config dir>/themes/*.json` live, so once "Shellomancy" is picked in its `/theme`, its prompt
//! band, diffs and selection follow every theme change here.
//!
//! The theme builds on Claude's `dark-ansi` / `light-ansi`, whose text colors are the terminal's
//! own palette, so they follow even a window with its own theme. Only the backgrounds ANSI slots
//! would paint garishly are written out, blended from the app theme's background.
#[cfg(test)]
#[path = "claude_theme_tests.rs"]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use pathfinder_color::ColorU;
use serde_json::json;
use settings::Setting as _;
use warp_core::channel::ChannelState;
use warp_core::ui::theme::{ColorScheme, WarpTheme};
use warpui::{Entity, ModelContext, SingletonEntity};

use crate::appearance::{Appearance, AppearanceEvent};
use crate::settings::madness_sync::{MadnessSyncSettings, MadnessSyncSettingsChangedEvent};
use crate::terminal::CLIAgent;
use crate::terminal::cli_agent_sessions::{CLIAgentSessionsModel, CLIAgentSessionsModelEvent};

pub struct ClaudeThemeSync {
    /// Config folders seen in Claude sessions' reports, beyond `~/.claude` and
    /// `$CLAUDE_CONFIG_DIR`.
    session_config_dirs: HashSet<PathBuf>,
    /// What was last written into each config folder, so an unchanged theme isn't rewritten.
    written: HashMap<PathBuf, String>,
}

impl Entity for ClaudeThemeSync {
    type Event = ();
}

impl SingletonEntity for ClaudeThemeSync {}

impl ClaudeThemeSync {
    pub fn new(ctx: &mut ModelContext<Self>) -> Self {
        ctx.subscribe_to_model(&Appearance::handle(ctx), |me, _, event, ctx| {
            if matches!(event, AppearanceEvent::ThemeChanged) {
                me.sync(ctx);
            }
        });
        ctx.subscribe_to_model(&MadnessSyncSettings::handle(ctx), |me, _, event, ctx| {
            if matches!(
                event,
                MadnessSyncSettingsChangedEvent::MadnessClaudeCodeTheme { .. }
            ) {
                me.sync(ctx);
            }
        });
        ctx.subscribe_to_model(&CLIAgentSessionsModel::handle(ctx), |me, _, event, ctx| {
            let terminal_view_id = match event {
                CLIAgentSessionsModelEvent::Started {
                    terminal_view_id, ..
                }
                | CLIAgentSessionsModelEvent::SessionUpdated {
                    terminal_view_id, ..
                } => *terminal_view_id,
                CLIAgentSessionsModelEvent::StatusChanged { .. }
                | CLIAgentSessionsModelEvent::InputSessionChanged { .. }
                | CLIAgentSessionsModelEvent::Ended { .. } => return,
            };
            let config_dir = CLIAgentSessionsModel::as_ref(ctx)
                .session(terminal_view_id)
                .filter(|session| session.agent == CLIAgent::Claude)
                .and_then(|session| session.session_context.config_dir.clone())
                .map(PathBuf::from)
                .filter(|dir| dir.is_absolute());
            if let Some(dir) = config_dir
                && me.session_config_dirs.insert(dir)
            {
                me.sync(ctx);
            }
        });
        let mut me = Self {
            session_config_dirs: HashSet::new(),
            written: HashMap::new(),
        };
        me.sync(ctx);
        me
    }

    fn sync(&mut self, ctx: &mut ModelContext<Self>) {
        if !*MadnessSyncSettings::as_ref(ctx).claude_code_theme.value() {
            return;
        }
        let (slug, name) = theme_slug_and_name(ChannelState::data_profile().as_deref());
        let contents = theme_file_contents(Appearance::as_ref(ctx).theme(), &name);
        for config_dir in self.config_dirs() {
            if self.written.get(&config_dir) == Some(&contents) {
                continue;
            }
            match write_theme(&config_dir, &slug, &contents) {
                Ok(()) => {
                    self.written.insert(config_dir, contents.clone());
                }
                Err(err) => {
                    log::warn!(
                        "Couldn't write the Claude Code theme into {}: {err}",
                        config_dir.display()
                    );
                }
            }
        }
    }

    /// Existing config folders, each once, however it was reached.
    fn config_dirs(&self) -> Vec<PathBuf> {
        let default = dirs::home_dir().map(|home| home.join(".claude"));
        let from_env = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
        let mut seen = HashSet::new();
        default
            .into_iter()
            .chain(from_env)
            .chain(self.session_config_dirs.iter().cloned())
            .filter(|dir| dir.is_absolute() && dir.is_dir())
            .filter(|dir| seen.insert(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.clone())))
            .collect()
    }
}

/// A dev copy (`make dev`) writes its own theme, so it doesn't fight the installed app over one
/// file.
pub(crate) fn theme_slug_and_name(data_profile: Option<&str>) -> (String, String) {
    match data_profile {
        Some(profile) => (
            format!("shellomancy-{profile}"),
            format!("Shellomancy ({profile})"),
        ),
        None => ("shellomancy".to_owned(), "Shellomancy".to_owned()),
    }
}

/// The theme file Claude Code reads: `{name, base, overrides}`, with colors as `rgb(r,g,b)`.
pub(crate) fn theme_file_contents(theme: &WarpTheme, name: &str) -> String {
    let background: ColorU = theme.background().into_solid();
    let foreground: ColorU = theme.foreground().into_solid();
    let accent: ColorU = theme.accent().into_solid();
    let palette = &theme.terminal_colors().normal;
    let (red, green, blue): (ColorU, ColorU, ColorU) = (
        palette.red.into(),
        palette.green.into(),
        palette.blue.into(),
    );
    let (magenta, cyan): (ColorU, ColorU) = (palette.magenta.into(), palette.cyan.into());
    let base = match theme.inferred_color_scheme() {
        ColorScheme::LightOnDark => "dark-ansi",
        ColorScheme::DarkOnLight => "light-ansi",
    };
    let tint = |color: ColorU, amount: f32| rgb(mix(background, color, amount));
    // Strengths follow Claude's own dark theme, whose prompt band and diff lines are a fifth to
    // a third of the way from the background to their color.
    let theme = json!({
        "name": name,
        "base": base,
        "overrides": {
            "userMessageBackground": tint(accent, 0.30),
            "userMessageBackgroundHover": tint(accent, 0.42),
            "promptBorder": rgb(accent),
            "promptBorderShimmer": rgb(mix(accent, foreground, 0.35)),
            "selectionBg": tint(blue, 0.40),
            "diffAdded": tint(green, 0.35),
            "diffRemoved": tint(red, 0.35),
            "diffAddedDimmed": tint(green, 0.18),
            "diffRemovedDimmed": tint(red, 0.18),
            "diffAddedWord": tint(green, 0.60),
            "diffRemovedWord": tint(red, 0.60),
            "bashMessageBackgroundColor": tint(magenta, 0.18),
            "memoryBackgroundColor": tint(cyan, 0.18),
            "composerSidebarBackground": tint(foreground, 0.08),
        },
    });
    let mut contents = serde_json::to_string_pretty(&theme).unwrap_or_default();
    contents.push('\n');
    contents
}

fn mix(from: ColorU, to: ColorU, amount: f32) -> ColorU {
    let channel =
        |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount).round() as u8;
    ColorU::new(
        channel(from.r, to.r),
        channel(from.g, to.g),
        channel(from.b, to.b),
        255,
    )
}

fn rgb(color: ColorU) -> String {
    format!("rgb({},{},{})", color.r, color.g, color.b)
}

/// Writes beside the target and renames, so Claude's watcher never reads half a file. The
/// temporary name doesn't end in `.json`, which Claude skips.
fn write_theme(config_dir: &Path, slug: &str, contents: &str) -> std::io::Result<()> {
    let themes = config_dir.join("themes");
    std::fs::create_dir_all(&themes)?;
    let target = themes.join(format!("{slug}.json"));
    let partial = themes.join(format!(".{slug}.json.partial"));
    std::fs::write(&partial, contents)?;
    std::fs::rename(&partial, &target)
}
