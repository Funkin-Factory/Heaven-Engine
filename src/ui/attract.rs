//! Attract videos (V-Slice `AttractState`): after a while on the title screen it plays the next
//! trailer, until the video ends or the player holds Accept.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use bevy::asset::RenderAssetUsages;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

use crate::core::audio::backend::AudioSource;
use crate::input::{Action, Controls};
use crate::mods::ModRegistry;
use crate::play::cutscene::video::{decode_video_audio_ogg, find_ffmpeg};

use super::genesis_style::flx;
use super::menu_scripts::MenuScriptLook;
use super::menu_shared::{ActiveScene, AppScene, MenuSharedState};
use super::menu_video::MenuVideo;
use super::title::{TitleState, tick_title_system};

/// `Constants.TITLE_ATTRACT_DELAY`.
const ATTRACT_DELAY_S: f32 = 37.5;
/// Time a key must be held to skip the video.
const HOLD_S: f32 = 1.5;
/// `AttractState.VIDEO_PATHS`; the videos of the scripts go before them.
const ATTRACT_VIDEOS: [&str; 3] = [
    "ui/title/attract/rift-collab-trailer.mp4",
    "ui/title/attract/mobile-release.mp4",
    "ui/title/attract/boyfriend-everywhere.mp4",
];
/// Radius of the skip dial and of the hole in it.
const DIAL_RADIUS_PX: f32 = 40.0;
const DIAL_HOLE_PX: f32 = 20.0;
const DIAL_SIZE: u32 = 80;
/// Over the video.
const Z_DIAL: f32 = 891.0;

/// A video whose audio is being decoded in the background.
struct NextVideo {
    file: PathBuf,
    ffmpeg: String,
    audio: Mutex<Receiver<Option<Vec<u8>>>>,
}

/// The ring that fills while Accept is held.
struct SkipDial {
    entity: Entity,
    texture: Handle<Image>,
    drawn: f32,
}

#[derive(Resource, Default)]
pub(crate) struct AttractState {
    idle_s: f32,
    /// Position in the list of the next video; it goes on from one time to the next.
    next: usize,
    loading: Option<NextVideo>,
    video: Option<MenuVideo>,
    dial: Option<SkipDial>,
    hold_s: f32,
    /// The video ended: the title starts over.
    finished: bool,
}

impl AttractState {
    /// Keyboard activity and script popups restart the full idle delay.
    pub(crate) fn wait_for_idle(
        &mut self,
        keys: &ButtonInput<KeyCode>,
        blocked: bool,
        dt: f32,
    ) -> bool {
        if blocked
            || keys.get_pressed().next().is_some()
            || keys.get_just_released().next().is_some()
        {
            self.idle_s = 0.0;
            self.loading = None;
            return false;
        }
        self.idle_s += dt.min(0.1);
        self.idle_s >= ATTRACT_DELAY_S
    }

    pub(crate) fn skip_held(
        keys: &ButtonInput<KeyCode>,
        controls: &Controls,
        blocked: bool,
    ) -> bool {
        !blocked && controls.pressed(keys, Action::Accept)
    }

    /// The video covers the title, which waits.
    pub(crate) fn is_playing(&self) -> bool {
        self.video.is_some()
    }

    /// Whether a video ended since the last call.
    pub(crate) fn take_finished(&mut self) -> bool {
        std::mem::take(&mut self.finished)
    }

    fn stop(&mut self, commands: &mut Commands) {
        if let Some(video) = self.video.take() {
            video.stop(commands);
        }
        if let Some(dial) = self.dial.take() {
            commands.entity(dial.entity).despawn();
        }
        self.loading = None;
        self.idle_s = 0.0;
        self.hold_s = 0.0;
    }
}

/// The videos in the order they play: those of the scripts, then the game's.
pub(crate) fn attract_playlist(script_videos: &[String]) -> Vec<&str> {
    script_videos
        .iter()
        .map(String::as_str)
        .chain(ATTRACT_VIDEOS)
        .collect()
}

/// Next video from position `next` that exists, with the position after it.
fn next_video(
    mods: &ModRegistry,
    script_videos: &[String],
    next: usize,
) -> Option<(PathBuf, usize)> {
    let list = attract_playlist(script_videos);
    (0..list.len()).find_map(|skip| {
        let at = (next + skip) % list.len();
        let file = mods.resolve_file(list.get(at)?)?;
        Some((file, (at + 1) % list.len()))
    })
}

/// Hold time after a frame: it fills while Accept is down and drains smoothly otherwise.
pub(crate) fn step_hold(hold_s: f32, held: bool, dt_s: f32) -> f32 {
    let next = if held {
        hold_s + dt_s
    } else {
        hold_s + (-0.1 - hold_s) * (dt_s * 3.0).clamp(0.0, 1.0)
    };
    next.clamp(0.0, HOLD_S)
}

/// Filled part of the dial for a hold time.
pub(crate) fn dial_amount(hold_s: f32) -> f32 {
    (hold_s / HOLD_S * 1.025).clamp(0.0, 1.0)
}

/// RGBA pixels of the dial: a white ring filled clockwise from the top up to `amount`.
pub(crate) fn dial_pixels(amount: f32) -> Vec<u8> {
    let center = DIAL_SIZE as f32 * 0.5;
    let mut pixels = Vec::with_capacity((DIAL_SIZE * DIAL_SIZE * 4) as usize);
    for y in 0..DIAL_SIZE {
        for x in 0..DIAL_SIZE {
            let dx = x as f32 + 0.5 - center;
            let dy = y as f32 + 0.5 - center;
            let distance = dx.hypot(dy);
            let turn = (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.0);
            let coverage = if turn < amount {
                (DIAL_RADIUS_PX - distance + 0.5).clamp(0.0, 1.0)
                    * (distance - DIAL_HOLE_PX + 0.5).clamp(0.0, 1.0)
            } else {
                0.0
            };
            pixels.extend_from_slice(&[255, 255, 255, (coverage * 255.0) as u8]);
        }
    }
    pixels
}

