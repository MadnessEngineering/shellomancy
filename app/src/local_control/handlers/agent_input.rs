//! Shellomancy: `input.send`, which submits to the CLI agent (such as Claude Code) running in a
//! pane, and the agent statuses `tab.list` and `pane.list` report so scripts can wait on them.
#[cfg(test)]
#[path = "agent_input_tests.rs"]
mod tests;

use std::collections::HashSet;

use ::local_control::protocol::{InputSendParams, TabTarget, TargetSelector};
use ::local_control::{ActionKind, ControlError, ErrorCode, InstanceId};
use serde_json::json;
use warpui::{AppContext, ModelContext, SingletonEntity, ViewHandle};

use super::metadata::{PaneEntry, select_pane_entries};
use crate::local_control::LocalControlBridge;
use crate::local_control::permissions::ensure_settings_allow_command_execution;
use crate::local_control::resolver::reject_target_families;
use crate::pane_group::{PaneGroup, PaneId};
use crate::settings::LocalControlSettings;
use crate::terminal::TerminalView;
use crate::terminal::cli_agent_sessions::{CLIAgentSessionStatus, CLIAgentSessionsModel};

const ACTION: ActionKind = ActionKind::InputSend;

/// Long enough for a detailed prompt; a PTY write this size still lands well inside the agent's
/// submit delay.
const MAX_SEND_TEXT_LEN: usize = 16 * 1024;

pub(crate) fn input_send(
    instance_id: &Option<InstanceId>,
    target: &TargetSelector,
    action: &::local_control::Action,
    ctx: &mut ModelContext<LocalControlBridge>,
) -> Result<serde_json::Value, ControlError> {
    let InputSendParams { text, force } = action.params_as()?;
    ensure_settings_allow_command_execution(LocalControlSettings::as_ref(ctx))?;
    let text = text.map(validated_send_text).transpose()?;
    let (entry, terminal_view) = agent_pane(target, ctx)?;
    let (agent, status) = CLIAgentSessionsModel::as_ref(ctx)
        .session(terminal_view.id())
        .map(|session| (session.agent, session.status.clone()))
        .ok_or_else(|| {
            ControlError::new(
                ErrorCode::StaleTarget,
                "the target pane's agent session ended",
            )
        })?;
    if let CLIAgentSessionStatus::Blocked { message, .. } = &status
        && !force
    {
        let waiting_on = message.as_deref().unwrap_or("an answer");
        return Err(ControlError::new(
            ErrorCode::TargetStateConflict,
            format!(
                "{} is waiting on you ({waiting_on}), and Enter would answer it; pass force to \
                 send anyway",
                agent.display_name()
            ),
        ));
    }
    let sent = submit(&terminal_view, text, ctx)?;
    Ok(json!({
        "action": ACTION.as_str(),
        "ok": true,
        "instance_id": instance_id.as_ref().map(|id| id.0.as_str()),
        "window_id": entry.window_id.to_string(),
        "tab_id": entry.tab_id,
        "pane_id": entry.pane_id.to_string(),
        "agent": agent.command_prefix(),
        "agent_status": agent_status_name(&status),
        "sent": sent,
    }))
}

#[cfg(feature = "local_tty")]
fn submit(
    terminal_view: &ViewHandle<TerminalView>,
    text: Option<String>,
    ctx: &mut ModelContext<LocalControlBridge>,
) -> Result<&'static str, ControlError> {
    terminal_view.update(ctx, |terminal_view, ctx| match text {
        Some(text) => {
            terminal_view.submit_text_to_cli_agent_pty(text, ctx);
            Ok("text")
        }
        None => {
            terminal_view.submit_bare_enter_to_cli_agent_pty(ctx);
            Ok("enter")
        }
    })
}

#[cfg(not(feature = "local_tty"))]
fn submit(
    _: &ViewHandle<TerminalView>,
    _: Option<String>,
    _: &mut ModelContext<LocalControlBridge>,
) -> Result<&'static str, ControlError> {
    Err(ControlError::new(
        ErrorCode::UnsupportedAction,
        "input.send needs a local terminal",
    ))
}

/// Newlines and tabs go through as typed; other control characters could smuggle escape
/// sequences into the agent's terminal, and a carriage return would submit part way through.
fn validated_send_text(text: String) -> Result<String, ControlError> {
    let invalid = |message: String| ControlError::new(ErrorCode::InvalidParams, message);
    if text.trim().is_empty() {
        return Err(invalid(
            "text must not be empty; leave it out to press Enter".to_owned(),
        ));
    }
    if text.len() > MAX_SEND_TEXT_LEN {
        return Err(invalid(format!(
            "text is longer than {MAX_SEND_TEXT_LEN} bytes"
        )));
    }
    if text
        .chars()
        .any(|character| character.is_control() && character != '\n' && character != '\t')
    {
        return Err(invalid(
            "text rejects carriage returns and control characters other than newlines and tabs"
                .to_owned(),
        ));
    }
    Ok(text)
}

