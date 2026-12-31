//! What mod scripts put on the menus: sprites, texts and sounds, the locked and NEW songs of
//! Freeplay, the title's sprites and videos, the credits, and the calls that go with them. Every
//! API is checked in both backends.

use std::sync::Arc;

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use bevy::sprite::Anchor;
use bevy::text::TextBounds;

use crate::audio::{PcmSfxAudio, PcmSfxCache};
use crate::core::audio::backend::AudioSource;
use crate::input::Controls;
use crate::mods::{ModRegistry, ModStore};
use crate::play::playlist::PlayStatePlaylist;
use crate::play::scene::PlayState;
use crate::play::shaders::systems::PropCamera;
use crate::play::stage::sync::{DynamicScriptProp, DynamicScriptText};
use crate::play::types::{CameraShake, PlayStateParams};
use crate::scripting::api::{
    CreditsEntry, ScriptCommand, ScriptPlayerInfo, ScriptStateSnapshot, ShakeCamera, TitleSprite,
};
use crate::scripting::events::{HookKind, ScriptEvent};
use crate::scripting::{ScriptHost, ScriptSource};
use crate::ui::attract::{attract_playlist, dial_amount, dial_pixels, step_hold};
use crate::ui::credits::layout_credits;
use crate::ui::freeplay::vslice::{icon_transition_frame, locked_text_color, step_icon_transition};
use crate::ui::menu_scripts::MenuScriptLook;
use crate::ui::menu_stage::{MenuStage, draw_menu_props, draw_menu_texts};

use super::scripting_runtime_apis::run_create;

/// The same body as a Rhai and a Lua `on_create`.
fn both(body: &str) -> [(&'static str, String); 2] {
    let lua = body.replace(';', "").replace('[', "{").replace(']', "}");
    [
        ("rhai", format!("fn on_create() {{\n{body}\n}}\n")),
        ("lua", format!("function on_create()\n{lua}\nend\n")),
    ]
}

fn base_registry() -> ModRegistry {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    ModRegistry::discover(dir.join("assets"), dir.join("no-mods"))
}

/// Runs `cmds` on the menu stage of a bare app and draws them.
fn menu_app(cmds: Vec<ScriptCommand>) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Font>()
        .init_asset::<Image>()
        .init_asset::<TextureAtlasLayout>()
        .init_asset::<AudioSource>()
        .init_asset::<PcmSfxAudio>()
        .init_resource::<PcmSfxCache>()
        .init_resource::<Controls>()
        .init_resource::<ButtonInput<KeyCode>>()
        .insert_resource(base_registry());
    app.world_mut()
        .run_system_once(
            move |mut commands: Commands, mods: Res<ModRegistry>, mut stage: MenuStage| {
                stage.apply(&mut commands, &mods, cmds.clone());
            },
        )
        .expect("commands run");
    draw(&mut app);
    app
}

fn draw(app: &mut App) {
    app.world_mut()
        .run_system_once(draw_menu_props)
        .expect("props draw");
    app.world_mut()
        .run_system_once(draw_menu_texts)
        .expect("texts draw");
}

#[test]
fn menu_sprites_and_texts_are_placed_in_screen_pixels() {
    let body = r##"
    spawn_hud_sprite("arrow", "ui/title/newgrounds-logo", 100, 50, 44);
    spawn_hud_text("hint", "Press", 640, 11, 45, 28, "#FFFFFF", "top_center");
    set_text_width("hint", 300);
    text_shadow("hint", false);
"##;
    for (ext, code) in both(body) {
        let cmds = run_create(ext, &code, ScriptStateSnapshot::default());
        let mut app = menu_app(cmds);

        let world = app.world_mut();
        let mut props = world.query::<(&DynamicScriptProp, &Transform, &Visibility)>();
        let (prop, transform, visibility) = props.single(world).expect("one sprite");
        assert_eq!(prop.id, "arrow", "{ext}");
        assert!(!prop.hud, "{ext}: menus have one camera");
        assert!((transform.translation.z - 44.0).abs() < 0.1, "{ext}");
        assert_ne!(*visibility, Visibility::Hidden, "{ext}");

        let mut texts = world.query::<(
            &DynamicScriptText,
            &Transform,
            &TextBounds,
            &TextLayout,
            &Anchor,
            Has<bevy::sprite::Text2dShadow>,
        )>();
        let (text, transform, bounds, layout, anchor, shadow) =
            texts.single(world).expect("one text");
        assert!(!shadow, "{ext}: text_shadow(id, false)");
        assert_eq!(text.id, "hint", "{ext}");
        // The top centre of the text is 11 px under the top of the screen.
        assert_eq!(transform.translation, Vec3::new(0.0, 349.0, 45.0), "{ext}");
        assert_eq!(bounds.width, Some(300.0), "{ext}");
        assert_eq!(layout.justify, Justify::Center, "{ext}");
        assert_eq!(*anchor, Anchor::TOP_CENTER, "{ext}");
    }
}

