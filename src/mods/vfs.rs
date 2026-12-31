use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use bevy::prelude::Resource;
use heaven_app::{resolve_assets_dir, resolve_extra_mods_dirs, resolve_mods_dir};

use crate::core::missing_assets::report_missing_file;
use crate::core::render::animations::{AtlasFiles, AtlasSheetFiles};
use crate::scripting::value::ScriptLanguage;
use crate::utils::constants::MOD_ASSET_SOURCE_ID;

use super::json_patch;
use super::loader::{
    DiscoveredScript, ScriptScope, default_script_extensions, discover_mod_scripts,
    sort_mods_by_priority_and_deps,
};
use super::manifest::{ModError, ModManifest, load_manifest_for_dir};
use super::mod_list::{InstalledMod, ModList, ModListError};

const POLYMOD_APPEND_DIR: &str = "_append";
const POLYMOD_MERGE_DIR: &str = "_merge";

/// A data file with the changes of the mods, see [`ModRegistry::read_data_file`].
#[derive(Debug, Clone)]
pub struct DataFile {
    /// The file the changes start from.
    pub path: PathBuf,
    pub text: String,
}

#[derive(Debug)]
pub struct DataFileError {
    pub path: PathBuf,
    pub source: std::io::Error,
}

#[derive(Debug, Clone)]
pub struct LoadedMod {
    pub manifest: ModManifest,
    pub root: PathBuf,
    pub manifest_path: Option<PathBuf>,
    pub scripts: Vec<DiscoveredScript>,
}

#[derive(Resource, Debug, Clone)]
pub struct ModRegistry {
    pub assets_dir: PathBuf,
    pub mods_dir: PathBuf,
    /// Additional mod root directories scanned after `mods_dir` (e.g. Android external
    /// `Documents/HeavenEngine/mods`, or OS-standard user data `mods/` in desktop release builds).
    pub extra_mods_dirs: Vec<PathBuf>,
    pub mods: Vec<LoadedMod>,
    pub disabled_mods: Vec<(String, String)>,
    pub load_warnings: Vec<String>,
    pub reload_count: u64,
    /// The player's choices in the mod menu, and the file they are kept in (`None`: memory only).
    mod_list: ModList,
    mod_list_path: Option<PathBuf>,
    script_io: ScriptIoMemo,
}

impl Default for ModRegistry {
    fn default() -> Self {
        Self::from_default_dirs()
    }
}

impl ModRegistry {
    pub fn from_default_dirs() -> Self {
        let path = heaven_app::resolve_user_paths().mod_list_file();
        Self::discover_with_list(
            resolve_assets_dir(),
            resolve_mods_dir(),
            resolve_extra_mods_dirs(),
            Some(path),
        )
    }

    pub fn discover(assets_dir: PathBuf, mods_dir: PathBuf) -> Self {
        Self::discover_multi(assets_dir, mods_dir, Vec::new())
    }

    pub fn discover_multi(
        assets_dir: PathBuf,
        mods_dir: PathBuf,
        extra_mods_dirs: Vec<PathBuf>,
    ) -> Self {
        Self::discover_with_list(assets_dir, mods_dir, extra_mods_dirs, None)
    }

    /// [`Self::discover_multi`] with the player's choices read from (and saved to) `mod_list_path`.
    pub fn discover_with_list(
        assets_dir: PathBuf,
        mods_dir: PathBuf,
        extra_mods_dirs: Vec<PathBuf>,
        mod_list_path: Option<PathBuf>,
    ) -> Self {
        let mut reg = Self {
            assets_dir,
            mods_dir,
            extra_mods_dirs,
            mods: Vec::new(),
            disabled_mods: Vec::new(),
            load_warnings: Vec::new(),
            reload_count: 0,
            mod_list: mod_list_path
                .as_deref()
                .map(ModList::load)
                .unwrap_or_default(),
            mod_list_path,
            script_io: ScriptIoMemo::default(),
        };
        let _ = reg.scan_mods();
        reg
    }

    pub fn reload(&mut self) -> Result<(), ModError> {
        self.reload_count += 1;
        self.clear_script_io_memo();
        self.scan_mods()
    }

    /// Turns on `enabled` (lowest precedence first), turns off `disabled`, saves the choice and
    /// reloads. The choice applies even when it cannot be saved.
    pub fn set_mod_list(
        &mut self,
        enabled: Vec<String>,
        disabled: Vec<String>,
    ) -> Result<(), ModListError> {
        self.mod_list.set(enabled, disabled);
        if let Err(err) = self.reload() {
            self.load_warnings.push(err.to_string());
        }
        match &self.mod_list_path {
            Some(path) => self.mod_list.save(path),
            None => Ok(()),
        }
    }

    /// Drops remembered script file, directory, and listing results.
    pub fn clear_script_io_memo(&self) {
        self.script_io.clear();
    }