/// The pane `input.send` writes to. A tab selector finds the tab's agent pane, preferring the
/// focused one when the tab has several; with no selector it's the active tab's.
fn agent_pane(
    target: &TargetSelector,
    ctx: &mut ModelContext<LocalControlBridge>,
) -> Result<(PaneEntry, ViewHandle<TerminalView>), ControlError> {
    reject_target_families(ACTION, target.session.is_some(), "session selectors")?;
    let target = match (&target.tab, &target.pane) {
        (None, None) => TargetSelector {
            tab: Some(TabTarget::Active),
            ..target.clone()
        },
        _ => target.clone(),
    };
    let entries = select_pane_entries(&target, ACTION, ctx)?;
    if entries
        .iter()
        .map(|entry| &entry.tab_id)
        .collect::<HashSet<_>>()
        .len()
        > 1
    {
        return Err(ControlError::new(
            ErrorCode::AmbiguousTarget,
            "input.send matched more than one tab",
        ));
    }
    let sessions = CLIAgentSessionsModel::as_ref(ctx);
    let mut candidates = entries
        .into_iter()
        .filter_map(|entry| {
            let terminal_view = entry.pane_group.read(ctx, |pane_group, ctx| {
                pane_group.terminal_view_from_pane_id(entry.pane_id, ctx)
            })?;
            sessions
                .session(terminal_view.id())
                .is_some()
                .then_some((entry, terminal_view))
        })
        .collect::<Vec<_>>();
    if candidates.len() > 1 {
        candidates.retain(|(entry, _)| {
            entry
                .pane_group
                .read(ctx, |pane_group, ctx| pane_group.focused_pane_id(ctx))
                == entry.pane_id
        });
    }
    match candidates.len() {
        0 => Err(ControlError::new(
            ErrorCode::MissingTarget,
            "no CLI agent session (such as Claude Code) is running in the target",
        )),
        1 => Ok(candidates.remove(0)),
        _ => Err(ControlError::new(
            ErrorCode::AmbiguousTarget,
            "the tab has several agent panes and none is focused; pick one with a pane selector",
        )),
    }
}

/// How scripts see a CLI agent session's status.
pub(super) fn agent_status_name(status: &CLIAgentSessionStatus) -> &'static str {
    match status {
        CLIAgentSessionStatus::InProgress => "working",
        CLIAgentSessionStatus::Success => "done",
        CLIAgentSessionStatus::Failed { .. } => "failed",
        CLIAgentSessionStatus::Blocked { .. } => "needs_you",
        CLIAgentSessionStatus::Cancelled => "cancelled",
    }
}

/// A tab's agent status is its busiest session's, so a tab reads "done" only once every agent in
/// it has finished, and reads "working" while any still is.
pub(super) fn tab_agent_status(pane_group: &PaneGroup, ctx: &AppContext) -> Option<&'static str> {
    let sessions = CLIAgentSessionsModel::as_ref(ctx);
    busiest_status(
        pane_group
            .terminal_views(ctx)
            .iter()
            .filter_map(|terminal_view| sessions.session(terminal_view.id()))
            .map(|session| &session.status),
    )
}

fn busiest_status<'a>(
    statuses: impl IntoIterator<Item = &'a CLIAgentSessionStatus>,
) -> Option<&'static str> {
    statuses
        .into_iter()
        .max_by_key(|status| busyness(status))
        .map(agent_status_name)
}

/// The agent status of one pane's terminal, if an agent runs there.
pub(super) fn pane_agent_status(
    pane_group: &PaneGroup,
    pane_id: PaneId,
    ctx: &AppContext,
) -> Option<&'static str> {
    let terminal_view = pane_group.terminal_view_from_pane_id(pane_id, ctx)?;
    CLIAgentSessionsModel::as_ref(ctx)
        .session(terminal_view.id())
        .map(|session| agent_status_name(&session.status))
}

fn busyness(status: &CLIAgentSessionStatus) -> u8 {
    match status {
        CLIAgentSessionStatus::Success => 0,
        CLIAgentSessionStatus::Cancelled => 1,
        CLIAgentSessionStatus::Failed { .. } => 2,
        CLIAgentSessionStatus::Blocked { .. } => 3,
        CLIAgentSessionStatus::InProgress => 4,
    }
}
