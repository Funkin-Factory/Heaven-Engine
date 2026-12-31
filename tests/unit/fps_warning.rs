use crate::core::frame_limiter::ScreenRefresh;
use crate::core::frame_timer::{FrameWork, elapsed_nanos};
use crate::core::preferences::{PreferencesData, VSyncMode};
use crate::ui::fps_warning::*;
use bevy::prelude::*;

const SCREEN: ScreenRefresh = ScreenRefresh(Some(144_000));

fn prefs(vsync_mode: VSyncMode, framerate: u32, unlocked_framerate: bool) -> PreferencesData {
    PreferencesData {
        vsync_mode,
        framerate,
        unlocked_framerate,
        ..Default::default()
    }
}

/// Share of every frame the GPU works (when it can be measured) and the game waits.
type Shares = (Option<f64>, f64);
/// As measured with a cap at 60 FPS.
const CAPPED: Shares = (Some(0.11), 0.85);

/// One second at each frame rate.
/// Rounding can leave the last window a frame short.
fn play(
    watch: &mut FpsWatch,
    expected: ExpectedFps,
    (gpu, waiting): Shares,
    seconds: &[f64],
) -> Vec<FpsCap> {
    let mut caps = Vec::new();
    for fps in seconds {
        for _ in 0..fps.ceil() as u32 {
            let work = FrameWork {
                gpu_seconds: gpu.map(|share| share / fps),
                waited_seconds: waiting / fps,
            };
            caps.extend(watch.observe(1.0 / fps, work, Some(expected)));
        }
    }
    caps
}

#[test]
fn the_expected_rate_follows_the_settings_and_the_screen() {
    let fps = |prefs: &PreferencesData, screen| expected_fps(prefs, screen).map(|e| e.fps.round());
    assert_eq!(fps(&prefs(VSyncMode::Off, 60, false), SCREEN), Some(60.0));
    assert_eq!(fps(&prefs(VSyncMode::Off, 240, false), SCREEN), Some(240.0));
    // VSync cannot go past the refresh rate; VRR stays just below it.
    assert_eq!(fps(&prefs(VSyncMode::On, 240, false), SCREEN), Some(144.0));
    assert_eq!(fps(&prefs(VSyncMode::Vrr, 60, false), SCREEN), Some(138.0));
    assert_eq!(fps(&prefs(VSyncMode::Off, 60, true), SCREEN), Some(144.0));
    // Nothing to compare with.
    let unknown = ScreenRefresh(None);
    assert_eq!(expected_fps(&prefs(VSyncMode::On, 60, true), unknown), None);
}

#[test]
fn a_driver_cap_is_reported_once() {
    let expected = expected_fps(&prefs(VSyncMode::Vrr, 60, false), SCREEN).unwrap();
    // Measured with HYPR-RX Eco on: 138 FPS, one mixed second, then pinned to 60.
    let drop = [138.0, 138.0, 95.0, 60.0, 60.0, 60.8, 60.0];
    let shares = CAPPED;
    let mut watch = FpsWatch::default();
    let caps = play(&mut watch, expected, shares, &drop);
    assert_eq!(caps.len(), 1);
    let text = fps_warning_text(&caps[0]);
    assert!(text.starts_with("FPS STUCK AT 60 (expected about 138)"));
    assert!(text.contains("HYPR-RX Eco"));
    assert!(play(&mut watch, expected, shares, &[60.0; 20]).is_empty());
}

#[test]
fn a_computer_that_cannot_keep_up_gets_no_notice() {
    let caps = |vsync, unlocked, shares: Shares, seconds: &[f64]| {
        let expected = expected_fps(&prefs(vsync, 144, unlocked), SCREEN).unwrap();
        play(&mut FpsWatch::default(), expected, shares, seconds).len()
    };
    assert_eq!(caps(VSyncMode::Off, false, CAPPED, &[60.0; 12]), 1);
    // As steady as a cap, but the GPU sets the pace. Measured on an integrated one: 168 FPS.
    let gpu_limit = (Some(0.72), 0.8);
    assert_eq!(caps(VSyncMode::Off, false, gpu_limit, &[60.0; 12]), 0);
    // Or the processor does: the GPU has time to spare, and nothing waits for the screen.
    let cpu_limit = (Some(0.2), 0.05);
    assert_eq!(caps(VSyncMode::Off, false, cpu_limit, &[60.0; 12]), 0);
    assert_eq!(caps(VSyncMode::Off, false, (None, 0.85), &[60.0; 12]), 0);
    assert_eq!(caps(VSyncMode::Off, false, (None, 0.05), &[60.0; 12]), 0);
    let uneven = [70.0, 82.0, 64.0, 90.0, 75.0, 68.0];
    assert_eq!(caps(VSyncMode::Off, false, CAPPED, &uneven), 0);
    // Missing every other refresh gives a steady half rate, spent waiting for the next one.
    assert_eq!(caps(VSyncMode::On, false, CAPPED, &[72.0; 12]), 0);
    // Unlocked: a cap still shows.
    assert_eq!(caps(VSyncMode::Off, true, CAPPED, &[60.0; 12]), 1);
    assert_eq!(caps(VSyncMode::Off, true, gpu_limit, &[60.0; 12]), 0);
}

