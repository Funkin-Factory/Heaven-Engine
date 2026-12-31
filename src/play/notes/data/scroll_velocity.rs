use crate::play::types::SongEventData;
use crate::utils::conductor::Conductor;
use crate::utils::easing::EaseKind;

/// Parts an eased ramp is integrated in, once, when the timeline is built.
const RAMP_PARTS: usize = 32;
/// Midpoint samples per part, and for the rest of a part cut short by the time asked for.
const PART_SLICES: usize = 2;

#[derive(Debug, Clone)]
pub struct ScrollVelocitySegment {
    pub time_ms: f64,
    pub from: f64,
    pub to: f64,
    pub duration_ms: f64,
    pub ease: Option<EaseKind>,
    pub set_start: bool,
    pub jump_ms: f64,
}

#[derive(Debug, Clone)]
pub struct ScrollVelocityTimeline {
    pub segments: Vec<ScrollVelocitySegment>,
    raw_starts: Vec<f64>,
    /// Distance scrolled from the start of a ramp to the start of each of its [`RAMP_PARTS`]
    /// parts and to its end, for every ramp one after another.
    ramp_sums: Vec<f64>,
    /// Where each segment's sums start in `ramp_sums`.
    ramp_starts: Vec<Option<usize>>,
    spans: SpanIndex,
}

/// Part of the timeline and the scroll positions it goes through.
#[derive(Debug, Clone, Copy)]
struct Span {
    from_ms: f64,
    to_ms: f64,
    min: f64,
    max: f64,
    /// Set when the span is a straight line.
    line: Option<Line>,
}

#[derive(Debug, Clone, Copy)]
struct Line {
    /// A time of the line and the position there.
    at_ms: f64,
    position: f64,
    velocity: f64,
}

impl Line {
    fn position_at(self, time_ms: f64) -> f64 {
        // A stopped line must not multiply by the infinite end of the timeline.
        if self.velocity == 0.0 {
            self.position
        } else {
            self.position + self.velocity * (time_ms - self.at_ms)
        }
    }

    fn time_at(self, position: f64) -> f64 {
        self.at_ms + (position - self.position) / self.velocity
    }
}

/// Finds the parts of the timeline that scroll through a range of positions. With stops, turns
/// and jumps those are separate stretches of time, some of them minutes away. A binary tree of
/// position bounds skips the rest, so a lookup costs what it finds, not what the chart lasts.
#[derive(Debug, Clone, Default)]
struct SpanIndex {
    /// In time order. The last one never ends.
    spans: Vec<Span>,
    /// `[min, max]` per node, the root at 1 and the leaves from `tree.len() / 2` on.
    tree: Vec<[f64; 2]>,
}

impl SpanIndex {
    fn new(spans: Vec<Span>) -> Self {
        let leaves = spans.len().next_power_of_two();
        let mut tree = vec![[f64::INFINITY, f64::NEG_INFINITY]; leaves * 2];
        for (leaf, span) in tree[leaves..].iter_mut().zip(&spans) {
            *leaf = [span.min, span.max];
        }
        for node in (1..leaves).rev() {
            let [a, b] = [tree[node * 2], tree[node * 2 + 1]];
            tree[node] = [a[0].min(b[0]), a[1].max(b[1])];
        }
        Self { spans, tree }
    }

    fn collect(&self, after_ms: f64, lo: f64, hi: f64, out: &mut Vec<(f64, f64)>) {
        let first = self.spans.partition_point(|s| s.to_ms < after_ms);
        if first < self.spans.len() {
            self.visit(1, 0, self.tree.len() / 2, first, (lo, hi), out);
        }
    }

