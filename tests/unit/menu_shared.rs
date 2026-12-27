use crate::ui::menu_shared::*;

#[test]
fn trim_process_heap_is_safe_and_handles_repeated_calls() {
    let big = vec![42_u8; 4 * 1024 * 1024];
    assert_eq!(big.len(), 4 * 1024 * 1024);
    drop(big);
    let first = trim_process_heap();
    let second = trim_process_heap();
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    let _ = (first, second);
    #[cfg(target_os = "windows")]
    assert!(first && second);
    #[cfg(not(any(all(target_os = "linux", target_env = "gnu"), target_os = "windows")))]
    assert!(!first && !second);
}

#[test]
fn left_play_scene_only_fires_on_the_play_exit_frame() {
    use ActiveScene::{MainMenu, Play, Title};
    assert!(left_play_scene(Some(Play), MainMenu));
    assert!(left_play_scene(Some(Play), Title));
    assert!(!left_play_scene(None, MainMenu));
    assert!(!left_play_scene(Some(Play), Play));
    assert!(!left_play_scene(Some(MainMenu), Play));
    assert!(!left_play_scene(Some(MainMenu), MainMenu));
}

#[test]
fn glyph_atlases_are_dropped_and_text_relaid_out_when_leaving_play() {
    use bevy::prelude::*;
    use bevy::text::{FontAtlas, FontAtlasKey, FontAtlasSet, FontHinting, FontSmoothing};

    let mut world = World::new();
    world.insert_resource(AppScene {
        current: ActiveScene::Play,
        ..AppScene::default()
    });
    let mut images = Assets::<Image>::default();
    let mut atlases = FontAtlasSet::default();
    let key = FontAtlasKey {
        id: 0,
        index: 0,
        font_size_bits: 24.0_f32.to_bits(),
        variations_hash: 0,
        hinting: FontHinting::default(),
        font_smoothing: FontSmoothing::default(),
    };
    atlases.insert(
        key,
        vec![FontAtlas::new(
            &mut images,
            UVec2::splat(64),
            FontSmoothing::default(),
        )],
    );
    world.insert_resource(atlases);
    let text = world.spawn(TextLayout::default()).id();
    let system = world.register_system(clear_glyph_atlases_on_play_exit);

    // Frames inside PlayState keep the atlases.
    world.run_system(system).expect("system runs");
    world.run_system(system).expect("system runs");
    assert_eq!(world.resource::<FontAtlasSet>().len(), 1);

    world.clear_trackers();
    let before = world
        .entity(text)
        .get_ref::<TextLayout>()
        .expect("layout")
        .last_changed();
    world.resource_mut::<AppScene>().current = ActiveScene::MainMenu;
    world.increment_change_tick();
    world.run_system(system).expect("system runs");
    assert!(
        world.resource::<FontAtlasSet>().is_empty(),
        "atlases must be dropped when leaving PlayState"
    );
    let after = world
        .entity(text)
        .get_ref::<TextLayout>()
        .expect("layout")
        .last_changed();
    assert_ne!(before, after, "text must be laid out again");

    // Later menu frames do not clear again.
    world.resource_mut::<FontAtlasSet>().insert(key, Vec::new());
    world.run_system(system).expect("system runs");
    assert_eq!(world.resource::<FontAtlasSet>().len(), 1);
}

#[test]
fn compute_letterbox_viewport_preserves_16_by_9_aspect_ratio() {
    use bevy::math::UVec2;

    // Exact 16:9 fills the entire window with zero bars.
    assert_eq!(
        compute_letterbox_viewport(1920, 1080),
        (UVec2::ZERO, UVec2::new(1920, 1080))
    );
    // Ultrawide 21:9 (2560x1080) centers a 1920x1080 viewport with side bars.
    assert_eq!(
        compute_letterbox_viewport(2560, 1080),
        (UVec2::new(320, 0), UVec2::new(1920, 1080))
    );
    // 4:3 (1280x960) centers a 1280x720 viewport with top/bottom bars.
    assert_eq!(
        compute_letterbox_viewport(1280, 960),
        (UVec2::new(0, 120), UVec2::new(1280, 720))
    );
    assert_eq!(compute_letterbox_viewport(0, 0), (UVec2::ZERO, UVec2::ONE));
}
