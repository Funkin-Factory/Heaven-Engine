//! Mods that change the game's files the way V-Slice's do: a file with the same path, a
//! `_merge` JSON Patch or an `_append` file.

use std::fs;
use std::path::PathBuf;

use bevy::prelude::*;
use serde_json::{Value, json};

use crate::animations::AtlasFiles;
use crate::mods::ModRegistry;
use crate::play::characters::{CharacterRole, load_single_character};
use crate::play::notes::skin::NoteStyle;
use crate::play::song::load_song_chart_in;
use crate::play::stage::begin_stage_load;
use crate::play::stage::schema::StageCharacterSlot;

const DATA: &str = "gameplay/data.json";

/// A game in a temporary folder with the files `(path, text)`: `game/...` are the base game's
/// and `<mod>/...` a mod's.
struct Game {
    root: PathBuf,
}

impl Game {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let root =
            std::env::temp_dir().join(format!("heaven-overlay-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("game")).unwrap();
        let game = Self { root };
        for (path, text) in files {
            game.write(path, text);
        }
        game
    }

    fn write(&self, path: &str, text: &str) {
        let path = match path.strip_prefix("game/") {
            Some(rel) => self.root.join("game").join(rel),
            None => self.root.join("mods").join(path),
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn mods(&self) -> ModRegistry {
        ModRegistry::discover(self.root.join("game"), self.root.join("mods"))
    }

    /// `DATA` as the game sees it.
    fn data(&self) -> Value {
        let file = self.mods().read_data_file(&[DATA]).unwrap();
        serde_json::from_str(&file.text).unwrap()
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// `base` with `patch` in the `_merge` folder of a mod.
fn patched(name: &str, base: &Value, patch: &Value) -> Value {
    let game = Game::new(name, &[]);
    game.write(&format!("game/{DATA}"), &base.to_string());
    game.write(&format!("skin/_merge/{DATA}"), &patch.to_string());
    game.data()
}

#[test]
fn a_merge_file_is_a_json_patch() {
    let base = json!({
        "assetPath": "characters/bf", "flipX": true, "old": 1,
        "animations": [{"name": "idle", "fps": 24}, {"name": "hey", "fps": 24}],
    });
    let patch = json!([
        {"op": "test", "path": "/flipX", "value": true},
        {"op": "replace", "path": "/assetPath", "value": "characters/neon"},
        {"op": "replace", "path": "/scale", "value": 2},
        {"op": "remove", "path": "/old"},
        {"op": "add", "path": "/animations/-", "value": {"name": "cheer"}},
        {"op": "add", "path": "/animations/0", "value": {"name": "first"}},
        {"op": "move", "from": "/flipX", "path": "/flipY"},
        {"op": "copy", "from": "/animations/1/fps", "path": "/a~1b"},
    ]);
    assert_eq!(
        patched("patch", &base, &patch),
        json!({
            "assetPath": "characters/neon", "flipY": true, "scale": 2, "a/b": 24,
            "animations": [
                {"name": "first"}, {"name": "idle", "fps": 24}, {"name": "hey", "fps": 24},
                {"name": "cheer"},
            ],
        })
    );
}

#[test]
fn a_patch_can_find_values_with_a_json_path() {
    let base = json!({"animations": [
        {"name": "idle", "prefix": "Idle"}, {"name": "hey", "prefix": "Hey"},
        {"name": "a]b", "prefix": "x", "offsets": [1, 2]},
    ]});
    let patch = json!([
        {"op": "replace", "path": "$.animations[?(@.name=='idle')].prefix", "value": "New Idle"},
        {"op": "add", "path": "$['animations'][*].fps", "value": 12},
        {"op": "replace", "path": "$.animations[-1].offsets[0]", "value": 9},
        {"op": "replace", "path": "$.animations[?(@.name == \"a]b\")].prefix", "value": "y"},
        {"op": "remove", "path": "$.animations[?(!@.offsets)]"},
    ]);
    // The last operation is not a filter the engine knows, so the patch changes nothing.
    assert_eq!(patched("path-bad", &base, &patch), base);

    let mut patch = patch;
    patch[4]["path"] = json!("$.animations[?(@.name!='a]b')]");
    assert_eq!(
        patched("path", &base, &patch),
        json!({"animations": [{"name": "a]b", "prefix": "y", "offsets": [9, 2], "fps": 12}]})
    );
}

#[test]
fn a_patch_that_fails_changes_nothing_and_the_other_ones_apply() {
    let game = Game::new(
        "failed",
        &[
            ("game/gameplay/data.json", r#"{"a": 1, "b": 1}"#),
            (
                "m1/_merge/gameplay/data.json",
                r#"[{"op": "replace", "path": "/a", "value": 2}, {"op": "remove", "path": "/no"}]"#,
            ),
            // A list of patches: each one is independent.
            (
                "m2/_merge/gameplay/data.json",
                r#"[[{"op": "test", "path": "/a", "value": 7}, {"op": "remove", "path": "/b"}],
                    [{"op": "add", "path": "/c", "value": 3}]]"#,
            ),
            ("m3/_merge/gameplay/data.json", "{ not json"),
            ("m4/_append/gameplay/data.json", r#"{"b": [5], "d": 4}"#),
        ],
    );
    assert_eq!(game.data(), json!({"a": 1, "b": [5], "c": 3, "d": 4}));
}

/// The engine's own form, for a file that is easier to write as the fields to change.
#[test]
fn a_merge_file_can_be_an_object_with_the_fields_to_change() {
    let base = json!({"death": {"zoom": 1, "x": 2}, "owned": ["bf"], "name": "BF"});
    let overlay = json!({"death": {"zoom": 3}, "owned": ["neon"], "name": "Neon"});
    assert_eq!(
        patched("object", &base, &overlay),
        json!({"death": {"zoom": 3, "x": 2}, "owned": ["bf", "neon"], "name": "Neon"})
    );
}

const ANIMATION: &str = r#"{"AN": {"N": "t", "SN": "t", "TL": {"L": [
    {"LN": "labels", "FR": [{"N": "Idle", "I": 0, "DU": 2, "E": []}]},
    {"LN": "art", "FR": [{"I": 0, "DU": 2, "E": [
        {"ASI": {"N": "sq", "MX": [1, 0, 0, 1, 0, 0]}}]}]}
]}}, "MD": {"FRT": 24}}"#;
const SPRITEMAP: &str = r#"{"ATLAS": {"SPRITES": [{"SPRITE":
    {"name": "sq", "x": 0, "y": 0, "w": 10, "h": 10, "rotated": false}}]},
    "meta": {"size": {"w": 10, "h": 10}}}"#;
