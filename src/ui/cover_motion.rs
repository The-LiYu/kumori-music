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

pub(super) fn interpolate(from: Frame, to: Frame, elapsed: Duration) -> Frame {
    if elapsed >= DURATION {
        return to;
    }
    // Fast initial response and a gentle deceleration into the matched slot.
    let t = elapsed.as_secs_f64() / DURATION.as_secs_f64();
    let progress = 1.0 - (1.0 - t).powi(3);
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
    fn artwork_starts_and_ends_pixel_exact_on_the_original_slots() {
        for dpi in [96, 120, 144, 168, 192, 288] {
            let p = |px: i32| px * dpi / 96;
            let tile = Frame {
                edges: [p(663), p(222), p(839), p(398)],
                diameter: p(22),
            };
            let detail = Frame {
                edges: [p(62), p(80), p(350), p(368)],
                diameter: p(28),
            };
            for (from, to) in [(tile, detail), (detail, tile)] {
                assert_eq!(interpolate(from, to, Duration::ZERO), from);
                assert_eq!(interpolate(from, to, DURATION), to);
                assert_eq!(interpolate(from, to, DURATION * 2), to);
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
