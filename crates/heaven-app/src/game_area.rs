//! Where the 1280x720 game is drawn inside the window.
//!
//! Follows what V-Slice does while its window is resized (`funkin.ui.FullScreenScaleMode`,
//! `onMeasureAwait`): the whole game keeps its size in game pixels, is scaled by one factor to the
//! largest size that fits, and is centered over black bars. Everything inside the game scales with
//! it. Overlays outside of it, such as the performance counter, cover the whole window and scale
//! too, but never below their own size (`Main.repositionCounters`).

use bevy::camera::{
    CameraUpdateSystems, NormalizedRenderTarget, RenderTarget, ScalingMode, Viewport,
};
use bevy::prelude::*;
use bevy::text::{DEFAULT_REM_SIZE_PX, FontAtlasSet, RemSize, TextLayout};
use bevy::time::Real;
use bevy::ui::UiSystems;
use bevy::window::{PrimaryWindow, WindowRef, WindowScaleFactorChanged};

/// Size of the game in its own pixels, whatever the window's size.
pub const GAME_WIDTH: f32 = 1280.0;
pub const GAME_HEIGHT: f32 = 720.0;

/// Part of the window the game covers, in physical pixels.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameArea {
    pub origin: UVec2,
    pub size: UVec2,
    pub window: UVec2,
}

impl Default for GameArea {
    fn default() -> Self {
        let size = UVec2::new(GAME_WIDTH as u32, GAME_HEIGHT as u32);
        Self {
            origin: UVec2::ZERO,
            size,
            window: size,
        }
    }
}

impl GameArea {
    /// The centered 16:9 area of a window (or an image of one) of this size, `None` when it is
    /// empty, as while minimized. Rounds up like V-Slice.
    pub fn in_window(width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let window = UVec2::new(width, height);
        // Whole-number arithmetic: 1280:720 is 16:9.
        let (w, h) = (u64::from(width), u64::from(height));
        let size = if w * 9 > h * 16 {
            UVec2::new((h * 16).div_ceil(9) as u32, height)
        } else {
            UVec2::new(width, (w * 9).div_ceil(16) as u32)
        }
        .min(window);
        let bars = window - size;
        Some(Self {
            origin: UVec2::new(bars.x.div_ceil(2), bars.y.div_ceil(2)),
            size,
            window,
        })
    }

    /// Physical pixels per game pixel.
    pub fn scale(&self) -> f32 {
        (self.size.x as f32 / GAME_WIDTH).max(self.size.y as f32 / GAME_HEIGHT)
    }

    /// Physical pixels per pixel of an overlay sized in [`overlay_rem`].
    pub fn overlay_scale(&self) -> f32 {
        self.scale().max(1.0)
    }

    /// Whether black bars surround the game.
    pub fn has_bars(&self) -> bool {
        self.size != self.window
    }

    /// The area as `(left, top, width, height)` fractions of the window, for shaders that read
    /// the whole window's texture.
    pub fn uv_rect(&self) -> Vec4 {
        let window = self.window.as_vec2();
        let (origin, size) = (self.origin.as_vec2() / window, self.size.as_vec2() / window);
        Vec4::new(origin.x, origin.y, size.x, size.y)
    }
}

/// A camera drawing to the window whose viewport and projection [`GameArea`] leaves alone: the
/// overlays that cover the whole window, and cameras that place themselves.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct SelfPlacedCamera;

/// `Val::Rem` / `FontSize::Rem` value for `px` pixels of a window overlay. `Val::Px` in Bevy UI is
/// a game pixel and shrinks with the game; these do not go below one physical pixel.
pub const fn overlay_rem(px: f32) -> f32 {
    px / DEFAULT_REM_SIZE_PX
}

/// The system set that fits the cameras, in `PostUpdate`.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct FitGameArea;

pub struct GameAreaPlugin;

impl Plugin for GameAreaPlugin {
    fn build(&self, app: &mut App) {
        // Black bars, and black where a stage draws nothing, as Flixel's cameras.
        app.insert_resource(ClearColor(Color::BLACK))
            .init_resource::<GameArea>()
            .init_resource::<UiScale>()
            .init_resource::<RemSize>()
            .add_message::<WindowScaleFactorChanged>()
            .add_systems(Update, drop_outgrown_glyphs)
            .add_systems(
                PostUpdate,
                (update_game_area, fit_cameras, keep_viewports_on_rescale)
                    .chain()
                    .in_set(FitGameArea)
                    .before(CameraUpdateSystems)
                    .before(UiSystems::Prepare),
            );
    }
}

