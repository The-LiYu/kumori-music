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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CoverFrames {
    pub visible: Frame,
    pub full: Frame,
}

fn interpolate(a: Frame, b: Frame, t: f64) -> Frame {
    let lerp = |a: i32, b: i32| (f64::from(a) + f64::from(b - a) * t).round() as i32;
    Frame {
        edges: std::array::from_fn(|i| lerp(a.edges[i], b.edges[i])),
        diameter: lerp(a.diameter, b.diameter),
    }
}

/// Scene reveal and shared image geometry are independent values of one clock.
/// The destination screenshot doesn't stretch. The image moves, genuinely
/// scales, and lands at the exact rectangle where the live page draws it.
pub(super) fn shot(card: CoverFrames, body: Frame, hero: Frame, openness: f64) -> Shot {
    if openness <= 0.0 {
        return Shot::Gallery;
    }
    if openness >= 1.0 {
        return Shot::Detail;
    }
    Shot::Panel {
        frame: interpolate(card.visible, body, openness),
        artwork: interpolate(card.full, hero, openness),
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
            let card = CoverFrames {
                visible: tile,
                full: tile,
            };
            let hero = Frame {
                edges: [p(62), p(67), p(288), p(293)],
                diameter: p(22),
            };
            let opening = Motion::new(Direction::Open);
            let closing = Motion::new(Direction::Close);
            assert_eq!(
                shot(card, body, hero, opening.at(Duration::ZERO)),
                Shot::Gallery
            );
            assert_eq!(
                shot(card, body, hero, opening.at(opening.duration())),
                Shot::Detail
            );
            assert_eq!(
                shot(card, body, hero, closing.at(Duration::ZERO)),
                Shot::Detail
            );
            assert_eq!(
                shot(card, body, hero, closing.at(closing.duration())),
                Shot::Gallery
            );
            let width = |progress| match shot(card, body, hero, progress) {
                Shot::Panel { frame, artwork } => {
                    assert_eq!(frame.clipped_to(body.edges), Some(frame));
                    assert_eq!(tile.clipped_to(frame.edges), Some(tile));
                    assert!(artwork.width() >= tile.width() && artwork.width() <= hero.width());
                    assert!((artwork.width() - artwork.height()).abs() <= 1);
                    assert!(artwork.clipped_to(frame.edges).is_some());
                    assert!(artwork.edges[0] <= tile.edges[0] && artwork.edges[1] <= tile.edges[1]);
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
    fn a_partly_clipped_card_keeps_its_full_square_source() {
        let cover = Frame {
            edges: [72, 109, 235, 272],
            diameter: 22,
        };
        let partial = cover.clipped_to([0, 140, 800, 400]).unwrap();
        assert_eq!(partial.edges, [72, 140, 235, 272]);
        assert_eq!(cover.clipped_to([0, 272, 800, 400]), None);
        let card = CoverFrames {
            visible: partial,
            full: cover,
        };
        let body = Frame {
            edges: [0, 52, 800, 500],
            diameter: 0,
        };
        let hero = Frame {
            edges: [52, 64, 268, 280],
            diameter: 22,
        };
        let Shot::Panel { frame, artwork } = shot(card, body, hero, 0.5) else {
            panic!("must show the intermediate motion");
        };
        assert!((artwork.width() - artwork.height()).abs() <= 1);
        assert!(artwork.edges[0] < cover.edges[0] && artwork.width() > cover.width());
        assert!(
            frame
                .edges
                .iter()
                .enumerate()
                .all(|(i, &edge)| edge != partial.edges[i])
        );
    }

    #[test]
    fn artwork_endpoint_and_all_four_clip_edges_share_the_finish_clock() {
        let tile = Frame {
            edges: [650, 200, 816, 366],
            diameter: 22,
        };
        let hero = Frame {
            edges: [62, 67, 288, 293],
            diameter: 22,
        };
        let body = Frame {
            edges: [44, 56, 1100, 672],
            diameter: 0,
        };
        let card = CoverFrames {
            visible: tile,
            full: tile,
        };
        let Shot::Panel { frame, artwork } = shot(card, body, hero, 0.5) else {
            panic!()
        };
        for i in 0..4 {
            assert!((frame.edges[i] * 2 - tile.edges[i] - body.edges[i]).abs() <= 1);
            assert!((artwork.edges[i] * 2 - tile.edges[i] - hero.edges[i]).abs() <= 1);
        }
        let Shot::Panel { frame, artwork } = shot(card, body, hero, 0.9999) else {
            panic!()
        };
        assert_eq!(frame, body);
        assert_eq!(artwork, hero);
    }
}
