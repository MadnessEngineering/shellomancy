//! Shellomancy: orders tabs by their Claude sessions' activity, without making them jump around.
//! A tab whose session acts joins the front of the list, behind the tabs already there, and keeps
//! its place until it has sat idle for [`IDLE_BEFORE_DROP`]. Then it drops behind the front, where
//! tabs sort by when they last acted. Tabs that never ran a session stay at the end, in the order
//! they were in. Pinned tabs and groups stay ahead of all of it.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use instant::Instant;
use warpui::EntityId;

/// How long a tab at the front sits idle before it drops back.
pub const IDLE_BEFORE_DROP: Duration = Duration::from_secs(30 * 60);

/// Claude activity by tab, keyed by the tab's pane group.
#[derive(Default)]
pub struct TabRecency {
    tabs: HashMap<EntityId, Activity>,
}

struct Activity {
    last_active: Instant,
    /// When the tab joined the front; the front keeps the order tabs joined it in.
    joined_front: Instant,
    /// Terminals in this tab running a turn or waiting on you. While any are, the tab can't
    /// go idle.
    live_terminals: HashSet<EntityId>,
}

impl Activity {
    fn at_front(&self, now: Instant) -> bool {
        !self.live_terminals.is_empty()
            || now.saturating_duration_since(self.last_active) < IDLE_BEFORE_DROP
    }
}

/// One block of the tab list that moves as a whole: a lone tab, or a group's tabs.
pub struct TabUnit {
    pub pinned: bool,
    /// The pane group ids of the unit's tabs.
    pub tabs: Vec<EntityId>,
}

/// Where a unit sorts. Variants are in list order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Pinned,
    Front { joined: Instant },
    Behind { last_active: Reverse<Instant> },
    Never,
}

impl TabRecency {
    /// Records a session status in `terminal` of `tab`. `live` is true while the session runs a
    /// turn or waits on you.
    pub fn note(&mut self, tab: EntityId, terminal: EntityId, live: bool, now: Instant) {
        let activity = self.tabs.entry(tab).or_insert_with(|| Activity {
            last_active: now,
            joined_front: now,
            live_terminals: HashSet::new(),
        });
        if !activity.at_front(now) {
            activity.joined_front = now;
        }
        activity.last_active = now;
        if live {
            activity.live_terminals.insert(terminal);
        } else {
            activity.live_terminals.remove(&terminal);
        }
    }

    /// Records that the session in `terminal` ended. One that ended mid-turn starts its idle
    /// clock now.
    pub fn end(&mut self, tab: EntityId, terminal: EntityId, now: Instant) {
        if let Some(activity) = self.tabs.get_mut(&tab)
            && activity.live_terminals.remove(&terminal)
        {
            activity.last_active = now;
        }
    }

    /// Drops tabs no longer in the window.
    pub fn retain_tabs(&mut self, tabs: &HashSet<EntityId>) {
        self.tabs.retain(|tab, _| tabs.contains(tab));
    }

    /// The order `units` should be in, as indices into `units`.
    pub fn order(&self, units: &[TabUnit], now: Instant) -> Vec<usize> {
        let mut order: Vec<usize> = (0..units.len()).collect();
        // A stable sort, so units of equal rank keep their current order.
        order.sort_by_key(|&index| self.rank(&units[index], now));
        order
    }

    fn rank(&self, unit: &TabUnit, now: Instant) -> Rank {
        if unit.pinned {
            return Rank::Pinned;
        }
        let activities = || unit.tabs.iter().filter_map(|tab| self.tabs.get(tab));
        if let Some(joined) = activities()
            .filter(|activity| activity.at_front(now))
            .map(|activity| activity.joined_front)
            .min()
        {
            return Rank::Front { joined };
        }
        match activities().map(|activity| activity.last_active).max() {
            Some(last_active) => Rank::Behind {
                last_active: Reverse(last_active),
            },
            None => Rank::Never,
        }
    }

    /// How long until the next tab at the front goes idle long enough to drop back.
    pub fn next_drop(&self, now: Instant) -> Option<Duration> {
        self.tabs
            .values()
            .filter(|activity| activity.live_terminals.is_empty() && activity.at_front(now))
            .map(|activity| IDLE_BEFORE_DROP - now.saturating_duration_since(activity.last_active))
            .min()
    }
}

#[cfg(test)]
#[path = "tab_recency_tests.rs"]
mod tests;
