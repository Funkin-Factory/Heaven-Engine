//! Unit tests for the runtime_perf work package (see docs/PERFORMANCE-PLAN.md).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::core::frame_limiter::{
    FramePacer, ScreenRefresh, background_frame_duration, frame_cap_duration, preferred_cap,
    vrr_fps, wait_until,
};
use crate::play::song::{chart_notes_from_json, chart_notes_from_json_all_difficulties};
use crate::scripting::ScriptValue;
use crate::ui::menu_shared::ActiveScene;
use crate::vulkan_drivers_to_disable;

// ---- frame cap -------------------------------------------------------------------------

#[test]
fn frame_cap_follows_framerate_preference() {
    assert_eq!(
        frame_cap_duration(60, false),
        Some(Duration::from_nanos(16_666_666))
    );
    assert_eq!(
        frame_cap_duration(145, false),
        Some(Duration::from_nanos(1_000_000_000 / 145))
    );
}

#[test]
fn unlocked_framerate_disables_the_cap() {
    assert_eq!(frame_cap_duration(60, true), None);
    assert_eq!(frame_cap_duration(0, true), None);
}

#[test]
fn background_cap_applies_with_unlocked_framerate() {
    let fps_30 = Duration::from_nanos(1_000_000_000 / 30);
    let fps_60 = Duration::from_nanos(1_000_000_000 / 60);
    for scene in [
        ActiveScene::Title,
        ActiveScene::MainMenu,
        ActiveScene::Results,
    ] {
        assert_eq!(background_frame_duration(None, scene), fps_30);
    }
    assert_eq!(background_frame_duration(None, ActiveScene::Play), fps_60);
}

#[test]
fn background_cap_never_raises_the_users_cap() {
    let user_30 = frame_cap_duration(30, false);
    let user_145 = frame_cap_duration(145, false);
    assert_eq!(
        Some(background_frame_duration(user_30, ActiveScene::Play)),
        user_30
    );
    assert_eq!(
        Some(background_frame_duration(user_145, ActiveScene::Play)),
        frame_cap_duration(60, false)
    );
}

#[test]
fn frame_cap_clamps_out_of_range_framerates() {
    assert_eq!(frame_cap_duration(0, false), frame_cap_duration(30, false));
    assert_eq!(frame_cap_duration(10, false), frame_cap_duration(30, false));
    assert_eq!(
        frame_cap_duration(10_000, false),
        frame_cap_duration(500, false)
    );
    assert_eq!(
        frame_cap_duration(u32::MAX, false),
        Some(Duration::from_millis(2))
    );
}

#[test]
fn pacer_keeps_a_fixed_cadence_from_the_frame_start() {
    let target = Duration::from_millis(10);
    let mut pacer = FramePacer::default();
    pacer.set_target(Some(target));
    let t0 = Instant::now();

    // First frame: nothing to wait for; it becomes the cadence origin.
    assert_eq!(pacer.deadline(t0), None);
    // Work took 3 ms: wait until origin + 10 ms, not until now + 10 ms.
    assert_eq!(
        pacer.deadline(t0 + Duration::from_millis(3)),
        Some(t0 + target)
    );
    // Next frame is measured from the previous deadline, so work time does not drift it.
    assert_eq!(
        pacer.deadline(t0 + Duration::from_millis(17)),
        Some(t0 + 2 * target)
    );
}

#[test]
fn pacer_does_not_burst_after_an_overrun() {
    let target = Duration::from_millis(10);
    let mut pacer = FramePacer::default();
    pacer.set_target(Some(target));
    let t0 = Instant::now();
    assert_eq!(pacer.deadline(t0), None);

    // A 35 ms frame (e.g. a paused low-power frame) overran: no wait ...
    let late = t0 + Duration::from_millis(35);
    assert_eq!(pacer.deadline(late), None);
    // ... and the cadence restarts from that frame instead of catching up.
    assert_eq!(
        pacer.deadline(late + Duration::from_millis(1)),
        Some(late + target)
    );
}

