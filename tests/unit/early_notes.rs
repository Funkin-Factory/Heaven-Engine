//! Notes the scroll velocity shows before their time, against an exhaustive walk of the chart.

use serde_json::json;
use std::sync::Arc;

use crate::play::camera::events::parse_raw_song_event;
use crate::play::notes::data::{NoteSprite, ScrollVelocityTimeline, SongNoteData};
use crate::play::notes::skin::NoteStyle;
use crate::play::notes::strum::Strumline;
use crate::play::types::SongEventData;
use crate::utils::conductor::Conductor;

/// Small deterministic generator (SplitMix64), so a failing case can be repeated.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn range(&mut self, from: f64, to: f64) -> f64 {
        from + (to - from) * (self.next() >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn pick<T: Copy>(&mut self, options: &[T]) -> T {
        options[(self.next() % options.len() as u64) as usize]
    }
}

fn sv(time_ms: f64, value: serde_json::Value) -> SongEventData {
    parse_raw_song_event(time_ms, "ScrollVelocity".to_string(), value)
}

fn timeline(events: &[SongEventData]) -> Option<Arc<ScrollVelocityTimeline>> {
    ScrollVelocityTimeline::from_events(events, "player", &Conductor::new(150.0)).map(Arc::new)
}

fn sprite(id: usize, time_ms: f64, length_ms: f64) -> NoteSprite {
    NoteSprite::from_data(SongNoteData {
        id,
        time_ms,
        direction: id % 4,
        sustain_length_ms: length_ms,
        kind: None,
        low_priority: false,
        scoreable: true,
        params: None,
    })
    .expect("valid note")
}

fn strumline(events: &[SongEventData], notes: Vec<NoteSprite>, speed: f64) -> Strumline {
    let mut strum = Strumline::new(true, speed, NoteStyle::default());
    strum.scroll_velocity = timeline(events);
    strum.notes = notes;
    strum
}

/// Pixels from the receptors to the head and to the tail of a note.
fn ends_px(strum: &Strumline, note: &NoteSprite) -> (f32, f32) {
    let end_ms = note.data.time_ms + note.data.sustain_length_ms;
    let at = |t| strum.scroll_distance_px(t, strum.visual_song_position);
    (at(note.data.time_ms), at(end_ms))
}

fn random_events(rng: &mut Rng, length_ms: f64) -> Vec<SongEventData> {
    let count = 1 + rng.next() % 14;
    let mut events = Vec::new();
    let mut time_ms = 0.0;
    for _ in 0..count {
        // Some events share their time.
        if !rng.next().is_multiple_of(5) {
            time_ms = rng.range(0.0, length_ms);
        }
        let mut value = json!({
            "velocity": rng.pick(&[0.0, 0.0, 1.0, 0.25, 3.0, -1.0, -0.4, 12.0, -8.0]),
            "ease": "INSTANT",
        });
        if rng.next().is_multiple_of(3) {
            value["jump"] = json!(rng.range(-9000.0, 9000.0));
        }
        if rng.next().is_multiple_of(3) {
            value["ease"] = json!(rng.pick(&["linear", "sine", "expo", "back", "elastic"]));
            value["easeDir"] = json!(rng.pick(&["In", "Out", "InOut"]));
            value["duration"] = json!(rng.range(0.5, 120.0));
        }
        if rng.next().is_multiple_of(4) {
            value["useStart"] = json!(true);
            value["startVelocity"] = json!(rng.range(-3.0, 3.0));
        }
        events.push(sv(time_ms, value));
    }
    events
}

