//! Preferences changed from the UI, remembered across restarts.
//!
//! Avam never *reserialises* its config — a round trip through `toml` would
//! discard every comment in it — so a setting changed with a keystroke has
//! nowhere obvious to go unless it is worth the surgery [`crate::layout_edit`]
//! does for `[layout]`. This file is the answer: the config *seeds* a value,
//! and this records where you have moved since.
//!
//! Every field is optional and absent means "no opinion, use the config". So a
//! state file listing one preference overrides exactly one, an empty one
//! overrides nothing, and deleting it puts everything back to what the config
//! says. That last property is the point: there must be an obvious way to undo
//! a preference you cannot remember setting.
//!
//! Deliberately *not* here: anything that belongs to `[layout]` — which panels
//! exist and how wide they are. Those are written back to the config itself by
//! [`crate::layout_edit`], because `[layout]` is the part of the config people
//! actually read and curate.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// The persisted preferences, all optional.
///
/// **Unknown keys are ignored rather than refused**, which is a departure from
/// every other file avam parses and is deliberate. Elsewhere
/// `deny_unknown_fields` earns its place by catching a typo in something a
/// person wrote; nobody writes this file by hand, so there is no typo to catch
/// and the strictness bought nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    /// `u` in the temperature panel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_units: Option<String>,
    /// `t` in the dashboard.
    ///
    /// A theme name and not a set of colours: the picker offers names, and
    /// storing the resolved palette would freeze a copy of a theme file the
    /// user can still edit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
}

impl UiState {
    /// The preferences a config expresses, used as the baseline to compare
    /// against.
    ///
    /// Must be taken from the config **as loaded from disk**, before
    /// [`crate::config::Config::apply_state`] has folded any remembered values
    /// into it — otherwise the baseline already contains last session's changes
    /// and nothing can ever be seen to differ from it.
    pub fn from_config(config: &crate::config::Config) -> Self {
        Self {
            temperature_units: Some(if config.temperature.units == "fahrenheit" {
                "fahrenheit".into()
            } else {
                "celsius".into()
            }),
            // `None` when the config carries an inline `[theme]` table, which
            // is right: such a config names no theme, so *any* name the picker
            // returns is a change from it.
            theme: config.theme.name.clone(),
        }
    }

    /// Drop every field that matches `baseline`, keeping only real changes.
    ///
    /// This is what makes a preference retractable. Panels report their current
    /// values unconditionally and the comparison happens here, in one place, so
    /// setting a value back to what the config says *removes* it from the file
    /// rather than leaving the old change asserted forever.
    #[must_use]
    pub fn only_changes_from(mut self, baseline: &Self) -> Self {
        macro_rules! keep_if_changed {
            ($($field:ident),+ $(,)?) => {
                $(if self.$field == baseline.$field {
                    self.$field = None;
                })+
            };
        }
        keep_if_changed!(temperature_units, theme);
        self
    }

    /// Read the state file, treating a missing one as no preferences.
    ///
    /// A *corrupt* one is also treated as no preferences rather than as a
    /// startup failure. This file is written by the program, not by a person,
    /// so a parse error here is avam's fault or a half-written file — and
    /// refusing to start a dashboard over a remembered unit would be a wildly
    /// disproportionate response.
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        toml::from_str(&raw).unwrap_or_default()
    }

    /// Write atomically; see [`crate::store::write_atomic`].
    pub fn save(&self, path: &Path) -> Result<()> {
        let body = toml::to_string_pretty(self).context("serialising ui state")?;
        let contents = format!(
            "# avam remembers preferences you changed from the keyboard here.\n\
             # Config seeds these; this file records where you moved since.\n\
             # Safe to delete: everything falls back to your config.\n\n{body}"
        );

        crate::store::write_atomic(path, &contents)
    }
}

/// Where the state file lives, beside the update cache.
pub fn default_path(data_dir: &Path) -> PathBuf {
    data_dir.join("state.toml")
}

