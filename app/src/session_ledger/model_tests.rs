use std::path::Path;

use warpui::EntityId;

use super::SessionLedger;
use crate::session_ledger::load;
use crate::settings::madness_sync::ResurrectSessions;
use crate::terminal::cli_agent_sessions::CLIAgentSessionContext;

const ID: &str = "0b1c2d3e-4f50-4617-8899-aabbccddeeff";
const OTHER_ID: &str = "9f8e7d6c-5b4a-4321-8765-0fedcba98765";

fn context(session_id: &str, cwd: &str, permission_mode: Option<&str>) -> CLIAgentSessionContext {
    CLIAgentSessionContext {
        session_id: Some(session_id.to_owned()),
        cwd: Some(cwd.to_owned()),
        permission_mode: permission_mode.map(str::to_owned),
        ..Default::default()
    }
}

fn ledger_in(dir: &Path) -> SessionLedger {
    SessionLedger::with_path(Some(dir.join("session_ledger.json")))
}

/// A home whose default Claude config dir holds a transcript for each of `ids`.
fn home_with_transcripts(ids: &[&str]) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let project = home.path().join(".claude/projects/-Users-alice-proj");
    std::fs::create_dir_all(&project).unwrap();
    for id in ids {
        std::fs::write(project.join(format!("{id}.jsonl")), "{}\n").unwrap();
    }
    home
}

#[test]
fn a_session_is_written_down_and_crossed_off_when_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session_ledger.json");
    let mut ledger = ledger_in(dir.path());
    let view = EntityId::new();

    let mut session = context(ID, "/Users/alice/proj", Some("bypassPermissions"));
    session.query = Some("fix the ledger".to_owned());
    ledger.note(view, "aa11".to_owned(), &session, None);
    let saved = load(&path);
    let entry = &saved["aa11"];
    assert_eq!(entry.session_id, ID);
    assert_eq!(entry.cwd.as_deref(), Some("/Users/alice/proj"));
    assert_eq!(entry.permission_mode.as_deref(), Some("bypassPermissions"));
    assert_eq!(entry.title.as_deref(), Some("fix the ledger"));

    ledger.forget(view);
    assert!(load(&path).is_empty());
}

#[test]
fn where_it_started_and_its_mode_stick_for_the_process() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = ledger_in(dir.path());
    let view = EntityId::new();

    ledger.note(
        view,
        "aa11".to_owned(),
        &context(ID, "/Users/alice/proj", Some("bypassPermissions")),
        None,
    );
    // /clear gives a new session id; the process, its start dir and its mode stay.
    let mut later = context(OTHER_ID, "/Users/alice/proj/sub", Some("plan"));
    later.config_dir = Some("/Users/alice/claude-work".to_owned());
    ledger.note(view, "aa11".to_owned(), &later, None);
    let entry = &ledger.entries["aa11"];
    assert_eq!(entry.session_id, OTHER_ID);
    assert_eq!(entry.cwd.as_deref(), Some("/Users/alice/proj"));
    assert_eq!(entry.permission_mode.as_deref(), Some("bypassPermissions"));
    assert_eq!(
        entry.config_dir.as_deref(),
        Some("/Users/alice/claude-work")
    );

    // A new Claude process in the same pane learns them afresh.
    ledger.process_started(view);
    ledger.note(view, "aa11".to_owned(), &later, None);
    let entry = &ledger.entries["aa11"];
    assert_eq!(entry.cwd.as_deref(), Some("/Users/alice/proj/sub"));
    assert_eq!(entry.permission_mode.as_deref(), Some("plan"));
}

#[test]
fn the_launcher_sticks_for_the_process() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = ledger_in(dir.path());
    let view = EntityId::new();
    let session = context(ID, "/Users/alice/proj", None);

    ledger.note(view, "aa11".to_owned(), &session, Some("emclau".to_owned()));
    ledger.note(view, "aa11".to_owned(), &session, None);
    assert_eq!(ledger.entries["aa11"].launcher.as_deref(), Some("emclau"));

    // A new Claude process in the pane brings its own.
    ledger.process_started(view);
    ledger.note(view, "aa11".to_owned(), &session, None);
    assert_eq!(ledger.entries["aa11"].launcher, None);
}

