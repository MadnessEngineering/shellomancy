mod v1;

use serde::Deserialize;
pub use warp_core::cli_agent_protocol::CLI_AGENT_NOTIFICATION_SENTINEL;
use warp_errors::report_error;

use crate::terminal::CLIAgent;

#[cfg_attr(not(feature = "local_tty"), allow(dead_code))]
type EventParser = fn(&str) -> Option<CLIAgentEvent>;

/// The event type encoded in the `"event"` field of the JSON body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CLIAgentEventType {
    SessionStart,
    PromptSubmit,
    /// Shellomancy: a tool is about to run (plugin 3.1+ `PreToolUse`). Only
    /// feeds the tab's live activity line; never changes status.
    ToolStart,
    ToolComplete,
    Stop,
    StopFailure,
    PermissionRequest,
    PermissionReplied,
    QuestionAsked,
    NeedsInput,
    IdlePrompt,
    Unknown(String),
}

/// How a CLI agent event reached Warp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CLIAgentEventSource {
    /// Structured OSC 777 notification from a rich plugin.
    RichPlugin,
    /// Native Codex OSC 9 fallback notification.
    CodexOsc9Fallback,
}

/// Event-specific fields that vary by event type.
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct CLIAgentEventPayload {
    pub query: Option<String>,
    pub response: Option<String>,
    pub transcript_path: Option<String>,
    pub summary: Option<String>,
    pub tool_name: Option<String>,
    pub tool_input_preview: Option<String>,
    /// Shellomancy: the Omnispindle todo an `mcp__*omnispindle*__*` tool call
    /// touched (plugin 3.1+). `None` for other tools and older plugins.
    pub todo: Option<TodoTouch>,
    pub plugin_version: Option<String>,
    /// On Claude Code, this comes from the `StopFailure` hook (e.g. `"rate_limit"`).
    /// Not implemented for Codex.
    pub error_type: Option<String>,
    /// Background tasks and scheduled wakeups still pending when a `Stop` fired. Claude Code
    /// wakes the agent again when any of them completes or fires, so a stop with pending work is
    /// a pause, not the end of the session. `None` when the plugin predates this field.
    pub pending_background_work_count: Option<u32>,
    /// Shellomancy: the session's `CLAUDE_CONFIG_DIR` (plugin 3.2+). `None` when it runs on the
    /// default config dir, or the plugin predates the field.
    pub config_dir: Option<String>,
    /// Shellomancy: the session's permission mode (plugin 3.2+), e.g. `bypassPermissions`.
    pub permission_mode: Option<String>,
}

/// What an Omnispindle MCP call did to a todo, as the plugin reported it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TodoTouch {
    /// The tool's action: `add_todo`, `update_todo`, `complete_todo`, ...
    pub action: String,
    pub todo_id: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
    /// The first todo id in the tool's response, e.g. `add_todo`'s new id.
    pub result_id: Option<String>,
}

impl TodoTouch {
    /// Reads the plugin's `tool_input` subset for an Omnispindle tool call;
    /// `None` for any other tool.
    pub fn from_tool_call(
        tool_name: Option<&str>,
        tool_input: Option<&serde_json::Value>,
    ) -> Option<Self> {
        let tool_name = tool_name?;
        if !tool_name.starts_with("mcp__") || !tool_name.contains("omnispindle") {
            return None;
        }
        let action = tool_name.rsplit("__").next().unwrap_or_default().to_owned();
        let field = |key: &str| {
            tool_input
                .and_then(|input| input.get(key))
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        Some(Self {
            action,
            todo_id: field("todo_id"),
            description: field("description"),
            status: field("status"),
            result_id: field("result_id"),
        })
    }
}

impl CLIAgentEventPayload {
    /// Whether the agent reported work that will wake it again without user input.
    pub fn has_pending_background_work(&self) -> bool {
        self.pending_background_work_count
            .is_some_and(|count| count > 0)
    }
}

/// A parsed event from a CLI agent plugin.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct CLIAgentEvent {
    pub v: u32,
    pub agent: CLIAgent,
    pub event: CLIAgentEventType,
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    pub project: Option<String>,
    pub payload: CLIAgentEventPayload,
    pub source: CLIAgentEventSource,
}

/// Version-specific parsers, indexed by (version - 1).
/// Adding a new version means appending a parser here.
#[cfg_attr(not(feature = "local_tty"), allow(dead_code))]
const VERSIONED_PARSERS: &[EventParser] = &[v1::parse];

/// Attempts to parse an OSC 777 `PluggableNotification` into a typed `CLIAgentEvent`.
/// Dispatches to the correct version-specific parser based on the `"v"` field. Returns `None`
/// if the title doesn't match the sentinel, the body isn't valid JSON, or the version is unsupported.
pub fn parse_event(title: Option<&str>, body: &str) -> Option<CLIAgentEvent> {
    if title? != CLI_AGENT_NOTIFICATION_SENTINEL {
        return None;
    }

    let version_probe: VersionProbe = serde_json::from_str(body).ok()?;
    let version = version_probe.v.unwrap_or(1);

    let index = (version as usize).checked_sub(1)?;
    match VERSIONED_PARSERS.get(index) {
        Some(parser) => parser(body),
        None => {
            report_error!(
                "Received CLI agent event with unsupported schema version. The CLI agent plugin or Warp may need to be updated.",
                extra: { "version" => %version }
            );
            None
        }
    }
}

#[derive(Deserialize)]
struct VersionProbe {
    v: Option<u32>,
}
