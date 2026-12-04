use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{
    LedgerEntry, default_config_dirs, entry_title, is_session_id, launcher_of, load,
    resume_command, save, transcript_exists,
};

const ID: &str = "0b1c2d3e-4f50-4617-8899-aabbccddeeff";

fn entry() -> LedgerEntry {
    LedgerEntry {
        session_id: ID.to_owned(),
        cwd: Some("/Users/alice/proj".to_owned()),
        config_dir: None,
        permission_mode: None,
        title: None,
        launcher: None,
    }
}

#[test]
fn a_launcher_is_one_plain_word_of_the_users_own() {
    assert_eq!(launcher_of("emclau").as_deref(), Some("emclau"));
    assert_eq!(launcher_of("  emclau  ").as_deref(), Some("emclau"));
    // A session resumed through its launcher keeps it.
    assert_eq!(
        launcher_of(&format!("emclau --resume {ID}")).as_deref(),
        Some("emclau")
    );
    assert_eq!(
        launcher_of(&format!("emclau --resume={ID}")).as_deref(),
        Some("emclau")
    );
    assert_eq!(launcher_of("yolo -c").as_deref(), Some("yolo"));

    // `claude` itself, or a launch with more to it, has none: the reported fields say more.
    assert_eq!(launcher_of("claude"), None);
    assert_eq!(launcher_of(&format!("claude --resume {ID}")), None);
    assert_eq!(launcher_of("claude --model opus"), None);
    assert_eq!(launcher_of("emclau 'fix the build'"), None);
    assert_eq!(launcher_of("CLAUDE_CONFIG_DIR=/x claude"), None);
    assert_eq!(launcher_of("~/bin/claude-work"), None);
    assert_eq!(launcher_of("a;b"), None);
    assert_eq!(launcher_of("$(touch pwned)"), None);
    assert_eq!(launcher_of(""), None);
}

#[test]
fn a_session_with_a_launcher_resumes_through_it() {
    let entry = LedgerEntry {
        config_dir: Some("/Users/alice/claude-work".to_owned()),
        permission_mode: Some("bypassPermissions".to_owned()),
        launcher: Some("emclau".to_owned()),
        ..entry()
    };
    let command = resume_command(&entry, Some(Path::new("/Users/alice/proj")), &defaults());
    assert_eq!(
        command.as_deref(),
        Some(format!("emclau --resume {ID}").as_str())
    );
    let command = resume_command(&entry, Some(Path::new("/tmp")), &defaults()).unwrap();
    assert_eq!(
        command,
        format!("cd /Users/alice/proj && emclau --resume {ID}")
    );

    // A launcher that isn't a plain word, say from an edited ledger file, is passed over.
    let tampered = LedgerEntry {
        launcher: Some("emclau; touch pwned".to_owned()),
        ..entry
    };
    let command =
        resume_command(&tampered, Some(Path::new("/Users/alice/proj")), &defaults()).unwrap();
    assert!(command.starts_with("CLAUDE_CONFIG_DIR=/Users/alice/claude-work claude --resume"));
}

fn defaults() -> Vec<PathBuf> {
    vec![PathBuf::from("/Users/alice/.claude")]
}

#[test]
fn session_ids_are_hyphenated_uuids() {
    assert!(is_session_id(ID));
    assert!(!is_session_id("0b1c2d3e4f5046178899aabbccddeeff"));
    assert!(!is_session_id("x; rm -rf ~"));
    assert!(!is_session_id(""));
}

#[test]
fn a_plain_session_resumes_in_its_pane() {
    let command = resume_command(&entry(), Some(Path::new("/Users/alice/proj")), &defaults());
    assert_eq!(
        command.as_deref(),
        Some(format!("claude --resume {ID}").as_str())
    );
}

#[test]
fn an_emclau_session_keeps_its_account_and_permission_mode() {
    let entry = LedgerEntry {
        config_dir: Some("/Users/alice/claude-work".to_owned()),
        permission_mode: Some("bypassPermissions".to_owned()),
        ..entry()
    };
    let command = resume_command(&entry, Some(Path::new("/Users/alice/proj")), &defaults());
    assert_eq!(
        command.as_deref(),
        Some(
            format!(
                "CLAUDE_CONFIG_DIR=/Users/alice/claude-work claude --resume {ID} --permission-mode bypassPermissions"
            )
            .as_str()
        )
    );
}

