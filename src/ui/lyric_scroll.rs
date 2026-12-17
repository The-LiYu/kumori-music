//! Pixel geometry and monotonic scroll curves, independent of Win32/GDI.

use std::time::Duration;

pub(crate) fn resting_top(top: i32, bottom: i32, line_step: i32, text_center: i32) -> i32 {
    // Use the whole lyric screen's midline, not 56% or the bottom of the
    // lyric group. Translation, ruby, and wrapping don't move the focus.
    (bottom / 2 - line_step - text_center).clamp(top, (bottom - 1).max(top))
}

pub(crate) fn rebase_offset(
    current: i32,
    previous_top: i32,
    target_top: i32,
    previous: usize,
    target: usize,
    viewport_height: i32,
    mut row_height: impl FnMut(usize) -> i32,
) -> Option<i32> {
    // Nobody wants to watch an entire verse race by after a long jump.
    if previous.abs_diff(target) > 7 {
        return None;
    }
    let shift = if target >= previous {
        (previous..target).map(&mut row_height).sum::<i32>()
    } else {
        -(target..previous).map(&mut row_height).sum::<i32>()
    };
    let pixels = current + previous_top + shift - target_top;
    (pixels.unsigned_abs() <= viewport_height.max(1) as u32).then_some(pixels)
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Sample {
    pub offset: i32,
    pub velocity: f64,
}

pub(crate) struct Tween {
    from: f64,
    duration: Duration,
    slope: f64,
}

impl Tween {
    pub fn new(offset: i32, velocity: f64, duration: Duration) -> Self {
        let from = f64::from(offset);
        let duration = duration.max(Duration::from_millis(1));
        // Preserve speed when retargeting in the same direction, but clamp
        // the incoming tangent to keep the next curve monotonic.
        let slope = if from == 0.0 {
            0.0
        } else {
            (-velocity * duration.as_secs_f64() / from).clamp(0.0, 2.6)
        };
        Self {
            from,
            duration,
            slope,
        }
    }

    pub fn duration(&self) -> Duration {
        self.duration
    }

    pub fn at(&self, elapsed: Duration) -> Sample {
        let t = (elapsed.as_secs_f64() / self.duration.as_secs_f64()).clamp(0.0, 1.0);
        let q = 1.0 - t;
        let position = self.from * q * q * (1.0 + (2.0 - self.slope) * t);
        let speed = self.from * q * ((3.0 * self.slope - 6.0) * t - self.slope);
        Sample {
            offset: position.round() as i32,
            velocity: speed / self.duration.as_secs_f64(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_text_center_lands_one_scaled_line_above_screen_center() {
        for factor in [1, 2, 3] {
            let (top, height, stride) = (52 * factor, 702 * factor, 44 * factor);
            for offset in [13, 28, 51] {
                let focus = offset * factor;
                assert_eq!(
                    resting_top(top, height, stride, focus) + focus,
                    height / 2 - stride,
                );
            }
        }
        assert_eq!(resting_top(52, 154, 44, 51), 52);
    }

    #[test]
    fn wrapped_and_translated_lyrics_use_their_exact_pixel_distance() {
        let heights = [48, 115, 70, 40, 84];
        let between =
            |from, to, x, y, current| rebase_offset(current, x, y, from, to, 640, |i| heights[i]);
        assert_eq!(between(0, 3, 305, 283, -10), Some(245));
        assert_eq!(between(3, 0, 283, 305, 10), Some(-245));
        assert_eq!(rebase_offset(0, 0, 0, 0, 8, 500, |_| 30), None);
        assert_eq!(rebase_offset(0, 0, 0, 0, 2, 500, |_| 300), None);
    }

    #[test]
    fn scroll_is_visible_at_intermediate_frames_and_lands_without_overshoot() {
        for offset in [-151, 47, 279] {
            for velocity in [-9900.0, 0.0, 9900.0] {
                let tween = Tween::new(offset, velocity, Duration::from_millis(286));
                let frames: Vec<_> = (0..=22)
                    .map(|i| tween.at(Duration::from_millis(i * 13)).offset)
                    .collect();
                assert_eq!(frames[0], offset);
                assert_eq!(frames[22], 0);
                assert!(0 < frames[8].abs() && frames[8].abs() < offset.abs());
                assert!(
                    frames.windows(2).all(|p| p[1].abs() <= p[0].abs()
                        && (p[1] == 0 || p[1].signum() == offset.signum()))
                );
            }
        }
    }

    #[test]
    fn rapid_retargeting_starts_at_the_current_rendered_position() {
        let time = Duration::from_millis(290);
        let mid = Tween::new(79, 0.0, time).at(Duration::from_millis(110));
        let new_offset = rebase_offset(mid.offset, 299, 299, 2, 3, 650, |_| 50).unwrap();
        let joined = Tween::new(new_offset, mid.velocity, time);
        assert_eq!(joined.at(Duration::ZERO).offset - 50, mid.offset);
        assert!((joined.at(Duration::ZERO).velocity - mid.velocity).abs() < 1e-9);
        assert_eq!(joined.at(time).offset, 0);
    }
}
