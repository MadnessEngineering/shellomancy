#[cfg(not(test))]
use std::env::var_os;

use anyhow::Context;
use itertools::Itertools;
use serde::{Deserialize, Serialize};
use vec1::{Vec1, vec1};
use warpui::AppContext;
use warpui::keymap::Keystroke;
#[cfg(not(test))]
use warpui::keymap::Trigger;

/// Environment variable to disable saving keybindings to file (used in integration tests)
pub const DISABLE_SAVE_ENV_VAR: &str = "WARP_TEST_DISABLE_KEYBINDING_SAVE";
const REMOVED_KEYBINDING_SERIALIZATION: &str = "none";

#[derive(PartialEq, Debug)]
/// A type to encapsulate the valid states of a keybinding
/// provided by a user in their keybindings.yaml file
pub enum UserDefinedKeybinding {
    /// Keybinding we can normalize/parse and will be recognized
    Keystrokes(Vec1<Keystroke>),
    /// User chose to remove the keybinding for an action
    Removed,
}

impl UserDefinedKeybinding {
    pub fn keystroke(value: Keystroke) -> Self {
        UserDefinedKeybinding::Keystrokes(vec1![value])
    }
}

const KEYBINDINGS_FILE_NAME: &str = "keybindings.yaml";

/// Shellomancy's actions that are madness-sdk shared actions: spec id → our
/// binding name. A binding set for one of these in ~/.madness/keybindings.json
/// (every Madness app reads it) applies here too, unless keybindings.yaml sets
/// it, which wins. Not here: Settings (⌘, is a fixed binding), the zoom reset,
/// and the browser-only actions (back, forward, focus-address…).
pub const SHARED_BINDINGS: &[(&str, &str)] = &[
    ("new-tab", "workspace:new_tab"),
    ("close-tab", "workspace:close_active_tab"),
    ("reopen-closed-tab", "app:reopen_closed_session"),
    ("new-window", "workspace:new_window"),
    ("next-tab", "workspace:activate_next_tab"),
    ("previous-tab", "workspace:activate_prev_tab"),
    ("select-tab-1", "workspace:activate_first_tab"),
    ("select-tab-2", "workspace:activate_second_tab"),
    ("select-tab-3", "workspace:activate_third_tab"),
    ("select-tab-4", "workspace:activate_fourth_tab"),
    ("select-tab-5", "workspace:activate_fifth_tab"),
    ("select-tab-6", "workspace:activate_sixth_tab"),
    ("select-tab-7", "workspace:activate_seventh_tab"),
    ("select-tab-8", "workspace:activate_eighth_tab"),
    ("select-tab-9", "workspace:activate_last_tab"),
    ("search", "terminal:find"),
    ("zoom-in", "workspace:increase_zoom"),
    ("zoom-out", "workspace:decrease_zoom"),
];

/// The shared layer's bindings under our binding names, from the overrides
/// read out of ~/.madness/keybindings.json. Ids we don't have (other apps'
/// actions) are left alone; a binding Warp can't parse is skipped and logged.
pub fn shared_keybindings_from(
    overrides: &madness_keys::Overrides,
) -> Vec<(String, UserDefinedKeybinding)> {
    SHARED_BINDINGS
        .iter()
        .filter_map(|(spec_id, name)| {
            let binding = match overrides.get(spec_id)? {
                None => UserDefinedKeybinding::Removed,
                Some(binding) => match Keystroke::parse(binding.warp()) {
                    Ok(keystroke) => UserDefinedKeybinding::keystroke(keystroke),
                    Err(e) => {
                        log::warn!("Shared keybinding {spec_id} = {binding}: not a Warp keystroke ({e}); skipped");
                        return None;
                    }
                },
            };
            Some((name.to_string(), binding))
        })
        .collect()
}

/// The shared layer (~/.madness/keybindings.json), read now. Problems with
/// the file are logged; it never fails.
pub fn shared_keybindings() -> Vec<(String, UserDefinedKeybinding)> {
    let Some(path) = madness_keys::shared_overrides_path() else {
        return Vec::new();
    };
    let (overrides, problems) = madness_keys::read_overrides(&path);
    for problem in problems {
        log::warn!("Shared keybindings ({}): {problem}", path.display());
    }
    shared_keybindings_from(&overrides)
}