#[test]
fn a_mode_reported_late_is_still_taken() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = ledger_in(dir.path());
    let view = EntityId::new();
    ledger.note(
        view,
        "aa11".to_owned(),
        &context(ID, "/Users/alice/proj", None),
        None,
    );
    ledger.note(
        view,
        "aa11".to_owned(),
        &context(ID, "/Users/alice/proj", Some("acceptEdits")),
        None,
    );
    assert_eq!(
        ledger.entries["aa11"].permission_mode.as_deref(),
        Some("acceptEdits")
    );
}

#[test]
fn ids_that_are_not_session_ids_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = ledger_in(dir.path());
    ledger.note(
        EntityId::new(),
        "aa11".to_owned(),
        &context("$(touch pwned)", "/Users/alice/proj", None),
        None,
    );
    assert!(ledger.entries.is_empty());
}

#[test]
fn quitting_keeps_the_sessions_its_shells_take_down() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session_ledger.json");
    let mut ledger = ledger_in(dir.path());
    let view = EntityId::new();
    ledger.note(
        view,
        "aa11".to_owned(),
        &context(ID, "/Users/alice/proj", None),
        None,
    );

    ledger.freeze();
    ledger.forget(view);
    assert_eq!(load(&path)["aa11"].session_id, ID);
}

#[test]
fn the_next_launch_offers_what_has_a_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session_ledger.json");
    let mut ledger = ledger_in(dir.path());
    ledger.note(
        EntityId::new(),
        "aa11".to_owned(),
        &context(ID, "/Users/alice/proj", None),
        None,
    );
    ledger.note(
        EntityId::new(),
        "bb22".to_owned(),
        &context(OTHER_ID, "/Users/alice/proj", None),
        None,
    );

    // The next launch reads the file back; only `ID` has a transcript.
    let home = home_with_transcripts(&[ID]);
    let mut next_run = ledger_in(dir.path());
    next_run.collect_offers(ResurrectSessions::Ask, Some(home.path()));
    assert_eq!(next_run.offers.keys().collect::<Vec<_>>(), ["aa11"]);
    assert_eq!(load(&path).keys().collect::<Vec<_>>(), ["aa11"]);

    // Running Claude in the pane again takes it off the offer.
    next_run.note(
        EntityId::new(),
        "aa11".to_owned(),
        &context(ID, "/Users/alice/proj", None),
        None,
    );
    assert!(next_run.offers.is_empty());
}

#[test]
fn resuming_crosses_the_sessions_off() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session_ledger.json");
    let mut ledger = ledger_in(dir.path());
    ledger.note(
        EntityId::new(),
        "aa11".to_owned(),
        &context(ID, "/Users/alice/proj", None),
        None,
    );

    let home = home_with_transcripts(&[ID]);
    let mut next_run = ledger_in(dir.path());
    next_run.collect_offers(ResurrectSessions::Always, Some(home.path()));
    let taken = next_run.take_offers();
    assert_eq!(taken.keys().collect::<Vec<_>>(), ["aa11"]);
    assert!(next_run.offers.is_empty());
    // A resume that fails leaves nothing to retry on the launch after.
    assert!(load(&path).is_empty());
}

#[test]
fn never_offers_nothing_and_clears_the_ledger() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session_ledger.json");
    let mut ledger = ledger_in(dir.path());
    ledger.note(
        EntityId::new(),
        "aa11".to_owned(),
        &context(ID, "/Users/alice/proj", None),
        None,
    );

    let home = home_with_transcripts(&[ID]);
    let mut next_run = ledger_in(dir.path());
    next_run.collect_offers(ResurrectSessions::Never, Some(home.path()));
    assert!(next_run.offers.is_empty());
    assert!(load(&path).is_empty());
}

#[test]
fn declining_drops_the_offered_sessions_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session_ledger.json");
    let mut ledger = ledger_in(dir.path());
    ledger.note(
        EntityId::new(),
        "aa11".to_owned(),
        &context(ID, "/Users/alice/proj", None),
        None,
    );

    let home = home_with_transcripts(&[ID]);
    let mut next_run = ledger_in(dir.path());
    next_run.collect_offers(ResurrectSessions::Ask, Some(home.path()));
    // A session started in another pane before the offer is answered stays.
    next_run.note(
        EntityId::new(),
        "cc33".to_owned(),
        &context(OTHER_ID, "/Users/alice/proj", None),
        None,
    );
    next_run.decline();
    assert!(next_run.offers.is_empty());
    assert_eq!(load(&path).keys().collect::<Vec<_>>(), ["cc33"]);
}