#[test]
fn the_menu_stage_tells_scripts_what_is_there_and_which_keys_are_down() {
    let body = r##"
    spawn_hud_sprite("arrow", "ui/title/newgrounds-logo", 100, 50, 44);
    spawn_hud_text("hint", "Press", 640, 11, 45, 28, "#FFFFFF", "center");
"##;
    let [(ext, code), _] = both(body);
    let cmds = run_create(ext, &code, ScriptStateSnapshot::default());
    let mut app = menu_app(cmds);
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Enter);
    let snapshot = app
        .world_mut()
        .run_system_once(|stage: MenuStage| stage.snapshot())
        .expect("snapshot");
    assert_eq!(snapshot.prop_positions.get("arrow"), Some(&[100.0, 50.0]));
    assert_eq!(
        snapshot.texts.get("hint").map(String::as_str),
        Some("Press")
    );
    assert!(snapshot.ctrls_hit.iter().any(|name| name == "ACCEPT"));
}

#[test]
fn menu_calls_reach_the_menu_look() {
    let body = r#"
    set_freeplay_new("Lo-Fight", true);
    set_freeplay_new("lo-fight", false, "erect");
    set_intro_texts([["the bomb", "literally"]]);
    set_title_logo("ui/logo", -100, -10);
    set_title_dancer("ui/dancer", 740, 45, "dance");
    add_attract_video("videos/trailer.mp4");
    add_attract_video("videos/trailer.mp4");
    add_credits_entry("Artists", ["One", "Two"]);
    add_credits_entry("Artists", ["One", "Two"]);
    set_menu_input(false);
"#;
    for (ext, code) in both(body) {
        let mut look = MenuScriptLook::default();
        for cmd in run_create(ext, &code, ScriptStateSnapshot::default()) {
            assert!(look.apply(&cmd), "{ext}: {cmd:?}");
        }
        assert!(look.is_freeplay_new("lo-fight", "hard"), "{ext}");
        assert!(!look.is_freeplay_new("lo-fight", "erect"), "{ext}");
        assert!(!look.is_freeplay_new("overhead", "hard"), "{ext}");
        assert_eq!(
            look.only_intro_texts,
            [["the bomb".to_string(), "literally".to_string()]],
            "{ext}"
        );
        let logo = TitleSprite {
            path: "ui/logo".to_string(),
            pos: Some([-100.0, -10.0]),
            prefix: None,
        };
        assert_eq!(look.title_logo, Some(logo), "{ext}");
        let dancer = look.title_dancer.as_ref().and_then(|d| d.prefix.as_deref());
        assert_eq!(dancer, Some("dance"), "{ext}");
        assert_eq!(look.attract_videos, ["videos/trailer.mp4"], "{ext}");
        assert_eq!(look.credits_entries.len(), 1, "{ext}");
        assert!(look.is_input_held(), "{ext}");
    }
}

#[test]
fn an_empty_path_gives_the_title_its_own_sprites_back() {
    for (ext, code) in both("set_title_logo(\"\");\nset_title_dancer(\"\");") {
        let cmds = run_create(ext, &code, ScriptStateSnapshot::default());
        assert!(
            matches!(
                cmds.as_slice(),
                [
                    ScriptCommand::SetTitleLogo(None),
                    ScriptCommand::SetTitleDancer(None)
                ]
            ),
            "{ext}: {cmds:?}"
        );
    }
}

