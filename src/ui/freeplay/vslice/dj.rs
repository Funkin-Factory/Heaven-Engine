//! What the Freeplay DJ does when nobody touches the menu: `BaseFreeplayDJ`'s easter egg (falling
//! asleep) after a minute and, for Boyfriend, `bf.hxc`'s TV after two more.
//!
//! [`DjIdle`] only decides; [`DjTv`] plays the TV's sounds.

use std::time::Duration;

use bevy::asset::LoadState;

use super::*;
use crate::core::audio::LoopingAudio;
use crate::core::audio::backend::{
    AudioPlayer, AudioRoute, AudioSink, AudioSinkPlayback, AudioSource, PlaybackMode,
    PlaybackSettings, Volume,
};
use crate::ui::results::data::FreeplayDjData;
use crate::ui::soundtray::SelfManagedVolume;
use crate::ui::stickers::StickerRng;

/// `IDLE_EGG_PERIOD`.
pub(crate) const EASTER_EGG_AFTER_S: f32 = 60.0;
/// `IDLE_CARTOON_PERIOD`.
pub(crate) const CARTOON_AFTER_S: f32 = 120.0;
/// Volume of the song previews while the TV is on (`getMusicPreviewMult`).
const TV_PREVIEW_MULT: f32 = 0.15;
/// What the music playing when a cartoon starts fades to, and in how long.
const TV_MUSIC_VOLUME: f32 = 0.1;
const TV_MUSIC_FADE_S: f32 = 1.0;
/// The TV goes quiet this fast when a song is confirmed.
const TV_FADE_OUT_S: f32 = 0.25;
/// Cartoons start at a random point up to this far from their end.
const CARTOON_TAIL_S: f64 = 5.0;

/// Frames of the TV clip the script reads from the labels inside its symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CartoonFrames {
    pub(crate) remote_click: usize,
    pub(crate) tv_sound: usize,
    pub(crate) change_channel: usize,
    pub(crate) blink: usize,
    pub(crate) watch: usize,
}

impl CartoonFrames {
    fn of(dj: &CharacterAnim) -> Option<Self> {
        Some(Self {
            remote_click: dj.symbol_label_frame("REMOTE_CLICK")?,
            tv_sound: dj.symbol_label_frame("TV_SOUND")?,
            change_channel: dj.symbol_label_frame("CHANGE_CHANNEL")?,
            blink: dj.symbol_label_frame("BLINK")?,
            watch: dj.symbol_label_frame("LOOP")?,
        })
    }
}

/// What the DJ's animation did in one frame.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct DjFrame<'a> {
    /// The clip and frame it shows now.
    pub(crate) clip: Option<(&'a str, usize)>,
    /// The clip that ended or looped.
    pub(crate) ended: Option<&'a str>,
}

/// What [`DjIdle::step`] asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DjCue {
    /// Play this frame label from this frame.
    Play(String, usize),
    /// The remote clicks.
    RemoteClick,
    /// The TV turns on, or changes channel.
    SwitchChannel,
}

/// Idle clock of the DJ and the clips it leads to.
#[derive(Debug, Default)]
pub(crate) struct DjIdle {
    idle_label: String,
    easter_egg_label: Option<String>,
    cartoon_label: Option<String>,
    idling_s: f32,
    seen_easter_egg: bool,
    /// Last frame of the TV clip whose sounds have been handled.
    tv_frame: Option<usize>,
}

impl DjIdle {
    pub(crate) fn new(dj: &FreeplayDjData) -> Self {
        let label = |name: &str| dj.animation_prefix(name).map(str::to_string);
        Self {
            idle_label: label("idle").unwrap_or_else(|| "Idle".to_string()),
            easter_egg_label: label("idleEasterEgg"),
            cartoon_label: label("cartoon"),
            ..Self::default()
        }
    }

