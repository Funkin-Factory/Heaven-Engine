//! Sprites, texts and sounds of global mod scripts on menu screens.
//!
//! The same commands as in songs (`spawn_sprite`, `spawn_text`, `play_snd`, `play_anim`, tweens…)
//! run by the same handlers, drawn without a stage camera: positions are screen pixels and every
//! one is on the menu's own camera, so `z` orders them against the menu. They live as long as the
//! screen that was open when they were spawned.

use std::collections::HashMap;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::audio::{PcmSfxAudio, PcmSfxCache};
use crate::core::audio::backend::prelude::*;
use crate::core::audio::backend::{AudioRoute, AudioSink};
use crate::input::{Controls, collect_key_names};
use crate::mods::ModRegistry;
use crate::play::plugin::script_commands::{
    PropsQuery, ScriptSparrowData, TextsQuery, handle_prop_cmd, handle_sound_cmd, handle_text_cmd,
    play_prop_anim, set_prop_anim_paused,
};
use crate::play::plugin::{TaggedScriptSound, script_sound_active};
use crate::play::stage::sync::{
    AnimatedPropsQuery, PropView, ScriptTextsQuery, StagePiecesQuery, StageQuadsQuery, draw_props,
    draw_script_texts,
};
use crate::play::stage::{DynamicScriptProp, DynamicScriptText, StageCompositeProp};
use crate::scripting::ScriptCommand;
use crate::scripting::api::ScriptStateSnapshot;

/// Everything the menu scripts spawned, and what their commands need.
#[derive(SystemParam)]
pub(crate) struct MenuStage<'w, 's> {
    asset_server: Res<'w, AssetServer>,
    layouts: ResMut<'w, Assets<TextureAtlasLayout>>,
    images: ResMut<'w, Assets<Image>>,
    props: PropsQuery<'w, 's>,
    sparrows: Query<'w, 's, &'static ScriptSparrowData>,
    texts: TextsQuery<'w, 's>,
    sounds: Query<'w, 's, (Entity, &'static mut TaggedScriptSound)>,
    sinks: Query<'w, 's, &'static mut AudioSink>,
    audio_sources: Res<'w, Assets<AudioSource>>,
    pcm_sfx: ResMut<'w, Assets<PcmSfxAudio>>,
    sfx_cache: ResMut<'w, PcmSfxCache>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    controls: Res<'w, Controls>,
}

impl MenuStage<'_, '_> {
    /// What is on screen and which keys are down, for the script getters and tweens.
    pub(crate) fn snapshot(&self) -> ScriptStateSnapshot {
        let (keys_down, keys_hit, keys_up) = collect_key_names(&self.keys);
        let (ctrls_down, ctrls_hit, ctrls_up) = self.controls.collect_active_names(&self.keys);
        let mut snap = ScriptStateSnapshot {
            keys_down,
            keys_hit,
            keys_up,
            ctrls_down,
            ctrls_hit,
            ctrls_up,
            ..ScriptStateSnapshot::default()
        };
        for (_, vis, sprite, anim, _, _) in &self.props {
            let id = || vis.name.clone();
            snap.prop_positions.insert(id(), vis.base_position);
            snap.prop_scales.insert(id(), vis.base_scale);
            snap.prop_angles.insert(id(), vis.base_angle_deg);
            snap.prop_alphas.insert(id(), sprite.color.alpha());
            snap.prop_z.insert(id(), vis.z_layer);
            snap.prop_scrolls.insert(id(), vis.scroll_factor);
            snap.prop_flips.insert(id(), vis.base_flip);
            snap.prop_vis.insert(id(), vis.visible);
            snap.prop_sizes.insert(id(), vis.raw_size);
            snap.prop_velocities.insert(id(), vis.velocity);
            if let Some(ctrl) = anim {
                snap.prop_anims
                    .insert(id(), ctrl.current.clone().unwrap_or_default());
                snap.prop_anim_done.insert(id(), ctrl.is_finished());
            }
        }
        for (_, txt, t2d, _, color, _, _) in &self.texts {
            snap.texts.insert(txt.id.clone(), t2d.0.clone());
            snap.text_positions
                .insert(txt.id.clone(), txt.base_position);
            snap.text_alphas.insert(txt.id.clone(), color.0.alpha());
        }
        for (ent, sound) in &self.sounds {
            snap.sound_volumes
                .insert(sound.tag.clone(), sound.base_volume);
            let sink = self.sinks.get(ent).ok();
            if let Some(sink) = sink {
                snap.sound_positions_ms
                    .insert(sound.tag.clone(), sink.position().as_secs_f64() * 1000.0);
            }
            let load_failed = sink.is_none()
                && matches!(
                    self.asset_server.load_state(sound.source),
                    bevy::asset::LoadState::Failed(_)
                );
            if script_sound_active(sink.map(|s| (s.is_paused(), s.empty())), load_failed) {
                snap.active_sounds.push(sound.tag.clone());
            }
        }
        snap
    }

