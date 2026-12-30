use crate::core::audio::backend::prelude::*;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::audio::{PcmSfxAudio, PcmSfxCache};
use crate::core::audio::backend::{AudioRoute, Volume};
use bevy::prelude::*;
use bevy::render::view::window::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk};

use crate::play::hud::health_icon::apply_icon_char_id;
use crate::scripting::ScriptCommand;

use super::super::hud_audio::{TaggedScriptSound, spawn_one_shot, spawn_tagged_sound};
use super::super::{AudioTickParams, ScriptHudAndTextParams, ScriptTickParams};

static SCREENSHOT_SEQ: AtomicU64 = AtomicU64::new(1);

fn side_matches_icon(player_id: u8, side: &str) -> bool {
    crate::play::hud::elements::icon_side_matches(player_id, side)
}

fn sanitize_screenshot_path(mods_dir: &std::path::Path, name_opt: Option<&str>) -> PathBuf {
    let dir = mods_dir.join(".store").join("screenshots");
    let _ = fs::create_dir_all(&dir);
    let raw = name_opt.unwrap_or("").trim();
    let stem: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let filename = if stem.is_empty() {
        let seq = SCREENSHOT_SEQ.fetch_add(1, Ordering::Relaxed);
        format!("shot_{seq:04}.png")
    } else if stem.to_ascii_lowercase().ends_with(".png") {
        stem
    } else {
        format!("{stem}.png")
    };
    dir.join(filename)
}

fn trigger_sandboxed_screenshot(
    commands: &mut Commands,
    mods_dir: &std::path::Path,
    name_opt: Option<&str>,
) {
    let out_path = sanitize_screenshot_path(mods_dir, name_opt);
    let mut saver = save_to_disk(out_path.clone());
    commands
        .spawn(Screenshot::primary_window())
        .observe(move |event: On<ScreenshotCaptured>| {
            saver(event);
            info!("Saved screenshot to {}", out_path.display());
        });
}

fn resolve_audio_asset_path(mods: &crate::mods::ModRegistry, path: &str) -> String {
    if let Some(resolved) = mods.resolve_asset_server_path(path) {
        return resolved;
    }
    const AUDIO_EXTS: [&str; 5] = [".ogg", ".opus", ".wav", ".mp3", ".flac"];
    let has_ext = AUDIO_EXTS.iter().any(|ext| path.ends_with(ext));
    if !has_ext {
        for ext in AUDIO_EXTS {
            let candidate = format!("{path}{ext}");
            if let Some(resolved) = mods.resolve_asset_server_path(&candidate) {
                return resolved;
            }
        }
    }
    path.to_string()
}

/// The sounds scripts start (`play_sfx`, `play_snd` & co.), in songs and menus.
#[allow(clippy::too_many_arguments)] // The audio resources of whichever system calls it.
pub(crate) fn handle_sound_cmd(
    cmd: &ScriptCommand,
    commands: &mut Commands,
    mods: &crate::mods::ModRegistry,
    asset_server: &AssetServer,
    route: AudioRoute,
    tagged_sounds: &mut Query<(Entity, &mut TaggedScriptSound)>,
    sinks: &mut Query<&mut AudioSink>,
    audio_sources: &Assets<AudioSource>,
    pcm_sfx: &mut Assets<PcmSfxAudio>,
    sfx_cache: &mut PcmSfxCache,
) {
    match cmd {
        ScriptCommand::PlaySfx { path, volume } => {
            let resolved = resolve_audio_asset_path(mods, path);
            let handle: Handle<AudioSource> = asset_server.load(resolved);
            spawn_one_shot(commands, handle, *volume, audio_sources, pcm_sfx, sfx_cache);
        }
        ScriptCommand::PlaySound {
            tag,
            path,
            volume,
            looped,
            pitch,
            start_ms,
        } => {
            for (ent, tagged) in tagged_sounds.iter() {
                if tagged.tag == *tag {
                    commands.entity(ent).try_despawn();
                }
            }
            let resolved = resolve_audio_asset_path(mods, path);
            let handle: Handle<AudioSource> = asset_server.load(resolved);
            spawn_tagged_sound(
                commands,
                tag,
                handle,
                *volume,
                *looped,
                *pitch,
                *start_ms,
                route,
                audio_sources,
                pcm_sfx,
                sfx_cache,
            );
        }
        ScriptCommand::StopSound(tag) => {
            for (ent, tagged) in tagged_sounds.iter() {
                if tagged.tag == *tag {
                    commands.entity(ent).try_despawn();
                }
            }
        }
        ScriptCommand::PauseSound { tag, paused } => {
            for (ent, tagged) in tagged_sounds.iter() {
                if tagged.tag == *tag
                    && let Ok(sink) = sinks.get(ent)
                {
                    if *paused {
                        sink.pause();
                    } else {
                        sink.play();
                    }
                }
            }
        }
        ScriptCommand::SetSoundParam { tag, volume, pitch } => {
            for (ent, mut tagged) in tagged_sounds.iter_mut() {
                if tagged.tag == *tag
                    && let Ok(mut sink) = sinks.get_mut(ent)
                {
                    if let Some(v) = volume {
                        let clamped = v.clamp(0.0, 2.0);
                        tagged.base_volume = clamped;
                        sink.set_volume(Volume::Linear(clamped));
                    }
                    if let Some(p) = pitch {
                        sink.set_speed(p.max(0.05));
                    }
                }
            }
        }
        _ => {}
    }
}

