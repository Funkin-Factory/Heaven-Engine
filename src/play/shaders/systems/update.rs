use bevy::prelude::*;

use crate::mods::ModRegistry;
use crate::play::PauseOverlayCamera;
use crate::play::camera::hud::{HudCamera, OverlayCamera};
use crate::play::characters::CharacterActor;
use crate::play::characters::behavior::CompositeRtCamera;
use crate::play::scene::PlayState;
use crate::play::stage::schema::StageCoordMode;
use crate::play::stage::{DynamicScriptProp, StagePropVisual};
use crate::play::types::{PlayPhase, SongEventData};
use crate::ui::{LoadingOverlayCamera, SoundTrayOverlayCamera};
use crate::utils::constants::{SCREEN_HEIGHT, SCREEN_WIDTH};

use super::super::defs::{
    CharShaderRole, SHADER_MODE_BUILDING, SHADER_MODE_DROP_SHADOW, SHADER_MODE_RAIN_SPRITE,
    SHADER_MODE_WIGGLE,
};
use super::super::material::FunkinSpriteMaterial;
use super::super::rain_post::{FULL_AREA, RainCameraEffect};
use super::super::stage_blend_mask::StageOverlayMasks;
use super::super::stage_blend_post::{
    MAX_STAGE_POST_OVERLAYS, StageBlendPostImages, StageBlendPostUniform, StageOverlaySlot,
    StagePostOverlayProp,
};
use super::commands::{DynamicStagePropsQuery, StaticStagePropsQuery, apply_shader_script_command};
use super::events::handle_song_shader_event;
use super::{
    ManagedSpriteShader, PendingShaderCommands, ShaderScriptCommand, ShaderTargetKind,
    StageShaderRuntime,
};

fn smooth_lerp_precision(
    base: f32,
    target: f32,
    dt_s: f32,
    duration_s: f32,
    precision: f32,
) -> f32 {
    if dt_s <= 0.0 || (base - target).abs() <= f32::EPSILON {
        return base;
    }
    let alpha = precision.powf(dt_s / duration_s);
    target + (base - target) * alpha
}

