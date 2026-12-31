//! Frame pacing report over a stretch of a song, for A/B benchmarks (see
//! `docs/PERFORMANCE-PLAN.md`).
//!
//! `HEAVEN_FRAME_REPORT=<file.json>` records every frame while the song goes through
//! `HEAVEN_FRAME_REPORT_WINDOW=<from_ms>..<to_ms>` (song time, default 5000..20000), writes the
//! file and closes the game. The window is song time, not wall time, so two builds measure the
//! same content whatever they take to load. Percentiles come from single frames, never from
//! averages per second.
//!
//! `HEAVEN_FRAME_REPORT_PASSES=1` adds GPU and CPU time, fragments and draw calls per render
//! pass. It costs timestamps and a readback per frame: compare passes with it, not frame rates.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use bevy::app::AppExit;
use bevy::core_pipeline::core_2d::Transparent2d;
use bevy::diagnostic::DiagnosticsStore;
use bevy::prelude::*;
use bevy::render::diagnostic::RenderDiagnosticsPlugin;
use bevy::render::render_phase::ViewSortedRenderPhases;
use bevy::render::{Render, RenderApp, RenderSystems};
use serde::Serialize;

use super::pipeline_report::report_env_enabled;
use crate::play::notes::render::visuals::NoteVisual;
use crate::play::scene::PlayState;
use crate::play::types::PlayPhase;

/// Path of the JSON report; the report is off without it.
pub const FRAME_REPORT_ENV: &str = "HEAVEN_FRAME_REPORT";
/// Song-time window, `<from_ms>..<to_ms>`.
pub const FRAME_REPORT_WINDOW_ENV: &str = "HEAVEN_FRAME_REPORT_WINDOW";
/// Adds the per-pass measurements.
pub const FRAME_REPORT_PASSES_ENV: &str = "HEAVEN_FRAME_REPORT_PASSES";
pub const DEFAULT_WINDOW_MS: (f64, f64) = (5000.0, 20000.0);
/// Frames between two samples of the scene counters, which walk the entities.
const COUNTERS_EVERY_FRAMES: usize = 64;

pub struct FrameReportPlugin;

impl Plugin for FrameReportPlugin {
    fn build(&self, app: &mut App) {
        let Some(path) = std::env::var_os(FRAME_REPORT_ENV).filter(|p| !p.is_empty()) else {
            return;
        };
        let window = std::env::var(FRAME_REPORT_WINDOW_ENV).ok();
        let passes = std::env::var(FRAME_REPORT_PASSES_ENV).ok();
        let passes = report_env_enabled(passes.as_deref());
        let draws = DrawCounter::default();
        app.insert_resource(FrameReport {
            path: path.into(),
            window_ms: parse_window(window.as_deref()),
            passes_on: passes,
            started: Instant::now(),
            load_s: None,
            last_frame: None,
            recorded_since: None,
            frames_ms: Vec::with_capacity(1 << 16),
            counters: Vec::new(),
            passes: BTreeMap::new(),
            pass_frames: 0,
        })
        .insert_resource(draws.clone())
        .add_systems(Last, record_frame);
        if passes {
            app.add_plugins(RenderDiagnosticsPlugin);
            if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
                render_app
                    .insert_resource(draws)
                    .add_systems(Render, count_draws.in_set(RenderSystems::Cleanup));
            }
        }
    }
}

/// `<from_ms>..<to_ms>`; anything else gives the default window.
pub fn parse_window(value: Option<&str>) -> (f64, f64) {
    value
        .and_then(|v| v.split_once(".."))
        .and_then(|(from, to)| Some((from.trim().parse().ok()?, to.trim().parse().ok()?)))
        .filter(|(from, to): &(f64, f64)| from.is_finite() && to.is_finite() && from < to)
        .unwrap_or(DEFAULT_WINDOW_MS)
}

/// Draw calls and sprites or meshes in them, added up over the frames rendered so far.
#[derive(Resource, Clone, Default)]
struct DrawCounter(Arc<[AtomicU64; 3]>);

fn count_draws(phases: Res<ViewSortedRenderPhases<Transparent2d>>, counter: Res<DrawCounter>) {
    let (mut draws, mut instances) = (0_u64, 0_u64);
    for phase in phases.values() {
        for item in phase.items.values() {
            let batch = item.batch_range.len() as u64;
            draws += u64::from(batch > 0);
            instances += batch;
        }
    }
    counter.0[0].fetch_add(1, Ordering::Relaxed);
    counter.0[1].fetch_add(draws, Ordering::Relaxed);
    counter.0[2].fetch_add(instances, Ordering::Relaxed);
}