    /// Visits `node`, which covers `count` leaves from `start`, skipping spans before `first`.
    fn visit(
        &self,
        node: usize,
        start: usize,
        count: usize,
        first: usize,
        (lo, hi): (f64, f64),
        out: &mut Vec<(f64, f64)>,
    ) {
        let [min, max] = self.tree[node];
        if start + count <= first || max < lo || min > hi {
            return;
        }
        if count > 1 {
            let half = count / 2;
            self.visit(node * 2, start, half, first, (lo, hi), out);
            self.visit(node * 2 + 1, start + half, half, first, (lo, hi), out);
            return;
        }
        let Some(span) = self.spans.get(start) else {
            return;
        };
        let (mut from_ms, mut to_ms) = (span.from_ms, span.to_ms);
        if let Some(line) = span.line.filter(|l| l.velocity != 0.0) {
            let [a, b] = [lo, hi].map(|p| line.time_at(p));
            from_ms = from_ms.max(a.min(b));
            to_ms = to_ms.min(a.max(b));
        }
        out.push((from_ms, to_ms));
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScrollLagState {
    pub stretch_start: f64,
    pub lag_pixels: f64,
    pub lag_previous: f64,
    pub lag_song_time: f64,
}

fn target_matches_strumline(target: &str, strumline: &str) -> bool {
    let norm = target.trim().to_ascii_lowercase();
    match norm.as_str() {
        "" | "both" | "all" => true,
        "player" | "ply" | "bf" | "boyfriend" | "p1" | "0" => strumline == "player",
        "opponent" | "opp" | "dad" | "p2" | "1" => strumline == "opponent",
        _ => norm == strumline,
    }
}

impl ScrollVelocityTimeline {
    /// Builds a variable scroll-velocity timeline from `"ScrollVelocity"` song events for one strumline.
    pub fn from_events(
        events: &[SongEventData],
        strumline: &str,
        conductor: &Conductor,
    ) -> Option<Self> {
        let mut sv_events: Vec<&SongEventData> = events
            .iter()
            .filter(|e| {
                e.kind == "ScrollVelocity"
                    && target_matches_strumline(&e.strumline_target, strumline)
            })
            .collect();
        if sv_events.is_empty() {
            return None;
        }
        sv_events.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));

        let mut timeline = Self {
            segments: vec![ScrollVelocitySegment {
                time_ms: 0.0,
                from: 1.0,
                to: 1.0,
                duration_ms: 0.0,
                ease: None,
                set_start: false,
                jump_ms: 0.0,
            }],
            raw_starts: vec![0.0],
            ramp_sums: Vec::new(),
            ramp_starts: vec![None],
            spans: SpanIndex::default(),
        };

        for event in sv_events {
            let time_ms = event.time_ms.max(0.0);
            let cur_vel = timeline.velocity_at(time_ms);
            let jump_ms = event.jump_ms.unwrap_or(0.0);
            let velocity = event.scroll_velocity.unwrap_or(cur_vel);
            let from = if event.use_start {
                event.start_velocity.unwrap_or(cur_vel)
            } else {
                cur_vel
            };

            let is_instant = event.ease.eq_ignore_ascii_case("INSTANT");
            let ease_fn = if is_instant {
                None
            } else {
                EaseKind::from_name(&event.ease, &event.ease_dir).or(Some(EaseKind::Linear))
            };

            let duration_ms = if is_instant || ease_fn.is_none() {
                0.0
            } else if event.duration_s > 0.0 {
                event.duration_s * 1000.0
            } else if let Some(steps) = event.duration_steps.filter(|s| *s > 0.0) {
                let step = conductor.get_time_in_steps(time_ms);
                (conductor.get_step_time_in_ms(step + steps) - conductor.get_step_time_in_ms(step))
                    .max(0.0)
            } else {
                0.0
            };

            let next_start = timeline.position_in(timeline.segments.len() - 1, time_ms) + jump_ms;

            timeline.push_segment(ScrollVelocitySegment {
                time_ms,
                from,
                to: velocity,
                duration_ms,
                ease: if duration_ms > 0.0 { ease_fn } else { None },
                set_start: event.use_start && duration_ms > 0.0,
                jump_ms,
            });
            timeline.raw_starts.push(next_start);
        }

        if timeline.segments.len() <= 1 {
            return None;
        }
        timeline.spans = SpanIndex::new(timeline.build_spans());
        Some(timeline)
    }