#[test]
fn the_default_config_dir_and_mode_need_no_flags() {
    let entry = LedgerEntry {
        config_dir: Some("/Users/alice/.claude".to_owned()),
        permission_mode: Some("default".to_owned()),
        ..entry()
    };
    let command = resume_command(&entry, Some(Path::new("/Users/alice/proj")), &defaults());
    assert_eq!(
        command.as_deref(),
        Some(format!("claude --resume {ID}").as_str())
    );

    // A mode `--permission-mode` doesn't take is left off rather than passed through.
    let entry = LedgerEntry {
        permission_mode: Some("--dangerously-skip-permissions".to_owned()),
        ..entry
    };
    let command = resume_command(&entry, Some(Path::new("/Users/alice/proj")), &defaults());
    assert_eq!(
        command.as_deref(),
        Some(format!("claude --resume {ID}").as_str())
    );
}

#[test]
fn a_pane_elsewhere_changes_directory_first() {
    let entry = LedgerEntry {
        cwd: Some("/Users/alice/my proj".to_owned()),
        ..entry()
    };
    let command = resume_command(&entry, Some(Path::new("/Users/alice")), &defaults()).unwrap();
    assert_eq!(
        shlex::split(&command).unwrap(),
        ["cd", "/Users/alice/my proj", "&&", "claude", "--resume", ID]
    );
    let command = resume_command(&entry, None, &defaults()).unwrap();
    assert_eq!(
        shlex::split(&command).unwrap()[..2],
        ["cd", "/Users/alice/my proj"]
    );
}

#[test]
fn untrustworthy_entries_build_no_command() {
    let forged = LedgerEntry {
        session_id: "x; touch /tmp/pwned".to_owned(),
        ..entry()
    };
    assert_eq!(resume_command(&forged, None, &defaults()), None);

    let relative_dir = LedgerEntry {
        config_dir: Some("claude-work".to_owned()),
        ..entry()
    };
    assert_eq!(
        resume_command(
            &relative_dir,
            Some(Path::new("/Users/alice/proj")),
            &defaults()
        ),
        None
    );

    let newline_in_cwd = LedgerEntry {
        cwd: Some("/tmp/a\nrm -rf ~".to_owned()),
        ..entry()
    };
    assert_eq!(resume_command(&newline_in_cwd, None, &defaults()), None);

    // Quoting keeps shell syntax in a path inert.
    let quoted = LedgerEntry {
        config_dir: Some("/tmp/$(touch pwned)'x".to_owned()),
        ..entry()
    };
    let command =
        resume_command(&quoted, Some(Path::new("/Users/alice/proj")), &defaults()).unwrap();
    assert_eq!(
        shlex::split(&command).unwrap(),
        [
            "CLAUDE_CONFIG_DIR=/tmp/$(touch pwned)'x",
            "claude",
            "--resume",
            ID
        ]
    );
}

#[test]
fn titles_are_one_short_line() {
    assert_eq!(
        entry_title("\n  fix the ledger  \nand more").as_deref(),
        Some("fix the ledger")
    );
    assert_eq!(entry_title("   \n "), None);
    let long = "a".repeat(100);
    let title = entry_title(&long).unwrap();
    assert_eq!(title.chars().count(), 61);
    assert!(title.ends_with('…'));
}

#[test]
fn the_ledger_file_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session_ledger.json");
    assert!(load(&path).is_empty(), "a missing file is an empty ledger");

    let mut panes = BTreeMap::new();
    panes.insert("ab12".to_owned(), entry());
    save(&path, &panes).unwrap();
    assert_eq!(load(&path), panes);
    assert!(!path.with_extension("json.tmp").exists());

    std::fs::write(&path, "not json").unwrap();
    assert!(load(&path).is_empty(), "a broken file is an empty ledger");
}

#[test]
fn only_sessions_with_a_transcript_on_disk_count() {
    let home = tempfile::tempdir().unwrap();
    let work = home.path().join("claude-work");
    std::fs::create_dir_all(work.join("projects/-Users-alice-proj")).unwrap();
    std::fs::write(
        work.join(format!("projects/-Users-alice-proj/{ID}.jsonl")),
        "{}\n",
    )
    .unwrap();

    let on_work = LedgerEntry {
        config_dir: Some(work.to_string_lossy().into_owned()),
        ..entry()
    };
    assert!(transcript_exists(&on_work, home.path()));
    // The same id under the default config dir has no transcript.
    assert!(!transcript_exists(&entry(), home.path()));
    let forged = LedgerEntry {
        session_id: "../../../etc/passwd".to_owned(),
        ..on_work
    };
    assert!(!transcript_exists(&forged, home.path()));
}

#[test]
fn the_default_config_dir_includes_where_it_links() {
    let home = tempfile::tempdir().unwrap();
    let target = home.path().join("claude-prime");
    std::fs::create_dir_all(&target).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, home.path().join(".claude")).unwrap();

    let dirs = default_config_dirs(home.path());
    assert_eq!(dirs[0], home.path().join(".claude"));
    #[cfg(unix)]
    assert_eq!(
        dirs.last().unwrap(),
        &std::fs::canonicalize(&target).unwrap()
    );
}
