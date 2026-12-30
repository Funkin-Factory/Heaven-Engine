//! Window resizing: the 1280x720 game scaled into the window (`heaven_app::GameArea`) and what
//! depends on it.

use bevy::camera::{CameraUpdateSystems, RenderTarget, ScalingMode, Viewport};
use bevy::prelude::*;
use bevy::render::camera::camera_system;
use bevy::render::texture::ManualTextureViews;
use bevy::text::{FontAtlasKey, FontAtlasSet, FontHinting, FontSmoothing, RemSize};
use bevy::window::{
    PrimaryWindow, WindowCreated, WindowMode, WindowResized, WindowScaleFactorChanged,
};
use heaven_app::{GameArea, GameAreaPlugin, SelfPlacedCamera, enter_fullscreen};

use crate::input::Controls;
use crate::play::camera::hud::{HudCamera, OverlayCamera, spawn_hud_camera};
use crate::play::plugin::transition_freeze::frozen_frame_sprite;
use crate::play::shaders::rain_post::RainCameraEffect;
use crate::play::shaders::stage_blend_post::StageBlendPostUniform;
use crate::play::shaders::systems::follow_game_area;
use crate::ui::fullscreen::toggle_fullscreen_on_key;

fn area(width: u32, height: u32) -> (UVec2, UVec2) {
    let area = GameArea::in_window(width, height).expect("the window is not empty");
    (area.origin, area.size)
}

fn resize(app: &mut App, width: u32, height: u32) {
    let mut windows = app
        .world_mut()
        .query_filtered::<&mut Window, With<PrimaryWindow>>();
    let mut window = windows
        .single_mut(app.world_mut())
        .expect("one primary window");
    window.resolution.set_physical_resolution(width, height);
    app.update();
}

/// An app with a 1600x900 window on a 125 % screen, where the game opens at its own size.
fn app_with_window() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, GameAreaPlugin));
    let mut window = Window::default();
    window.resolution.set_scale_factor(1.25);
    app.world_mut().spawn((window, PrimaryWindow));
    app
}

/// The part of the window a camera draws to and the world size it shows there.
fn view(app: &App, camera: Entity) -> (Option<(UVec2, UVec2)>, Option<Vec2>) {
    let camera = app.world().entity(camera);
    let viewport = camera
        .get::<Camera>()
        .and_then(|c| c.viewport.as_ref())
        .map(|v| (v.physical_position, v.physical_size));
    let size = match camera.get::<Projection>() {
        Some(Projection::Orthographic(ortho)) => match ortho.scaling_mode {
            ScalingMode::Fixed { width, height } => Some(Vec2::new(width, height)),
            _ => None,
        },
        _ => None,
    };
    (viewport, size)
}

const GAME: Vec2 = Vec2::new(1280.0, 720.0);

#[test]
fn the_game_keeps_16_by_9_centered_in_any_window() {
    // Exact 16:9 fills the entire window with zero bars.
    assert_eq!(area(1920, 1080), (UVec2::ZERO, UVec2::new(1920, 1080)));
    // Ultrawide 21:9 (2560x1080) centers a 1920x1080 area with side bars.
    assert_eq!(
        area(2560, 1080),
        (UVec2::new(320, 0), UVec2::new(1920, 1080))
    );
    // 4:3 (1280x960) centers a 1280x720 area with top/bottom bars.
    assert_eq!(area(1280, 960), (UVec2::new(0, 120), UVec2::new(1280, 720)));
    // A minimized window has no area.
    assert_eq!(GameArea::in_window(0, 0), None);
    assert_eq!(GameArea::in_window(1280, 0), None);
}

#[test]
fn the_area_never_leaves_the_window() {
    for width in (1..2600).step_by(37) {
        for height in (1..1500).step_by(41) {
            let (origin, size) = area(width, height);
            assert!(size.x > 0 && size.y > 0, "{width}x{height}");
            assert!(origin.x + size.x <= width, "{width}x{height}");
            assert!(origin.y + size.y <= height, "{width}x{height}");
            assert!(size.x == width || size.y == height, "{width}x{height}");
        }
    }
}