#[test]
fn early_notes_match_an_exhaustive_walk_of_the_chart() {
    const LENGTH_MS: f64 = 60_000.0;
    let mut early_seen = 0;
    for seed in 0..300 {
        let mut rng = Rng(seed);
        let events = random_events(&mut rng, LENGTH_MS);
        let mut times: Vec<f64> = (0..400).map(|_| rng.range(0.0, LENGTH_MS)).collect();
        times.sort_by(f64::total_cmp);
        let notes = times
            .iter()
            .enumerate()
            .map(|(id, &t)| {
                let length = if rng.next().is_multiple_of(4) {
                    rng.range(20.0, 8000.0)
                } else {
                    0.0
                };
                sprite(id, t, length)
            })
            .collect();
        let speed = rng.pick(&[0.6, 1.0, 2.4]);
        let mut strum = strumline(&events, notes, speed);
        let mut announced = vec![0; strum.notes.len()];
        let mut pos_ms = -2000.0;
        while pos_ms < LENGTH_MS {
            strum.update_notes(0.2, pos_ms, 0.0);
            for idx in strum.pending_incoming_notes.drain(..) {
                announced[idx] += 1;
            }
            let window = strum.active_start_index..strum.next_note_index;
            assert!(strum.early_notes.is_sorted_by(|a, b| a < b), "seed {seed}");
            assert!(
                strum.early_notes.iter().all(|i| !window.contains(i)),
                "seed {seed}"
            );
            early_seen += strum.early_notes.len();
            let drawn = strum.drawn_notes();
            for (idx, note) in strum.notes.iter().enumerate().skip(window.end) {
                let (head, tail) = ends_px(&strum, note);
                // Notes are drawn up to 520 px from the centre; the receptors are 240 px away.
                let shown = head.min(tail) <= 760.0 && head.max(tail) >= -760.0;
                assert!(
                    !shown || drawn.contains(idx),
                    "seed {seed}, {pos_ms} ms: note {idx} at {head}..{tail} px is not drawn"
                );
                let far = head.min(tail) > 1000.0 || head.max(tail) < -1000.0;
                assert!(
                    !far || !drawn.contains(idx),
                    "seed {seed}, {pos_ms} ms: note {idx} at {head}..{tail} px is drawn"
                );
            }
            // As the game does once they are over.
            for note in &mut strum.notes[window] {
                note.killed |= note.data.time_ms < pos_ms;
                note.hold_killed |= note.data.time_ms + note.data.sustain_length_ms < pos_ms;
            }
            pos_ms += 170.0;
        }
        assert!(
            announced.iter().all(|&times| times == 1),
            "seed {seed}: every note is announced once, got {announced:?}"
        );
    }
    assert!(early_seen > 10_000, "the charts must exercise the search");
}

#[test]
fn a_velocity_change_minutes_away_does_not_activate_the_notes_before_it() {
    let notes = || {
        (0..9000)
            .map(|i| sprite(i, f64::from(i as u32) * 40.0, 0.0))
            .collect::<Vec<_>>()
    };
    let far_away = [
        sv(1000.0, json!({ "velocity": 1.0 })),
        // The end of a stream of changes: back to 1x with a ramp, five minutes in.
        sv(
            300_000.0,
            json!({ "velocity": 1.0, "ease": "linear", "duration": 8.0 }),
        ),
    ];
    let mut plain = strumline(&[], notes(), 2.0);
    let mut changed = strumline(&far_away, notes(), 2.0);
    for frame in 0..600 {
        let pos_ms = f64::from(frame) * 16.0;
        for strum in [&mut plain, &mut changed] {
            strum.update_notes(0.016, pos_ms, 0.0);
            let end = strum.next_note_index;
            for note in &mut strum.notes[..end] {
                note.killed = note.data.time_ms < pos_ms;
            }
        }
        assert_eq!(changed.next_note_index, plain.next_note_index);
        assert!(changed.early_notes.is_empty());
        assert!(changed.active_slice().len() < 60);
    }
}

#[test]
fn a_stop_shows_the_notes_behind_it_and_a_turn_only_the_ones_it_reaches() {
    // Stopped from 5 s to 60 s: everything in between piles up on one spot, in view from the
    // start of the approach. From 60 s on the notes are far below.
    let events = [
        sv(5000.0, json!({ "velocity": 0.0 })),
        sv(60_000.0, json!({ "velocity": 1.0 })),
    ];
    let notes = (0..100)
        .map(|i| sprite(i, i as f64 * 1000.0, 0.0))
        .collect();
    let mut strum = strumline(&events, notes, 1.0);
    strum.update_notes(0.0, 4000.0, 0.0);
    assert_eq!(strum.next_note_index, 6, "judged by time only");
    assert_eq!(strum.early_notes, (6..=61).collect::<Vec<_>>());

    // A jump back at 50 s to where the song is at 1 s: a separate group of notes is in view.
    let events = [sv(50_000.0, json!({ "velocity": 1.0, "jump": -49_000.0 }))];
    let notes = (0..100)
        .map(|i| sprite(i, i as f64 * 1000.0, 0.0))
        .collect();
    let mut strum = strumline(&events, notes, 1.0);
    strum.update_notes(0.0, 1000.0, 0.0);
    assert_eq!(strum.next_note_index, 3);
    assert_eq!(strum.early_notes, vec![3, 50, 51, 52]);
}