#[test]
fn scripts_read_favorites_keys_and_sound_positions() {
    let body = r#"
    log(`${is_favorite("My-Song")} ${is_favorite("milf")}`);
    log(control_key("freeplay_left"));
    log(control_key("nothing"));
    log("" + snd_position("voice"));
    log("" + snd_position("none"));
"#;
    let lua = r#"
    log(tostring(is_favorite("My-Song")) .. " " .. tostring(is_favorite("milf")))
    log(control_key("freeplay_left"))
    log(control_key("nothing"))
    log(snd_position("voice"))
    log(snd_position("none"))
"#;
    for (ext, code) in [
        ("rhai", format!("fn on_create() {{{body}}}")),
        ("lua", format!("function on_create() {lua} end")),
    ] {
        let mods = ModRegistry::default();
        let mut host = ScriptHost::with_default_backends();
        host.load_source(ext, ScriptSource::inline("info", "info", &code))
            .expect("script loads");
        host.set_player_info(Arc::new(ScriptPlayerInfo {
            favorites: vec!["my-song".to_string()],
            control_keys: [("FREEPLAY_LEFT".to_string(), "Q".to_string())].into(),
        }));
        let mut snapshot = ScriptStateSnapshot::default();
        snapshot
            .sound_positions_ms
            .insert("voice".to_string(), 1500.0);
        let mut store = ModStore::default();
        let mut ctx = host.make_context(snapshot, &mods, &mut store);
        let mut ev = ScriptEvent::new(HookKind::Create);
        host.dispatch(&HookKind::Create, &mut ev, &mut ctx);
        let ctx = host.finalize_context(ctx, &mut store);
        assert!(host.runtime_errors.is_empty(), "{:?}", host.runtime_errors);
        let logged: Vec<String> = ctx
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                ScriptCommand::Log { message, .. } => Some(message.clone()),
                _ => None,
            })
            .collect();
        let [favorites, key, no_key, position, stopped] = logged.as_slice() else {
            panic!("{ext}: {logged:?}");
        };
        assert_eq!(favorites, "true false", "{ext}");
        assert_eq!(key, "Q", "{ext}");
        assert_eq!(no_key, "", "{ext}");
        assert_eq!(position.parse::<f64>().ok(), Some(1500.0), "{ext}");
        assert_eq!(stopped.parse::<f64>().ok(), Some(0.0), "{ext}");
    }
}

#[test]
fn a_script_can_answer_a_locked_song_itself() {
    let rhai = "fn on_freeplay_locked(e) { if e.song == \"my-song\" { e.cancel(); } }";
    let lua = "function on_freeplay_locked(e) if e.song == \"my-song\" then e:cancel() end end";
    for (ext, code) in [("rhai", rhai), ("lua", lua)] {
        let mods = ModRegistry::default();
        let mut host = ScriptHost::with_default_backends();
        host.load_source(ext, ScriptSource::inline("locked", "locked", code))
            .expect("script loads");
        for (song, canceled) in [("my-song", true), ("tutorial", false)] {
            let mut store = ModStore::default();
            let mut ctx = host.make_context(ScriptStateSnapshot::default(), &mods, &mut store);
            let mut ev = ScriptEvent::new(HookKind::FreeplayLocked).with_field("song", song);
            host.dispatch(&HookKind::FreeplayLocked, &mut ev, &mut ctx);
            assert_eq!(ev.canceled, canceled, "{ext}: {song}");
        }
    }
}

#[test]
fn a_capsule_icon_plays_its_transition_and_rewinds_it() {
    let (transition, idle) = ([10, 11, 12], [20, 21]);
    let frame = |s: f32| icon_transition_frame(&transition, &idle, s);
    assert_eq!(frame(0.0), Some(10));
    assert_eq!(frame(0.25), Some(12));
    assert_eq!(frame(0.35), Some(20));
    assert_eq!(frame(0.55), Some(20));
    // Without an idle it stays on the last frame.
    assert_eq!(icon_transition_frame(&transition, &[], 9.0), Some(12));

    // Leaving it after a long time starts from the end of the transition.
    let selected_s = step_icon_transition(9.9, 3, true, 0.1);
    assert!((selected_s - 10.0).abs() < 1e-5);
    let leaving_s = step_icon_transition(selected_s, 3, false, 0.1);
    assert!((leaving_s - 0.2).abs() < 1e-5);
    assert!(step_icon_transition(leaving_s, 3, false, 5.0).abs() < 1e-5);
}

#[test]
fn a_locked_title_is_a_dark_gray() {
    let color = locked_text_color(Color::srgba(0.0, 0.8, 1.0, 0.5)).to_srgba();
    assert_eq!(color.red, color.green);
    assert_eq!(color.green, color.blue);
    assert!(color.red < 0.3, "{color:?}");
    assert_eq!(color.alpha, 0.5);
}

