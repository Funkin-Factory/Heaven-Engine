//! Notes a scroll velocity brings into view long before their time: behind a stop, a turn or a
//! jump. They are found by scroll position and kept apart from the active window, which follows
//! the song's time, so a velocity change minutes away does not make every note before it active.

use std::sync::Arc;

use crate::play::notes::data::{NoteSprite, ScrollVelocityTimeline};
use crate::utils::constants::{PIXELS_PER_MS, SCREEN_HEIGHT};

use super::strumline::Strumline;

/// Pixels from the receptors at which a note can still show, with room to spare: notes are drawn
/// up to 520 px from the centre of the screen and the receptors are 240 px from it.
const VIEW_REACH_PX: f64 = SCREEN_HEIGHT as f64 * 1.35;
/// Slack of the search, in scroll ms, over the exact check of each note.
const SEARCH_SLACK_MS: f64 = 1.0;

/// What finding the early notes keeps from one frame to the next.
#[derive(Debug, Clone, Default)]
pub struct EarlySearch {
    /// The song position of the last update and the scroll position there, on this timeline.
    origin: Option<(Arc<ScrollVelocityTimeline>, f64, f64)>,
    /// At least the length of the longest hold; `None` until the notes are measured.
    longest_hold_ms: Option<f64>,
    spans: Vec<(f64, f64)>,
}

impl EarlySearch {
    /// Scroll position at `song_pos_ms`, when the last update left it calculated.
    pub(super) fn origin_at(
        &self,
        sv: &Arc<ScrollVelocityTimeline>,
        song_pos_ms: f64,
    ) -> Option<f64> {
        self.origin
            .as_ref()
            .filter(|(of, pos_ms, _)| *pos_ms == song_pos_ms && Arc::ptr_eq(of, sv))
            .map(|&(_, _, origin)| origin)
    }

    fn set_origin(&mut self, sv: &Arc<ScrollVelocityTimeline>, song_pos_ms: f64) -> f64 {
        let position = sv.scroll_position_at(song_pos_ms);
        match &mut self.origin {
            Some((of, pos_ms, origin)) if Arc::ptr_eq(of, sv) => {
                (*pos_ms, *origin) = (song_pos_ms, position);
            }
            origin => *origin = Some((sv.clone(), song_pos_ms, position)),
        }
        position
    }

    /// The notes were replaced: measure them again.
    pub(super) fn forget_notes(&mut self) {
        self.longest_hold_ms = None;
    }

    /// A note was added or its hold changed to `length_ms`.
    pub(super) fn note_hold_length(&mut self, length_ms: f64) {
        if let Some(longest) = &mut self.longest_hold_ms {
            *longest = longest.max(length_ms);
        }
    }
}

impl Strumline {
    /// Scroll distance from the receptors, in ms, that can still be in view.
    fn view_reach_ms(&self) -> f64 {
        if self.moved_view || self.use_custom_render_distance {
            return self.render_distance_ms().abs() * 1.35;
        }
        let moved_px = self
            .receptors
            .iter()
            .map(|r| r.mod_offset[1].abs())
            .fold(self.note_style.notes_offset[1].abs(), f32::max);
        (VIEW_REACH_PX + f64::from(moved_px)) / (PIXELS_PER_MS * self.scroll_speed.max(0.05))
    }

    /// Finds the notes after the active window, which ends at `window_end_ms`, that are in view,
    /// and announces the new ones to scripts.
    pub(super) fn update_early_notes(&mut self, song_pos_ms: f64, window_end_ms: f64) {
        self.early_notes.clear();
        let Some(sv) = self.scroll_velocity.clone() else {
            return;
        };
        let reach_ms = self.view_reach_ms();
        let origin = self.early_search.set_origin(&sv, song_pos_ms);
        let view = (origin - reach_ms, origin + reach_ms);

        let longest_hold_ms = *self.early_search.longest_hold_ms.get_or_insert_with(|| {
            self.notes
                .iter()
                .map(|n| n.data.sustain_length_ms)
                .fold(0.0, f64::max)
        });
        let mut spans = std::mem::take(&mut self.early_search.spans);
        spans.clear();
        sv.spans_between(
            window_end_ms,
            view.0 - SEARCH_SLACK_MS,
            view.1 + SEARCH_SLACK_MS,
            &mut spans,
        );
        let mut next = self.next_note_index.min(self.notes.len());
        for &(from_ms, to_ms) in &spans {
            // A hold is in view from any time inside it.
            let from_ms = from_ms - SEARCH_SLACK_MS;
            next +=
                self.notes[next..].partition_point(|n| n.data.time_ms < from_ms - longest_hold_ms);
            while let Some(note) = self.notes.get_mut(next) {
                if note.data.time_ms > to_ms + SEARCH_SLACK_MS {
                    break;
                }
                let ends_before = note.data.time_ms + note.data.sustain_length_ms < from_ms;
                if !ends_before && note.is_drawable() && in_view(note, &sv, view) {
                    self.early_notes.push(next);
                    if !note.killed && !std::mem::replace(&mut note.announced_early, true) {
                        self.pending_incoming_notes.push(next);
                    }
                }
                next += 1;
            }
        }
        self.early_search.spans = spans;
    }
}

/// Whether a note's head, its tail or anything between them is at a scroll position in `view`.
fn in_view(note: &NoteSprite, sv: &ScrollVelocityTimeline, view: (f64, f64)) -> bool {
    let head = sv.scroll_position_at(note.data.time_ms);
    let tail = if note.is_hold_note() {
        sv.scroll_position_at(note.data.time_ms + note.data.sustain_length_ms)
    } else {
        head
    };
    head.max(tail) >= view.0 && head.min(tail) <= view.1
}
