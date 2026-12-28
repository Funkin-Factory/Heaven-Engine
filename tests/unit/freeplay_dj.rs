//! The Freeplay DJ's easter egg and TV (`ui::freeplay::vslice::dj`).

use std::path::Path;

use crate::ui::freeplay::vslice::{
    CARTOON_AFTER_S, CartoonFrames, DjCue, DjFrame, DjIdle, EASTER_EGG_AFTER_S, idle_time_s,
};
use crate::ui::results::character::{ClipPlayer, OnFinish, load_atlas};
use crate::ui::results::data::{FreeplayDjAnimation, FreeplayDjData};

const TV: CartoonFrames = CartoonFrames {
    remote_click: 79,
    tv_sound: 84,
    change_channel: 59,
    blink: 126,
    watch: 148,
};

fn dj(names: &[&str]) -> DjIdle {
    DjIdle::new(&FreeplayDjData {
        animations: names
            .iter()
            .map(|name| FreeplayDjAnimation {
                name: (*name).to_string(),
                prefix: (*name).to_string(),
            })
            .collect(),
        ..FreeplayDjData::default()
    })
}

fn boyfriend() -> DjIdle {
    dj(&["idle", "idleEasterEgg", "cartoon"])
}

/// One idle loop that lasts `dt_s`.
fn idle_loop(dj: &mut DjIdle, dt_s: f32) -> Vec<DjCue> {
    let frame = DjFrame {
        clip: Some(("idle", 0)),
        ended: Some("idle"),
    };
    dj.step(dt_s, frame, Some(TV), &mut || 0.5)
}

fn show(dj: &mut DjIdle, frame: usize) -> Vec<DjCue> {
    let now = DjFrame {
        clip: Some(("cartoon", frame)),
        ended: None,
    };
    dj.step(0.04, now, Some(TV), &mut || 0.5)
}

#[test]
fn the_dj_falls_asleep_after_a_minute_and_only_once() {
    let mut dj = boyfriend();
    assert!(idle_loop(&mut dj, EASTER_EGG_AFTER_S - 1.0).is_empty());
    assert_eq!(
        idle_loop(&mut dj, 1.0),
        [DjCue::Play("idleEasterEgg".into(), 0)]
    );
    assert!(idle_loop(&mut dj, EASTER_EGG_AFTER_S).is_empty());
}

#[test]
fn the_time_only_runs_while_he_idles_and_restarts_with_the_player() {
    let mut dj = boyfriend();
    let confirm = DjFrame {
        clip: Some(("confirm", 3)),
        ended: None,
    };
    dj.step(1000.0, confirm, Some(TV), &mut || 0.5);
    assert!(idle_loop(&mut dj, 1.0).is_empty());

    assert!(idle_loop(&mut dj, EASTER_EGG_AFTER_S - 2.0).is_empty());
    dj.player_acted();
    assert!(idle_loop(&mut dj, EASTER_EGG_AFTER_S - 1.0).is_empty());
    assert_eq!(idle_loop(&mut dj, 1.0).len(), 1);
    // The player's return also brings the easter egg back.
    dj.player_acted();
    assert_eq!(idle_loop(&mut dj, EASTER_EGG_AFTER_S).len(), 1);
}

#[test]
fn the_wait_stops_while_the_window_has_no_focus() {
    let mut dj = boyfriend();
    let away = idle_time_s(EASTER_EGG_AFTER_S * 10.0, false);
    assert!(idle_loop(&mut dj, away).is_empty());
    let here = idle_time_s(EASTER_EGG_AFTER_S, true);
    assert_eq!(idle_loop(&mut dj, here).len(), 1);
}

#[test]
fn boyfriend_turns_the_tv_on_two_minutes_after_waking_up() {
    let mut bf = boyfriend();
    idle_loop(&mut bf, EASTER_EGG_AFTER_S);
    assert!(idle_loop(&mut bf, CARTOON_AFTER_S - 1.0).is_empty());
    assert_eq!(idle_loop(&mut bf, 1.0), [DjCue::Play("cartoon".into(), 0)]);

    // Pico has no TV.
    let mut pico = dj(&["idle", "idleEasterEgg"]);
    idle_loop(&mut pico, EASTER_EGG_AFTER_S);
    assert!(idle_loop(&mut pico, CARTOON_AFTER_S * 2.0).is_empty());
}