#[test]
fn pacer_without_target_never_waits_and_retarget_restarts_cadence() {
    let mut pacer = FramePacer::default();
    let t0 = Instant::now();
    assert_eq!(pacer.deadline(t0), None);
    assert_eq!(pacer.deadline(t0 + Duration::from_micros(1)), None);

    pacer.set_target(Some(Duration::from_millis(5)));
    let t1 = t0 + Duration::from_millis(1);
    assert_eq!(pacer.deadline(t1), None);
    pacer.set_target(Some(Duration::from_millis(8)));
    // Changing the target drops the old origin.
    assert_eq!(pacer.deadline(t1 + Duration::from_millis(2)), None);
    pacer.set_target(None);
    assert_eq!(pacer.deadline(t1 + Duration::from_millis(3)), None);
}

#[test]
fn wait_until_reaches_the_deadline() {
    let start = Instant::now();
    let deadline = start + Duration::from_millis(3);
    wait_until(deadline);
    assert!(Instant::now() >= deadline);
    // A past deadline returns immediately.
    wait_until(start);
}

// ---- Vulkan driver filter --------------------------------------------------------------

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

const NVIDIA: u16 = 0x10de;
const AMD: u16 = 0x1002;
const INTEL: u16 = 0x8086;

#[test]
fn vulkan_filter_disables_lavapipe_and_radv_on_nvidia() {
    let icds = names(&[
        "lvp_icd.x86_64.json",
        "radeon_icd.x86_64.json",
        "nvidia_icd.x86_64.json",
        "intel_icd.x86_64.json",
    ]);
    assert_eq!(
        vulkan_drivers_to_disable(false, &[NVIDIA], &icds).as_deref(),
        Some("lvp_icd*,radeon_icd*")
    );
}

#[test]
fn vulkan_filter_keeps_radv_when_an_amd_gpu_is_present() {
    let icds = names(&["lvp_icd.x86_64.json", "radeon_icd.x86_64.json"]);
    assert_eq!(
        vulkan_drivers_to_disable(false, &[AMD], &icds).as_deref(),
        Some("lvp_icd*")
    );
    assert_eq!(
        vulkan_drivers_to_disable(false, &[INTEL, AMD], &icds).as_deref(),
        Some("lvp_icd*")
    );
}

#[test]
fn vulkan_filter_respects_user_driver_selection() {
    let icds = names(&["lvp_icd.x86_64.json", "nvidia_icd.json"]);
    assert_eq!(vulkan_drivers_to_disable(true, &[NVIDIA], &icds), None);
}

#[test]
fn vulkan_filter_never_disables_the_only_usable_driver() {
    // No GPU detected (VM, container): lavapipe may be the only Vulkan device.
    let icds = names(&["lvp_icd.x86_64.json", "intel_icd.x86_64.json"]);
    assert_eq!(vulkan_drivers_to_disable(false, &[], &icds), None);
    // A GPU without an installed driver manifest (proprietary driver missing its ICD).
    let icds = names(&["lvp_icd.x86_64.json", "intel_icd.x86_64.json"]);
    assert_eq!(vulkan_drivers_to_disable(false, &[NVIDIA], &icds), None);
    // Unknown GPU vendor.
    assert_eq!(vulkan_drivers_to_disable(false, &[0x1234], &icds), None);
}

// ---- chart parsing ---------------------------------------------------------------------

fn songs_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/gameplay/songs")
}

/// The selective parser must yield exactly what the old parse-everything path yielded, for
/// every difficulty of every versioned chart (compared through the full `Debug` output,
/// which prints `f64` values exactly).
#[test]
fn selective_chart_parse_matches_full_parse_for_all_versioned_charts() {
    let mut checked = 0usize;
    let mut entries: Vec<_> = std::fs::read_dir(songs_dir())
        .expect("versioned songs directory")
        .flatten()
        .map(|e| e.path().join("chart/notes.json"))
        .filter(|p| p.is_file())
        .collect();
    entries.sort();
    assert!(!entries.is_empty(), "no versioned notes.json found");
    for path in entries {
        let raw = std::fs::read_to_string(&path).expect("readable notes.json");
        let all: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&raw).expect("notes.json is a JSON object");
        for diff in all.keys().map(|k| k.to_ascii_lowercase()) {
            let new = chart_notes_from_json(&raw, &diff).expect("selective parse");
            let old = chart_notes_from_json_all_difficulties(&raw, &diff).expect("full parse");
            assert!(new.is_some(), "{} [{diff}] missing", path.display());
            assert_eq!(
                format!("{new:?}"),
                format!("{old:?}"),
                "{} [{diff}] differs",
                path.display()
            );
            checked += 1;
        }
    }
    assert!(checked > 0);
}

