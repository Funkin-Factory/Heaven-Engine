//! Loading of a character's animations from its JSON and atlases.

use std::fs;
use std::path::{Path, PathBuf};

use bevy::prelude::*;

use crate::mods::ModRegistry;
use crate::play::characters::behavior::ClipVisual;
use crate::play::characters::{CharacterRole, LoadedCharacter, load_single_character};
use crate::play::stage::schema::StageCharacterSlot;

/// An Animate atlas of one 10x10 sprite whose main timeline has `label` over `duration` frames.
fn write_atlas(dir: &Path, label: &str, duration: usize) {
    fs::create_dir_all(dir).expect("create atlas dir");
    let animation = format!(
        r#"{{"AN": {{"N": "t", "SN": "t", "TL": {{"L": [
            {{"LN": "labels", "FR": [{{"N": "{label}", "I": 0, "DU": {duration}, "E": []}}]}},
            {{"LN": "art", "FR": [{{"I": 0, "DU": {duration}, "E": [
                {{"ASI": {{"N": "sq", "MX": [1, 0, 0, 1, 0, 0]}}}}
            ]}}]}}
        ]}}}}, "MD": {{"FRT": 24}}}}"#
    );
    fs::write(dir.join("Animation.json"), animation).expect("write animation");
    fs::write(
        dir.join("spritemap1.json"),
        r#"{"ATLAS": {"SPRITES": [{"SPRITE": {"name": "sq", "x": 0, "y": 0, "w": 10, "h": 10, "rotated": false}}]},
            "meta": {"size": {"w": 10, "h": 10}}}"#,
    )
    .expect("write spritemap");
    fs::write(dir.join("spritemap1.png"), b"").expect("write image");
}

fn load(root: PathBuf, id: &str) -> LoadedCharacter {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<TextureAtlasLayout>();
    let asset_server = app.world().resource::<AssetServer>().clone();
    let mut mods = ModRegistry::default();
    mods.assets_dir = root;
    load_single_character(
        &mods,
        id,
        CharacterRole::Player,
        StageCharacterSlot::default(),
        &asset_server,
        &mut Assets::<TextureAtlasLayout>::default(),
        &mut Assets::<Image>::default(),
    )
    .expect("the character loads")
}

/// flixel-animate looks a frame label up in every atlas merged into the sprite, so an animation
/// can leave its atlas out when another animation names it (QT: Rewired's Pico and his dance).
#[test]
fn a_frame_label_is_searched_in_the_other_atlases_of_the_character() {
    let root = std::env::temp_dir().join(format!("heaven_char_atlases_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let dir = root.join("gameplay/characters/duo");
    write_atlas(&dir.join("basic"), "Idle", 3);
    write_atlas(&dir.join("extra"), "dance", 5);
    fs::write(
        dir.join("duo.json"),
        r#"{"renderType": "multianimateatlas", "assetPath": "gameplay/characters/duo/basic",
            "startingAnimation": "idle", "animations": [
                {"name": "idle", "prefix": "Idle"},
                {"name": "dance-alt", "prefix": "dance", "frameIndices": [0, 1]},
                {"name": "lost", "prefix": "nowhere"},
                {"name": "intro", "prefix": "dance", "assetPath": "gameplay/characters/duo/extra"}
            ]}"#,
    )
    .expect("write character");

    let loaded = load(root.clone(), "duo");
    let clip = |name: &str| match loaded.clips.get(name) {
        Some(ClipVisual::Composite {
            source_idx, clip, ..
        }) => Some((*source_idx, clip.frames.len())),
        _ => None,
    };
    let (basic, frames) = clip("idle").expect("idle is in its own atlas");
    assert_eq!(frames, 3);
    let (extra, frames) = clip("intro").expect("intro names its atlas");
    assert_eq!(frames, 5);
    assert_ne!(basic, extra);
    assert_eq!(clip("dance-alt"), Some((extra, 2)));
    // A label no atlas has still adds nothing.
    assert_eq!(clip("lost"), None);
    assert!(!loaded.controller.has_animation("lost"));
    assert_eq!(loaded.sources.len(), 2);
    let _ = fs::remove_dir_all(&root);
}