#[allow(clippy::too_many_arguments)]
pub fn update_stage_shaders(
    mut commands: Commands,
    time: Res<Time>,
    mut state: ResMut<PlayState>,
    mods: Res<ModRegistry>,
    asset_server: Res<AssetServer>,
    mut shaders: Option<ResMut<Assets<Shader>>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<FunkinSpriteMaterial>>,
    mut runtime: ResMut<StageShaderRuntime>,
    mut pending_cmds: ResMut<PendingShaderCommands>,
    mut managed: Query<(Entity, &mut ManagedSpriteShader)>,
    mut stage_props: StaticStagePropsQuery,
    mut dynamic_props: DynamicStagePropsQuery,
    dynamic_sprites: Query<&Sprite, With<DynamicScriptProp>>,
    mut actors: Query<&mut CharacterActor>,
    mut cameras: Query<
        (Entity, Option<&mut RainCameraEffect>),
        (
            With<Camera2d>,
            With<IsDefaultUiCamera>,
            Without<HudCamera>,
            Without<OverlayCamera>,
            Without<PauseOverlayCamera>,
            Without<LoadingOverlayCamera>,
            Without<SoundTrayOverlayCamera>,
            Without<CompositeRtCamera>,
        ),
    >,
) {
    if state.needs_reset {
        let stage_id = state.chart.stage_id.clone();
        runtime.reset_for_retry();
        state.pending_shader_events.clear();
        for (_, item) in managed.iter() {
            if let Some(mut mat) = materials.get_mut(&item.handle) {
                if stage_id == "tankmanBattlefieldErect"
                    && item.target == ShaderTargetKind::Character(CharShaderRole::Opponent)
                {
                    mat.config.drop_shadow.use_alt_mask = false;
                }
                if (mat.config.mode_flags & SHADER_MODE_BUILDING) != 0 {
                    mat.config.building.alpha_shit = 1.0;
                }
                mat.time_s = 0.0;
                mat.sync_uniform();
            }
        }
        return;
    }

    let paused = matches!(
        state.phase,
        PlayPhase::Paused(_) | PlayPhase::GameOver | PlayPhase::Ended
    );
    let dt = if paused { 0.0 } else { time.delta_secs() };

    if !paused {
        runtime.time_s += dt;
    }

    let events: Vec<SongEventData> = std::mem::take(&mut state.pending_shader_events);
    for event in &events {
        handle_song_shader_event(event, &mut runtime);
    }

    if state.phase != PlayPhase::Loading || state.shader_warmup {
        let mut pending_mats = std::collections::HashMap::new();
        let commands_to_apply: Vec<ShaderScriptCommand> = std::mem::take(&mut pending_cmds.0);
        for cmd in commands_to_apply {
            apply_shader_script_command(
                cmd,
                &mut commands,
                &mods,
                &asset_server,
                shaders.as_deref_mut(),
                &mut images,
                &mut materials,
                &mut runtime,
                &mut managed,
                &mut pending_mats,
                &mut stage_props,
                &mut dynamic_props,
                &mut actors,
                &mut cameras,
            );
        }
    }

    let mut actor_rot_flags = [false; 3];
    for actor in &actors {
        if let Some(idx) = actor.role.primary_slot_index() {
            actor_rot_flags[idx] = actor.controller.current_frame_rotated();
        }
    }

    for (entity, item) in managed.iter() {
        let Some(mut mat) = materials.get_mut(&item.handle) else {
            continue;
        };
        let mut dirty = false;

        if (mat.custom_shader.is_some()
            || (mat.config.mode_flags & (SHADER_MODE_WIGGLE | SHADER_MODE_RAIN_SPRITE)) != 0)
            && (mat.time_s - runtime.time_s).abs() > f32::EPSILON
        {
            mat.time_s = runtime.time_s;
            dirty = true;
        }
        if (mat.config.mode_flags & SHADER_MODE_BUILDING) != 0 {
            let alpha_opt = stage_props
                .get(entity)
                .ok()
                .map(|(_, _, sprite, _)| sprite.color.alpha())
                .or_else(|| dynamic_sprites.get(entity).ok().map(|s| s.color.alpha()));
            if let Some(sprite_alpha) = alpha_opt {
                let target_alpha_shit = (1.0 - sprite_alpha).clamp(0.0, 1.0);
                if (mat.config.building.alpha_shit - target_alpha_shit).abs() > f32::EPSILON {
                    mat.config.building.alpha_shit = target_alpha_shit;
                    dirty = true;
                }
            }
        }
        if let ShaderTargetKind::Character(role) = item.target
            && (mat.config.mode_flags & SHADER_MODE_DROP_SHADOW) != 0
        {
            let ridx = match role {
                CharShaderRole::Player => 0,
                CharShaderRole::Spectator => 1,
                CharShaderRole::Opponent => 2,
            };
            let target_off = if actor_rot_flags[ridx] { -90.0 } else { 0.0 };
            if (mat.config.drop_shadow.angle_offset_deg - target_off).abs() > f32::EPSILON {
                mat.config.drop_shadow.angle_offset_deg = target_off;
                dirty = true;
            }
            if role == CharShaderRole::Opponent
                && item.char_id == "tankman-bloody"
                && mat.config.drop_shadow.use_alt_mask != runtime.tankman_alt_mask
            {
                mat.config.drop_shadow.use_alt_mask = runtime.tankman_alt_mask;
                dirty = true;
            }
        }
        if dirty {
            mat.sync_uniform();
        }
    }

    if let Some(spec) = runtime.rain_spec {
        if !paused {
            if spec.time_scale_decay {
                let hits = state.tallies.total_notes_hit;
                if hits > runtime.last_total_notes_hit {
                    let delta_hits = (hits - runtime.last_total_notes_hit) as f32;
                    runtime.rain_time_scale += 0.7 * delta_hits;
                }
                runtime.last_total_notes_hit = hits;
                runtime.rain_time_s += dt * runtime.rain_time_scale;
                runtime.rain_time_scale =
                    smooth_lerp_precision(runtime.rain_time_scale, 0.02, dt, 1.535, 0.01);
            } else {
                runtime.rain_time_s = runtime.time_s;
            }
        }

        let length_ms = state.chart.length_ms.max(1.0);
        let progress =
            (state.conductor.song_position_ms.max(0.0) / length_ms).clamp(0.0, 1.0) as f32;
        let intensity =
            spec.start_intensity + (spec.end_intensity - spec.start_intensity) * progress;

        let zoom = (state.camera.current_zoom * state.camera.bop_multiplier).max(0.05) as f32;
        let half_w = (SCREEN_WIDTH * 0.5) / zoom;
        let half_h = (SCREEN_HEIGHT * 0.5) / zoom;
        let cx = state.camera.follow_point[0] as f32;
        let cy = state.camera.follow_point[1] as f32;
        let bounds = Vec4::new(cx - half_w, cy - half_h, cx + half_w, cy + half_h);
        let screen_and_scale = Vec4::new(SCREEN_WIDTH, SCREEN_HEIGHT, spec.scale, intensity);
        let time_and_color = Vec4::new(
            runtime.rain_time_s,
            spec.rain_color[0],
            spec.rain_color[1],
            spec.rain_color[2],
        );

        for (_, cam_fx) in &mut cameras {
            if let Some(mut fx) = cam_fx {
                if fx.bounds != bounds {
                    fx.bounds = bounds;
                }
                if fx.screen_and_scale != screen_and_scale {
                    fx.screen_and_scale = screen_and_scale;
                }
                if fx.time_and_color != time_and_color {
                    fx.time_and_color = time_and_color;
                }
            }
        }
    }
}

