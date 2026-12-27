use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::prelude::MessageReader;

/// Threshold for discrete line-based wheel events (smaller fractional deltas accumulate).
const LINE_STEP_THRESHOLD: f32 = 0.5;
/// Pixels of trackpad scroll required per discrete menu step.
const PIXEL_STEP_THRESHOLD: f32 = 40.0;

/// Converts mouse wheel events into discrete menu navigation steps (`-1` up, `+1` down).
#[derive(Debug, Default, Clone)]
pub struct MouseWheelAccumulator {
    line_acc: f32,
    pixel_acc: f32,
}

impl MouseWheelAccumulator {
    /// Clears any leftover partial scroll delta (for example when a menu opens or is inactive).
    pub fn reset(&mut self) {
        self.line_acc = 0.0;
        self.pixel_acc = 0.0;
    }

    /// Accumulates one wheel event and returns the resulting step delta (`< 0` up, `> 0` down).
    ///
    /// On Windows, a single wheel notch often reports `y = ±3.0` (`SPI_GETWHEELSCROLLLINES`), so a
    /// line event of magnitude `>= 0.5` is capped to one menu step per event instead of jumping
    /// three items at once.
    pub fn push(&mut self, unit: MouseScrollUnit, y: f32) -> isize {
        if !y.is_finite() || y == 0.0 {
            return 0;
        }
        match unit {
            MouseScrollUnit::Line => {
                if y.abs() >= LINE_STEP_THRESHOLD {
                    self.line_acc = 0.0;
                    if y > 0.0 { -1 } else { 1 }
                } else {
                    self.line_acc += y;
                    if self.line_acc.abs() >= LINE_STEP_THRESHOLD {
                        let step = if self.line_acc > 0.0 { -1 } else { 1 };
                        self.line_acc = 0.0;
                        step
                    } else {
                        0
                    }
                }
            }
            MouseScrollUnit::Pixel => {
                self.pixel_acc += y;
                let mut steps: isize = 0;
                while self.pixel_acc >= PIXEL_STEP_THRESHOLD {
                    self.pixel_acc -= PIXEL_STEP_THRESHOLD;
                    steps -= 1;
                }
                while self.pixel_acc <= -PIXEL_STEP_THRESHOLD {
                    self.pixel_acc += PIXEL_STEP_THRESHOLD;
                    steps += 1;
                }
                steps
            }
        }
    }

    /// Drains all pending [`MouseWheel`] messages and returns the combined step delta.
    pub fn drain_steps(&mut self, reader: &mut MessageReader<MouseWheel>) -> isize {
        let mut total: isize = 0;
        for ev in reader.read() {
            total += self.push(ev.unit, ev.y);
        }
        total
    }
}
