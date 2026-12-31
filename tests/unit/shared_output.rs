//! One copy to the window for a stack of cameras, and the overlay cameras that rest while hidden.

use bevy::camera::CameraOutputMode;
use bevy::camera::{RenderTarget, Viewport};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use crate::core::render::shared_output::{
    Output, StackedCamera, camera_outputs, share_camera_outputs,
};
use crate::ui::script_errors::{ScriptErrorCamera, rest_script_error_camera};

fn camera(order: isize, clears: bool, viewport: Option<[u32; 4]>) -> StackedCamera {
    StackedCamera {
        order,
        clears,
        viewport: viewport.map(|[x, y, w, h]| URect::new(x, y, x + w, y + h)),
        shader: false,
    }
}

#[test]
fn only_the_top_camera_of_a_plain_stack_copies() {
    let stack = [
        camera(0, true, None),
        camera(200, false, None),
        camera(10, false, None),
    ];
    assert_eq!(
        camera_outputs(&stack),
        [Output::Skip, Output::Replace, Output::Skip]
    );
    assert_eq!(camera_outputs(&stack[..1]), [Output::Replace]);
    assert_eq!(camera_outputs(&[]), []);
}

#[test]
fn a_camera_the_top_one_does_not_cover_copies_its_own_part() {
    // Picture-in-picture on top: the game below still needs its copy, the HUD gives it.
    let game = [0, 60, 1280, 720];
    let stack = [
        camera(0, true, Some(game)),
        camera(10, false, Some(game)),
        camera(20, false, Some([100, 100, 200, 200])),
    ];
    assert_eq!(
        camera_outputs(&stack),
        [Output::Skip, Output::Replace, Output::Replace]
    );
    // Under a camera that covers the whole window, all of them rest.
    let mut stack = stack.to_vec();
    stack.push(camera(999, false, None));
    assert_eq!(
        camera_outputs(&stack),
        [Output::Skip, Output::Skip, Output::Skip, Output::Replace]
    );
    // One that covers the window is not covered by one with a viewport.
    let stack = [camera(0, true, None), camera(1, false, Some(game))];
    assert_eq!(camera_outputs(&stack), [Output::Replace, Output::Replace]);
}

#[test]
fn a_camera_copies_before_another_clears_the_texture() {
    // As the loading screen does over the game.
    let stack = [
        camera(0, true, None),
        camera(10, false, None),
        camera(100, true, None),
        camera(200, false, None),
    ];
    assert_eq!(
        camera_outputs(&stack),
        [Output::Skip, Output::Default, Output::Skip, Output::Default]
    );
}

#[test]
fn a_shader_above_the_game_keeps_every_copy() {
    // It may write transparent pixels, which have to show the game, not black.
    let mut stack = [
        camera(0, true, None),
        camera(10, false, None),
        camera(200, false, None),
    ];
    stack[1].shader = true;
    assert_eq!(camera_outputs(&stack), [Output::Default; 3]);
    // On the bottom camera there is nothing below to show.
    stack[1].shader = false;
    stack[0].shader = true;
    assert_eq!(
        camera_outputs(&stack),
        [Output::Skip, Output::Skip, Output::Replace]
    );
}

#[test]
fn cameras_with_the_same_order_do_not_rely_on_each_other() {
    let stack = [camera(0, true, None), camera(0, false, None)];
    assert_eq!(camera_outputs(&stack), [Output::Default, Output::Default]);
    // Either may draw first, so the one that clears could erase the other.
    let stack = [
        camera(0, true, None),
        camera(0, false, None),
        camera(1, false, None),
    ];
    assert_eq!(
        camera_outputs(&stack),
        [Output::Skip, Output::Default, Output::Default]
    );
}

fn output_mode(app: &App, entity: Entity) -> CameraOutputMode {
    app.world()
        .get::<Camera>(entity)
        .expect("camera")
        .output_mode
}

fn skips(app: &App, entity: Entity) -> bool {
    matches!(output_mode(app, entity), CameraOutputMode::Skip)
}

#[test]
fn outputs_follow_cameras_that_come_go_and_move() {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_systems(Last, share_camera_outputs);
    app.world_mut().spawn((Window::default(), PrimaryWindow));
    let mut spawn = |order, clear_color, extra: Option<RenderTarget>| {
        let camera = Camera {
            order,
            clear_color,
            ..default()
        };
        let entity = app.world_mut().spawn((Camera2d, camera, Msaa::Off)).id();
        if let Some(target) = extra {
            app.world_mut().entity_mut(entity).insert(target);
        }
        entity
    };
    let game = spawn(0, ClearColorConfig::Default, None);
    let hud = spawn(10, ClearColorConfig::None, None);
    let top = spawn(200, ClearColorConfig::None, None);
    // Another target is another stack.
    let image = spawn(
        -5,
        ClearColorConfig::Custom(Color::NONE),
        Some(RenderTarget::Image(Handle::<Image>::default().into())),
    );
    app.update();
    assert!(skips(&app, game) && skips(&app, hud));
    assert!(!skips(&app, top) && !skips(&app, image));

    let mut set = |entity: Entity, change: &dyn Fn(&mut Camera)| {
        change(&mut app.world_mut().get_mut::<Camera>(entity).expect("camera"));
        app.update();
        [game, hud, top].map(|e| skips(&app, e))
    };
    // The top camera stops: the next one takes over in the same frame.
    assert_eq!(set(top, &|c| c.is_active = false)[..2], [true, false]);
    assert_eq!(set(top, &|c| c.is_active = true), [true, true, false]);
    // It shrinks to a corner: the camera below it copies the rest.
    let corner = Viewport {
        physical_size: UVec2::splat(64),
        ..default()
    };
    assert_eq!(
        set(top, &|c| c.viewport = Some(corner.clone())),
        [true, false, false]
    );
    assert_eq!(set(top, &|c| c.viewport = None), [true, true, false]);

    // A camera with another texture leaves Bevy's default to all.
    app.world_mut().entity_mut(hud).insert(Msaa::Sample4);
    app.update();
    for entity in [game, hud, top] {
        assert!(matches!(
            output_mode(&app, entity),
            CameraOutputMode::Write {
                blend_state: None,
                ..
            }
        ));
    }
    app.world_mut().entity_mut(hud).insert(Msaa::Off);
    app.world_mut().despawn(top);
    app.update();
    assert!(skips(&app, game) && !skips(&app, hud));
}

#[test]
fn the_error_camera_works_only_while_one_of_its_panels_is_open() {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_systems(Update, rest_script_error_camera);
    let camera = app.world_mut().spawn((Camera2d, ScriptErrorCamera)).id();
    let other = app.world_mut().spawn(Camera2d).id();
    let hidden = || Node {
        display: Display::None,
        ..default()
    };
    let errors = app
        .world_mut()
        .spawn((hidden(), UiTargetCamera(camera)))
        .id();
    let notice = app
        .world_mut()
        .spawn((hidden(), UiTargetCamera(camera)))
        .id();
    app.world_mut()
        .spawn((Node::default(), UiTargetCamera(other)));
    let mut show = |panel: Entity, display: Display| {
        app.world_mut()
            .get_mut::<Node>(panel)
            .expect("node")
            .display = display;
        app.update();
        app.world().get::<Camera>(camera).expect("camera").is_active
    };
    assert!(!show(errors, Display::None));
    assert!(show(errors, Display::Flex));
    assert!(show(notice, Display::Flex));
    assert!(show(errors, Display::None), "the notice is still up");
    assert!(!show(notice, Display::None));
}