/// Camera that draws a prop, and that blends it when it has a [`StagePostOverlayProp`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PropCamera {
    Stage,
    Hud,
    Overlay,
}

impl PropCamera {
    pub(crate) fn of(vis: &StagePropVisual, script: Option<&DynamicScriptProp>) -> Self {
        if vis.overlay {
            Self::Overlay
        } else if script.is_some_and(|prop| prop.hud) {
            Self::Hud
        } else {
            Self::Stage
        }
    }
}

type BlendedProps<'w, 's> = Query<
    'w,
    's,
    (
        &'static StagePropVisual,
        &'static Sprite,
        &'static StagePostOverlayProp,
        Option<&'static DynamicScriptProp>,
    ),
>;

/// Synchronizes the post-process overlay layers (`Overlay`, `HardLight`, `SrgbAdd`,
/// `Difference`) onto the camera of each prop so they composite in OpenFL sRGB space. The
/// stage's go after its props and characters, except those drawn above them
/// (`stage_blend_mask`); on the HUD and overlay cameras they blend over all of their layer.
#[allow(clippy::type_complexity)]
pub fn sync_stage_blend_post(
    mut commands: Commands,
    state: Res<PlayState>,
    masks: Res<StageOverlayMasks>,
    images: Res<Assets<Image>>,
    layouts: Option<Res<Assets<TextureAtlasLayout>>>,
    overlays: BlendedProps,
    mut cameras: Query<
        (
            Entity,
            &Transform,
            &Projection,
            Has<HudCamera>,
            Has<OverlayCamera>,
            Option<&mut StageBlendPostUniform>,
            Option<&mut StageBlendPostImages>,
        ),
        (
            With<Camera2d>,
            Or<(
                With<IsDefaultUiCamera>,
                With<HudCamera>,
                With<OverlayCamera>,
            )>,
            Without<PauseOverlayCamera>,
            Without<LoadingOverlayCamera>,
            Without<SoundTrayOverlayCamera>,
            Without<CompositeRtCamera>,
        ),
    >,
    mut warned_overflow: Local<Option<(String, usize)>>,
) {
    let loading = matches!(state.phase, PlayPhase::Loading) && !state.shader_warmup;
    let screen_center = Vec2::new(SCREEN_WIDTH, SCREEN_HEIGHT) * 0.5;
    let mut overflow = None;
    for (cam_entity, transform, projection, is_hud, is_overlay, u_opt, img_opt) in &mut cameras {
        let camera = match (is_overlay, is_hud) {
            (true, _) => PropCamera::Overlay,
            (_, true) => PropCamera::Hud,
            _ => PropCamera::Stage,
        };
        let active: Vec<_> = overlays
            .iter()
            .filter(|(vis, sprite, _, script)| {
                !loading
                    && vis.visible
                    && sprite.color.alpha() > 0.0001
                    && PropCamera::of(vis, *script) == camera
            })
            .map(|(vis, sprite, post, _)| (vis, sprite, post))
            .collect();
        if active.is_empty() {
            if u_opt.is_some() || img_opt.is_some() {
                commands
                    .entity(cam_entity)
                    .remove::<(StageBlendPostUniform, StageBlendPostImages)>();
            }
            continue;
        }
        if active.len() > MAX_STAGE_POST_OVERLAYS {
            overflow = Some((state.chart.stage_id.clone(), active.len()));
            if *warned_overflow != overflow {
                warn!(
                    "Stage '{}' has {} active post-process blend overlays on the {camera:?} camera (max {MAX_STAGE_POST_OVERLAYS}); the highest ones are not drawn",
                    state.chart.stage_id,
                    active.len(),
                );
            }
        }
        let view = if camera == PropCamera::Stage {
            Vec3::new(
                state.camera.follow_point[0] as f32,
                state.camera.follow_point[1] as f32,
                (state.camera.current_zoom * state.camera.bop_multiplier) as f32,
            )
        } else {
            let scale = match projection {
                Projection::Orthographic(ortho) => ortho.scale,
                _ => 1.0,
            };
            Vec3::new(
                screen_center.x + transform.translation.x,
                screen_center.y - transform.translation.y,
                1.0 / scale.max(1e-3),
            )
        };
        let slots = active_slots(active);
        let mut uniform = blend_post_uniform(
            view,
            camera != PropCamera::Stage,
            &images,
            layouts.as_deref(),
            &slots,
        );
        let next_images = StageBlendPostImages {
            ids: std::array::from_fn(|i| slots.get(i).map(|(_, sprite, _)| sprite.image.id())),
            masks: if camera == PropCamera::Stage {
                masks.images.each_ref().map(|m| m.as_ref().map(Handle::id))
            } else {
                [None; MAX_STAGE_POST_OVERLAYS]
            },
        };
        match (u_opt, img_opt) {
            (Some(mut cur_u), Some(mut cur_i)) => {
                uniform.area = cur_u.area;
                if *cur_u != uniform {
                    *cur_u = uniform;
                }
                if *cur_i != next_images {
                    *cur_i = next_images;
                }
            }
            _ => {
                commands.entity(cam_entity).insert((uniform, next_images));
            }
        }
    }
    *warned_overflow = overflow;
}

