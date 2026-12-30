//! Secondary / picture-in-picture cameras (`play::camera::sub_camera`): logical 1280x720
//! viewports mapped to the window's physical pixels.

use bevy::math::{UVec2, Vec2};

use crate::play::camera::sub_camera::{logical_to_physical_viewport, sub_camera_view_size};

#[test]
fn full_screen_maps_identically_at_720p() {
    let result = logical_to_physical_viewport([0.0, 0.0, 1280.0, 720.0], [1280, 720]);
    assert_eq!(result, Some((UVec2::new(0, 0), UVec2::new(1280, 720))));
}

#[test]
fn scales_to_1440p() {
    let result = logical_to_physical_viewport([640.0, 180.0, 320.0, 180.0], [2560, 1440]);
    assert_eq!(result, Some((UVec2::new(1280, 360), UVec2::new(640, 360))));
}

#[test]
fn clamps_partially_out_of_bounds_rect() {
    let result = logical_to_physical_viewport([-100.0, 500.0, 300.0, 400.0], [1280, 720]);
    assert_eq!(result, Some((UVec2::new(0, 500), UVec2::new(200, 220))));
}

#[test]
fn rejects_empty_or_offscreen_rects() {
    assert_eq!(
        logical_to_physical_viewport([0.0, 0.0, 0.0, 100.0], [1280, 720]),
        None
    );
    assert_eq!(
        logical_to_physical_viewport([0.0, 0.0, 100.0, -10.0], [1280, 720]),
        None
    );
    assert_eq!(
        logical_to_physical_viewport([1400.0, 0.0, 100.0, 100.0], [1280, 720]),
        None
    );
    assert_eq!(
        logical_to_physical_viewport([0.0, 0.0, 1280.0, 720.0], [0, 720]),
        None
    );
    // Script input is not trusted: NaN sizes must not produce a viewport.
    assert_eq!(
        logical_to_physical_viewport([0.0, 0.0, f32::NAN, 100.0], [1280, 720]),
        None
    );
}

#[test]
fn stays_inside_the_game_when_the_window_has_bars() {
    // 1800x720: the game covers x 260 to 1540.
    let window = [1800, 720];
    let rect = [640.0, 180.0, 320.0, 180.0];
    let (origin, size) = logical_to_physical_viewport(rect, window).expect("on screen");
    assert_eq!((origin, size), (UVec2::new(900, 180), UVec2::new(320, 180)));
    // A rectangle past the game's edge is cut there, not at the window's.
    assert_eq!(
        logical_to_physical_viewport([1200.0, 0.0, 200.0, 100.0], window),
        Some((UVec2::new(1460, 0), UVec2::new(80, 100)))
    );
}

#[test]
fn shows_the_same_world_at_any_window_size() {
    for window in [[1280, 720], [2560, 1440], [640, 360], [2560, 720]] {
        let rect = [640.0, 180.0, 320.0, 180.0];
        let (_, size) = logical_to_physical_viewport(rect, window).expect("on screen");
        assert_eq!(sub_camera_view_size(size, window), Vec2::new(320.0, 180.0));
    }
}