#[test]
fn every_camera_of_the_window_scales_with_it_in_menus_and_songs() {
    let mut app = app_with_window();
    spawn_hud_camera(&mut app.world_mut().commands());
    let main = app.world_mut().spawn((Camera2d, IsDefaultUiCamera)).id();
    let overlay = app.world_mut().spawn((Camera2d, SelfPlacedCamera)).id();
    let offscreen = app
        .world_mut()
        .spawn((Camera2d, RenderTarget::from(Handle::<Image>::default())))
        .id();
    app.world_mut().flush();
    let hud = app
        .world_mut()
        .query_filtered::<Entity, Or<(With<HudCamera>, With<OverlayCamera>)>>()
        .iter(app.world())
        .collect::<Vec<_>>();
    assert_eq!(hud.len(), 2);

    let sizes = [
        (960, 540),
        (1920, 1080),
        (1800, 720),
        (900, 960),
        (1600, 900),
    ];
    for (width, height) in sizes {
        resize(&mut app, width, height);
        let (origin, size) = area(width, height);
        let expected = (size != UVec2::new(width, height)).then_some((origin, size));
        for camera in hud.iter().copied().chain([main]) {
            assert_eq!(view(&app, camera), (expected, Some(GAME)));
        }
        // Whole-window overlays and offscreen textures are not the game.
        assert_eq!(view(&app, overlay), (None, None));
        assert_eq!(view(&app, offscreen), (None, None));
    }

    // Minimizing reports an empty window: the last view stays.
    resize(&mut app, 1800, 720);
    let before = view(&app, main);
    resize(&mut app, 0, 0);
    assert_eq!(view(&app, main), before);

    // Bars, and whatever no stage covers, are black.
    assert_eq!(app.world().resource::<ClearColor>().0, Color::BLACK);
}

#[test]
fn interface_pixels_follow_the_game_and_overlays_stay_readable() {
    let mut app = app_with_window();
    // Physical pixels of one `Val::Px` (game) and of one overlay pixel at this window size.
    let mut scales = |width, height| {
        resize(&mut app, width, height);
        let game = app.world().resource::<UiScale>().0 * 1.25;
        let rem = app.world().resource::<RemSize>().0;
        (game, heaven_app::overlay_rem(1.0) * rem * game)
    };
    for (size, game, overlay) in [
        ((1600, 900), 1.25, 1.25),
        ((1920, 1080), 1.5, 1.5),
        // V-Slice's counter never shrinks below its own size.
        ((640, 360), 0.5, 1.0),
        // Bars do not count.
        ((1800, 720), 1.0, 1.0),
    ] {
        let (g, o) = scales(size.0, size.1);
        assert!((g - game).abs() < 1e-3, "{size:?}: {g}");
        assert!((o - overlay).abs() < 1e-3, "{size:?}: {o}");
    }
}

#[test]
fn dragging_the_window_does_not_pile_up_glyph_atlases() {
    let mut app = app_with_window();
    app.init_resource::<FontAtlasSet>();
    resize(&mut app, 1600, 900);
    let mut most = 0;
    for step in 0..200 {
        // Each size draws its text into an atlas of its own.
        let key = FontAtlasKey {
            id: 0,
            index: 0,
            font_size_bits: step,
            variations_hash: 0,
            hinting: FontHinting::Disabled,
            font_smoothing: FontSmoothing::AntiAliased,
        };
        app.world_mut()
            .resource_mut::<FontAtlasSet>()
            .insert(key, Vec::new());
        resize(&mut app, 1600 - step * 2, 900 - step);
        most = most.max(app.world().resource::<FontAtlasSet>().len());
    }
    assert!(most <= 16, "{most} atlases");
}

#[test]
fn the_frozen_frame_between_songs_leaves_the_bars_out() {
    // A capture of a wide window holds bars at its sides; the game's camera has none.
    let sprite = frozen_frame_sprite(1800, 720);
    assert_eq!(sprite.custom_size, Some(GAME));
    assert_eq!(sprite.rect, Some(Rect::new(260.0, 0.0, 1540.0, 720.0)));
    let sprite = frozen_frame_sprite(1920, 1080);
    assert_eq!(sprite.rect, Some(Rect::new(0.0, 0.0, 1920.0, 1080.0)));
}

