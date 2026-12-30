//! How much fits in the title bar (`window_title_columns`), in both backends. The bars here are
//! estimated, as on Linux: measuring the one of Windows needs a window.

use std::sync::Arc;

use bevy::prelude::*;
use bevy::window::{MonitorSelection, WindowMode};

use crate::mods::scripting::backend::traits::ScriptSource;
use crate::mods::{ModRegistry, ModStore};
use crate::scripting::ScriptHost;
use crate::scripting::api::{ScriptCommand, ScriptStateSnapshot};
use crate::scripting::events::{HookKind, ScriptEvent};
use crate::ui::title_bar::{TitleBar, changed_bar, copies_that_fit};
use crate::ui::window_title::{MAX_TITLE_CHARS, title_from_script};

/// Asks from a script what `window_title_columns(args)` gives and returns what it logs, or the
/// error of the script.
fn ask(ext: &str, args: &str, bar: Option<TitleBar>) -> Result<String, String> {
    let code = if ext == "rhai" {
        format!(
            "fn on_beat(e) {{ let n = window_title_columns({args}); log(if n == () {{ \"none\" }} else {{ n.to_string() }}); }}"
        )
    } else {
        format!(
            "function on_beat(e) local n = window_title_columns({args}) log(n == nil and \"none\" or tostring(n)) end"
        )
    };
    let mut host = ScriptHost::with_default_backends();
    let source = ScriptSource::inline(format!("bar.{ext}"), "test", &code);
    host.load_source(ext, source).unwrap();
    let mods = ModRegistry::default();
    let mut store = ModStore::default();
    let mut ctx = host.make_context(ScriptStateSnapshot::default(), &mods, &mut store);
    ctx.title_bar = bar.map(Arc::new);
    let mut event = ScriptEvent::new(HookKind::BeatHit);
    host.dispatch(&HookKind::BeatHit, &mut event, &mut ctx);
    if let Some(error) = host.runtime_errors.first() {
        return Err(error.clone());
    }
    match ctx.commands.as_slice() {
        [ScriptCommand::Log { message, .. }] => Ok(message.clone()),
        other => panic!("{ext}: {other:?}"),
    }
}

#[test]
fn scripts_ask_how_many_copies_fit() {
    for ext in ["rhai", "lua"] {
        for (width, text, columns) in [
            (1280, "=", "94"),
            (1920, "=", "152"),
            // Wide characters take more room, and others may be as wide as a Japanese one.
            (1280, "W", "65"),
            (1280, "あ", "52"),
            // A text of several characters counts as one piece.
            (1280, "=-", "47"),
            (1280, "👩\u{200d}🎤", "17"),
            // Never more than the longest title.
            (20_000, "=", "256"),
            (20_000, "🎤", "256"),
            (20_000, "=-=", "85"),
            // No room at all.
            (200, "=", "0"),
        ] {
            let bar = TitleBar::estimated(width);
            assert_eq!(
                ask(ext, &format!("\"{text}\""), Some(bar)).as_deref(),
                Ok(columns),
                "{ext} {width} {text}"
            );
        }
        assert_eq!(ask(ext, "\"=\"", None).as_deref(), Ok("none"), "{ext}");
    }
}

#[test]
fn an_invalid_character_is_an_error_with_or_without_a_bar() {
    for ext in ["rhai", "lua"] {
        for (args, message) in [
            (r#""""#, "expected a character, got an empty text"),
            (r#""a\nb""#, "line breaks or control characters"),
            (r#""\t""#, "line breaks or control characters"),
            ("5", "expected string for argument 1"),
        ] {
            for bar in [None, Some(TitleBar::estimated(1280))] {
                let error = ask(ext, args, bar).unwrap_err();
                assert!(error.contains(message), "{ext} {args}: {error}");
            }
        }
    }
}

#[test]
fn the_answer_is_a_title_that_is_not_cut() {
    for text in ["=", "é", "あ", "🎤", "=-", "👩\u{200d}🎤"] {
        let copies = copies_that_fit(text, 0.001, 1.0e9);
        let title = text.repeat(copies);
        assert!(title.chars().count() <= MAX_TITLE_CHARS, "{text}");
        // What winit sends on Wayland.
        assert!(title.len() <= 1024, "{text}");
        assert_eq!(title_from_script(&title), Some(title), "{text}");
        assert!(text.repeat(copies + 1).chars().count() > MAX_TITLE_CHARS);
    }
    assert_eq!(copies_that_fit("=", 10.0, 99.9), 9);
    assert_eq!(copies_that_fit("=", 10.0, 100.0), 10);
    // Characters without width of their own.
    assert_eq!(copies_that_fit("\u{301}", 0.0, 100.0), MAX_TITLE_CHARS);
    assert_eq!(TitleBar::estimated(1280).columns(&"=".repeat(2000)), 0);
}

#[test]
fn it_remembers_a_few_answers() {
    let bar = TitleBar::estimated(1280);
    for _ in 0..3 {
        assert_eq!(bar.columns("="), 94);
    }
    assert_eq!(bar.remembered(), 1);
    for i in 0..1000 {
        bar.columns(&i.to_string());
        assert!(bar.remembered() <= 32);
    }
    assert_eq!(bar.columns("="), 94);
}

#[test]
fn the_bar_is_replaced_only_when_the_window_changes() {
    let mut window = Window::default();
    window.resolution.set_physical_resolution(1280, 720);
    let bar = changed_bar(None, &window, None).unwrap().unwrap();
    assert_eq!(bar.columns("="), 94);

    window.title = "Another".to_string();
    window.set_physical_cursor_position(Some(bevy::math::DVec2::new(5.0, 5.0)));
    assert!(changed_bar(Some(&bar), &window, None).is_none());

    // Maximized, then on a screen at 150 %, which leaves fewer logical pixels.
    window.resolution.set_physical_resolution(1920, 1017);
    let bar = changed_bar(Some(&bar), &window, None).unwrap().unwrap();
    assert_eq!(bar.columns("="), 152);
    window.resolution.set_scale_factor(1.5);
    let bar = changed_bar(Some(&bar), &window, None).unwrap().unwrap();
    assert_eq!(bar.columns("="), 94);

    // Minimized.
    window.resolution.set_physical_resolution(0, 0);
    assert!(changed_bar(Some(&bar), &window, None).is_none());
    window.resolution.set_physical_resolution(1920, 1080);

    for mode in [
        WindowMode::BorderlessFullscreen(MonitorSelection::Current),
        WindowMode::Windowed,
    ] {
        window.mode = mode;
        window.decorations = mode != WindowMode::Windowed;
        assert!(changed_bar(Some(&bar), &window, None).unwrap().is_none());
        assert!(changed_bar(None, &window, None).is_none());
    }
    window.decorations = true;
    assert!(changed_bar(None, &window, None).unwrap().is_some());

    // A window that is gone cannot be measured.
    let bar = changed_bar(None, &window, Some(-2)).unwrap().unwrap();
    assert_eq!(bar.columns("="), 94);
}