    /// Adds a segment and integrates its ramp.
    fn push_segment(&mut self, segment: ScrollVelocitySegment) {
        self.ramp_starts.push(None);
        if segment.ease.is_some() && segment.duration_ms > 0.0 {
            if let Some(start) = self.ramp_starts.last_mut() {
                *start = Some(self.ramp_sums.len());
            }
            let part_ms = segment.duration_ms / RAMP_PARTS as f64;
            let mut sum = 0.0;
            self.ramp_sums.push(sum);
            for part in 0..RAMP_PARTS {
                let from_ms = segment.time_ms + part_ms * part as f64;
                sum += integrate(&segment, from_ms, from_ms + part_ms);
                self.ramp_sums.push(sum);
            }
        }
        self.segments.push(segment);
    }

    /// Scroll position at `time_ms`, which must not be before segment `idx`.
    fn position_in(&self, idx: usize, time_ms: f64) -> f64 {
        let seg = &self.segments[idx];
        let start = self.raw_starts[idx];
        let elapsed_ms = (time_ms - seg.time_ms).max(0.0);
        let Some(sums) =
            self.ramp_starts[idx].map(|from| &self.ramp_sums[from..=from + RAMP_PARTS])
        else {
            return start + seg.to * elapsed_ms;
        };
        if elapsed_ms >= seg.duration_ms {
            return start + sums[RAMP_PARTS] + seg.to * (elapsed_ms - seg.duration_ms);
        }
        let part_ms = seg.duration_ms / RAMP_PARTS as f64;
        let part = ((elapsed_ms / part_ms) as usize).min(RAMP_PARTS - 1);
        let from_ms = seg.time_ms + part_ms * part as f64;
        start + sums[part] + integrate(seg, from_ms, time_ms)
    }

    /// Cuts the timeline into spans: the straight parts, the parts of the ramps, and the jumps,
    /// which take no time but are crossed by the holds that contain them.
    fn build_spans(&self) -> Vec<Span> {
        let straight = |from_ms: f64, to_ms: f64, line: Line| {
            let [a, b] = [from_ms, to_ms].map(|t| line.position_at(t));
            Span {
                from_ms,
                to_ms,
                min: a.min(b),
                max: a.max(b),
                line: Some(line),
            }
        };
        let mut spans = Vec::with_capacity(self.segments.len() * 2 + self.ramp_sums.len());
        // Before the song starts notes scroll at 1x.
        let before = Line {
            at_ms: 0.0,
            position: 0.0,
            velocity: 1.0,
        };
        spans.push(straight(f64::NEG_INFINITY, 0.0, before));
        for (idx, seg) in self.segments.iter().enumerate() {
            let next = self.segments.get(idx + 1);
            let end_ms = next.map_or(f64::INFINITY, |n| n.time_ms);
            let mut line_from_ms = seg.time_ms;
            if self.ramp_starts[idx].is_some() {
                let part_ms = seg.duration_ms / RAMP_PARTS as f64;
                let ramp_end_ms = (seg.time_ms + seg.duration_ms).min(end_ms);
                for part in 0..RAMP_PARTS {
                    let from_ms = seg.time_ms + part_ms * part as f64;
                    if from_ms >= ramp_end_ms {
                        break;
                    }
                    let to_ms = (from_ms + part_ms).min(ramp_end_ms);
                    let [a, b] = [from_ms, to_ms].map(|t| self.position_in(idx, t));
                    // The velocity can turn inside a part: leave room for the most it can move.
                    let fastest = (0..=PART_SLICES * 2)
                        .map(|i| {
                            let share = i as f64 / (PART_SLICES * 2) as f64;
                            velocity_of(seg, from_ms + (to_ms - from_ms) * share).abs()
                        })
                        .fold(0.0, f64::max);
                    let room = fastest * (to_ms - from_ms);
                    spans.push(Span {
                        from_ms,
                        to_ms,
                        min: a.min(b) - room,
                        max: a.max(b) + room,
                        line: None,
                    });
                }
                line_from_ms = ramp_end_ms;
            }
            if line_from_ms < end_ms {
                let line = Line {
                    at_ms: line_from_ms,
                    position: self.position_in(idx, line_from_ms),
                    velocity: seg.to,
                };
                spans.push(straight(line_from_ms, end_ms, line));
            }
            if let Some(next) = next
                && next.jump_ms != 0.0
            {
                let landing = self.raw_starts[idx + 1];
                let takeoff = landing - next.jump_ms;
                spans.push(Span {
                    from_ms: next.time_ms,
                    to_ms: next.time_ms,
                    min: landing.min(takeoff),
                    max: landing.max(takeoff),
                    line: None,
                });
            }
        }
        spans
    }