    /// Runs the sprite, text and sound commands of `cmds`; the rest have no target in menus.
    pub(crate) fn apply(
        &mut self,
        commands: &mut Commands,
        mods: &ModRegistry,
        cmds: Vec<ScriptCommand>,
    ) {
        let mut prop_index = None;
        let mut new_props: HashMap<String, Entity> = HashMap::new();
        let mut new_texts: HashMap<String, Entity> = HashMap::new();
        for mut cmd in cmds {
            match &mut cmd {
                // One camera draws the whole menu: there is no HUD or overlay to go to.
                ScriptCommand::SpawnProp { hud, .. }
                | ScriptCommand::SpawnAnimatedProp { hud, .. }
                | ScriptCommand::SpawnText { hud, .. } => *hud = false,
                ScriptCommand::SetPropOverlay { .. } => continue,
                ScriptCommand::SpawnVideo { id, .. } => {
                    warn!("[menu scripts] video '{id}' ignored: script videos play in songs only");
                    continue;
                }
                _ => {}
            }
            match &cmd {
                ScriptCommand::PlayAnim {
                    target,
                    anim,
                    force,
                } => {
                    play_prop_anim(
                        commands,
                        &mut self.props,
                        &new_props,
                        target,
                        anim,
                        *force,
                        0,
                    );
                }
                ScriptCommand::PlayAnimFrame {
                    target,
                    anim,
                    force,
                    frame,
                } => {
                    play_prop_anim(
                        commands,
                        &mut self.props,
                        &new_props,
                        target,
                        anim,
                        *force,
                        *frame,
                    );
                }
                ScriptCommand::SetAnimPaused { target, paused } => {
                    set_prop_anim_paused(commands, &mut self.props, &new_props, target, *paused);
                }
                _ => {
                    handle_prop_cmd(
                        &cmd,
                        commands,
                        &self.asset_server,
                        &mut self.layouts,
                        &mut self.images,
                        mods,
                        None,
                        &mut self.props,
                        &self.sparrows,
                        &mut self.texts,
                        &mut prop_index,
                        &mut new_props,
                        &new_texts,
                    );
                    handle_text_cmd(
                        &cmd,
                        commands,
                        &self.asset_server,
                        mods,
                        &mut self.texts,
                        &mut new_texts,
                    );
                    handle_sound_cmd(
                        &cmd,
                        commands,
                        mods,
                        &self.asset_server,
                        AudioRoute::SFX,
                        &mut self.sounds,
                        &mut self.sinks,
                        &self.audio_sources,
                        &mut self.pcm_sfx,
                        &mut self.sfx_cache,
                    );
                }
            }
        }
    }
}

/// Despawns what the menu scripts put on the screen that closes.
pub(crate) fn clear_menu_stage(
    commands: &mut Commands,
    props: &Query<(Entity, Option<&StageCompositeProp>), With<DynamicScriptProp>>,
    texts: &Query<Entity, With<DynamicScriptText>>,
    sounds: &Query<Entity, With<TaggedScriptSound>>,
) {
    for (ent, composite) in props {
        if let Some(composite) = composite {
            for &piece in &composite.piece_entities {
                commands.entity(piece).try_despawn();
            }
            composite.despawn_composite_rt(commands);
        }
        commands.entity(ent).try_despawn();
    }
    for ent in texts.iter().chain(sounds.iter()) {
        commands.entity(ent).try_despawn();
    }
}

/// Places the menu scripts' sprites (`draw_props` of the songs, without a stage camera).
pub(crate) fn draw_menu_props(
    time: Res<Time>,
    mut images: ResMut<Assets<Image>>,
    mut props: AnimatedPropsQuery,
    mut pieces: StagePiecesQuery,
    mut quads: StageQuadsQuery,
) {
    if props.is_empty() {
        return;
    }
    draw_props(
        &PropView::menu(time.delta_secs().min(0.1)),
        &mut images,
        &mut props,
        &mut pieces,
        &mut quads,
    );
}

/// Places the menu scripts' texts.
pub(crate) fn draw_menu_texts(mut texts: ScriptTextsQuery) {
    draw_script_texts(&PropView::menu(0.0), &mut texts);
}
