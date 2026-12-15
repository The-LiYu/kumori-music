//! Device-pixel geometry for the artwork shared between grid and detail.
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Frame {
    pub edges: [i32; 4],
    pub diameter: i32,
}

impl Frame {
    pub fn width(self) -> i32 {
        self.edges[2] - self.edges[0]
    }
    pub fn height(self) -> i32 {
        self.edges[3] - self.edges[1]
    }

    pub fn contained_in(self, [l, t, r, b]: [i32; 4]) -> bool {
        let [x0, y0, x1, y1] = self.edges;
        x0 >= l && y0 >= t && x1 <= r && y1 <= b && x1 > x0 && y1 > y0
    }
}

pub(super) const DURATION: Duration = Duration::from_millis(285);

pub(super) fn backdrop_alpha(elapsed: Duration) -> u8 {
    if elapsed >= DURATION {
        return 0;
    }
    const PAUSE: Duration = Duration::from_millis(25);
    let t = (elapsed.saturating_sub(PAUSE).as_secs_f64() / (DURATION - PAUSE).as_secs_f64())
        .clamp(0.0, 1.0);
    (255.0 * (1.0 - t * t * (3.0 - 2.0 * t))).round().max(1.0) as u8
}

pub(super) fn interpolate(from: Frame, to: Frame, elapsed: Duration) -> Frame {
    if elapsed >= DURATION {
        return to;
    }
    // Zero starting and ending velocity keep a 600px move from looking like
    // a jump on the first compositor tick (or snapping at the landing slot).
    let t = elapsed.as_secs_f64() / DURATION.as_secs_f64();
    let progress = t * t * (3.0 - 2.0 * t);
    let lerp = |a, b| (f64::from(a) + f64::from(b - a) * progress).round() as i32;
    Frame {
        edges: std::array::from_fn(|i| lerp(from.edges[i], to.edges[i])),
        diameter: lerp(from.diameter, to.diameter),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn body_and_artwork_share_the_same_handoff() {
        let mut last = 255;
        for ms in 0..=285 {
            let elapsed = Duration::from_millis(ms);
            let alpha = backdrop_alpha(elapsed);
            assert!(alpha <= last);
            if ms <= 25 {
                assert_eq!(alpha, 255);
            } else if elapsed < DURATION {
                assert!(alpha > 0);
            }
            last = alpha;
        }
        assert_eq!(backdrop_alpha(DURATION), 0);
    }

    #[test]
    fn artwork_starts_and_ends_pixel_exact_on_the_original_slots() {
        for dpi in [96, 120, 144, 168, 192, 288] {
            let p = |px: i32| px * dpi / 96;
            let tile = Frame {
                edges: [p(663), p(222), p(839), p(398)],
                diameter: p(22),
            };
            let detail = Frame {
                edges: [p(62), p(75), p(250), p(263)],
                diameter: p(28),
            };
            for (from, to) in [(tile, detail), (detail, tile)] {
                assert_eq!(interpolate(from, to, Duration::ZERO), from);
                assert_eq!(interpolate(from, to, DURATION), to);
                assert_eq!(interpolate(from, to, DURATION * 2), to);
                let first_display_tick = interpolate(from, to, Duration::from_millis(16));
                assert!((first_display_tick.edges[0] - from.edges[0]).abs() <= p(7));
                let middle = interpolate(from, to, Duration::from_millis(90));
                assert_ne!(middle, from);
                assert_ne!(middle, to);
                assert!(middle.width().min(middle.height()) > 0);
                assert!(middle.contained_in([0, 0, p(1104), p(640)]));
                for n in 0..4 {
                    assert!(
                        (from.edges[n].min(to.edges[n])..=from.edges[n].max(to.edges[n]))
                            .contains(&middle.edges[n])
                    );
                }
            }
        }
    }

    #[test]
    fn a_clipped_tile_is_not_a_fully_visible_anchor() {
        let cover = Frame {
            edges: [72, 109, 235, 272],
            diameter: 22,
        };
        assert!(cover.contained_in([0, 109, 800, 400]));
        assert!(!cover.contained_in([0, 110, 800, 400]));
        assert!(!cover.contained_in([0, 100, 800, 271]));
    }
}