#[test]
fn selective_chart_parse_lookup_rules() {
    let raw = r#"{
        "Hard": [{"t": 1, "d": 0, "p": "pl"}],
        "easy": [{"t": 2, "d": 1, "l": 50, "p": "op", "k": "alt"}],
        "easy": [{"t": 3, "d": 2, "p": "pl"}],
        "broken": [{"no_time": true}]
    }"#;
    // Case-insensitive fallback.
    let hard = chart_notes_from_json(raw, "hard").unwrap().unwrap();
    assert_eq!(hard.player_notes.len(), 1);
    // Duplicate key: the last one wins, as with the old HashMap path.
    let easy = chart_notes_from_json(raw, "easy").unwrap().unwrap();
    assert_eq!(easy.player_notes.len(), 1);
    assert_eq!(easy.player_notes[0].time_ms, 3.0);
    assert!(easy.opponent_notes.is_empty());
    // Missing difficulty.
    assert!(chart_notes_from_json(raw, "nightmare").unwrap().is_none());
    // The selected difficulty is still validated.
    assert!(chart_notes_from_json(raw, "broken").is_err());
    // Syntax errors anywhere, including trailing data, are still errors.
    assert!(chart_notes_from_json(r#"{"easy": [], "hard": [}"#, "easy").is_err());
    assert!(chart_notes_from_json(r#"{"easy": []} x"#, "easy").is_err());
    assert!(chart_notes_from_json(r#"[]"#, "easy").is_err());
}

#[test]
fn vslice_notes_keep_their_params_and_take_the_side_from_d() {
    // V-Slice notes: `d` 0-3 is the player, 4-7 the opponent, and `p` holds the parameters.
    let raw = r#"{"hard": [
        {"t": 1, "d": 0, "k": "multi", "p": [{"n": "cg5Sing", "v": 1}, {"n": "qtSing", "v": 0},
                                              {"n": "cg5Sing", "v": 9}]},
        {"t": 2, "d": 6, "l": 40, "p": []},
        {"t": 3, "d": 5, "p": null},
        {"t": 4, "d": 9},
        {"t": 5, "d": 2, "p": "op"}
    ]}"#;
    let notes = chart_notes_from_json(raw, "hard").unwrap().unwrap();
    assert_eq!(notes.player_notes.len(), 1);
    assert_eq!(notes.opponent_notes.len(), 3);

    let first = &notes.player_notes[0];
    let params = first.params.as_deref().expect("params kept");
    // A repeated name keeps its first value, as V-Slice's `getParam` does.
    assert_eq!(params.get("cg5Sing"), Some(&ScriptValue::Int(1)));
    assert_eq!(params.get("qtSing"), Some(&ScriptValue::Int(0)));

    let opp: Vec<(f64, usize)> = notes
        .opponent_notes
        .iter()
        .map(|n| (n.time_ms, n.direction))
        .collect();
    assert_eq!(opp, vec![(2.0, 2), (3.0, 1), (5.0, 2)]);
    assert!(notes.opponent_notes.iter().all(|n| n.params.is_none()));
    // A `p` that is neither a side nor a parameter list is a chart error.
    assert!(chart_notes_from_json(r#"{"hard": [{"t": 1, "d": 0, "p": 5}]}"#, "hard").is_err());
}

#[test]
fn vrr_caps_just_below_the_refresh_rate() {
    for (millihertz, expected) in [(60_000, 59.0), (143_981, 138.2), (240_000, 224.0)] {
        let fps = vrr_fps(millihertz).unwrap();
        assert!((fps - expected).abs() < 0.05, "{millihertz} mHz -> {fps}");
    }
    assert_eq!(vrr_fps(0), None);
    assert_eq!(vrr_fps(u32::MAX), None);
}

#[test]
fn vrr_replaces_the_fps_option_only_with_a_known_screen() {
    use crate::core::preferences::{PreferencesData, VSyncMode};

    let mut prefs = PreferencesData {
        framerate: 60,
        vsync_mode: VSyncMode::Vrr,
        ..Default::default()
    };
    let screen = ScreenRefresh(Some(144_000));
    let fps = |cap: Option<Duration>| cap.map(|d| (1.0 / d.as_secs_f64()).round());
    assert_eq!(fps(preferred_cap(&prefs, screen)), Some(138.0));
    assert_eq!(fps(preferred_cap(&prefs, ScreenRefresh(None))), Some(60.0));
    // An unlocked frame rate would push past the refresh rate, out of the VRR range.
    prefs.unlocked_framerate = true;
    assert_eq!(fps(preferred_cap(&prefs, screen)), Some(138.0));
    prefs.vsync_mode = VSyncMode::On;
    assert_eq!(preferred_cap(&prefs, screen), None);
}

// ---- schedules -------------------------------------------------------------------------

#[test]
fn the_systems_of_a_frame_share_one_thread() {
    use std::collections::HashSet;
    use std::sync::Mutex;
    use std::thread::ThreadId;

    use bevy::prelude::*;

    #[derive(Resource, Default)]
    struct Threads(Mutex<HashSet<ThreadId>>);

    fn note_thread(threads: Res<Threads>) {
        // Long enough for another worker to take the next system, were there any.
        std::thread::sleep(Duration::from_micros(200));
        let mut threads = threads.0.lock().expect("lock");
        threads.insert(std::thread::current().id());
    }

    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        crate::utils::serial_schedules::SerialSchedulesPlugin,
    ))
    .init_resource::<Threads>();
    for _ in 0..16 {
        app.add_systems(First, note_thread)
            .add_systems(PreUpdate, note_thread)
            .add_systems(Update, note_thread)
            .add_systems(PostUpdate, note_thread)
            .add_systems(Last, note_thread);
    }
    app.update();
    let threads = app.world().resource::<Threads>().0.lock().expect("lock");
    assert_eq!(*threads, HashSet::from([std::thread::current().id()]));
}

// ---- frame report ----------------------------------------------------------------------

#[test]
fn frame_report_window_is_two_song_times() {
    use crate::utils::frame_report::parse_window;

    let default = parse_window(None);
    assert!(default.0 < default.1);
    assert_eq!(parse_window(Some("5000..20000")), (5000.0, 20000.0));
    assert_eq!(parse_window(Some(" -500 .. 1.5 ")), (-500.0, 1.5));
    for bad in [
        "", "5000", "5000..", "20..10", "10..10", "a..b", "0..inf", "NaN..1",
    ] {
        assert_eq!(parse_window(Some(bad)), default, "{bad}");
    }
}

#[test]
fn frame_report_reads_the_slowest_frames() {
    use crate::utils::frame_report::FrameStats;

    // 990 frames of 1 ms, 9 of 10 ms and one of 100 ms, in no order.
    let mut frames = vec![1.0; 990];
    frames.splice(100..100, [10.0; 9]);
    frames.insert(500, 100.0);
    let stats = FrameStats::from_frames(&frames);
    let close = |a: f64, b: f64| assert!((a - b).abs() < 1e-6, "{a} is not {b}: {stats:?}");
    assert_eq!(stats.frames, 1000);
    close(stats.seconds, 1.18);
    close(stats.fps_mean, 1000.0 / 1.18);
    close(stats.fps_median, 1000.0);
    // The 10 slowest take 190 ms; the slowest one alone, 100.
    close(stats.fps_low_1, 10_000.0 / 190.0);
    close(stats.fps_low_01, 10.0);
    close(stats.p99_ms, 1.0);
    close(stats.p999_ms, 10.0);
    close(stats.max_ms, 100.0);
    assert_eq!((stats.over_16_67_ms, stats.over_33_33_ms), (1, 1));
    // Frames without a duration do not count.
    let with_gaps = [0.0, f32::NAN, 2.0, f32::INFINITY];
    assert_eq!(FrameStats::from_frames(&with_gaps).frames, 1);
    assert_eq!(FrameStats::from_frames(&[]), FrameStats::default());
}
