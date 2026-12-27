//! The player's mod choices (`mods::mod_list`): what is enabled, in what order, and the file.

use std::fs;
use std::path::PathBuf;

use crate::mods::ModRegistry;

struct Mods {
    base: PathBuf,
}

impl Mods {
    fn new(name: &str, mods: &[(&str, &str)]) -> Self {
        let base = std::env::temp_dir().join(format!("heaven-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("assets")).unwrap();
        for (id, manifest) in mods {
            let dir = base.join("mods").join(id);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("mod.toml"), format!("id = \"{id}\"\n{manifest}")).unwrap();
            fs::write(dir.join("who.txt"), id).unwrap();
        }
        Self { base }
    }

    fn list(&self) -> PathBuf {
        self.base.join("userdata/mods.json")
    }

    fn open(&self) -> ModRegistry {
        ModRegistry::discover_with_list(
            self.base.join("assets"),
            self.base.join("mods"),
            Vec::new(),
            Some(self.list()),
        )
    }
}

impl Drop for Mods {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| (*id).to_string()).collect()
}

#[test]
fn without_choices_every_mod_follows_its_manifest() {
    let mods = Mods::new(
        "mod-list-manifest",
        &[
            ("a", "priority = 5000"),
            ("b", ""),
            ("off", "enabled = false"),
        ],
    );
    let registry = mods.open();
    assert_eq!(registry.active_mod_ids(), ["b", "a"]);
    assert!(!mods.list().exists(), "nothing is written until a choice");
    let installed = registry.installed_mods();
    let off = installed.iter().find(|m| m.manifest.id == "off").unwrap();
    assert!(!off.enabled && off.problem.is_none());
}

#[test]
fn choices_override_the_manifests_and_survive_a_restart() {
    let mods = Mods::new(
        "mod-list-choices",
        &[
            ("a", "priority = 5000"),
            ("b", ""),
            ("off", "enabled = false"),
        ],
    );
    let manifest = fs::read_to_string(mods.base.join("mods/off/mod.toml")).unwrap();
    let mut registry = mods.open();
    registry
        .set_mod_list(ids(&["a", "off"]), ids(&["b"]))
        .unwrap();
    assert_eq!(registry.active_mod_ids(), ["a", "off"]);
    assert_eq!(registry.read_to_string("who.txt").unwrap(), "off");
    // The order is also the priority other parts compare.
    assert!(registry.mods[0].manifest.priority < registry.mods[1].manifest.priority);

    let reopened = mods.open();
    assert_eq!(reopened.active_mod_ids(), ["a", "off"]);
    assert_eq!(
        fs::read_to_string(mods.base.join("mods/off/mod.toml")).unwrap(),
        manifest,
        "the mod's files are not touched"
    );
}

#[test]
fn a_mod_installed_later_follows_its_manifest_above_the_rest() {
    let mods = Mods::new("mod-list-new", &[("a", ""), ("b", "")]);
    mods.open()
        .set_mod_list(ids(&["b", "a"]), Vec::new())
        .unwrap();
    let dir = mods.base.join("mods/new");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("mod.toml"), "id = \"new\"\npriority = -9\n").unwrap();
    assert_eq!(mods.open().active_mod_ids(), ["b", "a", "new"]);
}

#[test]
fn a_dependency_loads_before_whatever_the_order_says() {
    let mods = Mods::new(
        "mod-list-deps",
        &[("addon", "dependencies = [\"core\"]"), ("core", "")],
    );
    let mut registry = mods.open();
    registry
        .set_mod_list(ids(&["addon", "core"]), Vec::new())
        .unwrap();
    assert_eq!(registry.active_mod_ids(), ["core", "addon"]);
}

#[test]
fn choices_about_missing_mods_and_unknown_fields_are_kept() {
    let mods = Mods::new("mod-list-extra", &[("a", ""), ("b", "")]);
    fs::create_dir_all(mods.list().parent().unwrap()).unwrap();
    fs::write(
        mods.list(),
        r#"{"enabled":["gone","a"],"disabled":["away"],"later":1}"#,
    )
    .unwrap();
    mods.open().set_mod_list(ids(&["b"]), ids(&["a"])).unwrap();
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(mods.list()).unwrap()).unwrap();
    assert_eq!(saved["enabled"], serde_json::json!(["gone", "b"]));
    assert_eq!(saved["disabled"], serde_json::json!(["away", "a"]));
    assert_eq!(saved["later"], 1);
}

#[test]
fn broken_mods_are_listed_with_their_problem() {
    let mods = Mods::new("mod-list-broken", &[("ok", ""), ("bad", "id = [")]);
    let registry = mods.open();
    assert_eq!(registry.active_mod_ids(), ["ok"]);
    let bad = registry
        .installed_mods()
        .into_iter()
        .find(|m| m.root.ends_with("bad"))
        .unwrap();
    assert!(bad.problem.is_some() && !bad.enabled);
}

#[test]
fn an_unreadable_list_is_ignored() {
    let mods = Mods::new("mod-list-corrupt", &[("a", "")]);
    fs::create_dir_all(mods.list().parent().unwrap()).unwrap();
    fs::write(mods.list(), "{").unwrap();
    assert_eq!(mods.open().active_mod_ids(), ["a"]);
}