#[test]
fn script_videos_play_before_the_games_own() {
    let own = ["videos/trailer.mp4".to_string()];
    let list = attract_playlist(&own);
    assert_eq!(list.first(), Some(&"videos/trailer.mp4"));
    assert_eq!(list.len(), 4);
    let mods = base_registry();
    for path in attract_playlist(&[]) {
        assert!(mods.file_exists(path), "{path}");
    }
}

#[test]
fn a_held_key_fills_the_skip_dial_in_a_second_and_a_half() {
    let mut hold_s = 0.0;
    for _ in 0..60 {
        hold_s = step_hold(hold_s, true, 1.0 / 60.0);
    }
    assert!(dial_amount(hold_s) < 0.75);
    hold_s = step_hold(hold_s, true, 0.5);
    assert!(dial_amount(hold_s) >= 1.0);
    assert!(step_hold(hold_s, false, 0.1) < hold_s);

    // The ring fills clockwise from the top; its centre is always empty.
    let alpha = |pixels: &[u8], x: usize, y: usize| pixels[(y * 80 + x) * 4 + 3];
    let half = dial_pixels(0.5);
    assert_eq!(alpha(&half, 70, 40), 255);
    assert_eq!(alpha(&half, 10, 40), 0);
    assert_eq!(alpha(&dial_pixels(1.0), 10, 40), 255);
    assert_eq!(alpha(&dial_pixels(1.0), 40, 40), 0);
}

#[test]
fn credits_put_script_entries_first_and_wrap_long_lines() {
    let entry = CreditsEntry {
        header: "Artists".to_string(),
        lines: vec!["One".to_string(), "word ".repeat(20)],
    };
    let lines = layout_credits(&[entry]);
    let at = |i: usize| (lines[i].text.lines().count(), lines[i].y_px);
    assert!(lines[0].is_header);
    assert_eq!(at(0), (1, 0.0));
    assert_eq!(at(1), (1, 64.0));
    // 51 characters fit in a line.
    assert_eq!(at(2), (2, 88.0));
    // The game's entries follow, 60 px under the last line.
    assert!(lines[3].is_header);
    assert_eq!(lines[3].y_px, 88.0 + 48.0 + 60.0);
    assert!(lines[2].text.lines().all(|line| line.len() <= 51));
}

#[test]
fn overlay_shake_moves_only_the_cutscene_camera() {
    for (ext, code) in both("overlay_shake(0.01, 0.5);") {
        let cmds = run_create(ext, &code, ScriptStateSnapshot::default());
        assert!(
            matches!(
                cmds.as_slice(),
                [ScriptCommand::CameraShake {
                    camera: ShakeCamera::Overlay,
                    ..
                }]
            ),
            "{ext}: {cmds:?}"
        );
        let mut state = PlayState::new(PlayStateParams::default());
        for cmd in &cmds {
            state.apply_state_script_command(cmd, &mut PlayStatePlaylist::default());
        }
        state.advance_tweens(1.0 / 60.0);
        assert_ne!(state.camera.overlay_shake.offset, [0.0, 0.0], "{ext}");
        assert_eq!(state.camera.shake, CameraShake::default(), "{ext}");
        assert_eq!(state.camera.hud_shake, CameraShake::default(), "{ext}");
        state.advance_tweens(1.0);
        assert_eq!(state.camera.overlay_shake.offset, [0.0, 0.0], "{ext}");
    }
}

#[test]
fn a_blended_prop_belongs_to_the_camera_that_draws_it() {
    let hud = |hud| DynamicScriptProp {
        id: String::new(),
        hud,
    };
    let mut vis = super::stage_blend_post::overlay_prop(0.0, true);
    assert_eq!(PropCamera::of(&vis, None), PropCamera::Stage);
    assert_eq!(PropCamera::of(&vis, Some(&hud(false))), PropCamera::Stage);
    assert_eq!(PropCamera::of(&vis, Some(&hud(true))), PropCamera::Hud);
    vis.overlay = true;
    assert_eq!(PropCamera::of(&vis, Some(&hud(true))), PropCamera::Overlay);
}