/// Pixel art, because only those images keep their path in the handle.
const BF: &str = r#"{"renderType": "animateatlas", "isPixel": true, "assetPath": "gameplay/characters/bf/art",
    "startingAnimation": "idle", "animations": [{"name": "idle", "prefix": "Idle"}]}"#;

fn game_with_bf(name: &str) -> Game {
    Game::new(
        name,
        &[
            ("game/gameplay/characters/bf/bf.json", BF),
            ("game/gameplay/characters/bf/art/Animation.json", ANIMATION),
            ("game/gameplay/characters/bf/art/spritemap1.json", SPRITEMAP),
            ("game/gameplay/characters/bf/art/spritemap1.png", ""),
            ("game/gameplay/characters/bf/art/spritemap2.json", SPRITEMAP),
            ("game/gameplay/characters/bf/art/spritemap2.png", ""),
        ],
    )
}

/// Asset paths of the images `bf` is drawn with.
fn bf_images(game: &Game) -> Vec<String> {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<TextureAtlasLayout>();
    let asset_server = app.world().resource::<AssetServer>().clone();
    let loaded = load_single_character(
        &game.mods(),
        "bf",
        CharacterRole::Player,
        StageCharacterSlot::default(),
        &asset_server,
        &mut Assets::<TextureAtlasLayout>::default(),
        &mut Assets::<Image>::default(),
    )
    .unwrap();
    assert!(loaded.clips.contains_key("idle"), "it is not invisible");
    loaded
        .sources
        .iter()
        .flat_map(|source| {
            std::iter::once(&source.texture).chain(source.extra_layers.iter().map(|(t, _)| t))
        })
        .map(|image| image.path().unwrap().path().display().to_string())
        .map(|path| path.replace('\\', "/"))
        .collect()
}

#[test]
fn a_skin_can_replace_only_the_images_of_an_atlas() {
    let game = game_with_bf("skin");
    game.write("skin/gameplay/characters/bf/art/spritemap1.png", "");
    assert_eq!(
        bf_images(&game),
        [
            "skin/gameplay/characters/bf/art/spritemap1.png",
            "gameplay/characters/bf/art/spritemap2.png"
        ]
    );
}

