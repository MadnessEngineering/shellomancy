//! The ledger as a singleton model. It follows `CLIAgentSessionsModel` to keep the file current,
//! and after a launch restores its windows it offers the last run's sessions back.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use settings::Setting;
use warpui::{AppContext, Entity, EntityId, ModelContext, SingletonEntity, ViewHandle, WindowId};

use super::{
    LEDGER_FILE_NAME, LedgerEntry, default_config_dirs, entry_title, is_session_id, launcher_of,
    resume_command, transcript_exists,
};
use crate::settings::madness_sync::{MadnessSyncSettings, ResurrectSessions};
use crate::terminal::cli_agent_sessions::{
    CLIAgentSessionContext, CLIAgentSessionsModel, CLIAgentSessionsModelEvent,
};
use crate::terminal::{CLIAgent, TerminalView};
use crate::view_components::{DismissibleToast, ToastLink};
use crate::workspace::util::PaneViewLocator;
use crate::workspace::{ToastStack, WorkspaceAction, WorkspaceRegistry};

/// Names the offer's toast, so resurrecting can take it down.
const OFFER_TOAST_ID: &str = "shellomancy-session-ledger-offer";
/// Session titles the offer lists before it stops counting them out.
const MAX_OFFER_TITLES: usize = 3;

/// A session whose pane didn't come back, to resume in a new tab.
struct ResurrectTab {
    command: String,
    cwd: Option<PathBuf>,
    title: Option<String>,
}

/// A restored pane, found by its UUID.
struct FoundPane {
    window_id: WindowId,
    locator: PaneViewLocator,
    terminal_view: ViewHandle<TerminalView>,
}

pub struct SessionLedger {
    /// The ledger file; `None` keeps the ledger in memory only.
    path: Option<PathBuf>,
    /// What resuming each pane's session takes, by pane UUID (hex).
    entries: BTreeMap<String, LedgerEntry>,
    /// The pane UUID behind each terminal view seen running Claude.
    views: HashMap<EntityId, String>,
    /// Terminal views whose current Claude process has been noted at least once.
    noted: HashSet<EntityId>,
    /// The last run's sessions, on offer until resurrected or declined.
    offers: BTreeMap<String, LedgerEntry>,
    /// The window showing the offer.
    offer_window: Option<WindowId>,
    /// Set once the app starts quitting.
    frozen: bool,
}

impl Entity for SessionLedger {
    type Event = ();
}

impl SingletonEntity for SessionLedger {}

impl SessionLedger {
    /// The app's ledger, kept beside `warp.sqlite` so each data profile has its own.
    pub fn new(ctx: &mut ModelContext<Self>) -> Self {
        let path = warp_core::paths::secure_state_dir()
            .unwrap_or_else(warp_core::paths::state_dir)
            .join(LEDGER_FILE_NAME);
        ctx.subscribe_to_model(&CLIAgentSessionsModel::handle(ctx), |me, _, event, ctx| {
            me.handle_session_event(event, ctx);
        });
        Self::with_path(Some(path))
    }

    fn with_path(path: Option<PathBuf>) -> Self {
        let entries = path.as_deref().map(super::load).unwrap_or_default();
        Self {
            path,
            entries,
            views: HashMap::new(),
            noted: HashSet::new(),
            offers: BTreeMap::new(),
            offer_window: None,
            frozen: false,
        }
    }

    /// The app is quitting. From here on sessions end because their shells are killed, not
    /// because anyone finished with them, so the ledger keeps them.
    pub fn freeze(&mut self) {
        self.frozen = true;
    }

    fn handle_session_event(
        &mut self,
        event: &CLIAgentSessionsModelEvent,
        ctx: &mut ModelContext<Self>,
    ) {
        if self.frozen {
            return;
        }
        match event {
            CLIAgentSessionsModelEvent::Started {
                terminal_view_id, ..
            } => self.process_started(*terminal_view_id),
            CLIAgentSessionsModelEvent::StatusChanged {
                terminal_view_id, ..
            }
            | CLIAgentSessionsModelEvent::SessionUpdated {
                terminal_view_id, ..
            } => {
                let terminal_view_id = *terminal_view_id;
                let context = {
                    let Some(session) =
                        CLIAgentSessionsModel::as_ref(ctx).session(terminal_view_id)
                    else {
                        return;
                    };
                    if session.agent != CLIAgent::Claude || session.is_remote() {
                        return;
                    }
                    session.session_context.clone()
                };
                if !context.session_id.as_deref().is_some_and(is_session_id) {
                    return;
                }
                if let Some(pane) = self.pane_for_view(terminal_view_id, ctx) {
                    // The launcher is read once per Claude process, from the command running
                    // in its pane.
                    let launcher = if self.noted.contains(&terminal_view_id) {
                        None
                    } else {
                        running_command(terminal_view_id, ctx)
                            .as_deref()
                            .and_then(launcher_of)
                    };
                    self.note(terminal_view_id, pane, &context, launcher);
                }
            }
            CLIAgentSessionsModelEvent::Ended {
                terminal_view_id, ..
            } => self.forget(*terminal_view_id),
            CLIAgentSessionsModelEvent::InputSessionChanged { .. } => {}
        }
    }

