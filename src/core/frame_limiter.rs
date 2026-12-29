//! Frame-rate cap driven by the `framerate` / `unlockedFramerate` preferences, or by the screen's
//! refresh rate with `vsyncMode: VRR`.
//!
//! The limiter runs at the very end of the main schedule (`Last`). After it returns, the
//! winit runner pumps the OS events that arrived during the wait and starts the next update
//! straight away, so input is read right after the wait instead of one wait later.
//! Gameplay judgements are unaffected in mechanism: `PreciseInputManager` stamps key
//! presses when `handle_play_input` polls them and judges against the conductor's song
//! position of that frame, exactly as before; only the frame interval (and therefore the
//! polling granularity) follows the configured cap.
//!
//! The cap applies with any VSync mode (VSync alone can still be faster than the chosen
//! rate on high-refresh displays). While the play scene is paused, `sync_pause_power_mode`
//! switches winit to reactive low power; those frames are already longer than the target,
//! so the limiter finds its deadline in the past and does not wait.
//!
//! While no window has the focus, a lower background cap also applies, even with the frame
//! rate unlocked. Focus stands in for "minimized", which not every platform reports.

use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::window::{Monitor, OnMonitor, PrimaryWindow};

use crate::core::preferences::{PreferencesData, UserPreferences, VSyncMode};
use crate::ui::menu_shared::{ActiveScene, AppScene};

/// Lowest / highest accepted `framerate` preference (same range as the options menu).
pub(crate) const MIN_CAPPED_FPS: u32 = 30;
pub(crate) const MAX_CAPPED_FPS: u32 = 500;

/// Unfocused caps. A song keeps the higher one: its window may still be in view, and notes
/// and scripts advance once per frame.
pub(crate) const BACKGROUND_MENU_FPS: u32 = 30;
pub(crate) const BACKGROUND_PLAY_FPS: u32 = 60;

/// Time before the deadline at which the limiter stops sleeping and spins. Rust's
/// `thread::sleep` uses high-resolution waitable timers on Windows 10 1803+ and
/// `nanosleep`/`clock_nanosleep` on Linux/macOS (tens of microseconds late). Measured on an
/// idle Windows 11 laptop, sleeps wake ~0.5 ms late (median) and ~1.4 ms late (p99), so 600 us
/// does not absorb every late wakeup. Compared with 1500 us, process CPU at a 120 FPS cap drops
/// from 161 % to 150 % of one core, with no measurable change in the p99 frame time.
#[cfg(windows)]
const SPIN_MARGIN: Duration = Duration::from_micros(600);
#[cfg(not(windows))]
const SPIN_MARGIN: Duration = Duration::from_micros(400);

pub struct FrameLimiterPlugin {
    /// Lower the frame rate while unfocused. Off for runs driven from outside the window
    /// (frame capture, editor bridge).
    pub background_cap: bool,
}

#[derive(Resource)]
struct BackgroundCapEnabled(bool);

/// Refresh rate in millihertz of the screen the game window is on, once it is known. Bevy reads
/// it when the screen appears, so a rate changed while the game runs counts from the next launch.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ScreenRefresh(pub(crate) Option<u32>);

impl Plugin for FrameLimiterPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(BackgroundCapEnabled(self.background_cap))
            .init_resource::<ScreenRefresh>()
            .add_systems(Last, (read_screen_refresh, limit_frame_rate).chain());
    }
}

/// Target frame duration for the given preferences: `None` when the frame rate is
/// unlocked, otherwise `1 / framerate` with `framerate` clamped to 30..=500.
pub(crate) fn frame_cap_duration(framerate: u32, unlocked: bool) -> Option<Duration> {
    if unlocked {
        return None;
    }
    let fps = framerate.clamp(MIN_CAPPED_FPS, MAX_CAPPED_FPS);
    Some(Duration::from_nanos(1_000_000_000 / u64::from(fps)))
}

/// Frame rate that keeps a variable refresh rate screen in range: `hz - hz^2 / 3600`, a common
/// margin (138 FPS at 144 Hz, 59 at 60 Hz). At the refresh rate itself VSync would hold frames
/// back again and add its latency. `None` for rates no such screen has.
pub(crate) fn vrr_fps(refresh_millihertz: u32) -> Option<f64> {
    let hz = f64::from(refresh_millihertz) / 1000.0;
    (30.0..=1000.0).contains(&hz).then(|| hz - hz * hz / 3600.0)
}

