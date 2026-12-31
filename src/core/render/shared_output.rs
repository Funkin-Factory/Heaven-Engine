//! One copy to the window per frame, however many cameras are stacked on it.
//!
//! Cameras that draw to the same target share one intermediate texture, where each draws over what
//! the ones below left, and by default each of them then copies the whole texture to the target.
//! Only the last copy is ever seen. On a GTX 1050 Ti every copy of 1280x720 takes 0.06 ms, and a
//! song has six cameras or more.

use bevy::camera::{
    CameraMainTextureUsages, CameraOutputMode, CompositingSpace, Hdr, NormalizedRenderTarget,
    RenderTarget,
};
use bevy::prelude::*;
use bevy::render::render_resource::{BlendState, TextureUsages};
use bevy::window::PrimaryWindow;

use crate::play::shaders::custom_post::CustomCameraPost;

pub struct SharedOutputPlugin;

impl Plugin for SharedOutputPlugin {
    fn build(&self, app: &mut App) {
        // After everything that spawns, stops or moves cameras. One that changes even later keeps
        // Bevy's default, which is only slower.
        app.add_systems(Last, share_camera_outputs);
    }
}

/// What decides whether a camera must copy its image itself.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StackedCamera {
    pub(crate) order: isize,
    /// Clears the shared texture before drawing.
    pub(crate) clears: bool,
    /// Physical pixels it covers; `None` for the whole target.
    pub(crate) viewport: Option<URect>,
    /// A mod's shader rewrites the shared texture after this camera. It may leave transparent
    /// pixels, through which the copies of the cameras below have to show.
    pub(crate) shader: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Output {
    /// Bevy's default: copy, blending over the copies of the cameras below.
    Default,
    /// The only copy, of everything drawn so far.
    Replace,
    /// A camera above copies it.
    Skip,
}

/// The output of each of the active `cameras` of one target, which share its texture.
pub(crate) fn camera_outputs(cameras: &[StackedCamera]) -> Vec<Output> {
    let covers =
        |above: &StackedCamera, below: &StackedCamera| match (above.viewport, below.viewport) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(a), Some(b)) => a.contains(b.min) && a.contains(b.max),
        };
    let bottom = cameras.iter().map(|c| c.order).min().unwrap_or(0);
    if cameras.iter().any(|c| c.shader && c.order > bottom) {
        return vec![Output::Default; cameras.len()];
    }
    // Where only the bottom camera clears, the texture always holds the whole picture.
    let clears_once = cameras.iter().filter(|c| c.clears).count() == 1
        && cameras.iter().any(|c| c.clears && c.order == bottom)
        && cameras.iter().filter(|c| c.order == bottom).count() == 1;
    cameras
        .iter()
        .enumerate()
        .map(|(i, camera)| {
            let copied_above = cameras.iter().any(|above| {
                above.order > camera.order
                    && covers(above, camera)
                    && !cameras.iter().enumerate().any(|(k, between)| {
                        k != i
                            && between.clears
                            && (camera.order..=above.order).contains(&between.order)
                    })
            });
            match (copied_above, clears_once) {
                (true, _) => Output::Skip,
                (false, true) => Output::Replace,
                (false, false) => Output::Default,
            }
        })
        .collect()
}

/// Cameras can share a texture only when all of this is equal (Bevy's `main_texture_key`).
type TextureKey = (TextureUsages, bool, Msaa, Option<CompositingSpace>);

#[allow(clippy::type_complexity)] // One query over what decides a camera's output.
pub(crate) fn share_camera_outputs(
    primary: Query<Entity, With<PrimaryWindow>>,
    mut cameras: Query<(
        Entity,
        &mut Camera,
        &RenderTarget,
        &CameraMainTextureUsages,
        &Msaa,
        Has<Hdr>,
        Option<&CompositingSpace>,
        Has<CustomCameraPost>,
    )>,
    mut stacks: Local<
        Vec<(
            NormalizedRenderTarget,
            Vec<(Entity, TextureKey, StackedCamera)>,
        )>,
    >,
) {
    let primary = primary.iter().next();
    stacks.clear();
    for (entity, camera, target, usages, msaa, hdr, space, shader) in &cameras {
        let Some(target) = target.normalize(primary).filter(|_| camera.is_active) else {
            continue;
        };
        let stacked = StackedCamera {
            order: camera.order,
            clears: !matches!(camera.clear_color, ClearColorConfig::None),
            viewport: camera.viewport.as_ref().map(|v| {
                URect::from_corners(v.physical_position, v.physical_position + v.physical_size)
            }),
            shader,
        };
        let entry = (entity, (usages.0, hdr, *msaa, space.copied()), stacked);
        match stacks.iter_mut().find(|(of, _)| *of == target) {
            Some((_, stack)) => stack.push(entry),
            None => stacks.push((target, vec![entry])),
        }
    }
    for (_, stack) in &*stacks {
        let shared = stack.iter().all(|(_, key, _)| *key == stack[0].1);
        let outputs = if shared {
            let stacked: Vec<StackedCamera> = stack.iter().map(|(_, _, c)| c.clone()).collect();
            camera_outputs(&stacked)
        } else {
            vec![Output::Default; stack.len()]
        };
        for ((entity, ..), output) in stack.iter().zip(outputs) {
            if let Ok((_, mut camera, ..)) = cameras.get_mut(*entity)
                && output_of(&camera.output_mode) != Some(output)
            {
                camera.output_mode = match output {
                    Output::Default => CameraOutputMode::default(),
                    Output::Replace => CameraOutputMode::Write {
                        blend_state: Some(BlendState::REPLACE),
                        clear_color: ClearColorConfig::Default,
                    },
                    Output::Skip => CameraOutputMode::Skip,
                };
            }
        }
    }
}

fn output_of(mode: &CameraOutputMode) -> Option<Output> {
    match mode {
        CameraOutputMode::Skip => Some(Output::Skip),
        CameraOutputMode::Write {
            blend_state: None, ..
        } => Some(Output::Default),
        CameraOutputMode::Write {
            blend_state: Some(BlendState::REPLACE),
            ..
        } => Some(Output::Replace),
        CameraOutputMode::Write { .. } => None,
    }
}