#[test]
fn a_hold_is_drawn_while_only_its_body_is_in_view() {
    // The hold starts above the screen and ends below it after a jump over the view.
    let events = [sv(30_000.0, json!({ "velocity": 1.0, "jump": -60_000.0 }))];
    let notes = vec![sprite(0, 29_000.0, 2000.0), sprite(1, 29_500.0, 0.0)];
    let mut strum = strumline(&events, notes, 1.0);
    strum.update_notes(0.0, 100.0, 0.0);
    let (head, tail) = ends_px(&strum, &strum.notes[0]);
    assert!(head > 1000.0 && tail < -1000.0, "{head} {tail}");
    assert_eq!(strum.early_notes, vec![0]);
}

#[test]
fn max_visible_notes_counts_early_notes_after_the_active_window() {
    let events = [
        sv(1000.0, json!({ "velocity": 0.0 })),
        sv(60_000.0, json!({ "velocity": 1.0 })),
    ];
    let notes = (0..100).map(|i| sprite(i, i as f64 * 400.0, 0.0)).collect();
    let mut strum = strumline(&events, notes, 1.0);
    strum.update_notes(0.0, 0.0, 0.0);
    assert_eq!(strum.next_note_index, 5);
    assert_eq!(strum.early_notes.len(), 95);
    let drawn = |strum: &Strumline| strum.drawn_notes().iter().collect::<Vec<_>>();
    assert_eq!(drawn(&strum), (0..100).collect::<Vec<_>>());
    strum.max_visible_notes = Some(8);
    assert_eq!(drawn(&strum), (0..8).collect::<Vec<_>>());
    assert!(!strum.drawn_notes().contains(8));
    strum.notes[2].killed = true;
    assert_eq!(drawn(&strum), (0..9).collect::<Vec<_>>());
    strum.max_visible_notes = Some(3);
    assert_eq!(drawn(&strum), (0..4).collect::<Vec<_>>());
}

#[test]
fn notes_added_or_changed_mid_song_are_found_early() {
    let events = [
        sv(1000.0, json!({ "velocity": 0.0 })),
        sv(60_000.0, json!({ "velocity": 1.0 })),
    ];
    let mut strum = strumline(
        &events,
        vec![sprite(0, 500.0, 0.0), sprite(1, 90_000.0, 0.0)],
        1.0,
    );
    strum.update_notes(0.0, 0.0, 0.0);
    assert!(strum.early_notes.is_empty());
    strum.insert_note_sorted(sprite(2, 30_000.0, 0.0));
    strum.update_notes(0.0, 10.0, 0.0);
    assert_eq!(strum.early_notes, vec![1]);
    // An insertion before them keeps the indices right until the next update.
    strum.insert_note_sorted(sprite(3, 20_000.0, 0.0));
    assert_eq!(strum.early_notes, vec![2]);
    // A new hold longer than any other, starting far above the view.
    strum.insert_note_sorted(sprite(4, 61_000.0 + 5000.0, 0.0));
    strum.pending_incoming_notes.clear();
    strum.update_notes(0.0, 20.0, 0.0);
    assert_eq!(strum.early_notes, vec![1, 2]);
    assert_eq!(strum.pending_incoming_notes, vec![1], "announced once");
}

#[test]
fn a_fast_scroll_still_finds_notes_past_the_screen_for_a_hud_zoomed_out() {
    let events = [
        sv(1000.0, json!({ "velocity": 0.0 })),
        sv(60_000.0, json!({ "velocity": 1.0 })),
    ];
    // At speed 3 the notes of the stop are 1350 px away, off a screen of normal size.
    let mut strum = strumline(&events, vec![sprite(0, 30_000.0, 0.0)], 3.0);
    strum.update_notes(0.0, 0.0, 0.0);
    assert!(strum.early_notes.is_empty());
    strum.moved_view = true;
    strum.update_notes(0.0, 0.0, 0.0);
    let (head, _) = ends_px(&strum, &strum.notes[0]);
    assert!((1000.0..1500.0).contains(&head.abs()), "{head}");
    assert_eq!(strum.early_notes, vec![0]);
}
