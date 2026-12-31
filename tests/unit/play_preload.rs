use crate::audio::SongAudioPlayer;
use crate::core::audio::backend::prelude::*;
use crate::play::characters::{CharactersResource, LoadedCharacter};
use crate::play::hud::countdown::CountdownAssets;
use crate::play::hud::popups::PopupAssets;
use crate::play::notes::render::NoteskinAssets;
use crate::play::stage::StageResource;
use crate::play::stage::loader::{ResolvedStageProp, StagePropKind};
use bevy::asset::{LoadState, UntypedAssetId, UntypedHandle};
use bevy::prelude::*;
use std::collections::HashSet;
use std::time::{Duration, Instant};

use crate::play::preload::*;

/// Longest wait for the asset threads. Only a stuck load gets near it: on a busy computer they can
/// go without running for far longer than many updates take.
const ASSET_TIMEOUT: Duration = Duration::from_secs(60);

/// Updates `app` until `done` returns true, and panics if that takes longer than `ASSET_TIMEOUT`.
fn update_until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let started = Instant::now();
    loop {
        app.update();
        if done(app) {
            return;
        }
        assert!(
            started.elapsed() < ASSET_TIMEOUT,
            "{what} did not happen in {ASSET_TIMEOUT:?}"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn in_memory_handles_do_not_stall_preload_barrier() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Image>();
    let server = app.world().resource::<AssetServer>().clone();
    let mem_handle = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::default());

    let mut tracker = PlayPreloadTracker::default();
    tracker.register_handle(mem_handle);
    let prog = tracker.poll(&server, true);
    assert_eq!(prog.total_assets, 0);
    assert!(prog.is_complete());
}

/// `add_async` textures (BC3 / `screen_to_alpha`) have no path; the barrier must still wait for
/// them, using this app's `AssetServer` and no process-wide state shared with other apps.
#[test]
fn add_async_handles_hold_the_preload_barrier_until_loaded() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Image>();
    let server = app.world().resource::<AssetServer>().clone();
    let never: Handle<Image> =
        server.add_async(std::future::pending::<Result<Image, std::io::Error>>());
    let ready: Handle<Image> =
        server.add_async(async { Ok::<_, std::io::Error>(Image::default()) });

    let mut tracker = PlayPreloadTracker::default();
    tracker.register_handle(never);
    tracker.register_handle(ready.clone());
    update_until(&mut app, "loading the ready image", |app| {
        app.world().resource::<Assets<Image>>().contains(&ready)
    });
    let prog = tracker.poll(&server, true);
    assert_eq!(prog.total_assets, 2);
    assert_eq!(prog.loaded_assets, 1);
    assert!(!prog.is_complete());
}

/// A song stem whose file is missing fails to load and never reaches `Assets<AudioSource>`.
/// The mix must drop it instead of waiting for it, or PlayState never leaves the loading screen.
#[test]
fn failed_song_stem_does_not_stall_audio_mix() {
    use crate::audio::SyncedSongAudio;
    use crate::audio::sound::{TrackHandle, TrackRole};
    use bevy::ecs::world::CommandQueue;

    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<AudioSource>();
    let server = app.world().resource::<AssetServer>().clone();
    let missing: Handle<AudioSource> = server.load("gameplay/songs/__missing_song__/Voices.ogg");
    update_until(&mut app, "the failure of the missing stem", |_| {
        matches!(server.load_state(&missing), LoadState::Failed(_))
    });
    assert!(matches!(server.load_state(&missing), LoadState::Failed(_)));

    let track = |role, handle| TrackHandle {
        role,
        offset_ms: 0.0,
        base_volume: 1.0,
        handle,
    };
    let sources = Assets::<AudioSource>::default();
    let mut synced = Assets::<SyncedSongAudio>::default();
    let world = World::new();
    let mut queue = CommandQueue::default();
    let mut commands = Commands::new(&mut queue, &world);

    // A failed stem next to one still loading: keep waiting, for the loading one only.
    let mut player = SongAudioPlayer::default();
    player.tracks = vec![
        track(TrackRole::Instrumental, Handle::default()),
        track(TrackRole::SharedVocal, missing.clone()),
    ];
    assert!(!player.prepare_mix_if_ready(&mut commands, &server, &sources, &mut synced));
    assert_eq!(player.tracks.len(), 1);
    assert_eq!(player.tracks[0].role, TrackRole::Instrumental);

    // Only failed stems: the song proceeds without audio instead of hanging.
    let mut player = SongAudioPlayer::default();
    player.tracks = vec![track(TrackRole::SharedVocal, missing)];
    assert!(player.prepare_mix_if_ready(&mut commands, &server, &sources, &mut synced));
    assert!(player.is_ready());
}

#[test]
fn a_few_stage_props_load_at_once_and_every_one_gets_its_turn() {
    use crate::play::plugin::props_to_start;

    // However slowly they finish, some are always on their way, never more than at the start.
    let most = props_to_start(0, usize::MAX);
    assert!((2..=4).contains(&most));
    for finished_per_frame in 1..=most {
        let (mut pending, mut loading, mut frames) = (20, 0, 0);
        while pending + loading > 0 {
            let started = props_to_start(loading, pending);
            pending -= started;
            loading += started;
            assert!(loading > 0 && loading <= most);
            loading = loading.saturating_sub(finished_per_frame);
            frames += 1;
        }
        assert!(frames <= 21);
    }
    assert_eq!(props_to_start(most, 5), 0);
    assert_eq!(
        props_to_start(most + 10, 5),
        0,
        "one prop can have many sheets"
    );
    assert_eq!(props_to_start(0, 0), 0);
}