    /// Adds to `out`, in time order, the stretches of time from `after_ms` on whose scroll
    /// position is between `lo` and `hi`. They can be somewhat longer than needed where the
    /// velocity is eased, never shorter.
    pub fn spans_between(&self, after_ms: f64, lo: f64, hi: f64, out: &mut Vec<(f64, f64)>) {
        self.spans.collect(after_ms, lo, hi, out);
    }

    pub fn has_events(&self) -> bool {
        self.segments.len() > 1
    }

    /// Instantaneous scroll velocity multiplier `M(t)` at `time_ms`.
    pub fn velocity_at(&self, time_ms: f64) -> f64 {
        if !time_ms.is_finite() || time_ms < 0.0 || self.segments.is_empty() {
            return 1.0;
        }
        let idx = self.segment_index_at(time_ms);
        velocity_of(&self.segments[idx], time_ms)
    }

    /// Cumulative scroll position integral `P(t) = ∫ v(τ) dτ + Σ jumps` in equivalent `ms`.
    pub fn scroll_position_at(&self, time_ms: f64) -> f64 {
        if !time_ms.is_finite() {
            return 0.0;
        }
        if time_ms < 0.0 || self.segments.is_empty() {
            return time_ms;
        }
        self.position_in(self.segment_index_at(time_ms), time_ms)
    }

    /// Scroll distance in equivalent `ms` between `song_time_ms` and `target_time_ms` (`P(target) - P(song)`).
    pub fn distance_ms(&self, song_time_ms: f64, target_time_ms: f64) -> f64 {
        self.scroll_position_at(target_time_ms) - self.scroll_position_at(song_time_ms)
    }

    /// Backwards-compatible alias for [`Self::scroll_position_at`].
    pub fn visual_time(&self, time_ms: f64) -> f64 {
        self.scroll_position_at(time_ms)
    }

    fn segment_index_at(&self, time_ms: f64) -> usize {
        let mut low = 0usize;
        let mut high = self.segments.len().saturating_sub(1);
        while low < high {
            let mid = (low + high + 1) >> 1;
            if self.segments[mid].time_ms <= time_ms {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        low
    }
}

fn velocity_of(seg: &ScrollVelocitySegment, time_ms: f64) -> f64 {
    let Some(ease) = seg.ease else {
        return seg.to;
    };
    if seg.duration_ms <= 0.0 || time_ms >= seg.time_ms + seg.duration_ms {
        return seg.to;
    }
    if time_ms <= seg.time_ms {
        return seg.from;
    }
    seg.from + (seg.to - seg.from) * ease.eval((time_ms - seg.time_ms) / seg.duration_ms)
}

/// Distance scrolled between two times of a ramp.
fn integrate(seg: &ScrollVelocitySegment, from_ms: f64, to_ms: f64) -> f64 {
    let slice_ms = (to_ms - from_ms) / PART_SLICES as f64;
    (0..PART_SLICES)
        .map(|i| velocity_of(seg, from_ms + slice_ms * (i as f64 + 0.5)) * slice_ms)
        .sum()
}