/// The player's cap: in VRR mode the one for the screen instead of `framerate`, which still
/// applies while the refresh rate is unknown.
pub(crate) fn preferred_cap(prefs: &PreferencesData, screen: ScreenRefresh) -> Option<Duration> {
    if prefs.vsync_mode == VSyncMode::Vrr
        && let Some(fps) = screen.0.and_then(vrr_fps)
    {
        return Some(Duration::from_secs_f64(1.0 / fps));
    }
    frame_cap_duration(prefs.framerate, prefs.unlocked_framerate)
}

/// Target frame duration while unfocused: the user's cap, or the background cap of the
/// scene when that is slower.
pub(crate) fn background_frame_duration(
    user_cap: Option<Duration>,
    scene: ActiveScene,
) -> Duration {
    let fps = if scene == ActiveScene::Play {
        BACKGROUND_PLAY_FPS
    } else {
        BACKGROUND_MENU_FPS
    };
    let background = Duration::from_nanos(1_000_000_000 / u64::from(fps));
    user_cap.map_or(background, |cap| cap.max(background))
}

/// Fixed-cadence frame pacer. Each frame ends at `previous frame start + target`; the
/// moment a frame ends becomes the next frame's start. A frame that overruns its deadline
/// restarts the cadence from "now" instead of bursting to catch up.
#[derive(Debug, Default, Clone)]
pub(crate) struct FramePacer {
    target: Option<Duration>,
    frame_start: Option<Instant>,
}

impl FramePacer {
    pub(crate) fn set_target(&mut self, target: Option<Duration>) {
        if self.target != target {
            self.target = target;
            self.frame_start = None;
        }
    }

    /// Returns the instant the current frame should end at, or `None` when the frame may
    /// end now (no cap, first frame, or deadline already passed). Records the next frame's
    /// start either way.
    pub(crate) fn deadline(&mut self, now: Instant) -> Option<Instant> {
        let Some(target) = self.target else {
            self.frame_start = None;
            return None;
        };
        let deadline = self.frame_start.and_then(|start| start.checked_add(target));
        match deadline {
            Some(deadline) if deadline > now => {
                self.frame_start = Some(deadline);
                Some(deadline)
            }
            _ => {
                self.frame_start = Some(now);
                None
            }
        }
    }
}

/// Sleeps until `SPIN_MARGIN` before `deadline`, then spins in user space until it passes.
/// The spin does not call `thread::yield_now`: on Windows, yielding made no measurable
/// difference to CPU use.
pub(crate) fn wait_until(deadline: Instant) {
    let now = Instant::now();
    if deadline <= now {
        return;
    }
    let remaining = deadline - now;
    if remaining > SPIN_MARGIN {
        std::thread::sleep(remaining - SPIN_MARGIN);
    }
    while Instant::now() < deadline {
        std::hint::spin_loop();
    }
}

fn read_screen_refresh(
    window: Query<&OnMonitor, With<PrimaryWindow>>,
    monitors: Query<&Monitor>,
    mut screen: ResMut<ScreenRefresh>,
) {
    let refresh = window
        .single()
        .ok()
        .and_then(|on| monitors.get(on.0).ok())
        .and_then(|monitor| monitor.refresh_rate_millihertz);
    screen.set_if_neq(ScreenRefresh(refresh));
}

fn limit_frame_rate(
    preferences: Option<Res<UserPreferences>>,
    background_cap: Res<BackgroundCapEnabled>,
    screen: Res<ScreenRefresh>,
    app_scene: Option<Res<AppScene>>,
    windows: Query<&Window>,
    mut revision: Local<Option<u64>>,
    mut user_cap: Local<Option<Duration>>,
    mut pacer: Local<FramePacer>,
) {
    let Some(preferences) = preferences else {
        return;
    };
    let current = preferences.revision();
    if *revision != Some(current) || screen.is_changed() {
        *revision = Some(current);
        *user_cap = preferred_cap(&preferences.snapshot(), *screen);
    }
    let unfocused = !windows.is_empty() && windows.iter().all(|window| !window.focused);
    let target = match app_scene {
        Some(scene) if background_cap.0 && unfocused => {
            Some(background_frame_duration(*user_cap, scene.current))
        }
        _ => *user_cap,
    };
    pacer.set_target(target);
    if let Some(deadline) = pacer.deadline(Instant::now()) {
        wait_until(deadline);
    }
}