/// Scene counters at one frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneCounters {
    pub entities: usize,
    pub active_cameras: usize,
    pub sprites_in_view: usize,
    pub note_sprites: usize,
    pub note_sprites_in_view: usize,
    pub notes_in_window: usize,
}

#[derive(Resource)]
struct FrameReport {
    path: PathBuf,
    window_ms: (f64, f64),
    passes_on: bool,
    started: Instant,
    load_s: Option<f64>,
    last_frame: Option<Instant>,
    recorded_since: Option<Instant>,
    frames_ms: Vec<f32>,
    counters: Vec<SceneCounters>,
    /// Sum per diagnostic over the recorded frames.
    passes: BTreeMap<String, f64>,
    pass_frames: u32,
}

/// Frame-time statistics of a run, in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameStats {
    pub frames: usize,
    pub seconds: f64,
    pub fps_mean: f64,
    pub fps_median: f64,
    /// Average frame rate of the slowest 1 % and 0.1 % of the frames.
    pub fps_low_1: f64,
    pub fps_low_01: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub p999_ms: f64,
    pub max_ms: f64,
    pub over_16_67_ms: usize,
    pub over_33_33_ms: usize,
}

impl FrameStats {
    pub fn from_frames(frames_ms: &[f32]) -> Self {
        let mut sorted: Vec<f64> = frames_ms
            .iter()
            .map(|&ms| f64::from(ms))
            .filter(|ms| ms.is_finite() && *ms > 0.0)
            .collect();
        sorted.sort_by(f64::total_cmp);
        let Some(&max_ms) = sorted.last() else {
            return Self::default();
        };
        let total_ms: f64 = sorted.iter().sum();
        // Nearest-rank percentile: always a frame that happened.
        let percentile = |p: f64| {
            let rank = (p * sorted.len() as f64).ceil() as usize;
            sorted[rank.clamp(1, sorted.len()) - 1]
        };
        let low = |share: f64| {
            let count = ((sorted.len() as f64 * share).ceil() as usize).max(1);
            let slowest = &sorted[sorted.len() - count..];
            1000.0 * count as f64 / slowest.iter().sum::<f64>()
        };
        Self {
            frames: sorted.len(),
            seconds: total_ms / 1000.0,
            fps_mean: 1000.0 * sorted.len() as f64 / total_ms,
            fps_median: 1000.0 / percentile(0.5),
            fps_low_1: low(0.01),
            fps_low_01: low(0.001),
            p50_ms: percentile(0.5),
            p95_ms: percentile(0.95),
            p99_ms: percentile(0.99),
            p999_ms: percentile(0.999),
            max_ms,
            over_16_67_ms: sorted.iter().filter(|&&ms| ms > 1000.0 / 60.0).count(),
            over_33_33_ms: sorted.iter().filter(|&&ms| ms > 1000.0 / 30.0).count(),
        }
    }
}

#[allow(clippy::type_complexity)]
fn record_frame(
    mut report: ResMut<FrameReport>,
    state: Option<Res<PlayState>>,
    diagnostics: Option<Res<DiagnosticsStore>>,
    draws: Res<DrawCounter>,
    entities: Query<Entity>,
    cameras: Query<&Camera>,
    sprites: Query<&ViewVisibility, With<Sprite>>,
    notes: Query<&ViewVisibility, With<NoteVisual>>,
    mut exit: MessageWriter<AppExit>,
) {
    let now = Instant::now();
    let previous = report.last_frame.replace(now);
    let Some(state) = state else { return };
    if report.load_s.is_none() && !matches!(state.phase, PlayPhase::Loading) {
        report.load_s = Some(report.started.elapsed().as_secs_f64());
    }
    let (from_ms, to_ms) = report.window_ms;
    let song_ms = state.conductor.song_position_ms;
    if song_ms < from_ms || report.load_s.is_none() {
        return;
    }
    if report.recorded_since.is_none() {
        report.recorded_since = Some(now);
        for total in &*draws.0 {
            total.store(0, Ordering::Relaxed);
        }
        println!("[FrameReport] recording");
        return;
    }
    let ended = matches!(state.phase, PlayPhase::Ended | PlayPhase::GameOver);
    if song_ms < to_ms && !ended {
        if let Some(previous) = previous {
            let ms = now.duration_since(previous).as_secs_f64() * 1000.0;
            report.frames_ms.push(ms as f32);
        }
        if report.frames_ms.len() % COUNTERS_EVERY_FRAMES == 1 {
            let counters = SceneCounters {
                entities: entities.iter().count(),
                active_cameras: cameras.iter().filter(|c| c.is_active).count(),
                sprites_in_view: sprites.iter().filter(|v| v.get()).count(),
                note_sprites: notes.iter().count(),
                note_sprites_in_view: notes.iter().filter(|v| v.get()).count(),
                notes_in_window: state.player_strumline.notes_in_play().count()
                    + state.opponent_strumline.notes_in_play().count(),
            };
            report.counters.push(counters);
        }
        if report.passes_on
            && let Some(diagnostics) = diagnostics
        {
            add_passes(&mut report, &diagnostics);
        }
        return;
    }
    if let Err(err) = write_report(&report, &state, &draws) {
        error!(
            "[FrameReport] cannot write {}: {err}",
            report.path.display()
        );
    }
    exit.write(AppExit::Success);
}

