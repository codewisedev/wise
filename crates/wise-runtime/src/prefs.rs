//! What Wise remembers about services between runs: the user's own CLI paths and the last
//! connection result of each service. Kept in `services.json` beside the database, never in a
//! backup: both only make sense on this computer.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

const FILE: &str = "services.json";

/// The last connection check of one service.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedState {
    pub ok: bool,
    /// Where the CLI was found; a result is only reused for the same path.
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub version: String,
    /// Why it failed.
    #[serde(default)]
    pub message: String,
    /// Account name of a task board.
    #[serde(default)]
    pub account: String,
    #[serde(default)]
    pub choices: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServicePrefs {
    #[serde(default)]
    paths: BTreeMap<String, String>,
    #[serde(default)]
    states: BTreeMap<String, SavedState>,
}

impl ServicePrefs {
    /// A missing or unreadable file means nothing was remembered yet.
    pub fn load(root: &Path) -> Self {
        std::fs::read(root.join(FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        let tmp = root.join(format!("{FILE}.tmp"));
        std::fs::write(&tmp, json)
            .and_then(|()| std::fs::rename(&tmp, root.join(FILE)))
            .map_err(|e| format!("Could not save service settings: {e}"))
    }

    pub fn path(&self, key: &str) -> Option<&str> {
        self.paths.get(key).map(String::as_str)
    }

    /// An empty value forgets the custom path.
    pub fn set_path(&mut self, key: &str, value: &str) {
        match value.trim() {
            "" => self.paths.remove(key),
            v => self.paths.insert(key.to_owned(), v.to_owned()),
        };
    }

    pub fn state(&self, key: &str) -> Option<&SavedState> {
        self.states.get(key)
    }

    pub fn remember(&mut self, key: &str, state: SavedState) {
        self.states.insert(key.to_owned(), state);
    }

    pub fn forget(&mut self, key: &str) {
        self.states.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_states_survive_a_restart_and_an_empty_path_clears_one() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(ServicePrefs::load(tmp.path()), ServicePrefs::default());
        let mut prefs = ServicePrefs::default();
        prefs.set_path("claude", " /opt/claude ");
        prefs.remember(
            "claude",
            SavedState {
                ok: true,
                path: "/opt/claude".into(),
                ..Default::default()
            },
        );
        prefs.save(tmp.path()).unwrap();
        let mut again = ServicePrefs::load(tmp.path());
        assert_eq!(again.path("claude"), Some("/opt/claude"));
        assert!(again.state("claude").unwrap().ok);
        again.set_path("claude", "  ");
        assert_eq!(again.path("claude"), None);
    }
}
