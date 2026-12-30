//! Yellow notice in the top-left corner when something outside the game, usually a driver profile,
//! holds it well below the frame rate its settings ask for. It shows once per session and leaves by
//! itself, or with its Dismiss button (mouse, touch or Ctrl + D).

use bevy::prelude::*;
use bevy::text::LineBreak;
use bevy::ui::{ComputedNode, UiGlobalTransform};
use bevy::window::PrimaryWindow;
use heaven_app::{GameArea, overlay_rem};

use super::script_errors::{
    SCRIPT_ERROR_FONT_PATH, SCRIPT_ERROR_FONT_SIZE, ScriptErrorCamera, ScriptErrorPanel,
    corner_panel, corner_panel_text, script_error_panel_top, spawn_script_error_overlay,
};
use super::{AppScene, LoadingScreenState};
use crate::core::frame_limiter::{ScreenRefresh, preferred_cap};
use crate::core::frame_timer::{FrameTimer, FrameTimerPlugin, FrameWork};
use crate::core::preferences::{PreferencesData, UserPreferences, VSyncMode};
use crate::mods::ModRegistry;
use crate::play::scene::PlayState;
use crate::play::types::PlayPhase;

/// Shown as about (255, 222, 51): UI colours come out darker than written, because the UI pass writes
/// linear values into the gamma-encoded target (`core::render::compositing`).
const FPS_WARNING_RGB: [f32; 3] = [1.0, 0.94, 0.485];
/// In view before it leaves by itself, fading in included.
const NOTICE_SECONDS: f32 = 10.0;
const FADE_IN_SECONDS: f32 = 0.3;
/// Slow enough to catch it with the pointer.
const FADE_OUT_SECONDS: f32 = 1.0;
const DISMISS_SECONDS: f32 = 0.2;

const PANEL_ALPHA: f32 = 0.88;
const BUTTON_ALPHA: f32 = 0.12;
const BUTTON_HOVER_ALPHA: f32 = 0.35;

/// The frame rate is judged once per window.
const WINDOW_SECONDS: f64 = 1.0;
/// Low windows in a row before warning.
const LOW_WINDOWS: usize = 5;
/// Share of the expected frame rate below which a window is low.
const LOW_SHARE: f64 = 0.85;
/// A cap repeats the same rate every window (HYPR-RX Eco measured 60.0 to 60.8), while a computer
/// at its own limit wanders by more than this share.
const STEADY_SHARE: f64 = 0.02;
/// A longer frame is a load or a hitch, which says nothing about the sustained rate.
const HITCH_SECONDS: f64 = 0.25;

/// Share of each frame the GPU works above which it may be the one setting the pace. Measured: 0.11
/// under a 60 FPS cap, 0.72 on an integrated GPU at its limit (part of the work is not timed).
const GPU_BUSY_SHARE: f64 = 0.5;
/// Share of the time the game waits for the screen below which its own work sets the pace.
const WAITING_SHARE: f64 = 0.25;

/// Frame rate the settings should give on this screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ExpectedFps {
    pub(crate) fps: f64,
    /// Refresh rate VSync ties frames to: a late computer drops to a whole fraction of it.
    pub(crate) vsync_hz: Option<f64>,
}

/// The game is held at `fps`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FpsCap {
    pub(crate) fps: f64,
    pub(crate) expected: f64,
}

/// `None` when nothing says how fast the game should run. With no limit at all, any computer that
/// is held back is expected to reach at least the refresh rate.
pub(crate) fn expected_fps(prefs: &PreferencesData, screen: ScreenRefresh) -> Option<ExpectedFps> {
    let refresh = screen.0.map(|mhz| f64::from(mhz) / 1000.0);
    let cap = preferred_cap(prefs, screen).map(|frame| 1.0 / frame.as_secs_f64());
    let vsync_hz = refresh.filter(|_| prefs.vsync_mode != VSyncMode::Off);
    let fps = match (cap, vsync_hz) {
        (Some(cap), Some(hz)) => cap.min(hz),
        (Some(cap), None) => cap,
        (None, _) => refresh?,
    };
    Some(ExpectedFps { fps, vsync_hz })
}

