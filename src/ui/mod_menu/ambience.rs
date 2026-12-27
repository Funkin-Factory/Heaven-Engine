//! Sounds of the room (V-Slice `ModMenuAmbience`): a loop as the menu music and, now and then,
//! one of `ui/mods/sounds/<weight>_<name>.ogg`.

use bevy::prelude::*;

use super::MenuIo;
use crate::core::audio::backend::{
    AudioPlayer, AudioRoute, PlaybackMode, PlaybackSettings, Volume,
};
use crate::ui::menu_shared::MenuSharedState;
use crate::ui::stickers::StickerRng;

pub(super) const MUSIC: &str = "ui/mods/mod-menu-ambience/mod-menu-ambience.ogg";
const SOUNDS: &str = "ui/mods/sounds";
const FADE_IN_S: f32 = 4.0;
const FIRST_SOUND_S: f32 = 7.0;
const PAUSE_S: [f32; 2] = [6.0, 10.0];
/// Staying this long after the fade has its reward.
const TRAPPED_S: f32 = 180.0;

/// One random sound.
#[derive(Debug, Clone, PartialEq)]
struct RoomSound {
    file: String,
    weight: u32,
    /// Its name without the number at the end: `roar` for `200_roar2.ogg`.
    group: String,
    used: bool,
}

/// Picks random sounds by weight; the ones of a group take turns.
#[derive(Debug, Default)]
pub(crate) struct RoomSounds(Vec<RoomSound>);

impl RoomSounds {
    pub(crate) fn new(files: impl IntoIterator<Item = String>) -> Self {
        Self(
            files
                .into_iter()
                .filter_map(|file| {
                    let (weight, name) = file.strip_suffix(".ogg")?.split_once('_')?;
                    let weight = weight.parse().ok().filter(|w| *w > 0)?;
                    let group = name.trim_end_matches(|c: char| c.is_ascii_digit());
                    Some(RoomSound {
                        weight,
                        group: group.to_string(),
                        used: false,
                        file: file.clone(),
                    })
                })
                .collect(),
        )
    }

    /// The next sound for a random number in `[0, 1)`.
    pub(crate) fn pick(&mut self, random: f64) -> Option<String> {
        let free = || self.0.iter().enumerate().filter(|(_, s)| !s.used);
        let total: u32 = free().map(|(_, s)| s.weight).sum();
        let mut left = random * f64::from(total);
        let picked = free()
            .find(|(_, s)| {
                left -= f64::from(s.weight);
                left < 0.0
            })
            .or_else(|| free().next_back())
            .map(|(index, _)| index)?;
        let sound = self.0.get_mut(picked)?;
        sound.used = true;
        let (file, group) = (sound.file.clone(), sound.group.clone());
        if sound.weight <= 1 {
            // The rarest one plays once.
            self.0.remove(picked);
        }
        if self.0.iter().filter(|s| s.group == group).all(|s| s.used) {
            for sound in self.0.iter_mut().filter(|s| s.group == group) {
                sound.used = false;
            }
        }
        Some(file)
    }
}

pub(super) struct Ambience {
    sounds: RoomSounds,
    playing: Option<Entity>,
    /// Until the next sound, once the last one has ended.
    wait_s: f32,
    /// Until the trapped one speaks.
    trapped_s: Option<f32>,
}

impl Ambience {
    pub(super) fn start(
        commands: &mut Commands,
        shared: &mut MenuSharedState,
        io: &MenuIo,
    ) -> Self {
        shared.ensure_menu_music(commands, &io.mods, &io.asset_server, MUSIC, FADE_IN_S, true);
        Self {
            sounds: RoomSounds::new(io.mods.list_dir_entries(SOUNDS)),
            playing: None,
            wait_s: FADE_IN_S + FIRST_SOUND_S,
            trapped_s: Some(FADE_IN_S + TRAPPED_S),
        }
    }

    pub(super) fn step(
        &mut self,
        dt_s: f32,
        rng: &mut StickerRng,
        commands: &mut Commands,
        io: &MenuIo,
    ) {
        if let Some(left_s) = &mut self.trapped_s {
            *left_s -= dt_s;
            if *left_s <= 0.0 {
                self.trapped_s = None;
                play(commands, io, &format!("{SOUNDS}/phantomarcade-trapped.ogg"));
            }
        }
        // The backend despawns a sound that has ended.
        if let Some(sound) = self.playing {
            if commands.get_entity(sound).is_ok() {
                return;
            }
            self.playing = None;
            self.wait_s = rng.range_f32(PAUSE_S[0], PAUSE_S[1]);
        }
        self.wait_s -= dt_s;
        if self.wait_s <= 0.0
            && let Some(file) = self.sounds.pick(rng.unit())
        {
            self.playing = Some(play(commands, io, &format!("{SOUNDS}/{file}")));
        }
    }
}

/// Plays a sound that ends with the menu.
pub(super) fn play(commands: &mut Commands, io: &MenuIo, path: &str) -> Entity {
    let path = io
        .mods
        .resolve_asset_server_path(path)
        .unwrap_or_else(|| path.to_string());
    commands
        .spawn((
            AudioPlayer::new(io.asset_server.load(path)),
            PlaybackSettings {
                mode: PlaybackMode::Despawn,
                volume: Volume::Linear(1.0),
                ..PlaybackSettings::ONCE
            },
            AudioRoute::UI,
            super::ModMenuEntity,
        ))
        .id()
}
