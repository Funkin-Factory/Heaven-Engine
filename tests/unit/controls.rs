use bevy::prelude::{ButtonInput, KeyCode, Resource};
use std::collections::HashMap;

use crate::core::input::controls::*;

#[test]
fn set_note_keys_overrides_lanes_and_avoids_reset_pause_conflicts() {
    let mut controls = Controls::default();
    controls.set_note_keys([KeyCode::KeyA, KeyCode::KeyR, KeyCode::KeyP, KeyCode::KeyL]);

    assert_eq!(controls.scheme, KeyboardScheme::Custom);
    assert_eq!(controls.keys_for(Action::NoteLeft), &[KeyCode::KeyA]);
    assert_eq!(controls.keys_for(Action::NoteDown), &[KeyCode::KeyR]);
    assert_eq!(controls.keys_for(Action::NoteUp), &[KeyCode::KeyP]);
    assert_eq!(controls.keys_for(Action::NoteRight), &[KeyCode::KeyL]);
    assert!(!controls.keys_for(Action::Reset).contains(&KeyCode::KeyR));
    assert!(!controls.keys_for(Action::Pause).contains(&KeyCode::KeyP));
    assert!(controls.keys_for(Action::Pause).contains(&KeyCode::Escape));
}

#[test]
fn mouse_wheel_accumulator_caps_line_notches_and_accumulates_pixels() {
    use crate::core::input::MouseWheelAccumulator;
    use bevy::input::mouse::MouseScrollUnit;

    let mut acc = MouseWheelAccumulator::default();
    // Windows often sends +/-3.0 lines per wheel notch; each notch steps once.
    assert_eq!(acc.push(MouseScrollUnit::Line, 3.0), -1);
    assert_eq!(acc.push(MouseScrollUnit::Line, -3.0), 1);
    assert_eq!(acc.push(MouseScrollUnit::Line, 0.0), 0);
    assert_eq!(acc.push(MouseScrollUnit::Line, f32::NAN), 0);

    // Small pixel events accumulate until the threshold (40 px) is reached.
    assert_eq!(acc.push(MouseScrollUnit::Pixel, -25.0), 0);
    assert_eq!(acc.push(MouseScrollUnit::Pixel, -25.0), 1);
    assert_eq!(acc.push(MouseScrollUnit::Pixel, 50.0), -1);
    acc.reset();
    assert_eq!(acc.push(MouseScrollUnit::Pixel, 10.0), 0);
}
