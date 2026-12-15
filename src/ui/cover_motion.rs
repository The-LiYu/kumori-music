//! Shared container transform geometry, in device pixels.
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Direction {
    Open,
    Close,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Sample {
    pub frame: Frame,
    pub detail_alpha: u8,
    pub blur_alpha: u8,
}

impl Direction {
    pub fn duration(self) -> Duration {
        Duration::from_millis(match self {
            Self::Open => 335,
            Self::Close => 310,
        })
    }
}

fn smoothstep(value: f64, start: f64, end: f64) -> f64 {
    let t = ((value - start) / (end - start)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn grow(t: f64) -> f64 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    // A short acceleration shoulder preserves the exact clicked position
    // without the long hesitation of a globally symmetric ease-in-out.
    let lead = |t: f64| t - 0.038 * (1.0 - (-t / 0.038).exp());
    let response = |x: f64| 1.0 - (1.0 + x) * (-x).exp();
    response(14.0 * lead(t) / lead(1.0)) / response(14.0)
}

pub(super) fn sample(
    tile: Frame,
    body: Frame,
    direction: Direction,
    elapsed: Duration,
    dpi: i32,
) -> Sample {
    let duration = direction.duration();
    // The recording grows quickly, then coasts to full size. Use the same
    // damped path backwards on close, not another front-loaded opening.
    let clock = elapsed.as_secs_f64() / duration.as_secs_f64();
    let phase = if direction == Direction::Open {
        clock
    } else {
        1.0 - clock
    };
    let openness = grow(phase);
    let as_u8 = |value: f64| (255.0 * value).round() as u8;
    let radius = f64::from(tile.diameter);
    let portrait = 40.0 * f64::from(dpi) / 96.0;
    let diameter = (radius + (portrait - radius) * smoothstep(openness, 0.0, 0.52))
        * (1.0 - smoothstep(openness, 0.78, 1.0));
    Sample {
        frame: Frame {
            edges: std::array::from_fn(|i| {
                (f64::from(tile.edges[i]) + f64::from(body.edges[i] - tile.edges[i]) * openness)
                    .round() as i32
            }),
            diameter: diameter.round() as i32,
        },
        detail_alpha: as_u8(smoothstep(openness, 0.10, 0.72)),
        blur_alpha: as_u8(0.78 * smoothstep(openness, 0.015, 0.50)),
    }
}

/// Centered source crop for a uniform (never horizontally squeezed) scale.
pub(super) fn aspect_fill(source: [i32; 2], target: [i32; 2]) -> [i32; 4] {
    let [sw, sh] = source;
    let [w, h] = target;
    let crop = |full: i32, a: i32, b: i32| {
        (i64::from(full) * i64::from(a) / i64::from(b)).clamp(1, i64::from(i32::MAX)) as i32
    };
    if i64::from(sw) * i64::from(h) > i64::from(sh) * i64::from(w) {
        let cw = crop(sh, w, h);
        [(sw - cw) / 2, 0, cw, sh]
    } else {
        let ch = crop(sw, h, w);
        [0, (sh - ch) / 2, sw, ch]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_opens_and_closes_between_the_exact_icon_and_body() {
        for dpi in [96, 120, 144, 168, 192, 288] {
            let p = |v: i32| v * dpi / 96;
            let tile = Frame {
                edges: [p(662), p(222), p(838), p(398)],
                diameter: p(22),
            };
            let body = Frame {
                edges: [p(44), p(56), p(1104), p(630)],
                diameter: 0,
            };
            let start = sample(tile, body, Direction::Open, Duration::ZERO, dpi);
            let open = sample(tile, body, Direction::Open, Direction::Open.duration(), dpi);
            assert_eq!(
                start,
                Sample {
                    frame: tile,
                    detail_alpha: 0,
                    blur_alpha: 0
                }
            );
            assert_eq!(open.frame, body);
            assert_eq!(open.detail_alpha, 255);
            assert_eq!(
                sample(tile, body, Direction::Close, Duration::ZERO, dpi),
                open
            );
            assert_eq!(
                sample(
                    tile,
                    body,
                    Direction::Close,
                    Direction::Close.duration(),
                    dpi
                ),
                start
            );
            for direction in [Direction::Open, Direction::Close] {
                for elapsed in [16, 65, 100, 165, 225, 295] {
                    let step = sample(tile, body, direction, Duration::from_millis(elapsed), dpi);
                    assert!(step.frame.contained_in(body.edges));
                    assert!(tile.contained_in(step.frame.edges));
                }
            }
            let mid = sample(tile, body, Direction::Open, Duration::from_millis(55), dpi);
            assert!(mid.frame.width() > p(400) && mid.frame.height() > p(300));
            assert!(mid.frame.diameter > 0);
            assert!((1..255).contains(&mid.detail_alpha) && mid.blur_alpha > 0);
            let early_open = sample(tile, body, Direction::Open, Duration::from_millis(70), dpi);
            let early_close = sample(tile, body, Direction::Close, Duration::from_millis(70), dpi);
            // Opening is already expansive after ~70ms, while reverse still
            // preserves most of the full page before pulling briskly inward.
            assert!(early_open.frame.width() * 100 >= body.width() * 70);
            assert!(early_close.frame.width() > early_open.frame.width());
        }
    }

    #[test]
    fn crops_instead_of_squeezing_text_and_reuses_a_full_frame_on_landing() {
        assert_eq!(aspect_fill([1060, 574], [1060, 574]), [0, 0, 1060, 574]);
        assert_eq!(aspect_fill([1060, 574], [176, 176]), [243, 0, 574, 574]);
        assert_eq!(aspect_fill([176, 176], [96, 48]), [0, 44, 176, 88]);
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