/// Adds the newest readings of every render diagnostic. Cameras share pass names, so a frame has
/// several readings of one pass, all with the time of that frame.
fn add_passes(report: &mut FrameReport, diagnostics: &DiagnosticsStore) {
    let mut any = false;
    for diagnostic in diagnostics.iter() {
        let path = diagnostic.path().as_str();
        let Some(newest) = diagnostic
            .measurement()
            .filter(|m| path.starts_with("render/") && m.time.elapsed().as_secs_f64() < 0.1)
            .map(|m| m.time)
        else {
            continue;
        };
        any = true;
        let (mut sum, mut count) = (0.0, 0.0);
        for reading in diagnostic.measurements().filter(|m| m.time == newest) {
            sum += reading.value;
            count += 1.0;
        }
        *report.passes.entry(path.to_owned()).or_default() += sum;
        if let Some(pass) = path.strip_suffix("/elapsed_cpu") {
            *report.passes.entry(format!("{pass}/count")).or_default() += count;
        }
    }
    report.pass_frames += u32::from(any);
}

fn write_report(
    report: &FrameReport,
    state: &PlayState,
    draws: &DrawCounter,
) -> std::io::Result<()> {
    let mean = |get: fn(&SceneCounters) -> usize| {
        let sum: usize = report.counters.iter().map(get).sum();
        sum as f64 / report.counters.len().max(1) as f64
    };
    let peak = |get: fn(&SceneCounters) -> usize| report.counters.iter().map(get).max();
    let per_frame = |total: f64| total / f64::from(report.pass_frames.max(1));
    let [rendered, draw_calls, instances] =
        [0, 1, 2].map(|i| draws.0[i].load(Ordering::Relaxed) as f64);
    let json = serde_json::json!({
        "song": state.chart.song_id,
        "difficulty": state.chart.difficulty,
        "windowMs": report.window_ms,
        "loadSeconds": report.load_s,
        "stats": FrameStats::from_frames(&report.frames_ms),
        "sceneMean": {
            "entities": mean(|c| c.entities),
            "activeCameras": mean(|c| c.active_cameras),
            "spritesInView": mean(|c| c.sprites_in_view),
            "noteSprites": mean(|c| c.note_sprites),
            "noteSpritesInView": mean(|c| c.note_sprites_in_view),
            "notesInWindow": mean(|c| c.notes_in_window),
        },
        "scenePeak": {
            "entities": peak(|c| c.entities),
            "notesInWindow": peak(|c| c.notes_in_window),
            "noteSpritesInView": peak(|c| c.note_sprites_in_view),
        },
        "passesPerFrame": report
            .passes
            .iter()
            .map(|(path, total)| (path.clone(), per_frame(*total)))
            .collect::<BTreeMap<_, _>>(),
        "drawCallsPerFrame": draw_calls / rendered.max(1.0),
        "instancesPerFrame": instances / rendered.max(1.0),
        // The game's own judging, to notice a build that plays differently.
        "score": state.song_score,
        "misses": state.tallies.missed,
        "notesHit": state.tallies.total_notes_hit,
        "framesMs": report.frames_ms,
    });
    std::fs::write(&report.path, json.to_string())
}