/// Looks for an outside cap in the frame times. A computer that cannot keep up is left alone: its
/// player can do little about it, and the notice would only be in the way.
#[derive(Debug, Default)]
pub(crate) struct FpsWatch {
    expected: Option<ExpectedFps>,
    frames: u32,
    elapsed: f64,
    low: Vec<f64>,
    /// Measured since the rate went low.
    gpu_seconds: Vec<f64>,
    waited: f64,
    timed: f64,
    warned: bool,
}

impl FpsWatch {
    fn restart(&mut self) {
        self.frames = 0;
        self.elapsed = 0.0;
        self.low.clear();
        self.gpu_seconds.clear();
        self.waited = 0.0;
        self.timed = 0.0;
    }

    /// Whether the rate is low, so that measuring the frames would tell why.
    pub(crate) fn wants_frame_work(&self) -> bool {
        !self.low.is_empty()
    }

    /// Adds one frame. `expected` is `None` while the frame rate means nothing (loading, paused, in
    /// the background).
    pub(crate) fn observe(
        &mut self,
        frame_seconds: f64,
        work: FrameWork,
        expected: Option<ExpectedFps>,
    ) -> Option<FpsCap> {
        if self.warned {
            return None;
        }
        if expected != self.expected {
            self.expected = expected;
            self.restart();
        }
        let expected = expected?;
        if frame_seconds > HITCH_SECONDS {
            self.restart();
            return None;
        }
        if self.wants_frame_work() {
            self.gpu_seconds.extend(work.gpu_seconds);
            self.waited += work.waited_seconds;
            self.timed += frame_seconds;
        }
        self.frames += 1;
        self.elapsed += frame_seconds;
        if self.elapsed < WINDOW_SECONDS {
            return None;
        }
        let fps = f64::from(self.frames) / self.elapsed;
        self.frames = 0;
        self.elapsed = 0.0;
        if fps >= expected.fps * LOW_SHARE {
            self.restart();
            return None;
        }
        self.low.push(fps);
        if self.low.len() < LOW_WINDOWS {
            return None;
        }
        // The first low window can be half normal, half capped.
        let cap = outside_cap(
            &self.low[1..],
            &mut self.gpu_seconds,
            self.waited / self.timed,
            expected,
        );
        self.restart();
        self.warned = cap.is_some();
        cap
    }
}

fn outside_cap(
    windows: &[f64],
    gpu_seconds: &mut [f64],
    waiting_share: f64,
    expected: ExpectedFps,
) -> Option<FpsCap> {
    let fps = windows.iter().sum::<f64>() / windows.len() as f64;
    let near = |rate: f64| (rate - fps).abs() <= fps * STEADY_SHARE;
    let steady = windows.iter().all(|window| near(*window));
    let late_vsync = expected.vsync_hz.is_some_and(|hz| {
        let intervals = (hz / fps).round();
        intervals >= 2.0 && near(hz / intervals)
    });
    // Devices without timestamp queries have no GPU times; the rest still decides.
    gpu_seconds.sort_by(f64::total_cmp);
    let gpu_busy = gpu_seconds
        .get(gpu_seconds.len() / 2)
        .is_some_and(|median| median * fps >= GPU_BUSY_SHARE);
    let waiting = waiting_share >= WAITING_SHARE;
    (steady && !late_vsync && !gpu_busy && waiting).then_some(FpsCap {
        fps,
        expected: expected.fps,
    })
}

pub(crate) fn fps_warning_text(cap: &FpsCap) -> String {
    format!(
        "FPS STUCK AT {:.0} (expected about {:.0})\n\n\
         Something outside the game seems to limit it. Check the graphics driver for a power \
         saving profile or an FPS limit (AMD: HYPR-RX Eco, Radeon Chill, Frame Rate Target \
         Control. NVIDIA: Max Frame Rate, Battery Boost).",
        cap.fps, cap.expected
    )
}