/// Follows the window's size, and sizes Bevy UI so that one `Val::Px` is one game pixel.
fn update_game_area(
    windows: Query<&Window, With<PrimaryWindow>>,
    mut area: ResMut<GameArea>,
    mut ui_scale: ResMut<UiScale>,
    mut rem: ResMut<RemSize>,
) {
    let Ok(window) = windows.single() else {
        return;
    };
    let Some(next) = GameArea::in_window(window.physical_width(), window.physical_height()) else {
        return;
    };
    area.set_if_neq(next);
    // Bevy multiplies this by the screen's own scale factor.
    let next_ui = next.scale() / window.scale_factor();
    if (ui_scale.0 - next_ui).abs() > 1e-4 {
        ui_scale.0 = next_ui;
    }
    rem.set_if_neq(RemSize(
        DEFAULT_REM_SIZE_PX * next.overlay_scale() / next.scale(),
    ));
}

type FittedCamera = (With<Camera2d>, Without<SelfPlacedCamera>);

/// Shows the same 1280x720 game pixels in every camera that draws to the window.
fn fit_cameras(
    area: Res<GameArea>,
    mut cameras: Query<(&mut Camera, &mut Projection, &RenderTarget), FittedCamera>,
) {
    let viewport = area.has_bars().then_some((area.origin, area.size));
    for (mut camera, mut projection, target) in &mut cameras {
        if !matches!(target, RenderTarget::Window(WindowRef::Primary)) {
            continue;
        }
        let current = camera
            .viewport
            .as_ref()
            .map(|v| (v.physical_position, v.physical_size));
        if current != viewport {
            camera.viewport = viewport.map(|(physical_position, physical_size)| Viewport {
                physical_position,
                physical_size,
                ..default()
            });
        }
        fix_projection_size(&mut projection, Vec2::new(GAME_WIDTH, GAME_HEIGHT));
    }
}

/// Keeps Bevy from resizing the viewports when the screen's scale factor changes: `camera_system`
/// multiplies them by the change, but here they always come from the window's current size in
/// physical pixels. On Wayland the scale arrives after the window exists, and again on each screen
/// it moves to. Without the size it last knew, a camera only measures its target again.
fn keep_viewports_on_rescale(
    mut rescaled: MessageReader<WindowScaleFactorChanged>,
    primary: Query<Entity, With<PrimaryWindow>>,
    mut cameras: Query<(&mut Camera, &RenderTarget)>,
) {
    let primary = primary.iter().next();
    for event in rescaled.read() {
        for (mut camera, target) in &mut cameras {
            if let Some(NormalizedRenderTarget::Window(window)) = target.normalize(primary)
                && window.entity() == event.window
            {
                camera.computed.target_info = None;
            }
        }
    }
}

/// Makes a camera show `size` world units (before its zoom), however many pixels it covers.
pub fn fix_projection_size(projection: &mut Mut<Projection>, size: Vec2) {
    let fixed = matches!(
        &**projection,
        Projection::Orthographic(ortho)
            if matches!(ortho.scaling_mode, ScalingMode::Fixed { width, height }
                if (width - size.x).abs() < 1e-3 && (height - size.y).abs() < 1e-3)
    );
    if !fixed && let Projection::Orthographic(ortho) = &mut **projection {
        ortho.scaling_mode = ScalingMode::Fixed {
            width: size.x,
            height: size.y,
        };
    }
}

/// Drops every glyph atlas and lays out the text on screen again, which draws the glyphs it needs
/// anew. Bevy keeps one atlas (1 MiB) per font and size for the whole session.
pub fn drop_glyph_atlases<'a>(
    atlases: &mut FontAtlasSet,
    layouts: impl Iterator<Item = Mut<'a, TextLayout>>,
) {
    atlases.clear();
    for mut layout in layouts {
        layout.set_changed();
    }
}

/// UI sizes a resize may leave behind before their glyphs are dropped.
const MAX_OUTGROWN_SIZES: u32 = 12;
/// Time without a new size after which a resize is over.
const RESIZE_SETTLED_S: f32 = 0.5;

/// Dragging a window's edge draws the UI text in a new size on every step, each with its own glyph
/// atlases: drops them during a long drag and once it ends.
fn drop_outgrown_glyphs(
    time: Res<Time<Real>>,
    ui_scale: Res<UiScale>,
    atlases: Option<ResMut<FontAtlasSet>>,
    mut layouts: Query<&mut TextLayout>,
    mut last: Local<Option<f32>>,
    mut outgrown: Local<(u32, f32)>,
) {
    let Some(previous) = last.replace(ui_scale.0) else {
        return;
    };
    let (sizes, still_s) = &mut *outgrown;
    if previous != ui_scale.0 {
        *sizes += 1;
        *still_s = 0.0;
    } else {
        *still_s += time.delta_secs();
    }
    if *sizes >= MAX_OUTGROWN_SIZES || (*sizes > 0 && *still_s >= RESIZE_SETTLED_S) {
        *sizes = 0;
        if let Some(mut atlases) = atlases {
            drop_glyph_atlases(&mut atlases, layouts.iter_mut());
        }
    }
}
