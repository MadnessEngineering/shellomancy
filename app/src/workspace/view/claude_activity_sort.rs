//! Shellomancy: sorting a window's tabs by their Claude sessions' activity; the rules are in
//! `workspace::tab_recency`. The tab list itself is reordered, so ⌘1–9, the horizontal tab bar
//! and the saved session all follow the order the panel shows.

use std::collections::HashSet;
use std::ops::Range;
use std::time::Duration;

use instant::Instant;
use warpui::r#async::Timer;
use warpui::{EntityId, SingletonEntity, ViewContext};

use super::Workspace;
use crate::terminal::cli_agent_sessions::{CLIAgentSessionStatus, CLIAgentSessionsModelEvent};
use crate::workspace::tab_recency::TabUnit;
use crate::workspace::tab_settings::TabSettings;

/// How soon to try again when a menu, rename, drag or the pointer is in the way.
const RETRY_WHEN_BUSY: Duration = Duration::from_secs(2);

/// Extra wait past a drop deadline, so the timer never wakes a moment early.
const DROP_SLACK: Duration = Duration::from_secs(1);

impl Workspace {
    /// Records a session status change in this window, then re-sorts. Recorded even while
    /// sorting is off, so turning it on sorts by what already happened.
    pub(super) fn note_claude_activity(
        &mut self,
        event: &CLIAgentSessionsModelEvent,
        ctx: &mut ViewContext<Self>,
    ) {
        let (terminal_view_id, status) = match event {
            CLIAgentSessionsModelEvent::StatusChanged {
                terminal_view_id,
                status,
                ..
            } => (*terminal_view_id, Some(status)),
            CLIAgentSessionsModelEvent::Ended {
                terminal_view_id, ..
            } => (*terminal_view_id, None),
            CLIAgentSessionsModelEvent::Started { .. }
            | CLIAgentSessionsModelEvent::InputSessionChanged { .. }
            | CLIAgentSessionsModelEvent::SessionUpdated { .. } => return,
        };
        let Some(tab) = self.tab_holding_terminal(terminal_view_id, ctx) else {
            return;
        };
        let now = Instant::now();
        match status {
            Some(status) => {
                let live = matches!(
                    status,
                    CLIAgentSessionStatus::InProgress | CLIAgentSessionStatus::Blocked { .. }
                );
                self.tab_recency.note(tab, terminal_view_id, live, now);
            }
            None => self.tab_recency.end(tab, terminal_view_id, now),
        }
        self.sort_tabs_by_claude_activity(ctx);
    }

    /// Puts the tabs in Claude-activity order when that setting is on, and wakes up again when
    /// the next tab at the front is due to drop back.
    pub(super) fn sort_tabs_by_claude_activity(&mut self, ctx: &mut ViewContext<Self>) {
        if !*TabSettings::as_ref(ctx).sort_tabs_by_claude_activity {
            return;
        }
        let open_tabs: HashSet<EntityId> =
            self.tabs.iter().map(|tab| tab.pane_group.id()).collect();
        self.tab_recency.retain_tabs(&open_tabs);

        if self.tab_order_is_busy() {
            self.schedule_claude_activity_sort(RETRY_WHEN_BUSY, ctx);
            return;
        }

        let now = Instant::now();
        let (ranges, units) = self.tab_units();
        let order = self.tab_recency.order(&units, now);
        if order.iter().enumerate().any(|(slot, &unit)| slot != unit) {
            let active_tab = self
                .tabs
                .get(self.active_tab_index)
                .map(|tab| tab.pane_group.id());
            let mut slots: Vec<_> = std::mem::take(&mut self.tabs)
                .into_iter()
                .map(Some)
                .collect();
            for unit in order {
                for index in ranges[unit].clone() {
                    self.tabs.extend(slots[index].take());
                }
            }
            if let Some(active_tab) = active_tab
                && let Some(index) = self
                    .tabs
                    .iter()
                    .position(|tab| tab.pane_group.id() == active_tab)
            {
                self.active_tab_index = index;
            }
            ctx.dispatch_global_action("workspace:save_app", ());
            ctx.notify();
        }

        if let Some(wait) = self.tab_recency.next_drop(now) {
            self.schedule_claude_activity_sort(wait + DROP_SLACK, ctx);
        }
    }

    /// Re-sorts after `wait`, replacing any wake-up scheduled before.
    fn schedule_claude_activity_sort(&mut self, wait: Duration, ctx: &mut ViewContext<Self>) {
        self.claude_activity_sort_generation += 1;
        let generation = self.claude_activity_sort_generation;
        let _ = ctx.spawn(Timer::after(wait), move |me, _, ctx| {
            if me.claude_activity_sort_generation == generation {
                me.sort_tabs_by_claude_activity(ctx);
            }
        });
    }

    /// True while moving tabs would pull them out from under you: a tab menu or rename holds a
    /// tab's index, a drag or multi-selection is in progress, or the pointer is over the tabs.
    fn tab_order_is_busy(&self) -> bool {
        let hovered = |state: &warpui::elements::MouseStateHandle| {
            state.lock().is_ok_and(|state| state.is_hovered())
        };
        self.show_tab_right_click_menu.is_some()
            || self.show_tab_group_right_click_menu.is_some()
            || self.show_tab_selection_right_click_menu.is_some()
            || self.current_workspace_state.is_tab_being_renamed()
            || self.selected_tab_indices().len() > 1
            || self
                .tabs
                .iter()
                .any(|tab| tab.draggable_state.is_dragging())
            || self
                .tab_groups
                .values()
                .any(|group| group.draggable_state.is_dragging())
            || (self.vertical_tabs_panel_open && self.vertical_tabs_panel.is_pointer_over())
            || hovered(&self.tab_bar_hover_state)
    }

    /// The tab list cut into blocks that move whole: each lone tab, and each group's run of
    /// tabs. Returns each block's index range alongside it.
    fn tab_units(&self) -> (Vec<Range<usize>>, Vec<TabUnit>) {
        let mut ranges = Vec::new();
        let mut units = Vec::new();
        let mut start = 0;
        while start < self.tabs.len() {
            let len = match self.tabs[start].group_id {
                Some(group_id) => self.tabs[start..]
                    .iter()
                    .take_while(|tab| tab.group_id == Some(group_id))
                    .count(),
                None => 1,
            };
            let range = start..start + len;
            units.push(TabUnit {
                pinned: self.is_tab_effectively_pinned(&self.tabs[start]),
                tabs: self.tabs[range.clone()]
                    .iter()
                    .map(|tab| tab.pane_group.id())
                    .collect(),
            });
            ranges.push(range);
            start += len;
        }
        (ranges, units)
    }

    /// The pane group id of the tab holding `terminal_view_id`.
    fn tab_holding_terminal(
        &self,
        terminal_view_id: EntityId,
        ctx: &ViewContext<Self>,
    ) -> Option<EntityId> {
        self.tabs
            .iter()
            .find(|tab| {
                tab.pane_group
                    .as_ref(ctx)
                    .terminal_views(ctx)
                    .iter()
                    .any(|terminal_view| terminal_view.id() == terminal_view_id)
            })
            .map(|tab| tab.pane_group.id())
    }
}