#[test]
fn a_whole_atlas_does_not_use_the_extra_sheets_of_the_one_it_replaces() {
    let game = game_with_bf("whole");
    for (file, text) in [
        ("Animation.json", ANIMATION),
        ("spritemap1.json", SPRITEMAP),
        ("spritemap1.png", ""),
    ] {
        game.write(&format!("skin/gameplay/characters/bf/art/{file}"), text);
    }
    let dir = game.root.join("mods/skin/gameplay/characters/bf/art");
    let files = game.mods().resolve_atlas("gameplay/characters/bf/art");
    assert_eq!(files, Some(AtlasFiles::from(dir)));
}

#[test]
fn a_mod_changes_a_character_by_patching_its_asset_path() {
    let game = game_with_bf("asset-path");
    game.write(
        "neon/_merge/gameplay/characters/bf/bf.json",
        r#"[{"op": "replace", "path": "/assetPath", "value": "gameplay/characters/neon"}]"#,
    );
    for (file, text) in [
        ("Animation.json", ANIMATION),
        ("spritemap1.json", SPRITEMAP),
        ("spritemap1.png", ""),
    ] {
        game.write(&format!("neon/gameplay/characters/neon/{file}"), text);
    }
    assert_eq!(
        bf_images(&game),
        ["neon/gameplay/characters/neon/spritemap1.png"]
    );
}

#[test]
fn songs_stages_and_note_skins_can_be_patched() {
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets");
    let game = Game::new("others", &[]);
    let patch = |rel: &str, patch: Value| {
        game.write(&format!("mix/_merge/gameplay/{rel}"), &patch.to_string());
    };
    patch(
        "songs/bopeebo/chart/meta.json",
        json!([{"op": "replace", "path": "/base/characters/players/0", "value": "pico-playable"}]),
    );
    patch(
        "songs/bopeebo/chart/events.json",
        json!([{"op": "replace", "path": "", "value": [{"t": 5.0, "e": "MyEvent", "v": {}}]}]),
    );
    patch(
        "stages/mainStage/mainStage.json",
        json!([{"op": "replace", "path": "/name", "value": "Patched"}]),
    );
    patch(
        "noteskins/funkin/funkin.json",
        json!([{"op": "replace", "path": "/gameplay/notes/path", "value": "neon.png"}]),
    );
    let mods = ModRegistry::discover(assets, game.root.join("mods"));

    let chart = load_song_chart_in(&mods, "bopeebo", "normal", "default").unwrap();
    assert_eq!(chart.characters.players, ["pico-playable"]);
    assert_eq!(chart.events.len(), 1);
    let (stage, _) = begin_stage_load(&mods, "mainStage").unwrap();
    assert_eq!(stage.name, "Patched");
    let skin = NoteStyle::load_in(&mods, "funkin").unwrap();
    assert_eq!(skin.notes_path, "neon.png");
}

#[test]
fn rejected_and_read_only_patches_preserve_chart_bytes() {
    let raw = "{ \"z\": [1, 2], \"a\": 1 }\n";
    let game = Game::new("unchanged", &[("game/gameplay/data.json", raw)]);
    for patch in [
        json!([]),
        json!(42),
        json!(null),
        json!([{"op":"replace","path":"/a","value":2},{"path":"/z"}]),
        json!([{"op":"test","path":"/a","value":1}]),
        json!([{"op":"move","from":"/a","path":"$.missing[*]"}]),
        json!([{"op":"test","path":"$.missing[*]","value":2},{"op":"remove","path":"/a"}]),
        json!([{"op":"test","path":"/a"},{"op":"remove","path":"/a"}]),
        json!([{"op":"move","from":"/z","path":"/z/0"}]),
    ] {
        game.write("skin/_merge/gameplay/data.json", &patch.to_string());
        assert_eq!(
            game.mods().read_data_file(&[DATA]).unwrap().text,
            raw,
            "{patch}"
        );
    }
}

#[test]
fn a_failed_patch_undoes_root_array_and_wildcard_edits_in_reverse_order() {
    let base = json!({"rows":[{"a":[1,2]},{"a":[3]}],"name":"old"});
    let patches = json!([
        [{"op":"replace","path":"/name","value":"kept"}],
        [],
        [{"op":"add","path":"/rows/0/a/-","value":9},
         {"op":"move","from":"/rows/1","path":"/rows/0"},
         {"op":"copy","from":"/rows/1","path":"/name"},
         {"op":"remove","path":"$.rows[*].a[*]"},
         {"op":"replace","path":"","value":{"new":1}},
         {"op":"remove","path":"/missing"}],
        [{"op":"remove","path":"/name"},{"path":"/invalid"}],
        [{"op":"move","from":"/name","path":"/rows/42"}],
        [{"op":"test","path":"$.absent[*]","value":2,"inverse":true},
         {"op":"add","path":"/ok","value":true}]
    ]);
    let mut expected = base.clone();
    expected["name"] = json!("kept");
    expected["ok"] = json!(true);
    assert_eq!(patched("undo", &base, &patches), expected);
}