#[test]
fn a_title_popup_owns_accept_and_back_until_released() {
    use crate::ui::menu_shared::{AppScene, MenuSharedState};
    use crate::ui::title::{TitleState, tick_title_system};
    use bevy::app::AppExit;
    for key in [KeyCode::Escape, KeyCode::Enter] {
        let mut app = menu_app(vec![]);
        app.init_resource::<crate::utils::alphabet::AlphabetFontCache>()
            .init_resource::<MenuScriptLook>()
            .init_resource::<AppScene>()
            .init_resource::<MenuSharedState>()
            .insert_resource(TitleState {
                active: true,
                started_intro: true,
                ..default()
            })
            .add_systems(Update, tick_title_system);
        for enabled in [false, true] {
            app.world_mut()
                .resource_mut::<MenuScriptLook>()
                .apply(&ScriptCommand::SetMenuInput(enabled));
            let mut keys = ButtonInput::default();
            keys.press(key);
            app.insert_resource(keys);
            app.update();
            assert_eq!(
                !app.world().resource::<Messages<AppExit>>().is_empty(),
                enabled && key == KeyCode::Escape
            );
            assert_eq!(
                app.world().resource::<TitleState>().skipped_intro,
                enabled && key == KeyCode::Enter
            );
            assert!(
                app.world()
                    .resource::<ButtonInput<KeyCode>>()
                    .just_pressed(key)
            );
        }
    }
}

#[test]
fn global_timers_survive_navigation_but_screen_tweens_stop() {
    use crate::ui::main_menu::MainMenuState;
    use crate::ui::menu_scripts::{
        MenuScriptRuntime, close_menu_script_screen, tick_menu_scripts_system,
    };
    use crate::ui::menu_shared::{ActiveScene, AppScene, MenuSharedState};
    let mut host = ScriptHost::with_default_backends();
    host.load_source(
        "lua",
        ScriptSource::inline(
            "screen",
            "screen",
            r##"
        function on_state_change_end(e)
            if e.state == "title" then
                after(0.05, "short")
                after(0.3, "global_timer")
                spawn_hud_text("hint", "Test", 50, 50, 45, 28, "#FFFFFF", "center")
                tween("txt:hint", "alpha", 0, 0.5, "linear", "late")
            end
        end
        function short() set_window_title("ready") end
        function global_timer() set_window_title("global") end
        function late() set_window_title("stale") end
    "##,
        ),
    )
    .unwrap();
    let mut app = menu_app(vec![]);
    app.insert_resource(MenuScriptRuntime::with_host(host))
        .init_resource::<AppScene>()
        .init_resource::<MenuScriptLook>()
        .init_resource::<MainMenuState>()
        .init_resource::<MenuSharedState>()
        .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_millis(100),
        ))
        .add_systems(
            Update,
            (close_menu_script_screen, tick_menu_scripts_system).chain(),
        );
    app.update();
    app.update();
    assert_eq!(
        app.world()
            .resource::<MenuScriptLook>()
            .window_title
            .as_deref(),
        Some("ready")
    );
    assert_eq!(
        app.world_mut()
            .resource_mut::<MenuScriptRuntime>()
            .host_mut()
            .unwrap()
            .tweens
            .len(),
        1
    );
    app.world_mut().resource_mut::<AppScene>().current = ActiveScene::Results;
    for _ in 0..8 {
        app.update();
    }
    assert_eq!(
        app.world()
            .resource::<MenuScriptLook>()
            .window_title
            .as_deref(),
        Some("global")
    );
}

#[test]
fn attract_requires_idle_time_and_only_the_bound_accept_skips() {
    use crate::input::Action;
    use crate::ui::attract::AttractState;
    let mut controls = Controls::default();
    controls.bind_keys(Action::Accept, vec![KeyCode::KeyQ]);
    let mut keys = ButtonInput::default();
    let mut attract = AttractState::default();
    for _ in 0..374 {
        assert!(!attract.wait_for_idle(&keys, false, 0.1));
    }
    keys.press(KeyCode::Enter);
    assert!(!AttractState::skip_held(&keys, &controls, false));
    assert!(!attract.wait_for_idle(&keys, false, 0.1));
    keys.reset_all();
    for _ in 0..374 {
        assert!(!attract.wait_for_idle(&keys, false, 0.1));
    }
    assert!(attract.wait_for_idle(&keys, false, 0.1));
    assert!(!attract.wait_for_idle(&keys, true, 0.1));
    keys.press(KeyCode::KeyQ);
    assert!(AttractState::skip_held(&keys, &controls, false));
    assert!(!AttractState::skip_held(&keys, &controls, true));
}