/// How the notice comes and goes. The pointer over it brings it back in full and holds it; the way
/// out starts over once the pointer leaves.
#[derive(Debug, Default)]
pub(crate) struct NoticeFade {
    opacity: f32,
    /// Until it starts to leave by itself.
    seconds_left: f32,
    dismissed: bool,
}

impl NoticeFade {
    pub(crate) fn show(&mut self) {
        self.seconds_left = NOTICE_SECONDS;
        self.dismissed = false;
    }

    pub(crate) fn dismiss(&mut self) {
        self.dismissed = true;
    }

    /// Whether it is on screen and still takes input.
    pub(crate) fn is_open(&self) -> bool {
        !self.dismissed && (self.opacity > 0.0 || self.seconds_left > 0.0)
    }

    /// Advances the fade and returns the opacity.
    pub(crate) fn step(&mut self, seconds: f32, hovered: bool) -> f32 {
        if self.dismissed {
            self.seconds_left = 0.0;
            self.opacity -= seconds / DISMISS_SECONDS;
        } else if self.seconds_left > 0.0 {
            self.seconds_left -= seconds;
            self.opacity += seconds / FADE_IN_SECONDS;
        } else if hovered && self.opacity > 0.0 {
            self.opacity = 1.0;
        } else {
            self.opacity -= seconds / FADE_OUT_SECONDS;
        }
        self.opacity = self.opacity.clamp(0.0, 1.0);
        self.opacity
    }
}

/// Takes `D` out of the frame's input when it is part of the shortcut, since it is also a note and
/// a menu key. Returns whether the shortcut was pressed.
pub(crate) fn take_dismiss_shortcut(
    keys: &mut ButtonInput<KeyCode>,
    open: bool,
    holding: &mut bool,
) -> bool {
    let ctrl = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let pressed = open && ctrl && keys.just_pressed(KeyCode::KeyD);
    if pressed {
        *holding = true;
        keys.clear_just_pressed(KeyCode::KeyD);
    }
    // Its release belongs to the shortcut too.
    if *holding && !keys.pressed(KeyCode::KeyD) {
        *holding = false;
        keys.clear_just_released(KeyCode::KeyD);
    }
    pressed
}

#[derive(Resource, Default)]
struct FpsNotice {
    fade: NoticeFade,
    hovered: bool,
    button_hovered: bool,
}

#[derive(Component)]
struct FpsWarningPanel;

#[derive(Component)]
struct FpsWarningBody;

#[derive(Component)]
struct DismissButton;

/// Part of the notice that fades with it; holds the opacity of its background in full view.
#[derive(Component)]
struct Fades(f32);

pub(crate) struct FpsWarningPlugin {
    /// Off for runs driven from outside the window (frame capture, editor bridge).
    pub(crate) enabled: bool,
}

impl Plugin for FpsWarningPlugin {
    fn build(&self, app: &mut App) {
        if self.enabled {
            app.add_plugins(FrameTimerPlugin)
                .init_resource::<FpsNotice>()
                .add_systems(Startup, spawn_fps_warning.after(spawn_script_error_overlay))
                // Before anything reads the keys, replays included.
                .add_systems(
                    PreUpdate,
                    take_notice_input
                        .after(bevy::input::InputSystems)
                        .after(crate::core::input::gamepad::inject_gamepad_actions)
                        .before(crate::play::replay::drive_replay_input),
                )
                .add_systems(Update, (watch_frame_rate, draw_notice).chain());
        }
    }
}

