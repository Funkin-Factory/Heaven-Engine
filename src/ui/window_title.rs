//! Title of the game window: the engine's own, or the one a script set with `set_window_title`
//! (V-Slice's `WindowUtil.setWindowTitle`).
//!
//! The song's scripts keep theirs in [`PlayState::window_title`] and the menu scripts in
//! [`MenuScriptLook::window_title`], so each goes away with what set it.

use std::sync::OnceLock;

use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use super::menu_scripts::MenuScriptLook;
use super::menu_shared::{ActiveScene, AppScene};
use super::title_bar::track_title_bar;
use crate::play::scene::PlayState;

/// Longest title a script can set. At 4 bytes per character it stays within the 1024 bytes
/// that winit sends on Wayland.
pub(crate) const MAX_TITLE_CHARS: usize = 256;

static ENGINE_TITLE: OnceLock<&str> = OnceLock::new();

/// The engine's own title, for the whole run.
pub(crate) fn engine_title() -> &'static str {
    ENGINE_TITLE
        .get()
        .copied()
        .unwrap_or("Heaven Engine - Friday Night Funkin'")
}

/// Titles the window for a song launched from the command line. Call it before the window opens.
pub(crate) fn use_command_line_song_title() {
    let _ = ENGINE_TITLE.set("Heaven Engine - PlayState");
}

/// Characters a title cannot have.
pub(crate) fn breaks_title_line(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// The one-line title a script's `text` gives; `None`, the engine's own, when nothing is left.
///
/// Line breaks and control characters become spaces. It must not let a NUL through: winit
/// panics on X11 and cuts the title there on Windows.
pub(crate) fn title_from_script(text: &str) -> Option<String> {
    let title = text
        .split(breaks_title_line)
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if title.is_empty() {
        return None;
    }
    if title.chars().nth(MAX_TITLE_CHARS).is_none() {
        return Some(title);
    }
    let kept: String = title.chars().take(MAX_TITLE_CHARS - 1).collect();
    Some(format!("{}\u{2026}", kept.trim_end()))
}

pub struct WindowTitlePlugin;

impl Plugin for WindowTitlePlugin {
    fn build(&self, app: &mut App) {
        // `PreStartup` too: a song launched from the command line runs `on_create` before `First`.
        app.add_systems(PreStartup, track_title_bar)
            .add_systems(First, track_title_bar)
            .add_systems(PostUpdate, sync_window_title);
    }
}

/// Shows the title of the scripts of the current scene. It only touches the window when the text
/// changes, because each change is a call to the window system.
pub(crate) fn sync_window_title(
    scene: Res<AppScene>,
    play: Option<Res<PlayState>>,
    look: Option<Res<MenuScriptLook>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    let Ok(mut window) = windows.single_mut() else {
        return;
    };
    let script_title = if scene.current == ActiveScene::Play {
        play.as_deref().and_then(|p| p.window_title.as_deref())
    } else {
        look.as_deref().and_then(|l| l.window_title.as_deref())
    };
    let title = script_title.unwrap_or(engine_title());
    if window.title != title {
        window.title = title.to_string();
    }
}
