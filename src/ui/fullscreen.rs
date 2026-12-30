//! Fullscreen key (`FULLSCREEN`, F11 by default), active in every scene, like V-Slice's
//! `WindowUtil`: switches between the window and borderless fullscreen on the screen it is on.

use bevy::prelude::*;
use bevy::window::{MonitorSelection, PrimaryWindow, WindowMode};

use crate::input::{Action, Controls};

pub struct FullscreenKeyPlugin;

impl Plugin for FullscreenKeyPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, toggle_fullscreen_on_key);
    }
}

pub(crate) fn toggle_fullscreen_on_key(
    keys: Res<ButtonInput<KeyCode>>,
    controls: Option<Res<Controls>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    let Some(controls) = controls else { return };
    if !controls.just_pressed(&keys, Action::WindowFullscreen) {
        return;
    }
    for mut window in &mut windows {
        window.mode = match window.mode {
            WindowMode::Windowed => WindowMode::BorderlessFullscreen(MonitorSelection::Current),
            _ => WindowMode::Windowed,
        };
    }
}