    /// Every mod folder: the usable ones, enabled or not, and the broken ones with their problem.
    pub fn installed_mods(&self) -> Vec<InstalledMod> {
        let mut warnings = Vec::new();
        self.scan_installed(&mut warnings).unwrap_or_default()
    }

    /// Folders with a mod, without reading them.
    pub fn mod_folders(&self) -> Vec<PathBuf> {
        self.scan_folders(&mut Vec::new()).unwrap_or_default()
    }

    fn scan_folders(&self, warnings: &mut Vec<String>) -> Result<Vec<PathBuf>, ModError> {
        let mut roots: Vec<(&PathBuf, bool)> = Vec::with_capacity(1 + self.extra_mods_dirs.len());
        roots.push((&self.mods_dir, true));
        for extra in &self.extra_mods_dirs {
            if !roots.iter().any(|(existing, _)| *existing == extra) {
                roots.push((extra, false));
            }
        }

        let mut folders = Vec::new();
        for (root, is_primary) in roots {
            if !root.is_dir() {
                continue;
            }

            let entries = match fs::read_dir(root) {
                Ok(entries) => entries,
                Err(source) => {
                    if !is_primary || source.kind() == std::io::ErrorKind::PermissionDenied {
                        warnings.push(format!("cannot read mod root {}: {source}", root.display()));
                        continue;
                    }
                    return Err(ModError::Io {
                        path: root.clone(),
                        source,
                    });
                }
            };

            let mut dirs: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.is_dir()
                        && p.file_name()
                            .and_then(|s| s.to_str())
                            .is_some_and(|name| !name.starts_with('.'))
                })
                .collect();
            dirs.sort();
            folders.append(&mut dirs);
        }
        Ok(folders)
    }

    fn scan_installed(&self, warnings: &mut Vec<String>) -> Result<Vec<InstalledMod>, ModError> {
        let mut enabled_ids = HashSet::new();
        let mut installed: Vec<InstalledMod> = Vec::new();
        for mod_dir in self.scan_folders(warnings)? {
            let (manifest, manifest_path) = match load_manifest_for_dir(&mod_dir) {
                Ok(pair) => pair,
                Err(err) => {
                    warnings.push(err.to_string());
                    let folder_name = mod_dir
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("unnamed");
                    installed.push(InstalledMod {
                        manifest: ModManifest::fallback_for_dir(folder_name),
                        root: mod_dir,
                        manifest_path: None,
                        enabled: false,
                        problem: Some(err.cause()),
                    });
                    continue;
                }
            };
            let enabled = self.mod_list.is_enabled(&manifest);
            let duplicate = enabled && !enabled_ids.insert(manifest.id.clone());
            if duplicate {
                warnings.push(format!(
                    "duplicate mod id '{}' at {} ignored",
                    manifest.id,
                    mod_dir.display()
                ));
            }
            installed.push(InstalledMod {
                manifest,
                root: mod_dir,
                manifest_path,
                enabled: enabled && !duplicate,
                problem: duplicate.then(|| "duplicate mod id".to_string()),
            });
        }
        Ok(installed)
    }

    fn scan_mods(&mut self) -> Result<(), ModError> {
        self.mods.clear();
        self.disabled_mods.clear();
        self.load_warnings.clear();

        let mut warnings = Vec::new();
        let installed = self.scan_installed(&mut warnings);
        self.load_warnings = warnings;
        let exts = default_script_extensions();
        let mut discovered = Vec::new();
        for found in installed? {
            if let Some(problem) = found.problem {
                self.disabled_mods.push((found.manifest.id, problem));
                continue;
            }
            if !found.enabled {
                self.disabled_mods.push((
                    found.manifest.id,
                    "disabled in the mod menu, by its manifest or by a marker".to_string(),
                ));
                continue;
            }
            let mut manifest = found.manifest;
            manifest.enabled = true;
            let raw_scripts =
                discover_mod_scripts(&found.root, &manifest.id, manifest.priority, exts);
            let scripts = filter_mod_scripts_by_manifest_language(
                &manifest,
                raw_scripts,
                &mut self.load_warnings,
            );
            discovered.push(LoadedMod {
                manifest,
                root: found.root,
                manifest_path: found.manifest_path,
                scripts,
            });
        }

        self.mods =
            sort_mods_by_priority_and_deps(discovered, &self.mod_list, &mut self.load_warnings);
        if !self.mod_list.enabled.is_empty() {
            // The player's order rules wherever priorities are compared (script order).
            for (place, loaded) in (0_i32..).zip(&mut self.mods) {
                loaded.manifest.priority = place;
                for script in &mut loaded.scripts {
                    script.priority = place;
                }
            }
        }
        Ok(())
    }

    pub fn normalize_rel_path(rel: &str) -> Result<PathBuf, ModError> {
        let replaced = rel.trim().replace('\\', "/");
        if replaced.is_empty() || replaced.starts_with('/') {
            return Err(ModError::InvalidPath(rel.to_string()));
        }
        let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
        for comp in Path::new(&replaced).components() {
            match comp {
                Component::Normal(part) => parts.push(part),
                Component::CurDir => {}
                Component::ParentDir => {
                    if parts.pop().is_none() {
                        return Err(ModError::InvalidPath(rel.to_string()));
                    }
                }
                Component::RootDir | Component::Prefix(_) => {
                    return Err(ModError::InvalidPath(rel.to_string()));
                }
            }
        }
        if parts.is_empty() {
            return Err(ModError::InvalidPath(rel.to_string()));
        }
        let mut out = PathBuf::new();
        for part in parts {
            out.push(part);
        }
        Ok(out)
    }

    fn resolve_file_normalized(&self, normalized: &Path) -> Option<PathBuf> {
        self.resolve_layer(normalized).map(|(_, path)| path)
    }

    /// The file and where it comes from: 0 is the base game, then the mods in priority order.
    fn resolve_layer(&self, normalized: &Path) -> Option<(usize, PathBuf)> {
        for (idx, loaded_mod) in self.mods.iter().enumerate().rev() {
            let candidate = loaded_mod.root.join(normalized);
            if candidate.is_file() {
                return Some((idx + 1, candidate));
            }
        }
        if !self.assets_dir.as_os_str().is_empty() {
            let base_candidate = self.assets_dir.join(normalized);
            if base_candidate.is_file() {
                return Some((0, base_candidate));
            }
        }
        None
    }

    /// Searches mods from highest precedence (end of list) to lowest, falling back to `assets_dir`.
    pub fn resolve_file(&self, rel: &str) -> Option<PathBuf> {
        let normalized = Self::normalize_rel_path(rel).ok()?;
        self.resolve_file_normalized(&normalized)
    }

    pub fn resolve_dir(&self, rel: &str) -> Option<PathBuf> {
        let key = memo_key(rel);
        if let Some(cached) = self.script_io.dir(&key) {
            return cached;
        }
        let found = self.resolve_dir_uncached(rel);
        self.script_io.store_dir(key, found.clone());
        found
    }

    fn resolve_dir_uncached(&self, rel: &str) -> Option<PathBuf> {
        let normalized = Self::normalize_rel_path(rel).ok()?;
        for loaded_mod in self.mods.iter().rev() {
            let candidate = loaded_mod.root.join(&normalized);
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
        let base_candidate = self.assets_dir.join(&normalized);
        if base_candidate.is_dir() {
            return Some(base_candidate);
        }
        None
    }

    pub fn resolve_all_files(&self, rel: &str) -> Vec<PathBuf> {
        let Ok(normalized) = Self::normalize_rel_path(rel) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let base_candidate = self.assets_dir.join(&normalized);
        if base_candidate.is_file() {
            out.push(base_candidate);
        }
        for loaded_mod in &self.mods {
            let candidate = loaded_mod.root.join(&normalized);
            if candidate.is_file() {
                out.push(candidate);
            }
        }
        out
    }

    pub fn resolve_with_extensions(
        &self,
        rel_without_or_with_ext: &str,
        exts: &[&str],
    ) -> Option<PathBuf> {
        if let Some(exact) = self.resolve_file(rel_without_or_with_ext) {
            return Some(exact);
        }
        let trimmed = rel_without_or_with_ext.trim();
        for ext in exts {
            let candidate = if ext.starts_with('.') {
                format!("{trimmed}{ext}")
            } else {
                format!("{trimmed}.{ext}")
            };
            if let Some(found) = self.resolve_file(&candidate) {
                return Some(found);
            }
        }
        None
    }

    fn read_file_string(path: &Path) -> Result<String, ModError> {
        fs::read_to_string(path).map_err(|source| ModError::Io {
            path: path.to_path_buf(),
            source,
        })
    }

    fn is_json_path(path: &Path) -> bool {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    }

    fn merge_json_value(target: &mut serde_json::Value, overlay: serde_json::Value) {
        match (target, overlay) {
            (serde_json::Value::Object(base_map), serde_json::Value::Object(overlay_map)) => {
                for (key, value) in overlay_map {
                    match base_map.get_mut(&key) {
                        Some(existing) => Self::merge_json_value(existing, value),
                        None => {
                            base_map.insert(key, value);
                        }
                    }
                }
            }
            (serde_json::Value::Array(base_arr), serde_json::Value::Array(overlay_arr)) => {
                base_arr.extend(overlay_arr);
            }
            (slot, value) => {
                *slot = value;
            }
        }
    }

    fn append_text_fragment(base: &mut String, raw_fragment: &str) {
        let fragment = raw_fragment.trim_start_matches('\u{feff}');
        if fragment.trim().is_empty() {
            return;
        }
        if base.is_empty() {
            base.push_str(fragment);
            return;
        }
        if !base.ends_with('\n') && !fragment.starts_with('\n') && !fragment.starts_with("\r\n") {
            base.push('\n');
        }
        base.push_str(fragment);
    }

    fn append_text_lines(base: &mut String, raw_fragment: &str) {
        let fragment = raw_fragment.trim_start_matches('\u{feff}');
        let lines: Vec<&str> = fragment
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        if lines.is_empty() {
            return;
        }
        let preserve_trailing_newline = base.ends_with('\n') || fragment.ends_with('\n');
        if !base.is_empty() && !base.ends_with('\n') {
            base.push('\n');
        }
        base.push_str(&lines.join("\n"));
        if preserve_trailing_newline {
            base.push('\n');
        }
    }

    pub fn read_to_string(&self, rel: &str) -> Result<String, ModError> {
        let key = memo_key(rel);
        if let Some(cached) = self.script_io.text(&key) {
            return cached_text(rel, cached);
        }
        let path = self
            .resolve_file(rel)
            .ok_or_else(|| ModError::NotFound(rel.to_string()))?;
        let result = Self::read_file_string(&path);
        self.script_io.store_text(key, result.as_deref().ok());
        result
    }

    /// Applies the overlays of `loaded_mod` for the JSON file `rel` to `json`, as Polymod does:
    /// `_merge/` holds a JSON Patch, `_append/` an object whose fields are added or replaced.
    /// `_merge/` can also hold an object to merge field by field (lists are extended), which is
    /// easier to write. A broken overlay is reported and skipped.
    fn apply_json_overlays(
        loaded_mod: &LoadedMod,
        rel: &Path,
        content: &str,
        json: &mut Option<serde_json::Value>,
        changed: &mut bool,
    ) {
        use serde_json::Value;
        for folder in [POLYMOD_MERGE_DIR, POLYMOD_APPEND_DIR] {
            let path = loaded_mod.root.join(folder).join(rel);
            if !path.is_file() {
                continue;
            }
            let report = |reason: String| report_missing_file(&path, reason);
            let raw = match fs::read_to_string(&path) {
                Ok(raw) => raw,
                Err(err) => {
                    report(err.to_string());
                    continue;
                }
            };
            let raw = raw.trim_start_matches('\u{feff}');
            if raw.trim().is_empty() {
                continue;
            }
            let overlay: Value = match serde_json::from_str(raw) {
                Ok(overlay) => overlay,
                Err(err) => {
                    report(format!("invalid JSON: {err}"));
                    continue;
                }
            };
            if json.is_none() {
                *json = serde_json::from_str(content.trim_start_matches('\u{feff}')).ok();
            }
            // A broken base file is reported by whoever loads it.
            let Some(target) = json.as_mut() else {
                return;
            };
            if folder == POLYMOD_MERGE_DIR {
                if overlay.is_object() {
                    Self::merge_json_value(target, overlay);
                    *changed = true;
                } else {
                    let (applied, errors) = match json_patch::apply(target, &overlay) {
                        Ok(result) => result,
                        Err(err) => {
                            report(err.to_string());
                            *json = None;
                            *changed = false;
                            return;
                        }
                    };
                    *changed |= applied;
                    for error in errors {
                        report(format!("patch not applied: {error}"));
                    }
                }
                continue;
            }
            match (target, overlay) {
                (Value::Object(fields), Value::Object(added)) => fields.extend(added),
                (Value::Array(items), Value::Array(added)) => items.extend(added),
                _ => {
                    report("not the same kind of JSON as the original file".to_string());
                    continue;
                }
            }
            *changed = true;
        }
    }

    /// `content` of the file `rel` with the `_merge`/`_append` files of the active mods applied,
    /// in priority order.
    fn apply_overlays(&self, rel: &Path, mut content: String) -> Result<String, ModError> {
        if Self::is_json_path(rel) {
            let mut json = None;
            let mut changed = false;
            for loaded_mod in &self.mods {
                Self::apply_json_overlays(loaded_mod, rel, &content, &mut json, &mut changed);
            }
            // Keep the original bytes (and replay hash) after rejected or read-only patches.
            return Ok(match json.filter(|_| changed) {
                Some(json) => json.to_string(),
                None => content,
            });
        }
        for loaded_mod in &self.mods {
            let merge_path = loaded_mod.root.join(POLYMOD_MERGE_DIR).join(rel);
            if merge_path.is_file() {
                let fragment = Self::read_file_string(&merge_path)?;
                Self::append_text_lines(&mut content, &fragment);
            }
            let append_path = loaded_mod.root.join(POLYMOD_APPEND_DIR).join(rel);
            if append_path.is_file() {
                let fragment = Self::read_file_string(&append_path)?;
                Self::append_text_fragment(&mut content, &fragment);
            }
        }
        Ok(content)
    }

    /// Reads the first of `rels` that the game or a mod has, with the `_merge`/`_append` files
    /// of the mods applied. Every loader of a data file goes through here or
    /// [`Self::read_to_string_merged`], so mods can change part of any of them.
    pub fn read_data_file(&self, rels: &[&str]) -> Result<DataFile, DataFileError> {
        let found = rels.iter().find_map(|rel| {
            let normalized = Self::normalize_rel_path(rel).ok()?;
            Some((self.resolve_file_normalized(&normalized)?, normalized))
        });
        let Some((path, rel)) = found else {
            // Reported as the base game's file.
            let path = rels
                .first()
                .map_or_else(|| self.assets_dir.clone(), |rel| self.assets_dir.join(rel));
            let source = std::io::ErrorKind::NotFound.into();
            return Err(DataFileError { path, source });
        };
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(source) => return Err(DataFileError { path, source }),
        };
        match self.apply_overlays(&rel, text) {
            Ok(text) => Ok(DataFile { path, text }),
            Err(err) => Err(DataFileError {
                path,
                source: std::io::Error::other(err.to_string()),
            }),
        }
    }

    /// The files of the texture atlas folder `rel`. Each one comes from the highest mod that has
    /// it, so a skin can replace only the images.
    pub fn resolve_atlas(&self, rel: &str) -> Option<AtlasFiles> {
        let dir = self.resolve_dir(rel)?;
        let normalized = Self::normalize_rel_path(rel).ok()?;
        let find = |name: &str| self.resolve_layer(&normalized.join(name));
        let file = |name: &str| find(name).map_or_else(|| dir.join(name), |(_, path)| path);
        let mut sheets = vec![AtlasSheetFiles {
            json: file("spritemap1.json"),
            png: file("spritemap1.png"),
        }];
        // An atlas with fewer sheets than the one it replaces does not use the extra ones.
        let layer = find("spritemap1.json").map_or(0, |(layer, _)| layer);
        for number in 2.. {
            match find(&format!("spritemap{number}.json")) {
                Some((found, json)) if found >= layer => sheets.push(AtlasSheetFiles {
                    json,
                    png: file(&format!("spritemap{number}.png")),
                }),
                _ => break,
            }
        }
        Some(AtlasFiles {
            animation: file("Animation.json"),
            sheets,
            dir,
        })
    }

    /// Reads the highest-priority base/override file for `rel`, then applies Polymod-style
    /// `_merge/<rel>` and `_append/<rel>` overlays of the active mods in priority order.
    pub fn read_to_string_merged(&self, rel: &str) -> Result<String, ModError> {
        let key = memo_key(rel);
        if let Some(cached) = self.script_io.merged(&key) {
            return cached_text(rel, cached);
        }
        let result = self.read_to_string_merged_uncached(rel);
        self.script_io.store_merged(key, result.as_deref().ok());
        result
    }

    fn read_to_string_merged_uncached(&self, rel: &str) -> Result<String, ModError> {
        let normalized = Self::normalize_rel_path(rel)?;
        let base_path = self
            .resolve_file_normalized(&normalized)
            .ok_or_else(|| ModError::NotFound(rel.to_string()))?;
        self.apply_overlays(&normalized, Self::read_file_string(&base_path)?)
    }

    pub fn file_exists(&self, rel: &str) -> bool {
        let key = memo_key(rel);
        if let Some(cached) = self.script_io.file(&key) {
            return cached;
        }
        let exists = self.resolve_file(rel).is_some();
        self.script_io.store_file(key, exists);
        exists
    }

    /// Converts an on-disk path under `assets_dir`, `mods_dir`, or any `extra_mods_dirs` into a
    /// Bevy `AssetServer` path.
    pub fn to_asset_server_path(&self, disk_path: &Path) -> String {
        if let Ok(rel) = disk_path.strip_prefix(&self.mods_dir) {
            return format!(
                "{MOD_ASSET_SOURCE_ID}://{}",
                rel.to_string_lossy().replace('\\', "/")
            );
        }
        for (idx, extra_dir) in self.extra_mods_dirs.iter().enumerate() {
            if let Ok(rel) = disk_path.strip_prefix(extra_dir) {
                return format!(
                    "{MOD_ASSET_SOURCE_ID}-ext-{idx}://{}",
                    rel.to_string_lossy().replace('\\', "/")
                );
            }
        }
        if let Ok(rel) = disk_path.strip_prefix(&self.assets_dir) {
            return rel.to_string_lossy().replace('\\', "/");
        }
        if let Ok(canon_disk) = disk_path.canonicalize() {
            if let Ok(canon_mods) = self.mods_dir.canonicalize()
                && let Ok(rel) = canon_disk.strip_prefix(&canon_mods)
            {
                return format!(
                    "{MOD_ASSET_SOURCE_ID}://{}",
                    rel.to_string_lossy().replace('\\', "/")
                );
            }
            for (idx, extra_dir) in self.extra_mods_dirs.iter().enumerate() {
                if let Ok(canon_extra) = extra_dir.canonicalize()
                    && let Ok(rel) = canon_disk.strip_prefix(&canon_extra)
                {
                    return format!(
                        "{MOD_ASSET_SOURCE_ID}-ext-{idx}://{}",
                        rel.to_string_lossy().replace('\\', "/")
                    );
                }
            }
            if let Ok(canon_assets) = self.assets_dir.canonicalize()
                && let Ok(rel) = canon_disk.strip_prefix(&canon_assets)
            {
                return rel.to_string_lossy().replace('\\', "/");
            }
        }
        disk_path.to_string_lossy().replace('\\', "/")
    }

    pub fn resolve_asset_server_path(&self, rel: &str) -> Option<String> {
        self.resolve_file(rel)
            .map(|p| self.to_asset_server_path(&p))
    }

    pub fn list_dir_entries(&self, rel: &str) -> Vec<String> {
        let Ok(normalized) = Self::normalize_rel_path(rel) else {
            return Vec::new();
        };
        self.collect_dir_names(Some(&normalized))
    }

    pub fn list_dir(&self, rel: &str) -> Vec<String> {
        let key = memo_key(rel);
        if let Some(cached) = self.script_io.listing(&key) {
            return cached;
        }
        let trimmed = rel.trim().replace('\\', "/");
        let names = if trimmed.is_empty() || trimmed == "." || trimmed == "./" {
            self.collect_dir_names(None)
        } else {
            self.list_dir_entries(rel)
        };
        self.script_io.store_listing(key, names.clone());
        names
    }

    fn collect_dir_names(&self, sub: Option<&Path>) -> Vec<String> {
        let mut names = BTreeSet::new();
        let collect = |dir: PathBuf, out: &mut BTreeSet<String>| {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.filter_map(Result::ok) {
                    if let Some(name) = entry.file_name().to_str()
                        && !name.starts_with('.')
                    {
                        out.insert(name.to_string());
                    }
                }
            }
        };
        let base_dir = sub.map_or_else(|| self.assets_dir.clone(), |s| self.assets_dir.join(s));
        collect(base_dir, &mut names);
        for loaded_mod in &self.mods {
            let mod_dir = sub.map_or_else(|| loaded_mod.root.clone(), |s| loaded_mod.root.join(s));
            collect(mod_dir, &mut names);
        }
        names.into_iter().collect()
    }

    fn collect_files_recursive(dir: &Path, rel_prefix: &str, out: &mut BTreeSet<String>) {
        if !dir.is_dir() {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let rel_path = format!("{rel_prefix}/{name}");
            if path.is_dir() {
                Self::collect_files_recursive(&path, &rel_path, out);
            } else if path.is_file() {
                out.insert(rel_path);
            }
        }
    }

    /// Returns deduplicated, sorted, normalized relative file paths under `rel_dir`
    /// across `assets_dir` and all active mods, returning empty on invalid/traversal paths.
    pub fn list_mod_files_in(&self, rel_dir: &str) -> Vec<String> {
        let Ok(normalized) = Self::normalize_rel_path(rel_dir) else {
            return Vec::new();
        };
        let rel_prefix = normalized.to_string_lossy().replace('\\', "/");
        let mut files = BTreeSet::new();

        if !self.assets_dir.as_os_str().is_empty() {
            Self::collect_files_recursive(
                &self.assets_dir.join(&normalized),
                &rel_prefix,
                &mut files,
            );
        }
        for loaded_mod in &self.mods {
            if !loaded_mod.root.as_os_str().is_empty() {
                Self::collect_files_recursive(
                    &loaded_mod.root.join(&normalized),
                    &rel_prefix,
                    &mut files,
                );
            }
        }

        files.into_iter().collect()
    }

    pub fn list_songs(&self) -> Vec<String> {
        let mut songs = BTreeSet::new();
        let collect_songs = |dir: PathBuf, out: &mut BTreeSet<String>| {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.filter_map(Result::ok) {
                    let p = entry.path();
                    if p.is_dir()
                        && let Some(name) = p.file_name().and_then(|s| s.to_str())
                        && !name.starts_with('.')
                    {
                        out.insert(name.to_string());
                    }
                }
            }
        };
        collect_songs(self.assets_dir.join("songs"), &mut songs);
        for loaded_mod in &self.mods {
            collect_songs(loaded_mod.root.join("songs"), &mut songs);
        }
        songs.into_iter().collect()
    }

    pub fn scripts_for_context(
        &self,
        song_id: &str,
        stage_id: Option<&str>,
        character_ids: &[&str],
        note_kinds: &[&str],
        event_names: &[&str],
    ) -> Vec<DiscoveredScript> {
        let mut selected = Vec::new();
        for loaded_mod in &self.mods {
            for script in &loaded_mod.scripts {
                let matches = match &script.scope {
                    ScriptScope::Global => true,
                    ScriptScope::Song(target) => target.eq_ignore_ascii_case(song_id),
                    ScriptScope::Stage(target) => {
                        stage_id.is_some_and(|s| s.eq_ignore_ascii_case(target))
                    }
                    ScriptScope::Character(target) => {
                        character_ids.iter().any(|c| c.eq_ignore_ascii_case(target))
                    }
                    ScriptScope::NoteKind(target) => {
                        note_kinds.iter().any(|k| k.eq_ignore_ascii_case(target))
                    }
                    ScriptScope::Event(target) => {
                        event_names.iter().any(|e| e.eq_ignore_ascii_case(target))
                    }
                };
                if matches {
                    selected.push(script.clone());
                }
            }
        }
        selected.sort_by(|a, b| {
            a.scope
                .order_rank()
                .cmp(&b.scope.order_rank())
                .then_with(|| a.priority.cmp(&b.priority))
                .then_with(|| a.mod_id.cmp(&b.mod_id))
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
        selected
    }

    pub fn get_mod_config(&self, mod_id: &str, key: &str) -> Option<&serde_json::Value> {
        self.mods
            .iter()
            .find(|m| m.manifest.id == mod_id)
            .and_then(|m| m.manifest.config.get(key))
    }

    pub fn active_mod_ids(&self) -> Vec<&str> {
        self.mods.iter().map(|m| m.manifest.id.as_str()).collect()
    }

    /// Freeplay view (`"vslice"` or `"genesis"`) requested by the highest-priority enabled mod.
    pub(crate) fn freeplay_view_override(&self) -> Option<&str> {
        self.mods
            .iter()
            .filter(|m| m.manifest.enabled)
            .filter_map(|m| {
                m.manifest
                    .freeplay_view
                    .as_deref()
                    .map(|v| (m.manifest.priority, v))
            })
            .max_by_key(|(prio, _)| *prio)
            .map(|(_, v)| v)
    }

    /// Identifies the owning mod id (or `"assets"` for base assets) and normalized relative path
    /// for a resolved on-disk file path.
    pub fn mod_id_and_rel_for_path(&self, candidate: &Path) -> (String, String) {
        for loaded_mod in self.mods.iter().rev() {
            if let Ok(rel) = candidate.strip_prefix(&loaded_mod.root) {
                return (
                    loaded_mod.manifest.id.clone(),
                    rel.to_string_lossy().replace('\\', "/"),
                );
            }
        }
        if let Ok(canon_cand) = candidate.canonicalize() {
            for loaded_mod in self.mods.iter().rev() {
                if let Ok(canon_root) = loaded_mod.root.canonicalize()
                    && let Ok(rel) = canon_cand.strip_prefix(&canon_root)
                {
                    return (
                        loaded_mod.manifest.id.clone(),
                        rel.to_string_lossy().replace('\\', "/"),
                    );
                }
            }
        }
        let rel = candidate
            .strip_prefix(&self.assets_dir)
            .unwrap_or(candidate)
            .to_string_lossy()
            .replace('\\', "/");
        ("assets".to_string(), rel)
    }

    /// Returns `Some(manifest.scripting.as_ref())` if `mod_id` is a loaded external mod,
    /// or `None` for base `"assets"` / unregistered ids.
    pub fn declared_scripting_language(&self, mod_id: &str) -> Option<Option<&ScriptLanguage>> {
        self.mods
            .iter()
            .find(|m| m.manifest.id == mod_id)
            .map(|m| m.manifest.scripting.as_ref())
    }

    /// Validates whether `mod_id` is allowed to load a script with extension `ext` according
    /// to its manifest's `scripting` declaration. Cross-scripting and undeclared mod scripts
    /// are rejected.
    pub fn mod_allows_script_extension(&self, mod_id: &str, ext: &str) -> Result<(), String> {
        let Some(declared_opt) = self.declared_scripting_language(mod_id) else {
            return Ok(());
        };
        let Some(found_lang) = ScriptLanguage::from_extension(ext) else {
            return Err(format!(
                "mod '{mod_id}' cannot load script with empty/unknown extension '.{ext}'"
            ));
        };
        match declared_opt {
            Some(declared) if declared == &found_lang => Ok(()),
            Some(declared) => Err(format!(
                "mod '{mod_id}' declares scripting = '{declared}' and cannot cross-script with '{found_lang}'"
            )),
            None => Err(format!(
                "mod '{mod_id}' must declare `scripting = \"{found_lang}\"` in its manifest before loading scripts"
            )),
        }
    }
}

fn filter_mod_scripts_by_manifest_language(
    manifest: &ModManifest,
    raw_scripts: Vec<DiscoveredScript>,
    warnings: &mut Vec<String>,
) -> Vec<DiscoveredScript> {
    if raw_scripts.is_empty() {
        return raw_scripts;
    }
    let Some(declared) = &manifest.scripting else {
        let mut found_langs: Vec<String> = raw_scripts
            .iter()
            .filter_map(|s| ScriptLanguage::from_extension(&s.extension))
            .map(|lang| lang.id().to_string())
            .collect();
        found_langs.sort();
        found_langs.dedup();
        warnings.push(format!(
            "mod '{}' contains scripts ({}) but does not declare `scripting = \"...\"` in its manifest; skipping {} script(s)",
            manifest.id,
            found_langs.join(", "),
            raw_scripts.len()
        ));
        return Vec::new();
    };

    let mut allowed = Vec::with_capacity(raw_scripts.len());
    for script in raw_scripts {
        let found = ScriptLanguage::from_extension(&script.extension);
        if found.as_ref() == Some(declared) {
            allowed.push(script);
        } else {
            let found_label = found
                .as_ref()
                .map_or(script.extension.as_str(), ScriptLanguage::id);
            warnings.push(format!(
                "mod '{}' declares scripting = '{}' and cannot cross-script with '{}' ({}); script skipped",
                manifest.id, declared, found_label, script.rel_path
            ));
        }
    }
    allowed
}

const SCRIPT_IO_TEXT_CAP: usize = 64;
const SCRIPT_IO_LIST_CAP: usize = 64;

fn memo_key(rel: &str) -> String {
    rel.trim().replace('\\', "/")
}

fn cached_text(rel: &str, cached: Result<String, ()>) -> Result<String, ModError> {
    cached.map_err(|()| ModError::NotFound(rel.to_string()))
}

/// Remembers script-facing file, directory, and listing results until a mod reload.
#[derive(Clone, Default)]
struct ScriptIoMemo {
    inner: Arc<Mutex<ScriptIoMemoInner>>,
}

#[derive(Default)]
struct ScriptIoMemoInner {
    text: HashMap<String, Option<String>>,
    merged: HashMap<String, Option<String>>,
    files: HashMap<String, bool>,
    dirs: HashMap<String, Option<PathBuf>>,
    listings: HashMap<String, Vec<String>>,
}

impl std::fmt::Debug for ScriptIoMemo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ScriptIoMemo")
    }
}

