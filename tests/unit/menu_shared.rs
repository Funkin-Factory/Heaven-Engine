use crate::play::scene::PlayState;
use crate::play::types::{PlayPhase, PlayStateParams};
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
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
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
    let system = world.register_system(clear_unused_glyph_atlases);

    // Frames inside PlayState keep the atlases.
    world.run_system(system).expect("system runs");
    world.run_system(system).expect("system runs");
    assert_eq!(world.resource::<FontAtlasSet>().len(), 1);

    // The next song starts to load without going through a menu.
    let mut play = PlayState::new(PlayStateParams::default());
    play.phase = PlayPhase::Playing;
    world.insert_resource(play);
    world.run_system(system).expect("system runs");
    assert_eq!(world.resource::<FontAtlasSet>().len(), 1);
    world.resource_mut::<PlayState>().enter_loading_phase();
    world.run_system(system).expect("system runs");
    assert!(world.resource::<FontAtlasSet>().is_empty());
    // Once: the texts drawn while it loads keep theirs.
    world.resource_mut::<FontAtlasSet>().insert(key, Vec::new());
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
fn back_on_the_title_quits_only_once_the_screen_is_not_fading() {
    use crate::input::Controls;
    use crate::ui::title::{TitleState, tick_title_system};
    use bevy::app::AppExit;
    use bevy::prelude::*;

    let quits = |shared: MenuSharedState| {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<TextureAtlasLayout>()
            .init_resource::<crate::utils::alphabet::AlphabetFontCache>()
            .init_resource::<Controls>()
            .insert_resource(crate::mods::ModRegistry::default())
            .insert_resource(AppScene {
                current: ActiveScene::Title,
                ..AppScene::default()
            })
            .insert_resource(shared)
            .insert_resource(TitleState {
                active: true,
                started_intro: true,
                ..TitleState::default()
            })
            .add_systems(Update, tick_title_system);
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::Escape);
        app.insert_resource(keys);
        app.update();
        !app.world().resource::<Messages<AppExit>>().is_empty()
    };

    assert!(quits(MenuSharedState::default()));
    let mut fading_out = MenuSharedState::default();
    fading_out.transition_to(ActiveScene::Title, 0.1);
    assert!(!quits(fading_out));
    let mut fading_in = MenuSharedState::default();
    fading_in.pending_fade_in_black = true;
    assert!(!quits(fading_in));
}
