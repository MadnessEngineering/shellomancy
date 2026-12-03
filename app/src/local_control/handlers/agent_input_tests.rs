use ::local_control::ErrorCode;

use super::{agent_status_name, busiest_status, validated_send_text};
use crate::terminal::cli_agent_sessions::{BlockedSource, CLIAgentSessionStatus};

fn blocked() -> CLIAgentSessionStatus {
    CLIAgentSessionStatus::Blocked {
        message: Some("Bash: rm -rf build".to_owned()),
        source: BlockedSource::PermissionRequest,
    }
}

fn failed() -> CLIAgentSessionStatus {
    CLIAgentSessionStatus::Failed {
        error_type: Some("rate_limit".to_owned()),
        message: None,
    }
}

#[test]
fn statuses_read_the_way_scripts_wait_on_them() {
    assert_eq!(
        agent_status_name(&CLIAgentSessionStatus::InProgress),
        "working"
    );
    assert_eq!(agent_status_name(&CLIAgentSessionStatus::Success), "done");
    assert_eq!(agent_status_name(&failed()), "failed");
    assert_eq!(agent_status_name(&blocked()), "needs_you");
    assert_eq!(
        agent_status_name(&CLIAgentSessionStatus::Cancelled),
        "cancelled"
    );
}

#[test]
fn a_tab_is_done_only_when_every_agent_in_it_is() {
    let done = CLIAgentSessionStatus::Success;
    let working = CLIAgentSessionStatus::InProgress;
    assert_eq!(busiest_status([&done, &done]), Some("done"));
    assert_eq!(busiest_status([&done, &working]), Some("working"));
    assert_eq!(busiest_status([&done, &failed()]), Some("failed"));
    assert_eq!(busiest_status([&blocked(), &done]), Some("needs_you"));
    assert_eq!(busiest_status([&blocked(), &working]), Some("working"));
    assert_eq!(
        busiest_status([&CLIAgentSessionStatus::Cancelled, &done]),
        Some("cancelled")
    );
    assert_eq!(busiest_status([]), None);
}

#[test]
fn send_text_keeps_newlines_and_tabs() {
    let prompt = "Review the diff.\n\t- then commit".to_owned();
    assert_eq!(validated_send_text(prompt.clone()).unwrap(), prompt);
}

#[test]
fn send_text_refuses_what_would_misfire() {
    for text in [
        "",
        "   \n",
        "submit\rearly",
        "escape \u{1b}[2J",
        "bell \u{7}",
    ] {
        let err = validated_send_text(text.to_owned()).expect_err(text);
        assert_eq!(err.code, ErrorCode::InvalidParams, "{text:?}");
    }
    let err = validated_send_text("x".repeat(16 * 1024 + 1)).expect_err("too long");
    assert_eq!(err.code, ErrorCode::InvalidParams);
}