    /// A new Claude process started in this terminal view, so its fields are learned afresh.
    fn process_started(&mut self, terminal_view_id: EntityId) {
        self.noted.remove(&terminal_view_id);
    }

    /// Records what resuming the session in `pane` takes. The session id follows `/clear` and
    /// `/resume`; where the session started, its permission mode and its launcher are taken from
    /// the first sighting of this Claude process that has them, and later events can't change
    /// them.
    fn note(
        &mut self,
        terminal_view_id: EntityId,
        pane: String,
        context: &CLIAgentSessionContext,
        launcher: Option<String>,
    ) {
        if self.frozen {
            return;
        }
        let Some(session_id) = context.session_id.clone().filter(|id| is_session_id(id)) else {
            return;
        };
        self.views.insert(terminal_view_id, pane.clone());
        let first_sighting = self.noted.insert(terminal_view_id);
        let previous = if first_sighting {
            None
        } else {
            self.entries.get(&pane)
        };
        let entry = LedgerEntry {
            session_id,
            cwd: previous
                .and_then(|entry| entry.cwd.clone())
                .or_else(|| context.cwd.clone()),
            config_dir: context
                .config_dir
                .clone()
                .or_else(|| previous.and_then(|entry| entry.config_dir.clone())),
            permission_mode: previous
                .and_then(|entry| entry.permission_mode.clone())
                .or_else(|| context.permission_mode.clone()),
            title: context
                .latest_user_prompt()
                .as_deref()
                .and_then(entry_title)
                .or_else(|| previous.and_then(|entry| entry.title.clone())),
            launcher: previous
                .and_then(|entry| entry.launcher.clone())
                .or(launcher),
        };
        // A pane running Claude again isn't on offer anymore.
        self.offers.remove(&pane);
        if self.entries.get(&pane) != Some(&entry) {
            self.entries.insert(pane, entry);
            self.save();
        }
    }

    /// The session in this terminal view ended: its Claude exited, or its pane was closed.
    fn forget(&mut self, terminal_view_id: EntityId) {
        if self.frozen {
            return;
        }
        self.noted.remove(&terminal_view_id);
        if let Some(pane) = self.views.remove(&terminal_view_id)
            && self.entries.remove(&pane).is_some()
        {
            self.save();
        }
    }

    /// The UUID of the pane showing this terminal view, found once and then remembered.
    fn pane_for_view(&mut self, terminal_view_id: EntityId, ctx: &AppContext) -> Option<String> {
        if let Some(pane) = self.views.get(&terminal_view_id) {
            return Some(pane.clone());
        }
        let uuid = WorkspaceRegistry::as_ref(ctx)
            .all_workspaces(ctx)
            .iter()
            .find_map(|(_, workspace)| {
                workspace.as_ref(ctx).tab_views().find_map(|pane_group| {
                    pane_group
                        .as_ref(ctx)
                        .terminal_session_uuid_for_view(terminal_view_id, ctx)
                })
            })?;
        let pane = hex::encode(uuid);
        self.views.insert(terminal_view_id, pane.clone());
        Some(pane)
    }

    /// Once launch has restored its windows: offers the last run's sessions whose transcripts
    /// are still on disk, as the resurrect setting says.
    pub fn after_restore(&mut self, ctx: &mut ModelContext<Self>) {
        let setting = *MadnessSyncSettings::as_ref(ctx).resurrect_sessions.value();
        self.collect_offers(setting, dirs::home_dir().as_deref());
        if self.offers.is_empty() {
            return;
        }
        match setting {
            ResurrectSessions::Ask => self.show_offer(ctx),
            ResurrectSessions::Always => self.resurrect(false, ctx),
            ResurrectSessions::Never => {}
        }
    }