#[test]
fn screen_shaders_learn_which_part_of_the_window_is_the_game() {
    let mut app = App::new();
    app.insert_resource(GameArea::in_window(2560, 1080).expect("not empty"))
        .add_systems(Update, follow_game_area);
    let camera = app
        .world_mut()
        .spawn((
            RainCameraEffect::default(),
            StageBlendPostUniform::default(),
        ))
        .id();
    app.update();
    let camera = app.world().entity(camera);
    let expected = Vec4::new(0.125, 0.0, 0.75, 1.0);
    let rain = camera.get::<RainCameraEffect>().expect("rain");
    assert_eq!(rain.area, expected);
    let blend = camera.get::<StageBlendPostUniform>().expect("blend");
    assert_eq!(blend.area, expected);
}

fn press_fullscreen_key(app: &mut App) -> Window {
    let mut keys = ButtonInput::<KeyCode>::default();
    keys.press(KeyCode::F11);
    app.insert_resource(keys);
    app.update();
    primary_window(app)
}

fn primary_window(app: &mut App) -> Window {
    app.world_mut()
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .single(app.world())
        .expect("one primary window")
        .clone()
}

#[test]
fn the_fullscreen_key_switches_the_window_mode_and_back() {
    let mut app = App::new();
    app.init_resource::<Controls>()
        .init_resource::<ButtonInput<KeyCode>>()
        .add_systems(Update, toggle_fullscreen_on_key);
    let resolution = (1800, 720).into();
    app.world_mut().spawn((
        Window {
            resolution,
            ..default()
        },
        PrimaryWindow,
    ));
    let window = press_fullscreen_key(&mut app);
    assert!(matches!(window.mode, WindowMode::BorderlessFullscreen(_)));
    let window = press_fullscreen_key(&mut app);
    assert_eq!(window.mode, WindowMode::Windowed);
    // The system gives the window its earlier size back; asking for one here would be ignored on
    // Wayland, which still has the window in fullscreen.
    assert_eq!(window.physical_size(), UVec2::new(1800, 720));
}

#[test]
fn a_fullscreen_start_leaves_a_window_of_the_games_size_to_go_back_to() {
    // The window as `build_app` creates it: only its size at that moment is remembered.
    let mut app = App::new();
    app.add_systems(Startup, enter_fullscreen);
    app.world_mut().spawn((
        Window {
            visible: false,
            ..default()
        },
        PrimaryWindow,
    ));
    let before = primary_window(&mut app);
    assert_eq!((before.mode, before.size()), (WindowMode::Windowed, GAME));
    app.update();
    let window = primary_window(&mut app);
    assert!(matches!(window.mode, WindowMode::BorderlessFullscreen(_)));
    assert!(window.visible);
    assert_eq!(window.size(), GAME);
}

/// Scale factors desktops use: Wayland sends multiples of 1/120, X11 has Xft.dpi / 96.
fn linux_scales() -> impl Iterator<Item = f64> {
    let wayland = (60..=480).map(|n| f64::from(n) / 120.0);
    let x11 = (72..=288).map(|dpi| f64::from(dpi) / 96.0);
    wayland.chain(x11)
}

#[test]
fn rounding_the_scaled_window_never_leaves_a_bar() {
    // winit rounds each side of the 1280x720 window on its own (1707x960 at 1.3333).
    for scale in linux_scales() {
        let side = |logical: f64| (logical * scale).round() as u32;
        let window = UVec2::new(side(1280.0), side(720.0));
        assert_eq!(area(window.x, window.y), (UVec2::ZERO, window), "{scale}");
    }
}

#[test]
fn tiled_and_odd_window_sizes_fit() {
    // A tiling compositor ignores the size asked for.
    for (window, expected) in [
        // Half of a 1920x1080 screen, and a quarter less a panel.
        ((960, 1048), (UVec2::new(0, 254), UVec2::new(960, 540))),
        ((957, 511), (UVec2::new(24, 0), UVec2::new(909, 511))),
        // A narrow column and a very low row.
        ((301, 1405), (UVec2::new(0, 618), UVec2::new(301, 170))),
        ((2558, 97), (UVec2::new(1193, 0), UVec2::new(173, 97))),
    ] {
        assert_eq!(area(window.0, window.1), expected, "{window:?}");
    }
}