fn spawn_fps_warning(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mods: Res<ModRegistry>,
    cameras: Query<Entity, With<ScriptErrorCamera>>,
) {
    let Ok(camera) = cameras.single() else {
        return;
    };
    let font_path = mods
        .resolve_asset_server_path(SCRIPT_ERROR_FONT_PATH)
        .unwrap_or_else(|| SCRIPT_ERROR_FONT_PATH.to_string());
    let font: Handle<Font> = asset_server.load(font_path);
    let [r, g, b] = FPS_WARNING_RGB;
    let color = Color::srgb(r, g, b);
    let label = |text: &str| {
        (
            Text::new(text),
            TextFont {
                font: font.clone().into(),
                font_size: FontSize::Rem(overlay_rem(SCRIPT_ERROR_FONT_SIZE)),
                ..default()
            },
            TextColor(color),
            Fades(0.0),
        )
    };
    // A bordered box around a key's name, like a key cap.
    let key = || {
        (
            Node {
                padding: UiRect::axes(Val::Rem(overlay_rem(5.0)), Val::Rem(overlay_rem(1.0))),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: BorderRadius::all(Val::Rem(overlay_rem(3.0))),
                ..default()
            },
            BorderColor::all(color),
            Fades(0.0),
        )
    };
    commands
        .spawn((
            corner_panel(camera, color),
            FpsWarningPanel,
            Fades(PANEL_ALPHA),
        ))
        .with_children(|panel| {
            panel
                .spawn(Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Rem(overlay_rem(8.0)),
                    ..default()
                })
                .with_children(|column| {
                    column.spawn((
                        corner_panel_text(font.clone(), color, LineBreak::WordBoundary),
                        FpsWarningBody,
                        Fades(0.0),
                    ));
                    column
                        .spawn((
                            Node {
                                align_self: AlignSelf::FlexEnd,
                                align_items: AlignItems::Center,
                                column_gap: Val::Rem(overlay_rem(6.0)),
                                padding: UiRect::axes(
                                    Val::Rem(overlay_rem(12.0)),
                                    Val::Rem(overlay_rem(6.0)),
                                ),
                                border: UiRect::all(Val::Px(1.0)),
                                border_radius: BorderRadius::all(Val::Rem(overlay_rem(4.0))),
                                ..default()
                            },
                            BackgroundColor(color),
                            BorderColor::all(color),
                            DismissButton,
                            Fades(BUTTON_ALPHA),
                        ))
                        .with_children(|button| {
                            button.spawn(label("Dismiss"));
                            button.spawn(key()).with_child(label("Ctrl"));
                            button.spawn(label("+"));
                            button.spawn(key()).with_child(label("D"));
                        });
                });
        });
}

/// Mouse, touch and keyboard on the notice.
fn take_notice_input(
    mut notice: ResMut<FpsNotice>,
    keys: Option<ResMut<ButtonInput<KeyCode>>>,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    touches: Option<Res<Touches>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    panel: Query<(&ComputedNode, &UiGlobalTransform), With<FpsWarningPanel>>,
    button: Query<(&ComputedNode, &UiGlobalTransform), With<DismissButton>>,
    mut holding: Local<bool>,
) {
    let open = notice.fade.is_open();
    let shortcut =
        keys.is_some_and(|mut keys| take_dismiss_shortcut(&mut keys, open, &mut holding));
    if !open {
        notice.hovered = false;
        notice.button_hovered = false;
        return;
    }
    let Ok(window) = windows.single() else {
        return;
    };
    let on_panel = |point: Vec2| {
        panel
            .iter()
            .any(|(node, transform)| node.contains_point(*transform, point))
    };
    let on_button = |point: Vec2| {
        button
            .iter()
            .any(|(node, transform)| node.contains_point(*transform, point))
    };
    // Touches come in logical pixels, laid out nodes in physical ones.
    let scale = window.scale_factor();
    let cursor = window.physical_cursor_position();
    let touched = touches.as_ref().is_some_and(|touches| {
        touches
            .iter()
            .any(|touch| on_panel(touch.position() * scale))
    });
    let tapped = touches.as_ref().is_some_and(|touches| {
        touches
            .iter_just_pressed()
            .any(|touch| on_button(touch.position() * scale))
    });
    notice.hovered = touched || cursor.is_some_and(on_panel);
    notice.button_hovered = cursor.is_some_and(on_button);
    let clicked =
        notice.button_hovered && mouse.is_some_and(|mouse| mouse.just_pressed(MouseButton::Left));
    if shortcut || clicked || tapped {
        notice.fade.dismiss();
    }
}