/// The shared layer's trigger for one binding name, if it sets one: what a
/// binding goes back to when keybindings.yaml stops setting it.
#[cfg(not(test))]
pub fn shared_trigger_for(name: &str) -> Option<Trigger> {
    shared_keybindings()
        .into_iter()
        .find(|(shared_name, _)| shared_name == name)
        .map(|(_, binding)| match binding {
            UserDefinedKeybinding::Removed => Trigger::Empty,
            UserDefinedKeybinding::Keystrokes(keystrokes) => {
                Trigger::Keystrokes(keystrokes.to_vec())
            }
        })
}

/// Load all stored custom keybindings into the UI framework so that they are used:
/// the shared layer (~/.madness/keybindings.json) first, then keybindings.yaml,
/// which wins.
#[cfg(not(test))]
pub fn load_custom_keybindings(app: &mut AppContext) {
    for (name, binding) in shared_keybindings() {
        match binding {
            UserDefinedKeybinding::Removed => app.set_custom_trigger(name, Trigger::Empty),
            UserDefinedKeybinding::Keystrokes(keystrokes) => {
                app.set_custom_trigger(name, Trigger::Keystrokes(keystrokes.to_vec()))
            }
        }
    }
    if let Some(keybindings) = read_custom_keybindings() {
        for (name, trigger) in keybindings.0 {
            let keybinding_type = UserDefinedKeybinding::try_from(trigger.clone());

            match keybinding_type {
                Ok(UserDefinedKeybinding::Removed) => {
                    app.set_custom_trigger(name, Trigger::Empty);
                }
                Ok(UserDefinedKeybinding::Keystrokes(keystrokes)) => {
                    app.set_custom_trigger(name, Trigger::Keystrokes(keystrokes.to_vec()));
                }
                Err(e) => {
                    log::warn!(
                        "Tried to load an unparsable keybinding of {trigger:?} for action: {name}. error: {e}"
                    );
                }
            }
        }
    }
}

/// Write a new custom keybinding to disk
/// using the name of the editable binding and the new keystrokes
/// if keystrokes is UserDefinedKeybinding::Removed
/// we write a special value to disk to save that state
#[cfg(not(test))]
pub fn write_custom_keybinding(name: String, keybinding: UserDefinedKeybinding) {
    // In tests, we don't want to write the actual keybindings file, since that could clobber the
    // user's current settings, so we no-op
    if var_os(DISABLE_SAVE_ENV_VAR).is_some() {
        return;
    }

    let mut map = read_custom_keybindings().unwrap_or_default();

    map.0.insert(name, keybinding.into());
    save_custom_keybindings(map);
}

/// Remove a custom keybinding from disk.
#[cfg(not(test))]
pub fn remove_custom_keybinding<N>(name: N)
where
    N: AsRef<str>,
{
    // In tests, we don't want to write the actual keybindings file, since that could clobber the
    // users current settings, so we no-op
    if var_os(DISABLE_SAVE_ENV_VAR).is_some() {
        return;
    }

    let mut map = read_custom_keybindings().unwrap_or_default();

    map.0.remove(name.as_ref());
    save_custom_keybindings(map);
}

pub fn keybinding_file_path() -> std::path::PathBuf {
    warp_core::paths::config_local_dir().join(KEYBINDINGS_FILE_NAME)
}

/// Save the custom keybindings map to disk.
#[cfg(not(test))]
// Allow unused variables when no local filesystem exists as the arg is unused.
#[cfg_attr(not(feature = "local_fs"), allow(unused_variables))]
fn save_custom_keybindings(map: CustomKeybindings) {
    cfg_if::cfg_if! {
        if #[cfg(feature = "local_fs")] {
            let file = match crate::util::file::create_file(keybinding_file_path()) {
                Ok(f) => f,
                Err(e) => {
                    log::warn!("Unable to open file for storing custom keybindings: {e}");
                    return;
                }
            };
            let writer = std::io::BufWriter::new(file);

            if let Err(e) = serde_yaml::to_writer(writer, &map) {
                log::warn!("Unable to serialize custom keybindings to file: {e}");
            }
        } else {
            log::warn!("TODO(wasm): need to implement keybindings support");
        }
    }
}