    /// The frame labels the DJ's atlas needs for these clips.
    pub(crate) fn labels(&self) -> impl Iterator<Item = String> + '_ {
        [&self.easter_egg_label, &self.cartoon_label]
            .into_iter()
            .filter_map(|label| label.clone())
    }

    /// `onPlayerAction`: the player is back. A clip already playing goes on.
    pub(crate) fn player_acted(&mut self) {
        self.idling_s = 0.0;
        self.seen_easter_egg = false;
    }

    /// `tv` holds the TV clip's frames when the DJ has one. `roll` returns numbers in `0..1`.
    pub(crate) fn step(
        &mut self,
        dt_s: f32,
        now: DjFrame,
        tv: Option<CartoonFrames>,
        roll: &mut dyn FnMut() -> f32,
    ) -> Vec<DjCue> {
        let mut cues = Vec::new();
        let Some((clip, frame)) = now.clip else {
            return cues;
        };
        if clip == self.idle_label && now.ended.is_none_or(|ended| ended == clip) {
            self.idling_s += dt_s;
        }
        if now.ended == Some(self.idle_label.as_str()) {
            if self.idling_s >= EASTER_EGG_AFTER_S
                && !self.seen_easter_egg
                && let Some(label) = &self.easter_egg_label
            {
                self.seen_easter_egg = true;
                self.idling_s = 0.0;
                cues.push(DjCue::Play(label.clone(), 0));
            } else if self.idling_s >= CARTOON_AFTER_S
                && self.seen_easter_egg
                && let (Some(label), Some(_)) = (&self.cartoon_label, tv)
            {
                self.idling_s = 0.0;
                self.tv_frame = None;
                cues.push(DjCue::Play(label.clone(), 0));
            }
            return cues;
        }
        let (Some(label), Some(tv)) = (self.cartoon_label.as_deref(), tv) else {
            return cues;
        };
        if now.ended == Some(label) {
            // Another channel now and then; he also blinks a third of the times.
            let blinks = roll() < 0.33;
            let next = if roll() < 0.1 {
                tv.change_channel
            } else if blinks {
                tv.blink
            } else {
                tv.watch
            };
            self.tv_frame = next.checked_sub(1);
            cues.push(DjCue::Play(label.to_string(), next));
        } else if clip == label {
            let passed =
                |cue: usize| cue <= frame && self.tv_frame.is_none_or(|handled| handled < cue);
            if passed(tv.remote_click) {
                cues.push(DjCue::RemoteClick);
            }
            if passed(tv.tv_sound) {
                cues.push(DjCue::SwitchChannel);
            }
            self.tv_frame = Some(frame);
        }
        cues
    }

    /// The cartoon is over: he changes channel, unless he left the TV.
    pub(crate) fn cartoon_ended(&mut self, clip: Option<&str>, tv: CartoonFrames) -> Option<DjCue> {
        let label = self.cartoon_label.as_deref()?;
        if clip != Some(label) {
            return None;
        }
        self.tv_frame = tv.change_channel.checked_sub(1);
        Some(DjCue::Play(label.to_string(), tv.change_channel))
    }
}

/// The TV's sounds: the switch, then a cartoon.
pub(crate) struct DjTv {
    /// Folder of the DJ, with `remote-click`, `tv-on`, `channel-switch` and `cartoons/`.
    folder: String,
    rng: StickerRng,
    /// The sound of the switch; the next cartoon starts when it ends.
    switch: Option<Entity>,
    next_cartoon: Option<Handle<AudioSource>>,
    cartoon: Option<Entity>,
    /// A cartoon has started: song previews stay quiet (`playingCartoon`).
    pub(crate) on: bool,
    /// Seconds left of the fade out once a song is confirmed.
    fade_out_s: Option<f32>,
}

/// Whether a one-shot sound entity has played out.
fn finished(sinks: &Query<&mut AudioSink>, commands: &mut Commands, sound: Entity) -> bool {
    // `PlaybackMode::Despawn` removes the entity when the sound ends.
    commands.get_entity(sound).is_err() || sinks.get(sound).is_ok_and(|sink| sink.empty())
}

impl DjTv {
    /// `asset_path` is the DJ's atlas; the sounds are next to it.
    pub(crate) fn new(asset_path: &str) -> Self {
        Self {
            folder: asset_path
                .trim_end_matches('/')
                .rsplit_once('/')
                .map_or(asset_path, |(folder, _)| folder)
                .to_string(),
            rng: StickerRng::from_time(),
            switch: None,
            next_cartoon: None,
            cartoon: None,
            on: false,
            fade_out_s: None,
        }
    }

    pub(crate) fn roll(&mut self) -> f32 {
        self.rng.range_f32(0.0, 1.0)
    }

    fn load(&self, assets: &VSliceAssets, name: &str) -> Option<Handle<AudioSource>> {
        let path = assets
            .mods
            .resolve_asset_server_path(&format!("{}/{name}", self.folder))?;
        Some(assets.asset_server.load(path))
    }

    pub(crate) fn remote_click(&self, commands: &mut Commands, assets: &VSliceAssets) {
        if let Some(sound) = self.load(assets, "remote-click.ogg") {
            spawn_sound(commands, sound, None);
        }
    }

    /// `_runTVLogic`: the switch sounds and the next cartoon loads meanwhile.
    pub(crate) fn switch_channel(&mut self, commands: &mut Commands, assets: &VSliceAssets) {
        let name = if self.on {
            "channel-switch.ogg"
        } else {
            "tv-on.ogg"
        };
        self.switch = self
            .load(assets, name)
            .map(|sound| spawn_sound(commands, sound, None));
        let cartoons: Vec<String> = assets
            .mods
            .list_dir_entries(&format!("{}/cartoons", self.folder))
            .into_iter()
            .filter(|name| name.ends_with(".ogg"))
            .collect();
        self.next_cartoon = cartoons
            .get(self.rng.index(cartoons.len()))
            .and_then(|name| self.load(assets, &format!("cartoons/{name}")));
    }