impl ScriptIoMemo {
    fn clear(&self) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        inner.text.clear();
        inner.merged.clear();
        inner.files.clear();
        inner.dirs.clear();
        inner.listings.clear();
    }

    fn text(&self, key: &str) -> Option<Result<String, ()>> {
        let inner = self.inner.lock().ok()?;
        inner.text.get(key).map(|slot| match slot {
            Some(text) => Ok(text.clone()),
            None => Err(()),
        })
    }

    fn store_text(&self, key: String, value: Option<&str>) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        if inner.text.len() >= SCRIPT_IO_TEXT_CAP && !inner.text.contains_key(&key) {
            return;
        }
        if value.is_some_and(|text| text.len() > 256 * 1024) {
            return;
        }
        inner.text.insert(key, value.map(str::to_string));
    }

    fn merged(&self, key: &str) -> Option<Result<String, ()>> {
        let inner = self.inner.lock().ok()?;
        inner.merged.get(key).map(|slot| match slot {
            Some(text) => Ok(text.clone()),
            None => Err(()),
        })
    }

    fn store_merged(&self, key: String, value: Option<&str>) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        if inner.merged.len() >= SCRIPT_IO_TEXT_CAP && !inner.merged.contains_key(&key) {
            return;
        }
        if value.is_some_and(|text| text.len() > 256 * 1024) {
            return;
        }
        inner.merged.insert(key, value.map(str::to_string));
    }

    fn file(&self, key: &str) -> Option<bool> {
        self.inner.lock().ok()?.files.get(key).copied()
    }

    fn store_file(&self, key: String, exists: bool) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        if inner.files.len() >= SCRIPT_IO_LIST_CAP && !inner.files.contains_key(&key) {
            return;
        }
        inner.files.insert(key, exists);
    }

    fn dir(&self, key: &str) -> Option<Option<PathBuf>> {
        self.inner.lock().ok()?.dirs.get(key).cloned()
    }

    fn store_dir(&self, key: String, found: Option<PathBuf>) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        if inner.dirs.len() >= SCRIPT_IO_LIST_CAP && !inner.dirs.contains_key(&key) {
            return;
        }
        inner.dirs.insert(key, found);
    }

    fn listing(&self, key: &str) -> Option<Vec<String>> {
        self.inner.lock().ok()?.listings.get(key).cloned()
    }

    fn store_listing(&self, key: String, names: Vec<String>) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        if inner.listings.len() >= SCRIPT_IO_LIST_CAP && !inner.listings.contains_key(&key) {
            return;
        }
        inner.listings.insert(key, names);
    }
}
