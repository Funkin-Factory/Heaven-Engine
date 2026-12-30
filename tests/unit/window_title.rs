//! The window title scripts set: its text, how long it lasts and when the window is touched, in
//! both backends.

use std::fs;
use std::path::PathBuf;

use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use crate::mods::{ModRegistry, ModStore};
use crate::play::playlist::PlayStatePlaylist;
use crate::play::plugin::setup::load_and_init_scripts;
use crate::play::scene::PlayState;
use crate::play::types::PlayStateParams;
use crate::scripting::ScriptHost;
use crate::scripting::api::{ScriptCommand, ScriptStateSnapshot};
use crate::scripting::events::{HookKind, ScriptEvent};
use crate::ui::menu_scripts::{MenuFrame, MenuScriptLook, run_menu_hooks};
use crate::ui::window_title::{
    MAX_TITLE_CHARS, engine_title, sync_window_title, title_from_script,
};
use crate::ui::{ActiveScene, AppScene};

/// A song running the global scripts of mods made in a temporary folder.
struct Song {
    dir: PathBuf,
    mods: ModRegistry,
    store: ModStore,
    host: ScriptHost,
    state: PlayState,
    playlist: PlayStatePlaylist,
}

impl Song {
    /// One mod per script; they run in this order.
    fn load(ext: &str, scripts: &[&str]) -> Self {
        let dir = super::temp_path::unique_temp_path("window-title");
        let language = if ext == "lua" { "lua" } else { "rhai" };
        for (i, code) in scripts.iter().enumerate() {
            let root = dir.join("mods").join(format!("mod{i}"));
            fs::create_dir_all(root.join("scripts")).unwrap();
            let manifest = format!("id = \"mod{i}\"\nscripting = \"{language}\"\n");
            fs::write(root.join("mod.toml"), manifest).unwrap();
            fs::write(root.join(format!("scripts/title.{ext}")), code).unwrap();
        }
        fs::create_dir_all(dir.join("assets")).unwrap();
        let mods = ModRegistry::discover(dir.join("assets"), dir.join("mods"));
        let mut song = Self {
            store: ModStore::with_root(&dir),
            host: ScriptHost::with_registry(mods.clone()),
            state: PlayState::new(PlayStateParams::default()),
            playlist: PlayStatePlaylist::default(),
            mods,
            dir,
        };
        song.load_scripts();
        assert_eq!(song.host.script_count(), scripts.len());
        song
    }

    fn load_scripts(&mut self) {
        let _ = load_and_init_scripts(
            &self.mods,
            &mut self.store,
            &mut self.host,
            &mut self.state,
            &mut self.playlist,
            None,
            &[],
        );
    }

    /// Runs `hook` and returns the title the scripts want.
    fn run(&mut self, hook: HookKind) -> Option<&str> {
        let left = self.dispatch(hook);
        assert!(left.is_empty(), "{left:?}");
        self.state.window_title.as_deref()
    }

    /// Runs `hook` and returns what the scripts logged.
    fn logged(&mut self, hook: HookKind) -> Vec<String> {
        self.dispatch(hook)
            .into_iter()
            .map(|cmd| match cmd {
                ScriptCommand::Log { message, .. } => message,
                other => panic!("{other:?}"),
            })
            .collect()
    }

    /// Runs `hook` and returns the commands left for the ECS.
    fn dispatch(&mut self, hook: HookKind) -> Vec<ScriptCommand> {
        let left = self.state.run_script_hooks(
            vec![(hook.clone(), ScriptEvent::new(hook))],
            false,
            0.0,
            &mut self.playlist,
            &mut self.host,
            &self.mods,
            &mut self.store,
        );
        assert!(
            self.host.runtime_errors.is_empty(),
            "{:?}",
            self.host.runtime_errors
        );
        left
    }
}