/// Put the remembered preferences aside, so the config gets its say back.
///
/// Returns where the old file went, or `None` if there was nothing to move.
///
/// Remembered preferences are *deltas against the config* and they outrank it,
/// so restoring the config and leaving them in place means the deltas are still
/// measured against a config that is no longer there. Moved rather than
/// deleted: that is advice to a person who knows what they are doing, not a
/// licence for the program to throw away a setting somebody spent time
/// choosing.
pub fn clear(path: &Path) -> Result<Option<PathBuf>> {
    crate::store::move_aside(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::TempDir;

    #[test]
    fn clearing_moves_the_file_aside_rather_than_destroying_it() {
        let dir = TempDir::new("clear");
        let path = default_path(&dir);
        let state = UiState {
            theme: Some("nord".into()),
            ..UiState::default()
        };
        state.save(&path).expect("saves");

        let moved = clear(&path).expect("clears").expect("there was a file");
        assert!(!path.exists(), "the state file must be gone after a clear");
        assert!(moved.exists(), "and its contents kept at {}", moved.display());
        assert_eq!(UiState::load(&path), UiState::default());
    }

    #[test]
    fn clearing_nothing_is_not_a_failure() {
        let dir = TempDir::new("clear-none");
        assert!(clear(&default_path(&dir)).expect("no error").is_none());
    }

    fn dir(name: &str) -> (PathBuf, TempDir) {
        let dir = TempDir::new(&format!("state-{name}"));
        (dir.join("state.toml"), dir)
    }

    #[test]
    fn a_missing_file_means_no_preferences() {
        let (path, _g) = dir("missing");
        assert_eq!(UiState::load(&path), UiState::default());
    }

    #[test]
    fn preferences_survive_a_save_and_reload() {
        let (path, _g) = dir("roundtrip");
        let state = UiState {
            temperature_units: Some("fahrenheit".into()),
            theme: Some("nord".into()),
        };
        state.save(&path).unwrap();
        assert_eq!(UiState::load(&path), state);
    }

    #[test]
    fn only_what_was_set_is_written() {
        let (path, _g) = dir("sparse");
        let state = UiState {
            temperature_units: Some("celsius".into()),
            ..UiState::default()
        };
        state.save(&path).unwrap();

        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("temperature_units"));
        assert!(!raw.contains("theme"));
    }

    #[test]
    fn a_corrupt_file_is_ignored_rather_than_refusing_to_start() {
        let (path, _g) = dir("corrupt");
        std::fs::write(&path, "this is not toml =").unwrap();
        assert_eq!(UiState::load(&path), UiState::default());
    }

    #[test]
    fn a_key_from_a_newer_version_costs_only_that_key() {
        let (path, _g) = dir("unknown-key");
        std::fs::write(
            &path,
            "temperature_units = \"fahrenheit\"\nfuture_thing = 3\n",
        )
        .unwrap();

        let loaded = UiState::load(&path);
        assert_eq!(loaded.temperature_units.as_deref(), Some("fahrenheit"));
        assert_ne!(loaded, UiState::default(), "one unknown key must not empty the file");
    }

    #[test]
    fn saving_creates_the_directory_if_it_is_not_there_yet() {
        let (path, _g) = dir("mkdir");
        let nested = path.parent().unwrap().join("deeper").join("state.toml");
        UiState {
            theme: Some("nord".into()),
            ..UiState::default()
        }
        .save(&nested)
        .unwrap();
        assert!(nested.exists());
    }

    #[test]
    fn an_untouched_default_config_records_nothing() {
        let config = crate::config::Config::default();
        let baseline = UiState::from_config(&config);
        let reported = UiState {
            temperature_units: baseline.temperature_units.clone(),
            ..baseline.clone()
        };
        assert_eq!(reported.only_changes_from(&baseline), UiState::default());
    }

    #[test]
    fn a_preference_toggled_back_is_forgotten() {
        let baseline = UiState::from_config(&crate::config::Config::default());
        let changed = UiState {
            temperature_units: Some("fahrenheit".into()),
            ..baseline.clone()
        }
        .only_changes_from(&baseline);
        assert_eq!(changed.temperature_units.as_deref(), Some("fahrenheit"));

        let reverted = baseline.clone().only_changes_from(&baseline);
        assert_eq!(reverted, UiState::default());
    }

    #[test]
    fn a_remembered_preference_reaches_the_config_a_panel_is_built_from() {
        let mut config = crate::config::Config::default();
        config.temperature.units = "celsius".into();

        config.apply_state(&UiState {
            temperature_units: Some("fahrenheit".into()),
            ..UiState::default()
        });

        assert_eq!(config.temperature.units, "fahrenheit");
    }

    #[test]
    fn an_absent_preference_leaves_the_config_alone() {
        let mut config = crate::config::Config::default();
        config.temperature.units = "fahrenheit".into();
        config.apply_state(&UiState::default());
        assert_eq!(config.temperature.units, "fahrenheit");
    }
}