/// `app_with_window` plus Bevy's own camera update, which reacts to the window's messages.
fn app_with_camera_updates() -> App {
    let mut app = app_with_window();
    add_camera_updates(&mut app);
    app
}

fn add_camera_updates(app: &mut App) {
    app.init_resource::<Assets<Image>>()
        .init_resource::<ManualTextureViews>()
        .add_message::<AssetEvent<Image>>()
        .add_message::<WindowCreated>()
        .add_message::<WindowResized>()
        .add_systems(PostUpdate, camera_system.in_set(CameraUpdateSystems));
}

#[test]
fn bevy_alone_rescales_viewports_with_the_screen() {
    // Why `GameAreaPlugin` steps in. If this fails, Bevy no longer does it and
    // `keep_viewports_on_rescale` can go.
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_message::<WindowScaleFactorChanged>();
    add_camera_updates(&mut app);
    app.world_mut().spawn((Window::default(), PrimaryWindow));
    let viewport = Viewport {
        physical_position: UVec2::new(200, 0),
        physical_size: UVec2::new(400, 400),
        ..default()
    };
    let camera = Camera {
        viewport: Some(viewport),
        ..default()
    };
    let camera = app.world_mut().spawn((Camera2d, camera)).id();
    change_window(&mut app, 1.0, 1800, 720);
    change_window(&mut app, 1.5, 1800, 720);
    let rescaled = (UVec2::new(300, 0), UVec2::new(600, 600));
    assert_eq!(view(&app, camera).0, Some(rescaled));
}

/// What the game gets from the system when the scale factor, the size or both change.
fn change_window(app: &mut App, scale: f32, width: u32, height: u32) {
    let mut windows = app
        .world_mut()
        .query_filtered::<(Entity, &mut Window), With<PrimaryWindow>>();
    let (entity, mut window) = windows
        .single_mut(app.world_mut())
        .expect("one primary window");
    let rescaled = window.scale_factor() != scale;
    window.resolution.set_scale_factor(scale);
    window.resolution.set_physical_resolution(width, height);
    if rescaled {
        app.world_mut().write_message(WindowScaleFactorChanged {
            window: entity,
            scale_factor: scale.into(),
        });
    }
    app.world_mut().write_message(WindowResized {
        window: entity,
        width: width as f32 / scale,
        height: height as f32 / scale,
    });
    app.update();
}

#[test]
fn a_new_scale_factor_does_not_move_the_game_even_for_one_frame() {
    let mut app = app_with_camera_updates();
    let main = app.world_mut().spawn(Camera2d).id();
    let pip = app.world_mut().spawn((Camera2d, SelfPlacedCamera)).id();
    for (scale, width, height) in [
        (1.0, 1800, 720),
        // The scale arrives once the window exists, with the size in physical pixels.
        (1.25, 2250, 900),
        (1.5, 2700, 1080),
        // Another scale with the same size, as in a tiling compositor.
        (1.0, 2700, 1080),
        (1.25, 2700, 1080),
        // Another size with the same scale.
        (1.25, 957, 1011),
        // Smaller screen: a rescaled viewport would not even fit.
        (1.0, 640, 700),
    ] {
        let window = UVec2::new(width, height);
        let (origin, size) = area(width, height);
        // A camera that places itself has done so before Bevy's update.
        let placed = (origin + size / 4, size / 2);
        app.world_mut()
            .get_mut::<Camera>(pip)
            .expect("camera")
            .viewport = Some(Viewport {
            physical_position: placed.0,
            physical_size: placed.1,
            ..default()
        });
        change_window(&mut app, scale, width, height);
        let case = format!("{width}x{height} at {scale}");
        assert_eq!(
            view(&app, main),
            (Some((origin, size)), Some(GAME)),
            "{case}"
        );
        assert_eq!(view(&app, pip).0, Some(placed), "{case}");
        for camera in [main, pip] {
            let camera = app.world().get::<Camera>(camera).expect("camera");
            assert_eq!(camera.physical_target_size(), Some(window), "{case}");
            assert_eq!(camera.target_scaling_factor(), Some(scale), "{case}");
        }
        // One `Val::Px` is one game pixel whatever the screen's scale.
        let px = app.world().resource::<UiScale>().0 * scale;
        assert!((px - size.y as f32 / 720.0).abs() < 2e-3, "{case}: {px}");
    }
}