    /// Puts the last run's sessions on offer, and drops the rest of the ledger: a session never
    /// offered now (its transcript gone, or the setting off) never will be.
    fn collect_offers(&mut self, setting: ResurrectSessions, home: Option<&Path>) {
        self.offers = match (setting, home) {
            (ResurrectSessions::Never, _) | (_, None) => BTreeMap::new(),
            (_, Some(home)) => self
                .entries
                .iter()
                .filter(|(_, entry)| transcript_exists(entry, home))
                .map(|(pane, entry)| (pane.clone(), entry.clone()))
                .collect(),
        };
        if self.offers.len() != self.entries.len() {
            self.entries
                .retain(|pane, _| self.offers.contains_key(pane));
            self.save();
        }
    }

    fn show_offer(&mut self, ctx: &mut ModelContext<Self>) {
        let Some(window_id) = self
            .offers
            .keys()
            .find_map(|pane| find_pane(pane, ctx).map(|found| found.window_id))
            .or_else(|| ctx.windows().active_window())
            .or_else(|| ctx.window_ids().next())
        else {
            return;
        };
        let count = self.offers.len();
        let mut text = if count == 1 {
            madness_themes::t("shellomancy.ledger.offerOne").to_owned()
        } else {
            madness_themes::tf(
                "shellomancy.ledger.offerMany",
                &[("count", &count.to_string())],
            )
        };
        let titles: Vec<&str> = self
            .offers
            .values()
            .filter_map(|entry| entry.title.as_deref())
            .take(MAX_OFFER_TITLES)
            .collect();
        if !titles.is_empty() {
            text.push_str(&format!(" ({})", titles.join(" · ")));
        }
        let toast = DismissibleToast::default(text)
            .with_object_id(OFFER_TOAST_ID.to_owned())
            .with_link(
                ToastLink::new(madness_themes::t("shellomancy.ledger.resurrect").to_owned())
                    .with_onclick_action(WorkspaceAction::ResurrectClaudeSessions),
            )
            .with_on_dismiss(|ctx| {
                SessionLedger::handle(ctx).update(ctx, |ledger, _| ledger.decline());
            });
        ToastStack::handle(ctx).update(ctx, |stack, ctx| {
            stack.add_persistent_toast(toast, window_id, ctx);
        });
        self.offer_window = Some(window_id);
    }

    /// The offer's Resume link. The workspace showing the toast handles the click, and while it
    /// does it's out of its window's views, so none of its panes can be found; the sessions are
    /// resumed once that's over.
    pub fn resurrect_soon(&mut self, ctx: &mut ModelContext<Self>) {
        let _ = ctx.spawn(async {}, |ledger, _, ctx| ledger.resurrect(true, ctx));
    }

    /// Runs `claude --resume` for every session on offer: in its pane when that came back, else
    /// in a new tab where it started. With `focus` (the offer was taken up by hand), the first
    /// one comes into view.
    fn resurrect(&mut self, focus: bool, ctx: &mut ModelContext<Self>) {
        let defaults = dirs::home_dir()
            .as_deref()
            .map(default_config_dirs)
            .unwrap_or_default();
        let mut tabs = Vec::new();
        let mut focus_next = focus;
        for (pane, entry) in self.take_offers() {
            if let Some(found) = find_pane(&pane, ctx) {
                // A shell still starting up hasn't reported its folder. It opens in its
                // restored one, which is where its session started, so that needs no `cd`.
                let pane_cwd = found
                    .terminal_view
                    .as_ref(ctx)
                    .pwd_if_local(ctx)
                    .or_else(|| entry.cwd.clone());
                if let Some(command) =
                    resume_command(&entry, pane_cwd.as_deref().map(Path::new), &defaults)
                {
                    found.terminal_view.update(ctx, |view, ctx| {
                        view.execute_command_or_set_pending(&command, ctx);
                    });
                    if std::mem::take(&mut focus_next) {
                        focus_pane(&found, ctx);
                    }
                }
                continue;
            }
            // The tab starts where the session did, so the command needs no `cd`.
            let cwd = entry
                .cwd
                .as_deref()
                .map(PathBuf::from)
                .filter(|cwd| cwd.is_dir());
            if let Some(command) = resume_command(&entry, cwd.as_deref(), &defaults) {
                tabs.push(ResurrectTab {
                    command,
                    cwd,
                    title: entry.title.clone(),
                });
            }
        }
        if let Some(window_id) = self.offer_window.take() {
            ToastStack::handle(ctx).update(ctx, |stack, ctx| {
                stack.remove_toast_by_identifier(OFFER_TOAST_ID.to_owned(), window_id, ctx);
            });
        }
        self.open_tabs(tabs, focus_next, ctx);
    }