type BlendedProp<'a> = (&'a StagePropVisual, &'a Sprite, &'a StagePostOverlayProp);

/// The overlays that are drawn, bottom to top.
fn active_slots(mut active: Vec<BlendedProp>) -> Vec<BlendedProp> {
    active.sort_by(|a, b| a.0.z_layer.total_cmp(&b.0.z_layer));
    active.truncate(MAX_STAGE_POST_OVERLAYS);
    active
}

const WHOLE_TEXTURE: Vec4 = Vec4::new(0.0, 0.0, 1.0, 1.0);

/// The current frame of a sprite's atlas: its part of the texture and its size in pixels.
struct AtlasPart {
    uv: Vec4,
    size: Vec2,
}

fn atlas_frame(sprite: &Sprite, layouts: Option<&Assets<TextureAtlasLayout>>) -> Option<AtlasPart> {
    let atlas = sprite.texture_atlas.as_ref()?;
    let layout = layouts?.get(&atlas.layout)?;
    let rect = layout.textures.get(atlas.index)?.as_rect();
    let whole = layout.size.as_vec2().max(Vec2::ONE);
    let (at, size) = (rect.min / whole, rect.size() / whole);
    Some(AtlasPart {
        uv: Vec4::new(at.x, at.y, size.x, size.y),
        size: rect.size(),
    })
}