fn spawn_dial(commands: &mut Commands, images: &mut Assets<Image>) -> SkipDial {
    let texture = images.add(Image::new(
        Extent3d {
            width: DIAL_SIZE,
            height: DIAL_SIZE,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        dial_pixels(0.0),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    ));
    let entity = commands
        .spawn((
            Sprite {
                image: texture.clone(),
                color: Color::NONE,
                ..default()
            },
            Transform::from_translation(flx(1200.0, 640.0, Z_DIAL)),
        ))
        .id();
    SkipDial {
        entity,
        texture,
        drawn: 0.0,
    }
}

/// Assets and entities of the video on screen.
#[derive(SystemParam)]
pub(crate) struct AttractScreen<'w, 's> {
    commands: Commands<'w, 's>,
    images: ResMut<'w, Assets<Image>>,
    audio: Option<ResMut<'w, Assets<AudioSource>>>,
    dials: Query<'w, 's, (&'static mut Sprite, &'static mut Transform)>,
}

pub(crate) fn tick_attract_system(
    time: Res<Time>,
    app_scene: Res<AppScene>,
    mods: Res<ModRegistry>,
    title: Res<TitleState>,
    look: Option<Res<MenuScriptLook>>,
    keys: Res<ButtonInput<KeyCode>>,
    controls: Res<Controls>,
    mut shared: ResMut<MenuSharedState>,
    mut attract: ResMut<AttractState>,
    mut screen: AttractScreen,
) {
    if app_scene.current != ActiveScene::Title {
        if attract.video.is_some() || attract.loading.is_some() || attract.idle_s > 0.0 {
            attract.stop(&mut screen.commands);
        }
        return;
    }
    let blocked = look.as_deref().is_some_and(|l| l.is_input_held());
    if attract.video.is_some() {
        play_video(
            time.delta_secs(),
            AttractState::skip_held(&keys, &controls, blocked),
            &mut attract,
            &mut screen,
        );
        return;
    }
    let busy = blocked
        || !title.active
        || title.transitioning
        || title.cheat_active
        || shared.scene_changing();
    if !attract.wait_for_idle(&keys, busy, time.delta_secs()) {
        return;
    }
    let Some(loading) = &attract.loading else {
        let script_videos = look.as_deref().map_or(&[][..], |l| &l.attract_videos);
        let found = next_video(&mods, script_videos, attract.next);
        let (Some((file, next)), Some(ffmpeg)) = (found, find_ffmpeg()) else {
            // Nothing to play: look again after another wait.
            attract.idle_s = 0.0;
            return;
        };
        let (tx, rx) = channel();
        let (thread_ffmpeg, thread_file) = (ffmpeg.clone(), file.clone());
        std::thread::spawn(move || {
            // The title was left before it finished.
            let _ = tx.send(decode_video_audio_ogg(&thread_ffmpeg, &thread_file));
        });
        attract.next = next;
        attract.loading = Some(NextVideo {
            file,
            ffmpeg,
            audio: Mutex::new(rx),
        });
        return;
    };
    let decoded = match loading.audio.lock().map(|rx| rx.try_recv()) {
        Ok(Ok(ogg)) => ogg,
        Ok(Err(TryRecvError::Empty)) => return,
        // The decoder failed: play it without sound.
        Ok(Err(TryRecvError::Disconnected)) | Err(_) => None,
    };
    let Some(loading) = attract.loading.take() else {
        return;
    };
    let video = screen.audio.as_deref_mut().and_then(|audio| {
        MenuVideo::start_decoded(
            &loading.ffmpeg,
            &loading.file,
            decoded,
            &mut screen.commands,
            &mut screen.images,
            audio,
        )
    });
    attract.idle_s = 0.0;
    attract.hold_s = 0.0;
    if video.is_some() {
        shared.stop_menu_music(&mut screen.commands);
        attract.dial = Some(spawn_dial(&mut screen.commands, &mut screen.images));
        attract.video = video;
    }
}

fn play_video(dt_s: f32, held: bool, attract: &mut AttractState, screen: &mut AttractScreen) {
    attract.hold_s = step_hold(attract.hold_s, held, dt_s);
    let amount = dial_amount(attract.hold_s);

    if let Some(dial) = &mut attract.dial
        && let Ok((mut sprite, mut transform)) = screen.dials.get_mut(dial.entity)
    {
        sprite.color = Color::WHITE.with_alpha(amount);
        transform.scale = Vec3::new(1.0 + 0.3 * amount, 1.0 + 0.3 * amount, 1.0);
        if (dial.drawn - amount).abs() > f32::EPSILON
            && let Some(mut image) = screen.images.get_mut(&dial.texture)
        {
            image.data = Some(dial_pixels(amount));
            dial.drawn = amount;
        }
    }

    let running = attract
        .video
        .as_mut()
        .is_some_and(|video| video.step(f64::from(dt_s), &mut screen.images));
    if !running || amount >= 1.0 {
        attract.stop(&mut screen.commands);
        attract.finished = true;
    }
}

pub(crate) struct AttractPlugin;

impl Plugin for AttractPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AttractState>()
            .add_systems(Update, tick_attract_system.before(tick_title_system));
    }
}