impl Drop for Song {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_song_title_can_show_live_values_and_a_restart_brings_the_engine_one_back() {
    let rhai = r#"
fn on_update(e) { set_window_title("My mod | Score: " + score().to_int()); }
fn on_step(e) { set_window_title("¡Peligro! 危険 ⚠"); }
fn on_beat(e) { clear_window_title(); }
"#;
    let lua = r#"
function on_update(e) set_window_title("My mod | Score: " .. score()) end
function on_step(e) set_window_title("¡Peligro! 危険 ⚠") end
function on_beat(e) clear_window_title() end
"#;
    for (ext, code) in [("rhai", rhai), ("lua", lua)] {
        let mut song = Song::load(ext, &[code]);
        assert_eq!(song.state.window_title, None, "{ext}");
        for (score, title) in [
            (0.0, "My mod | Score: 0"),
            (350.0, "My mod | Score: 350"),
            (350.0, "My mod | Score: 350"),
        ] {
            song.state.song_score = score;
            assert_eq!(song.run(HookKind::Update), Some(title), "{ext}");
        }
        assert_eq!(
            song.run(HookKind::StepHit),
            Some("¡Peligro! 危険 ⚠"),
            "{ext}"
        );
        assert_eq!(song.run(HookKind::BeatHit), None, "{ext}");
        song.run(HookKind::Update);
        song.state.reset_song();
        assert_eq!(song.state.window_title, None, "{ext}");
    }
}

#[test]
fn scripts_read_the_title_in_use() {
    let first_rhai = r#"
fn on_beat(e) { set_window_title(" One\ntwo "); }
fn on_step(e) { clear_window_title(); }
"#;
    let second_rhai = r#"
fn on_update(e) { log(window_title()); }
fn on_beat(e) { log(window_title()); }
fn on_step(e) { log(window_title()); }
"#;
    let first_lua = r#"
function on_beat(e) set_window_title(" One\ntwo ") end
function on_step(e) clear_window_title() end
"#;
    let second_lua = r#"
function on_update(e) log(window_title()) end
function on_beat(e) log(window_title()) end
function on_step(e) log(window_title()) end
"#;
    for (ext, scripts) in [
        ("rhai", [first_rhai, second_rhai]),
        ("lua", [first_lua, second_lua]),
    ] {
        let mut song = Song::load(ext, &scripts);
        for (hook, title) in [
            (HookKind::Update, engine_title()),
            // Set by the other mod in the same hook, as the window shows it.
            (HookKind::BeatHit, "One two"),
            (HookKind::Update, "One two"),
            (HookKind::StepHit, engine_title()),
        ] {
            assert_eq!(song.logged(hook), [title], "{ext}");
        }
    }
}

#[test]
fn a_restart_keeps_the_title_set_on_load() {
    let rhai = r#"
fn on_create() { set_window_title("My mod"); }
fn on_beat(e) { set_window_title("Beat"); }
fn on_step(e) { clear_window_title(); }
"#;
    let lua = r#"
function on_create() set_window_title("My mod") end
function on_beat(e) set_window_title("Beat") end
function on_step(e) clear_window_title() end
"#;
    for (ext, code) in [("rhai", rhai), ("lua", lua)] {
        let mut song = Song::load(ext, &[code]);
        assert_eq!(song.state.window_title.as_deref(), Some("My mod"), "{ext}");
        assert_eq!(song.run(HookKind::BeatHit), Some("Beat"), "{ext}");
        assert_eq!(song.run(HookKind::StepHit), None, "{ext}");
        // `on_create` does not run again.
        song.state.reset_song();
        assert_eq!(song.state.window_title.as_deref(), Some("My mod"), "{ext}");
    }
}

#[test]
fn reloading_scripts_drops_the_title_of_the_old_ones() {
    let rhai = r#"
fn on_create() { set_window_title("Old"); }
fn on_destroy() { set_window_title("Bye"); }
"#;
    let lua = r#"
function on_create() set_window_title("Old") end
function on_destroy() set_window_title("Bye") end
"#;
    for (ext, code, empty) in [
        ("rhai", rhai, "fn on_create() {}"),
        ("lua", lua, "function on_create() end"),
    ] {
        let mut song = Song::load(ext, &[code]);
        assert_eq!(song.run(HookKind::Destroy), Some("Bye"), "{ext}");
        let script = song.dir.join(format!("mods/mod0/scripts/title.{ext}"));
        fs::write(script, empty).unwrap();
        song.load_scripts();
        assert_eq!(song.state.window_title, None, "{ext}");
        song.state.reset_song();
        assert_eq!(song.state.window_title, None, "{ext}");
    }
}

#[test]
fn the_last_of_two_mods_wins_and_either_can_clear() {
    let rhai = [
        r#"fn on_beat(e) { set_window_title("First"); }"#,
        r#"fn on_beat(e) { set_window_title("Second"); } fn on_step(e) { clear_window_title(); }"#,
    ];
    let lua = [
        r#"function on_beat(e) set_window_title("First") end"#,
        r#"function on_beat(e) set_window_title("Second") end
           function on_step(e) clear_window_title() end"#,
    ];
    for (ext, scripts) in [("rhai", rhai), ("lua", lua)] {
        let mut song = Song::load(ext, &scripts);
        assert_eq!(song.run(HookKind::BeatHit), Some("Second"), "{ext}");
        assert_eq!(song.run(HookKind::StepHit), None, "{ext}");
    }
}

#[test]
fn menu_scripts_set_the_title_without_rebuilding_the_screens() {
    let rhai = r#"
fn on_state_change_end(e) { set_window_title("My mod - " + e.state); }
fn on_menu_update(e) { log(window_title()); }
fn on_story_change(e) { clear_window_title(); }
"#;
    let lua = r#"
function on_state_change_end(e) set_window_title("My mod - " .. e.state) end
function on_menu_update(e) log(window_title()) end
function on_story_change(e) clear_window_title() end
"#;
    for (ext, code) in [("rhai", rhai), ("lua", lua)] {
        let mut song = Song::load(ext, &[code]);
        let mut look = MenuScriptLook::default();
        let stage = ScriptStateSnapshot::default();
        let mut frame = MenuFrame {
            state: "freeplay",
            entered: true,
            story: None,
            story_variation: "default",
            story_changed: false,
            dt_s: 1.0 / 60.0,
            results: None,
            stage: &stage,
        };
        for expected in [Some("My mod - freeplay"), None] {
            for cmd in run_menu_hooks(&mut song.host, &song.mods, &mut song.store, &look, frame) {
                if let ScriptCommand::Log { message, .. } = &cmd {
                    assert_eq!(message, expected.unwrap_or(engine_title()), "{ext}");
                } else {
                    assert!(look.apply(&cmd), "{ext}: {cmd:?}");
                }
            }
            assert_eq!(look.window_title.as_deref(), expected, "{ext}");
            frame.entered = false;
            frame.story = Some(("week1", "hard"));
            frame.story_changed = true;
        }
        assert_eq!(look.generation, 0, "{ext}");
        assert!(song.host.runtime_errors.is_empty(), "{ext}");
    }
}

#[test]
fn a_title_is_one_short_line_without_control_characters() {
    for (text, title) in [
        ("Plain", Some("Plain")),
        ("", None),
        ("  \t\n ", None),
        ("\0\u{1b}\u{7f}", None),
        ("  Padded  ", Some("Padded")),
        ("One\nTwo\r\nThree", Some("One Two Three")),
        ("One \n\n Two\tThree", Some("One Two Three")),
        ("NUL\0here", Some("NUL here")),
        ("Line\u{2028}paragraph\u{2029}", Some("Line paragraph")),
        // Spaces inside a line are the script's.
        ("君と　歌う  夜", Some("君と　歌う  夜")),
        ("👩‍🎤 🇯🇵 ñ é", Some("👩‍🎤 🇯🇵 ñ é")),
    ] {
        assert_eq!(title_from_script(text).as_deref(), title, "{text:?}");
    }

    let longest = "🎤".repeat(MAX_TITLE_CHARS);
    assert_eq!(title_from_script(&longest), Some(longest.clone()));
    let cut = title_from_script(&"🎤".repeat(MAX_TITLE_CHARS + 1)).unwrap();
    assert_eq!(cut.chars().count(), MAX_TITLE_CHARS);
    assert!(cut.ends_with("🎤…"));
    // What winit sends on Wayland.
    assert!(longest.len() <= 1024);
}

/// Frames in which the window changed, which are the ones Bevy passes to the window system.
#[derive(Resource, Default)]
struct WindowChanges(u32);

fn count_changes(windows: Query<(), Changed<Window>>, mut changes: ResMut<WindowChanges>) {
    changes.0 += windows.iter().count() as u32;
}

#[test]
fn the_window_is_only_touched_when_the_text_changes() {
    let mut app = App::new();
    app.init_resource::<WindowChanges>()
        .insert_resource(AppScene {
            current: ActiveScene::Play,
            ..AppScene::default()
        })
        .insert_resource(PlayState::new(PlayStateParams::default()))
        .init_resource::<MenuScriptLook>()
        .add_systems(Update, (sync_window_title, count_changes).chain());
    let window = Window {
        title: engine_title().to_string(),
        ..default()
    };
    app.world_mut().spawn((window, PrimaryWindow));
    let run = |app: &mut App| {
        app.world_mut().resource_mut::<WindowChanges>().0 = 0;
        for _ in 0..10 {
            app.update();
        }
        let mut windows = app.world_mut().query::<&Window>();
        let title = windows.single(app.world()).unwrap().title.clone();
        (title, app.world().resource::<WindowChanges>().0)
    };

    // The window was just created.
    assert_eq!(run(&mut app), (engine_title().to_string(), 1));
    assert_eq!(run(&mut app), (engine_title().to_string(), 0));

    let song_title = |app: &mut App, title: Option<&str>| {
        app.world_mut().resource_mut::<PlayState>().window_title = title.map(str::to_string);
    };
    song_title(&mut app, Some("危険"));
    assert_eq!(run(&mut app), ("危険".to_string(), 1));
    song_title(&mut app, Some("危険"));
    assert_eq!(run(&mut app), ("危険".to_string(), 0));
    song_title(&mut app, None);
    assert_eq!(run(&mut app), (engine_title().to_string(), 1));

    // Each scene shows its own scripts' title.
    song_title(&mut app, Some("Song"));
    app.world_mut()
        .resource_mut::<MenuScriptLook>()
        .window_title = Some("Menu".to_string());
    assert_eq!(run(&mut app), ("Song".to_string(), 1));
    app.world_mut().resource_mut::<AppScene>().current = ActiveScene::MainMenu;
    assert_eq!(run(&mut app), ("Menu".to_string(), 1));
    // As when the list of mods changes.
    *app.world_mut().resource_mut::<MenuScriptLook>() = MenuScriptLook::default();
    assert_eq!(run(&mut app), (engine_title().to_string(), 1));
}