    /// Takes the sessions on offer to resume them, crossing them off the ledger. One that comes
    /// back writes itself down again through its own events; one that fails isn't retried on
    /// every launch.
    fn take_offers(&mut self) -> BTreeMap<String, LedgerEntry> {
        let offers = std::mem::take(&mut self.offers);
        if !offers.is_empty() {
            self.entries.retain(|pane, _| !offers.contains_key(pane));
            self.save();
        }
        offers
    }

    /// Opens `tabs` in the active window, or else the first one; `focus_first` brings the first
    /// into view.
    fn open_tabs(&self, tabs: Vec<ResurrectTab>, focus_first: bool, ctx: &mut ModelContext<Self>) {
        if tabs.is_empty() {
            return;
        }
        let workspaces = WorkspaceRegistry::as_ref(ctx).all_workspaces(ctx);
        let active = ctx.windows().active_window();
        let Some((_, workspace)) = workspaces
            .iter()
            .find(|(window_id, _)| Some(*window_id) == active)
            .or_else(|| workspaces.first())
        else {
            return;
        };
        workspace.update(ctx, |workspace, ctx| {
            for (index, tab) in tabs.into_iter().enumerate() {
                workspace.add_terminal_tab_with_startup_command(
                    Some(tab.command),
                    tab.cwd,
                    tab.title,
                    None,
                    focus_first && index == 0,
                    ctx,
                );
            }
        });
    }

    /// The offer was turned down: those sessions stay where they ended.
    fn decline(&mut self) {
        self.offer_window = None;
        if self.offers.is_empty() {
            return;
        }
        let offers = std::mem::take(&mut self.offers);
        self.entries.retain(|pane, _| !offers.contains_key(pane));
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Err(err) = super::save(path, &self.entries) {
            log::warn!("Couldn't save the session ledger: {err}");
        }
    }
}

/// The command running in this terminal view's pane: for a Claude session, the one that
/// started it.
fn running_command(terminal_view_id: EntityId, ctx: &AppContext) -> Option<String> {
    let terminal_view = WorkspaceRegistry::as_ref(ctx)
        .all_workspaces(ctx)
        .iter()
        .find_map(|(_, workspace)| {
            workspace.as_ref(ctx).tab_views().find_map(|pane_group| {
                let pane_group = pane_group.as_ref(ctx);
                let pane_id = pane_group.find_pane_id_for_terminal_view(terminal_view_id, ctx)?;
                pane_group.terminal_view_from_pane_id(pane_id, ctx)
            })
        })?;
    let command = terminal_view
        .as_ref(ctx)
        .model
        .lock()
        .block_list()
        .active_block()
        .command_to_string();
    Some(command)
}

/// The pane with this UUID (hex), in any window.
fn find_pane(pane: &str, ctx: &AppContext) -> Option<FoundPane> {
    let uuid = hex::decode(pane).ok()?;
    WorkspaceRegistry::as_ref(ctx)
        .all_workspaces(ctx)
        .iter()
        .find_map(|(window_id, workspace)| {
            workspace
                .as_ref(ctx)
                .tab_views()
                .find_map(|pane_group_handle| {
                    let pane_group = pane_group_handle.as_ref(ctx);
                    let pane_id = pane_group.find_terminal_pane_by_session_uuid(&uuid)?;
                    let terminal_view = pane_group.terminal_view_from_pane_id(pane_id, ctx)?;
                    Some(FoundPane {
                        window_id: *window_id,
                        locator: PaneViewLocator {
                            pane_group_id: pane_group_handle.id(),
                            pane_id,
                        },
                        terminal_view,
                    })
                })
        })
}

/// Brings a pane's window forward and focuses the pane, as a session deep link does.
fn focus_pane(found: &FoundPane, ctx: &mut AppContext) {
    ctx.windows().show_window_and_focus_app(found.window_id);
    if let Some(root_view_id) = ctx.root_view_id(found.window_id) {
        ctx.dispatch_action_for_view(
            found.window_id,
            root_view_id,
            "root_view:handle_pane_navigation_event",
            &found.locator,
        );
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