#[test]
fn the_tv_clip_sounds_once_even_when_frames_are_skipped() {
    let mut bf = boyfriend();
    assert!(show(&mut bf, 0).is_empty());
    assert!(show(&mut bf, 78).is_empty());
    assert_eq!(show(&mut bf, 80), [DjCue::RemoteClick]);
    assert!(show(&mut bf, 80).is_empty());
    assert_eq!(show(&mut bf, 90), [DjCue::SwitchChannel]);
    assert!(show(&mut bf, 165).is_empty());
}

#[test]
fn he_keeps_watching_blinks_and_sometimes_changes_channel() {
    let ended = DjFrame {
        clip: Some(("idle", 0)),
        ended: Some("cartoon"),
    };
    let next = |rolls: [f32; 2]| {
        let mut bf = boyfriend();
        let mut rolls = rolls.into_iter();
        bf.step(0.04, ended, Some(TV), &mut || rolls.next().unwrap_or(1.0))
    };
    assert_eq!(next([0.9, 0.9]), [DjCue::Play("cartoon".into(), TV.watch)]);
    assert_eq!(next([0.1, 0.9]), [DjCue::Play("cartoon".into(), TV.blink)]);
    assert_eq!(
        next([0.9, 0.05]),
        [DjCue::Play("cartoon".into(), TV.change_channel)]
    );

    // Watching on does not click the remote again; changing channel does.
    let mut bf = boyfriend();
    show(&mut bf, 165);
    bf.step(0.04, ended, Some(TV), &mut || 0.9);
    assert!(show(&mut bf, TV.watch).is_empty());
    assert_eq!(
        bf.cartoon_ended(Some("cartoon"), TV),
        Some(DjCue::Play("cartoon".into(), TV.change_channel))
    );
    assert_eq!(show(&mut bf, 80), [DjCue::RemoteClick]);
    assert_eq!(bf.cartoon_ended(Some("confirm"), TV), None);
}

#[test]
fn clips_report_when_they_loop() {
    let mut player = ClipPlayer::new("idle");
    let step = |player: &mut ClipPlayer| player.advance(0.1, 10.0, &OnFinish::Repeat, |_| 2);
    step(&mut player);
    assert_eq!(player.ended(), None);
    step(&mut player);
    assert_eq!(player.ended(), Some("idle"));
    step(&mut player);
    assert_eq!(player.ended(), None);
}

#[test]
fn boyfriends_atlas_has_the_tv_cues() {
    let dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/ui/freeplay/dj/bf/freeplay-boyfriend");
    let atlas = load_atlas(dir, vec!["Watching TV".into(), "AFK".into()], Vec::new())
        .expect("BF's DJ atlas loads");
    let labels = atlas.symbol_labels();
    for (label, frame) in [
        ("REMOTE_CLICK", TV.remote_click),
        ("TV_SOUND", TV.tv_sound),
        ("CHANGE_CHANNEL", TV.change_channel),
        ("BLINK", TV.blink),
        ("LOOP", TV.watch),
    ] {
        assert_eq!(labels.get(label), Some(&frame), "{label}");
    }
}

/// `bf.hxc` rolls 10 % for another channel and, of the rest, 33 % for a blink.
#[test]
fn the_tv_clips_come_up_as_often_as_in_the_original() {
    const ROLLS: usize = 20_000;
    let mut rng = crate::ui::stickers::StickerRng::new(7);
    let ended = DjFrame {
        clip: Some(("idle", 0)),
        ended: Some("cartoon"),
    };
    let mut bf = boyfriend();
    let mut counts = [0usize; 3];
    for _ in 0..ROLLS {
        let cues = bf.step(0.04, ended, Some(TV), &mut || rng.range_f32(0.0, 1.0));
        let [DjCue::Play(_, frame)] = cues.as_slice() else {
            panic!("one clip per ending, got {cues:?}");
        };
        let clip = [TV.change_channel, TV.blink, TV.watch]
            .iter()
            .position(|start| start == frame)
            .expect("a known clip");
        counts[clip] += 1;
    }
    for (count, odds) in counts.into_iter().zip([0.1, 0.9 * 0.33, 0.9 * 0.67]) {
        let share = count as f64 / ROLLS as f64;
        assert!((share - odds).abs() < 0.015, "{share} instead of {odds}");
    }
}