#[allow(clippy::too_many_arguments)] // One Bevy system reading its inputs; no shared state to group.
fn watch_frame_rate(
    time: Res<Time<Real>>,
    prefs: Option<Res<UserPreferences>>,
    screen: Res<ScreenRefresh>,
    timer: Res<FrameTimer>,
    app_scene: Res<AppScene>,
    loading: Res<LoadingScreenState>,
    play: Option<Res<PlayState>>,
    windows: Query<&Window>,
    mut notice: ResMut<FpsNotice>,
    mut bodies: Query<&mut Text, With<FpsWarningBody>>,
    mut watch: Local<FpsWatch>,
    mut settings: Local<(Option<u64>, Option<ExpectedFps>)>,
) {
    let Some(prefs) = prefs else {
        return;
    };
    let revision = Some(prefs.revision());
    if settings.0 != revision || screen.is_changed() {
        *settings = (revision, expected_fps(&prefs.snapshot(), *screen));
    }
    let playing = app_scene.current == super::ActiveScene::Play;
    let busy = loading.is_active()
        || app_scene.pending_launch.is_some()
        || (playing
            && play.is_some_and(|play| {
                matches!(play.phase, PlayPhase::Loading | PlayPhase::Paused(_))
            }));
    let focused = windows.iter().any(|window| window.focused);
    let expected = settings.1.filter(|_| focused && !busy);

    let cap = watch.observe(time.delta_secs_f64(), timer.take(), expected);
    timer.set_wanted(watch.wants_frame_work());
    if let Some(cap) = cap {
        let text = fps_warning_text(&cap);
        warn!("{}", text.replace("\n\n", ". "));
        for mut body in &mut bodies {
            **body = text.clone();
        }
        notice.fade.show();
    }
}

fn draw_notice(
    time: Res<Time<Real>>,
    area: Res<GameArea>,
    overlay_bottom: Option<Res<heaven_app::DebugDisplayBottom>>,
    mut notice: ResMut<FpsNotice>,
    errors: Query<(&Node, &ComputedNode), (With<ScriptErrorPanel>, Without<FpsWarningPanel>)>,
    mut panels: Query<&mut Node, With<FpsWarningPanel>>,
    mut parts: Query<(
        &Fades,
        Option<&mut BackgroundColor>,
        Option<&mut BorderColor>,
        Option<&mut TextColor>,
        Has<DismissButton>,
    )>,
    mut drawn: Local<(f32, bool)>,
) {
    let hovered = notice.hovered;
    let opacity = notice.fade.step(time.delta_secs(), hovered);
    let shown = opacity > 0.0;
    if !shown && drawn.0 == 0.0 {
        return;
    }
    if *drawn != (opacity, notice.button_hovered) {
        *drawn = (opacity, notice.button_hovered);
        for (fades, background, border, text, is_button) in &mut parts {
            if let Some(mut background) = background {
                let lit = is_button && notice.button_hovered;
                let alpha = if lit { BUTTON_HOVER_ALPHA } else { fades.0 };
                background.0.set_alpha(alpha * opacity);
            }
            if let Some(mut border) = border {
                *border = BorderColor::all(border.top.with_alpha(opacity));
            }
            if let Some(mut text) = text {
                text.0.set_alpha(opacity);
            }
        }
    }
    // Below the script error panel while that one is open.
    let above = errors
        .iter()
        .find(|(node, _)| node.display != Display::None)
        .map(|(node, computed)| {
            let top = match node.top {
                Val::Rem(top) => top / overlay_rem(1.0),
                _ => 0.0,
            };
            top + computed.size().y / area.overlay_scale()
        })
        .unwrap_or_else(|| overlay_bottom.map_or(0.0, |bottom| bottom.0));
    let top = Val::Rem(overlay_rem(script_error_panel_top(above)));
    let display = if shown { Display::Flex } else { Display::None };
    for mut node in &mut panels {
        if node.display != display || node.top != top {
            node.display = display;
            node.top = top;
        }
    }
}
