use pathfinder_color::ColorU;
use warp_core::ui::theme::{Fill, WarpTheme, mock_terminal_colors};

use super::{theme_file_contents, theme_slug_and_name, write_theme};

/// Every key Claude Code 2.1.284's dark and light themes define that the generated theme sets.
/// Claude drops overrides for keys its base lacks, so a misspelling here would silently vanish.
const CLAUDE_THEME_KEYS: &[&str] = &[
    "userMessageBackground",
    "userMessageBackgroundHover",
    "promptBorder",
    "promptBorderShimmer",
    "selectionBg",
    "diffAdded",
    "diffRemoved",
    "diffAddedDimmed",
    "diffRemovedDimmed",
    "diffAddedWord",
    "diffRemovedWord",
    "bashMessageBackgroundColor",
    "memoryBackgroundColor",
    "composerSidebarBackground",
];

fn theme(background: ColorU, foreground: ColorU, accent: ColorU) -> WarpTheme {
    WarpTheme::new(
        Fill::Solid(background),
        foreground,
        Fill::Solid(accent),
        None,
        None,
        mock_terminal_colors(),
        None,
        Some("Test".to_owned()),
    )
}

fn parsed(theme: &WarpTheme) -> serde_json::Value {
    serde_json::from_str(&theme_file_contents(theme, "Shellomancy")).expect("valid JSON")
}

#[test]
fn a_dark_theme_builds_on_dark_ansi_and_a_light_one_on_light_ansi() {
    let dark = parsed(&theme(
        ColorU::black(),
        ColorU::white(),
        ColorU::new(255, 0, 0, 255),
    ));
    assert_eq!(dark["base"], "dark-ansi");
    assert_eq!(dark["name"], "Shellomancy");
    let light = parsed(&theme(
        ColorU::white(),
        ColorU::black(),
        ColorU::new(255, 0, 0, 255),
    ));
    assert_eq!(light["base"], "light-ansi");
}

#[test]
fn the_prompt_band_is_the_accent_blended_into_the_background() {
    let file = parsed(&theme(
        ColorU::black(),
        ColorU::white(),
        ColorU::new(255, 0, 0, 255),
    ));
    let overrides = &file["overrides"];
    assert_eq!(overrides["userMessageBackground"], "rgb(77,0,0)");
    assert_eq!(overrides["userMessageBackgroundHover"], "rgb(107,0,0)");
    assert_eq!(overrides["promptBorder"], "rgb(255,0,0)");
    // The palette's green (#B4FA72) a third of the way in from black.
    assert_eq!(overrides["diffAdded"], "rgb(63,88,40)");
}

#[test]
fn every_override_is_a_key_and_color_claude_accepts() {
    let file = parsed(&theme(
        ColorU::new(30, 30, 46, 255),
        ColorU::new(205, 214, 244, 255),
        ColorU::new(203, 166, 247, 255),
    ));
    let overrides = file["overrides"].as_object().expect("overrides object");
    assert_eq!(overrides.len(), CLAUDE_THEME_KEYS.len());
    for (key, value) in overrides {
        assert!(
            CLAUDE_THEME_KEYS.contains(&key.as_str()),
            "unexpected key {key}"
        );
        let value = value.as_str().expect("color string");
        let channels = value
            .strip_prefix("rgb(")
            .and_then(|rest| rest.strip_suffix(')'))
            .map(|inner| inner.split(',').collect::<Vec<_>>())
            .unwrap_or_default();
        assert_eq!(channels.len(), 3, "{key}: {value}");
        for channel in channels {
            assert!(
                (1..=3).contains(&channel.len()) && channel.parse::<u8>().is_ok(),
                "{key}: {value}"
            );
        }
    }
}

#[test]
fn a_dev_copy_writes_its_own_theme() {
    assert_eq!(
        theme_slug_and_name(None),
        ("shellomancy".to_owned(), "Shellomancy".to_owned())
    );
    assert_eq!(
        theme_slug_and_name(Some("dev")),
        ("shellomancy-dev".to_owned(), "Shellomancy (dev)".to_owned())
    );
}

#[test]
fn writing_creates_the_themes_folder_and_leaves_no_partial_file() {
    let config_dir = tempfile::tempdir().expect("temp dir");
    write_theme(config_dir.path(), "shellomancy", "{}\n").expect("first write");
    write_theme(config_dir.path(), "shellomancy", "{\"name\":\"x\"}\n").expect("rewrite");
    let themes = config_dir.path().join("themes");
    let names = std::fs::read_dir(&themes)
        .expect("themes folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("utf8")
        })
        .collect::<Vec<_>>();
    assert_eq!(names, vec!["shellomancy.json".to_owned()]);
    assert_eq!(
        std::fs::read_to_string(themes.join("shellomancy.json")).expect("read"),
        "{\"name\":\"x\"}\n"
    );
}