pub(super) fn handle_hud_audio_cmd(
    cmd: &ScriptCommand,
    commands: &mut Commands,
    audio_res: &mut AudioTickParams,
    scripts: &mut ScriptTickParams,
    hud_texts: &mut ScriptHudAndTextParams,
) {
    match cmd {
        ScriptCommand::SetBarColors { opp, ply } => {
            for (mut fill, mut sprite) in &mut hud_texts.bar_fills {
                let c = if fill.is_player { ply } else { opp };
                fill.base_alpha = c[3].clamp(0.0, 1.0);
                sprite.color = Color::srgba(c[0], c[1], c[2], c[3]);
            }
        }
        ScriptCommand::SetIcon { side, char_id } => {
            for (mut icon, mut anim, mut sprite) in &mut hud_texts.icons {
                if side_matches_icon(icon.player_id, side) {
                    apply_icon_char_id(
                        &mut icon,
                        &mut anim,
                        &mut sprite,
                        char_id,
                        None,
                        &scripts.mods,
                        &scripts.asset_server,
                        &mut scripts.layouts,
                        Some(&mut scripts.images),
                    );
                }
            }
        }
        ScriptCommand::SetIconFlip { side, flip_x } => {
            for (mut icon, _, mut sprite) in &mut hud_texts.icons {
                if side_matches_icon(icon.player_id, side) {
                    icon.flip_x = *flip_x;
                    sprite.flip_x = *flip_x;
                }
            }
        }
        ScriptCommand::SetIconVisible { side, visible } => {
            for (mut icon, _, _) in &mut hud_texts.icons {
                if side_matches_icon(icon.player_id, side) {
                    icon.visible = *visible;
                }
            }
        }
        ScriptCommand::SetHudElementVisible { element, visible } => {
            use crate::play::hud::elements::HudElement;
            let player_id = match element {
                HudElement::IconPlayer => 0,
                HudElement::IconOpponent => 1,
                _ => return,
            };
            for (mut icon, _, _) in &mut hud_texts.icons {
                if icon.player_id == player_id {
                    icon.visible = *visible;
                }
            }
        }
        ScriptCommand::SetIconScale { side, scale } => {
            let s = (*scale).max(0.05);
            for (mut icon, _, _) in &mut hud_texts.icons {
                if side_matches_icon(icon.player_id, side) {
                    icon.base_scale = [s, s];
                    icon.snap_to_target_size();
                }
            }
        }
        ScriptCommand::SetIconBop {
            side,
            enabled,
            every,
            angle_deg,
        } => {
            for (mut icon, _, _) in &mut hud_texts.icons {
                if side_matches_icon(icon.player_id, side) {
                    icon.should_bop = *enabled;
                    icon.bop_every = *every;
                    icon.bop_angle_deg = *angle_deg;
                }
            }
        }
        ScriptCommand::PreloadSound { path } => {
            let resolved = scripts
                .mods
                .resolve_asset_server_path(path)
                .unwrap_or_else(|| path.clone());
            let handle: Handle<AudioSource> = scripts.asset_server.load(resolved);
            if let Some(tr) = scripts.preload.as_deref_mut() {
                tr.register_handle(handle.clone());
            }
            if !audio_res.sfx.preloaded_sounds.contains(&handle) {
                audio_res.sfx.preloaded_sounds.push(handle.clone());
            }
            let _ = audio_res.sfx_cache.get_or_insert(
                &handle,
                &audio_res.audio_sources,
                &mut audio_res.pcm_sfx,
            );
        }
        ScriptCommand::PlaySfx { .. }
        | ScriptCommand::PlaySound { .. }
        | ScriptCommand::StopSound(_)
        | ScriptCommand::PauseSound { .. }
        | ScriptCommand::SetSoundParam { .. } => {
            let route = match cmd {
                ScriptCommand::PlaySound { tag, .. } => audio_res.fx.sound_route(tag),
                _ => AudioRoute::SFX,
            };
            handle_sound_cmd(
                cmd,
                commands,
                &scripts.mods,
                &scripts.asset_server,
                route,
                &mut hud_texts.tagged_sounds,
                &mut audio_res.sinks,
                &audio_res.audio_sources,
                &mut audio_res.pcm_sfx,
                &mut audio_res.sfx_cache,
            );
        }
        ScriptCommand::SeekSong(ms) => {
            audio_res.audio.play_from(*ms, &mut audio_res.sinks);
            audio_res.sync.was_countdown = false;
            hud_texts.pending_seek.0 = Some(*ms);
        }
        ScriptCommand::TakeScreenshot(name_opt) => {
            trigger_sandboxed_screenshot(commands, &scripts.mods.mods_dir, name_opt.as_deref());
        }
        ScriptCommand::LoadSong {
            song_id,
            difficulty,
            variation,
            instrumental,
        } => {
            hud_texts.pending_reload.request =
                Some((song_id.clone(), difficulty.clone(), variation.clone()));
            hud_texts.pending_reload.instrumental = instrumental.clone();
        }
        _ => {}
    }
}