/// Read the stored custom keybindings from disk into a map of Editable Binding Name -> Trigger
///
/// Returns `None` if the file can't be read or the deserialization fails
#[cfg(not(test))]
fn read_custom_keybindings() -> Option<CustomKeybindings> {
    let file = std::fs::File::open(keybinding_file_path()).ok()?;
    let reader = std::io::BufReader::new(file);

    match serde_yaml::from_reader(reader) {
        Ok(map) => Some(map),
        Err(e) => {
            log::warn!("Unable to deserialize stored keybindings: {e}");
            None
        }
    }
}

// For tests, we don't want to read or write from the filesystem.
//
// Unit tests are run with #[cfg(test)] enabled, so we can define custom no-op implementations
#[cfg(test)]
pub fn load_custom_keybindings(_: &mut AppContext) {}
#[cfg(test)]
pub fn write_custom_keybinding(_: String, _: UserDefinedKeybinding) {}
#[cfg(test)]
pub fn remove_custom_keybinding<N>(_: N)
where
    N: AsRef<str>,
{
}
#[cfg(test)]
pub fn shared_trigger_for(_: &str) -> Option<warpui::keymap::Trigger> {
    None
}

/// Struct that represents the full custom keybindings file for (de-)serialization
///
/// The file format is a top-level YAML map of (Editable Binding Name) -> Keybinding
/// Since many of the editable bindings have a `:` character in their name, the name will need to
/// be quoted in most cases.
/// The format of the keybinding is the normalized version that we use internally, with multiple
/// keystrokes separated by whitespace, if necessary.
///
/// For example:
/// ---
/// "editor:delete_all_left": cmd-shift-A
/// "editor:delete_all_right": cmd-shift-D escape
#[derive(Serialize, Deserialize, Default)]
#[cfg(not(test))]
struct CustomKeybindings(std::collections::HashMap<String, PersistedTrigger>);

/// The normalized version of a keystroke or series of keystrokes that is written into the
/// keybindings file. If there are multiple keystrokes, each is separated by a space
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct PersistedTrigger(String);

impl From<UserDefinedKeybinding> for PersistedTrigger {
    fn from(keybinding: UserDefinedKeybinding) -> Self {
        match keybinding {
            UserDefinedKeybinding::Keystrokes(keystrokes) => {
                PersistedTrigger(keystrokes.iter().map(Keystroke::normalized).join(" "))
            }
            UserDefinedKeybinding::Removed => {
                PersistedTrigger(REMOVED_KEYBINDING_SERIALIZATION.to_string())
            }
        }
    }
}

impl TryFrom<PersistedTrigger> for UserDefinedKeybinding {
    type Error = anyhow::Error;
    fn try_from(trigger: PersistedTrigger) -> anyhow::Result<Self> {
        if trigger.0 == REMOVED_KEYBINDING_SERIALIZATION {
            return Ok(UserDefinedKeybinding::Removed);
        }

        let mut keystrokes: Vec<Keystroke> = Vec::new();

        for keystroke in trigger.0.split_whitespace() {
            let parsed_keystroke: Keystroke = Keystroke::parse(keystroke).context(format!(
                "Failed to parse keystroke \"{}\" in trigger \"{}\"",
                keystroke, trigger.0,
            ))?;
            keystrokes.push(parsed_keystroke);
        }

        let parsed_keystrokes: Vec1<Keystroke> = Vec1::try_from(keystrokes).context(format!(
            "No valid keystrokes were found in trigger: {}",
            trigger.0
        ))?;

        Ok(UserDefinedKeybinding::Keystrokes(parsed_keystrokes))
    }
}

#[cfg(test)]
#[path = "keyboard_tests.rs"]
mod tests;