    /// Starts the next cartoon when it is its turn. `true` when the one playing has ended.
    pub(crate) fn step(
        &mut self,
        dt_s: f32,
        commands: &mut Commands,
        asset_server: &AssetServer,
        sources: &Assets<AudioSource>,
        sinks: &mut Query<&mut AudioSink>,
        shared: &mut MenuSharedState,
    ) -> bool {
        if let Some(left_s) = self.fade_out_s.as_mut() {
            *left_s -= dt_s;
            let volume = (*left_s / TV_FADE_OUT_S).max(0.0);
            if let Some(mut sink) = self.cartoon.and_then(|sound| sinks.get_mut(sound).ok()) {
                sink.set_volume(Volume::Linear(volume));
            }
            if volume <= 0.0 {
                self.stop(commands);
            }
            return false;
        }
        let switched = self
            .switch
            .is_none_or(|sound| finished(sinks, commands, sound));
        if switched && let Some(source) = self.next_cartoon.clone() {
            if let Some(audio) = sources.get(&source) {
                self.switch = None;
                self.next_cartoon = None;
                if let Some(old) = self.cartoon.take()
                    && let Ok(mut old) = commands.get_entity(old)
                {
                    old.despawn();
                }
                let len_s = LoopingAudio::source_duration_ms(audio).unwrap_or(0.0) / 1000.0;
                let start_s = f64::from(self.roll()) * (len_s - CARTOON_TAIL_S).max(0.0);
                self.cartoon = Some(spawn_sound(
                    commands,
                    source,
                    Duration::try_from_secs_f64(start_s).ok(),
                ));
                self.on = true;
                shared.fade_menu_music(TV_MUSIC_VOLUME, TV_MUSIC_FADE_S);
                return false;
            }
            if matches!(
                asset_server.get_load_state(&source),
                Some(LoadState::Failed(_))
            ) {
                self.next_cartoon = None;
            }
            return false;
        }
        if self.next_cartoon.is_none()
            && let Some(sound) = self.cartoon
            && finished(sinks, commands, sound)
        {
            self.cartoon = None;
            return true;
        }
        false
    }

    /// `onConfirm` and `toCharSelect`.
    pub(crate) fn fade_out(&mut self) {
        if self.fade_out_s.is_none() {
            self.next_cartoon = None;
            self.fade_out_s = Some(TV_FADE_OUT_S);
        }
    }

    pub(crate) fn stop(&mut self, commands: &mut Commands) {
        self.next_cartoon = None;
        for sound in [self.switch.take(), self.cartoon.take()]
            .into_iter()
            .flatten()
        {
            if let Ok(mut sound) = commands.get_entity(sound) {
                sound.despawn();
            }
        }
    }
}

/// How much of a frame of `dt_s` counts as waiting for the player: V-Slice stops while its
/// window has no focus (`FlxG.autoPause`), so nobody comes back to a DJ who fell asleep.
pub(crate) fn idle_time_s(dt_s: f32, focused: bool) -> f32 {
    if focused { dt_s } else { 0.0 }
}

/// One frame of the DJ's idle clips and the TV; `idle_s` is what [`idle_time_s`] counts of it.
#[allow(clippy::too_many_arguments)] // The DJ, the TV and the resources its sounds need.
pub(super) fn step_dj_idle(
    idle_s: f32,
    dt_s: f32,
    dj: &mut CharacterAnim,
    idle: &mut DjIdle,
    tv: &mut DjTv,
    commands: &mut Commands,
    assets: &mut VSliceAssets,
    sinks: &mut Query<&mut AudioSink>,
    shared: &mut MenuSharedState,
) {
    let frames = CartoonFrames::of(dj);
    let now = DjFrame {
        clip: dj.current_clip().zip(dj.current_frame()),
        ended: dj.ended_clip(),
    };
    let mut cues = idle.step(idle_s, now, frames, &mut || tv.roll());
    if let Some(sources) = assets.audio_sources.as_deref()
        && tv.step(dt_s, commands, &assets.asset_server, sources, sinks, shared)
        && let Some(frames) = frames
    {
        cues.extend(idle.cartoon_ended(dj.current_clip(), frames));
    }
    for cue in cues {
        match cue {
            DjCue::Play(label, frame) => dj.play(&label, frame, None),
            DjCue::RemoteClick => tv.remote_click(commands, assets),
            DjCue::SwitchChannel => tv.switch_channel(commands, assets),
        }
    }
    if tv.on
        && let Some(preview) = assets.preview.as_deref_mut()
    {
        preview.set_volume_mult(TV_PREVIEW_MULT);
    }
}

fn spawn_sound(
    commands: &mut Commands,
    sound: Handle<AudioSource>,
    start_position: Option<Duration>,
) -> Entity {
    commands
        .spawn((
            AudioPlayer(sound),
            PlaybackSettings {
                mode: PlaybackMode::Despawn,
                start_position,
                ..PlaybackSettings::ONCE
            },
            AudioRoute::UI,
            SelfManagedVolume,
        ))
        .id()
}
