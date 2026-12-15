//! Shared collection container motion in device pixels; no page opacity.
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

    /// Keep the visible part of a partly scrolled image as the real anchor.
    pub fn clipped_to(self, [l, t, r, b]: [i32; 4]) -> Option<Self> {
        let [x0, y0, x1, y1] = self.edges;
        let frame = Self {
            edges: [x0.max(l), y0.max(t), x1.min(r), y1.min(b)],
            diameter: self.diameter,
        };
        (frame.width() > 0 && frame.height() > 0).then_some(frame)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::ui) enum Route {
    Page,
    CollectionCard,
    CollectionInstant,
}

impl Route {
    pub(in crate::ui) fn collection(anchored: bool) -> Self {
        if anchored {
            Self::CollectionCard
        } else {
            Self::CollectionInstant
        }
    }

    pub(in crate::ui) fn back_to_gallery(anchored: bool, leaving_collection: bool) -> Self {
        if anchored || leaving_collection {
            Self::collection(anchored)
        } else {
            Self::Page
        }
    }

    pub(in crate::ui) fn uses_page_fade(self) -> bool {
        self == Self::Page
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Direction {
    Open,
    Close,
}

impl Direction {
    fn destination(self) -> f64 {
        if self == Self::Open { 1.0 } else { 0.0 }
    }

    fn duration(self) -> Duration {
        Duration::from_millis(match self {
            Self::Open => 405,
            Self::Close => 570,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Motion {
    pub direction: Direction,
    start: f64,
}

impl Motion {
    pub fn new(direction: Direction) -> Self {
        Self::from(direction, 1.0 - direction.destination())
    }

    pub fn from(direction: Direction, shown: f64) -> Self {
        Self {
            direction,
            start: shown.clamp(0.0, 1.0),
        }
    }

    pub fn duration(self) -> Duration {
        let distance = (self.direction.destination() - self.start).abs();
        if distance == 0.0 {
            return Duration::ZERO;
        }
        self.direction
            .duration()
            .mul_f64(distance.sqrt())
            .max(Duration::from_millis(170))
    }

    pub fn at(self, elapsed: Duration) -> f64 {
        let duration = self.duration();
        if elapsed >= duration {
            return self.direction.destination();
        }
        let t = elapsed.as_secs_f64() / duration.as_secs_f64();
        // An ease with zero velocity at both ends. Opening is a little more
        // responsive; closing spreads the travel over the whole animation
        // instead of doing almost everything in its last few frames.
        let progress = if self.direction == Direction::Open {
            let tail = 1.0 - t;
            1.0 - tail.powi(3) * (1.0 + 3.0 * t)
        } else {
            let tail = 1.0 - t;
            t * t / (t * t + tail * tail)
        };
        self.start + (self.direction.destination() - self.start) * progress
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Shot {
    Gallery,
    Panel { frame: Frame, artwork: Frame },
    Detail,
}

fn smoothstep(value: f64, start: f64, end: f64) -> f64 {
    let t = ((value - start) / (end - start)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn shot(tile: Frame, body: Frame, openness: f64, dpi: i32) -> Shot {
    if openness <= 0.0 {
        return Shot::Gallery;
    }
    if openness >= 1.0 {
        return Shot::Detail;
    }
    let radius = f64::from(tile.diameter);
    let portrait = 35.0 * f64::from(dpi) / 96.0;
    let diameter = (radius + (portrait - radius) * smoothstep(openness, 0.0, 0.52))
        * (1.0 - smoothstep(openness, 0.72, 1.0));
    let frame = Frame {
        edges: std::array::from_fn(|i| {
            (f64::from(tile.edges[i]) + f64::from(body.edges[i] - tile.edges[i]) * openness).round()
                as i32
        }),
        diameter: diameter.round() as i32,
    };

    // A small, spatial (opaque) reveal on the moving panel. The real pixels
    // from the clicked card give the first steps their identity. Reveal detail
    // from its right edge as the container expands; no layer opacity ramps.
    // Reverse follows the same geometry back to those exact card pixels.
    let art_fraction = 1.0 - smoothstep(openness, 0.008, 0.34);
    let artwork = Frame {
        edges: [
            0,
            0,
            (frame.width() as f64 * art_fraction).round() as i32,
            frame.height(),
        ],
        diameter: 0,
    };
    if frame.edges == tile.edges {
        return Shot::Gallery;
    }
    if frame.edges == body.edges && frame.diameter == 0 {
        return Shot::Detail;
    }
    Shot::Panel { frame, artwork }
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
    fn card_zoom_is_exclusive_across_open_delayed_reply_and_back() {
        for has_card in [true, false] {
            let route = Route::collection(has_card);
            assert_eq!(
                route,
                if has_card {
                    Route::CollectionCard
                } else {
                    Route::CollectionInstant
                }
            );
            // The same policy gates open, view commit and loading completion.
            // Setup failure only drops the layer, never changes this route.
            for zoom_available in [true, false] {
                if zoom_available && has_card {
                    assert_eq!(route, Route::CollectionCard);
                }
                assert!(!route.uses_page_fade());
                assert!(!Route::back_to_gallery(has_card, true).uses_page_fade());
            }
        }
        assert!(Route::back_to_gallery(false, false).uses_page_fade());
    }

    #[test]
    fn substantial_visible_motion_is_spread_across_the_full_duration() {
        let ms = Duration::from_millis;
        let open = Motion::new(Direction::Open);
        let close = Motion::new(Direction::Close);
        assert!(
            open.at(ms(80)) < 0.50,
            "don't complete most of the zoom in a few frames"
        );
        assert!(
            open.at(ms(185)) < 0.80,
            "opening is still moving near its midpoint"
        );
        assert!(
            close.at(ms(142)) < 0.94,
            "reverse must already be visibly moving"
        );
        let last_85 = close.duration() - ms(85);
        assert!(
            close.at(last_85) > 0.007,
            "keep some easing until close lands"
        );
        assert!(close.at(last_85) < 0.19, "no last-85ms collapse");
        let range = 0..=close.duration().as_millis() as u64;
        for t in range {
            assert!(close.at(ms(t + 1)) <= close.at(ms(t)));
            assert!(open.at(ms(t + 1)) >= open.at(ms(t)));
        }
    }

    #[test]
    fn container_moves_between_identical_endpoints_across_dpi() {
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
            let opening = Motion::new(Direction::Open);
            let closing = Motion::new(Direction::Close);
            assert_eq!(
                shot(tile, body, opening.at(Duration::ZERO), dpi),
                Shot::Gallery
            );
            assert_eq!(
                shot(tile, body, opening.at(opening.duration()), dpi),
                Shot::Detail
            );
            assert_eq!(
                shot(tile, body, closing.at(Duration::ZERO), dpi),
                Shot::Detail
            );
            assert_eq!(
                shot(tile, body, closing.at(closing.duration()), dpi),
                Shot::Gallery
            );
            let width = |progress| match shot(tile, body, progress, dpi) {
                Shot::Panel { frame, artwork } => {
                    assert_eq!(frame.clipped_to(body.edges), Some(frame));
                    assert_eq!(tile.clipped_to(frame.edges), Some(tile));
                    assert!(artwork.width() >= 0 && artwork.width() <= frame.width());
                    frame.width()
                }
                Shot::Gallery => tile.width(),
                Shot::Detail => body.width(),
            };
            let elapsed = |ms| Duration::from_millis(ms);
            // Both paths show geometric movement, with a readable reverse
            // well before the final instant; not a terminal snap.
            assert!(width(opening.at(elapsed(90))) > p(332));
            assert!(width(closing.at(elapsed(190))) < p(931));
            assert!(width(closing.at(elapsed(380))) > p(300));
            assert!(width(closing.at(elapsed(450))) < p(254));
        }
    }

    #[test]
    fn rapid_back_reverses_from_the_last_presented_frame_and_lands_exactly() {
        let enter = Motion::new(Direction::Open);
        let visible = enter.at(Duration::from_millis(120));
        let reverse = Motion::from(Direction::Close, visible);
        assert_eq!(reverse.at(Duration::ZERO), visible);
        assert!(reverse.at(Duration::from_millis(80)) < visible);
        assert_eq!(reverse.at(reverse.duration()), 0.0);
        let skipped = Motion::from(Direction::Close, enter.at(Duration::ZERO));
        assert_eq!(skipped.duration(), Duration::ZERO);
    }

    #[test]
    fn crops_instead_of_squeezing_and_keeps_partially_visible_card_pixels() {
        assert_eq!(aspect_fill([1060, 574], [1060, 574]), [0, 0, 1060, 574]);
        assert_eq!(aspect_fill([1060, 574], [176, 176]), [243, 0, 574, 574]);
        let cover = Frame {
            edges: [72, 109, 235, 272],
            diameter: 22,
        };
        let partial = cover.clipped_to([0, 140, 800, 400]).unwrap();
        assert_eq!(partial.edges, [72, 140, 235, 272]);
        assert_eq!(cover.clipped_to([0, 272, 800, 400]), None);
    }
}
