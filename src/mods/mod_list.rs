//! Which mods the player turned on and in what order (the mod menu), kept in the user data
//! folder: the mods' own files are never changed.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::manifest::ModManifest;
use crate::core::missing_assets::report_user_file;

/// The player's choices. A mod that is in neither list was installed later and follows its
/// manifest (`enabled`, `priority`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModList {
    /// Mod ids from the lowest to the highest precedence.
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
    /// Fields of newer versions, kept when the file is written again.
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, thiserror::Error)]
pub enum ModListError {
    #[error("cannot write '{path}': {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("cannot encode the mod list: {0}")]
    Encode(#[from] serde_json::Error),
}

impl ModList {
    /// Reads the list; without a file, or with an unreadable one, every mod follows its manifest.
    pub(super) fn load(path: &Path) -> Self {
        let raw = match fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(err) => {
                report_user_file(path, format!("cannot read the mod list: {err}"));
                return Self::default();
            }
        };
        serde_json::from_str(&raw).unwrap_or_else(|err| {
            report_user_file(path, format!("invalid mod list, ignored: {err}"));
            Self::default()
        })
    }

    pub(super) fn save(&self, path: &Path) -> Result<(), ModListError> {
        let io_err = |source| ModListError::Io {
            path: path.display().to_string(),
            source,
        };
        let json = serde_json::to_string_pretty(self)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_err)?;
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(io_err)?;
        fs::rename(&tmp, path).map_err(io_err)
    }

    /// Replaces the choices, keeping those about mods in neither list (not installed now).
    pub(super) fn set(&mut self, enabled: Vec<String>, disabled: Vec<String>) {
        let known = |id: &String| enabled.contains(id) || disabled.contains(id);
        let mut absent_enabled = std::mem::take(&mut self.enabled);
        absent_enabled.retain(|id| !known(id));
        self.disabled.retain(|id| !known(id));
        self.disabled.extend(disabled);
        absent_enabled.extend(enabled);
        self.enabled = absent_enabled;
    }

    pub(super) fn is_enabled(&self, manifest: &ModManifest) -> bool {
        if self.enabled.contains(&manifest.id) {
            return true;
        }
        manifest.enabled && !self.disabled.contains(&manifest.id)
    }

    /// Place of a mod in the player's order; the ones without one go after (above) the rest.
    pub(super) fn position(&self, id: &str) -> usize {
        self.enabled
            .iter()
            .position(|listed| listed == id)
            .unwrap_or(usize::MAX)
    }
}

/// One folder of the mods directories, enabled or not.
#[derive(Debug, Clone)]
pub struct InstalledMod {
    pub manifest: ModManifest,
    pub root: PathBuf,
    pub manifest_path: Option<PathBuf>,
    /// On, by the player's choice or else by its manifest.
    pub enabled: bool,
    /// Why it cannot be used: a broken manifest, or the id of another mod.
    pub problem: Option<String>,
}