#[test]
fn hitches_loads_and_short_drops_do_not_warn() {
    let expected = expected_fps(&prefs(VSyncMode::Vrr, 60, false), SCREEN).unwrap();
    let mut watch = FpsWatch::default();
    let dips = [
        60.0, 60.0, 60.0, 60.0, 138.0, 60.0, 60.0, 60.0, 60.0, 130.0, 130.0,
    ];
    assert!(play(&mut watch, expected, CAPPED, &dips).is_empty());
    // Frames are only measured while the rate is low.
    assert!(!watch.wants_frame_work());

    assert!(play(&mut watch, expected, CAPPED, &[60.0; 4]).is_empty());
    assert!(watch.wants_frame_work());
    assert_eq!(
        watch.observe(0.4, FrameWork::default(), Some(expected)),
        None
    );
    assert!(play(&mut watch, expected, CAPPED, &[60.0; 4]).is_empty());

    // Paused, loading or in the background.
    assert_eq!(watch.observe(1.0 / 60.0, FrameWork::default(), None), None);
    assert!(play(&mut watch, expected, CAPPED, &[60.0; 4]).is_empty());
}

#[test]
fn gpu_timestamps_become_nanoseconds() {
    let stamps = |start: u64, end: u64| [start.to_le_bytes(), end.to_le_bytes()].concat();
    assert_eq!(elapsed_nanos(&stamps(1_000, 5_000), 2.0), Some(8_000));
    assert_eq!(elapsed_nanos(&stamps(5_000, 1_000), 1.0), None);
    assert_eq!(elapsed_nanos(&stamps(7, 7), 1.0), None);
    assert_eq!(elapsed_nanos(&[0; 4], 1.0), None);
}

/// Opacity after each step of a tenth of a second.
fn fade(notice: &mut NoticeFade, tenths: u32, hovered: bool) -> f32 {
    (0..tenths).fold(0.0, |_, _| notice.step(0.1, hovered))
}

#[test]
fn the_notice_fades_in_waits_and_fades_out() {
    let mut notice = NoticeFade::default();
    assert!(!notice.is_open());
    notice.show();
    let first = notice.step(0.1, false);
    assert!(first > 0.0 && first < 1.0);
    assert_eq!(fade(&mut notice, 90, false), 1.0);
    let leaving = fade(&mut notice, 15, false);
    assert!(leaving > 0.0 && leaving < 1.0, "{leaving}");
    assert_eq!(fade(&mut notice, 20, false), 0.0);
    assert!(!notice.is_open());
}

#[test]
fn the_pointer_restarts_the_way_out() {
    let mut notice = NoticeFade::default();
    notice.show();
    let leaving = fade(&mut notice, 106, false);
    assert!(leaving > 0.0 && leaving < 1.0, "{leaving}");
    // Back in full for as long as the pointer stays.
    assert_eq!(notice.step(0.1, true), 1.0);
    assert_eq!(fade(&mut notice, 100, true), 1.0);
    // Then the whole way out again.
    let after = notice.step(0.1, false);
    assert!((after - 0.9).abs() < 0.001, "{after}");
    // Dismissing wins over the pointer.
    notice.dismiss();
    assert!(!notice.is_open());
    assert_eq!(fade(&mut notice, 5, true), 0.0);
    // A hidden notice does not come back when the pointer crosses its place.
    assert_eq!(notice.step(0.1, true), 0.0);
}

#[test]
fn ctrl_d_dismisses_without_playing_a_note() {
    let mut keys = ButtonInput::<KeyCode>::default();
    let mut holding = false;
    keys.press(KeyCode::ControlLeft);
    keys.press(KeyCode::KeyD);
    // Closed notice: the keys are the game's.
    assert!(!take_dismiss_shortcut(&mut keys, false, &mut holding));
    assert!(keys.just_pressed(KeyCode::KeyD));

    assert!(take_dismiss_shortcut(&mut keys, true, &mut holding));
    assert!(!keys.just_pressed(KeyCode::KeyD));
    keys.clear();
    keys.release(KeyCode::KeyD);
    assert!(!take_dismiss_shortcut(&mut keys, false, &mut holding));
    assert!(!keys.just_released(KeyCode::KeyD) && !holding);

    // Plain D is a note.
    keys.reset_all();
    keys.press(KeyCode::KeyD);
    assert!(!take_dismiss_shortcut(&mut keys, true, &mut holding));
    assert!(keys.just_pressed(KeyCode::KeyD));
}

#[test]
fn a_failed_gpu_readback_is_distinct_from_a_pending_one() {
    let mapping = crate::core::frame_timer::Mapping::default();
    assert_eq!(mapping.take(), None);
    mapping.finish(false);
    assert_eq!(mapping.take(), Some(false));
    assert_eq!(mapping.take(), None);
    mapping.finish(true);
    assert_eq!(mapping.take(), Some(true));
    assert_eq!(mapping.take(), None);
}