/// Uniform of a camera looking at `view` (centre and zoom). With `fixed`, a prop's scroll factor
/// does not count: the HUD and overlay cameras draw it at its own position.
fn blend_post_uniform(
    view: Vec3,
    fixed: bool,
    images: &Assets<Image>,
    layouts: Option<&Assets<TextureAtlasLayout>>,
    slots: &[BlendedProp],
) -> StageBlendPostUniform {
    let mut uniform = StageBlendPostUniform {
        camera: Vec4::new(view.x, view.y, view.z.max(0.05), slots.len() as f32),
        screen: Vec4::new(SCREEN_WIDTH, SCREEN_HEIGHT, 0.0, 0.0),
        // `follow_game_area` keeps it.
        area: FULL_AREA,
        slots: [StageOverlaySlot {
            rect: Vec4::ZERO,
            uv: WHOLE_TEXTURE,
            params: Vec4::new(0.0, 0.0, 0.0, -1.0),
            tint_and_flip: Vec4::ZERO,
        }; MAX_STAGE_POST_OVERLAYS],
    };
    for (slot, (vis, sprite, post_ov)) in uniform.slots.iter_mut().zip(slots) {
        let raw_sz = if vis.raw_size[0] > 0.0 && vis.raw_size[1] > 0.0 {
            vis.raw_size
        } else {
            images
                .get(&sprite.image)
                .map_or([0.0, 0.0], |im| [im.width() as f32, im.height() as f32])
        };
        let mut world_w = raw_sz[0] * vis.base_scale[0];
        let mut world_h = raw_sz[1] * vis.base_scale[1];
        let mut top_left = match vis.coord_mode {
            StageCoordMode::TopLeft => vis.base_position,
            StageCoordMode::Center => [
                vis.base_position[0] - world_w * 0.5,
                vis.base_position[1] - world_h * 0.5,
            ],
        };
        let mut uv = WHOLE_TEXTURE;
        let mut rotated = false;
        if let Some((frame, part)) = post_ov.frame.zip(atlas_frame(sprite, layouts)) {
            rotated = frame.rotated;
            uv = part.uv;
            let size = if rotated {
                Vec2::new(part.size.y, part.size.x)
            } else {
                part.size
            };
            world_w = size.x * vis.base_scale[0];
            world_h = size.y * vis.base_scale[1];
            top_left = [
                frame.center[0] - world_w * 0.5,
                frame.center[1] - world_h * 0.5,
            ];
        }
        let srgba = sprite.color.to_srgba();
        let flip_bits = (u32::from(sprite.flip_x)
            | (u32::from(sprite.flip_y) << 1)
            | (u32::from(rotated) << 2)) as f32;
        let scroll = if fixed { [1.0, 1.0] } else { vis.scroll_factor };
        *slot = StageOverlaySlot {
            rect: Vec4::new(top_left[0], top_left[1], world_w, world_h),
            uv,
            params: Vec4::new(
                scroll[0],
                scroll[1],
                srgba.alpha,
                post_ov.kind as u32 as f32,
            ),
            tint_and_flip: Vec4::new(srgba.red, srgba.green, srgba.blue, flip_bits),
        };
    }
    uniform
}

/// Tells the shaders that read the whole window's texture which part of it is the game.
pub fn follow_game_area(
    area: Option<Res<heaven_app::GameArea>>,
    mut rain: Query<&mut RainCameraEffect>,
    mut blend: Query<&mut StageBlendPostUniform>,
) {
    let next = area.map_or(FULL_AREA, |area| area.uv_rect());
    for mut effect in &mut rain {
        if effect.area != next {
            effect.area = next;
        }
    }
    for mut uniform in &mut blend {
        if uniform.area != next {
            uniform.area = next;
        }
    }
}