#[test]
fn wildcard_edits_are_atomic_and_insert_at_original_indices() {
    let base = json!({"rows":[{},{"x":2}],"items":[1,2]});
    let patch = json!([
        [{"op":"remove","path":"$.rows[*].x"}],
        [{"op":"add","path":"$.items[*]","value":0}]
    ]);
    assert_eq!(
        patched("partial", &base, &patch),
        json!({"rows":[{},{"x":2}],"items":[0,1,0,2]})
    );
}

#[test]
fn independent_patches_keep_unrelated_chart_data_in_place() {
    let mut chart = json!({"easy":[{"t":0}],"hard":[{"t":10}]});
    let hard = chart["hard"].as_array().unwrap().as_ptr();
    let patches = json!([
        [{"op":"replace","path":"/easy/0/t","value":1}],
        [{"op":"remove","path":"/missing"}],
        [{"op":"replace","path":"/easy/0/t","value":2}]
    ]);
    let (changed, errors) = crate::mods::apply_json_patch(&mut chart, &patches).unwrap();
    assert!(changed);
    assert_eq!(errors.len(), 1);
    assert_eq!(chart["easy"][0]["t"], 2);
    assert_eq!(chart["hard"].as_array().unwrap().as_ptr(), hard);
}

#[test]
fn a_patch_can_escape_names_replace_the_root_and_refuses_bad_indices() {
    let base = json!({"a/b": 1, "m~n": 2, "~1": 3, "list": [10, 20]});
    let patch = json!([
        {"op": "replace", "path": "/a~1b", "value": "slash"},
        {"op": "replace", "path": "/m~0n", "value": "tilde"},
        {"op": "remove", "path": "/~01"},
        {"op": "add", "path": "/list/2", "value": 30},
    ]);
    assert_eq!(
        patched("escapes", &base, &patch),
        json!({"a/b": "slash", "m~n": "tilde", "list": [10, 20, 30]})
    );
    let root = json!([
        {"op": "replace", "path": "", "value": {"new": [1]}},
        {"op": "add", "path": "/new/0", "value": 0},
    ]);
    assert_eq!(patched("root", &base, &root), json!({"new": [0, 1]}));
    for (op, path) in [
        ("add", "/list/3"),
        ("add", "/list/-1"),
        ("add", "/list/x"),
        ("remove", "/list/2"),
        ("remove", "/list/-"),
        ("replace", "/list/9"),
        ("add", "/list/18446744073709551616"),
    ] {
        let patch = json!([
            {"op": "remove", "path": "/m~0n"},
            {"op": op, "path": path, "value": 0},
        ]);
        assert_eq!(patched("indices", &base, &patch), base, "{op} {path}");
    }
}

#[test]
fn mods_patch_in_priority_order_and_edits_show_when_read_again() {
    let raw = r#"{"steps": []}"#;
    let game = Game::new("order", &[("game/gameplay/data.json", raw)]);
    let step = |name: &str| format!(r#"[{{"op": "add", "path": "/steps/-", "value": "{name}"}}]"#);
    for (name, priority) in [("a_last", 30), ("m_first", 10), ("z_middle", 20)] {
        let toml = format!("id = \"{name}\"\nname = \"{name}\"\npriority = {priority}\n");
        game.write(&format!("{name}/mod.toml"), &toml);
        game.write(&format!("{name}/_merge/{DATA}"), &step(name));
    }
    // The `_append` of a mod goes after its own patch, here replacing the field, and before the
    // patches of the later mods.
    game.write(
        &format!("m_first/_append/{DATA}"),
        r#"{"steps": ["added"]}"#,
    );
    let mods = game.mods();
    let read =
        || -> Value { serde_json::from_str(&mods.read_data_file(&[DATA]).unwrap().text).unwrap() };
    let expected = json!({"steps": ["added", "z_middle", "a_last"]});
    assert_eq!(read(), expected);
    assert_eq!(
        read(),
        expected,
        "reading does not add to what was read before"
    );

    game.write(&format!("z_middle/_merge/{DATA}"), &step("edited"));
    assert_eq!(read(), json!({"steps": ["added", "edited", "a_last"]}));
    let on_disk = fs::read_to_string(game.root.join("game").join(DATA)).unwrap();
    assert_eq!(on_disk, raw, "the game's file is never written");
}
