//! The actual panel compositor, platform-independent so it can be checked
//! against source picture pixels without taking screenshots of the user's UI.

use super::{cover_motion::Frame, rounded_art::Shape};

#[derive(Clone, Copy)]
pub(super) struct Picture<'a> {
    pub size: [i32; 2],
    pub bgra: &'a [u8],
}

#[derive(Clone, Copy)]
pub(super) enum Art<'a> {
    Image(Picture<'a>),
    Placeholder([u8; 3]),
}

fn clip([l, t, r, b]: [i32; 4], size: [i32; 2]) -> [i32; 4] {
    [
        l.clamp(0, size[0]),
        t.clamp(0, size[1]),
        r.clamp(0, size[0]),
        b.clamp(0, size[1]),
    ]
}

fn union(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn intersection(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

fn blend(dst: &mut [u8], src: &[u8], alpha: u8) {
    let a = u32::from(alpha);
    if a == 255 {
        dst[..3].copy_from_slice(&src[..3]);
    } else if a != 0 {
        for (out, &input) in dst[..3].iter_mut().zip(src) {
            *out = ((u32::from(*out) * (255 - a) + u32::from(input) * a + 127) / 255) as u8;
        }
    }
    dst[3] = 255;
}

#[derive(Clone, Copy)]
struct Sample {
    a: usize,
    b: usize,
    weight: u32,
}

impl Sample {
    fn new(pos: i32, source_size: i32, destination_size: i32) -> Self {
        let source = (((i64::from(pos) * 2 + 1) * i64::from(source_size) * 128
            / i64::from(destination_size))
            - 128)
            .clamp(0, i64::from(source_size - 1) * 256);
        let a = (source >> 8) as usize;
        Self {
            a,
            b: (a + 1).min((source_size - 1) as usize),
            weight: (source & 255) as u32,
        }
    }
}

#[derive(Default)]
pub(super) struct Composer {
    x: Vec<Sample>,
}

impl Composer {
    pub fn reserve(&mut self, width: usize) {
        self.x.reserve(width);
    }

    pub fn render(
        &mut self,
        size: [i32; 2],
        canvas: &mut [u8],
        gallery: &[u8],
        detail: &[u8],
        previous: [i32; 4],
        panel: Frame,
        hero: Frame,
        frame_art: Art<'_>,
    ) -> [i32; 4] {
        let dirty = clip(union(previous, panel.edges), size);
        let panel_on_screen = clip(panel.edges, size);
        let hero_on_screen = clip(intersection(hero.edges, panel.edges), size);
        let stride = size[0] as usize * 4;
        let [dx, dy, dr, db] = dirty;
        let [px, py, pr, pb] = panel_on_screen;
        let [hx, hy, hr, hb] = hero_on_screen;
        let panel_radius =
            (panel.diameter.max(0) / 2 + 1).min(panel.width().min(panel.height()) / 2);
        let hero_radius = (hero.diameter.max(0) / 2 + 1).min(hero.width().min(hero.height()) / 2);
        let panel_shape = Shape::new(panel.width(), panel.height(), panel.diameter);
        let hero_shape = Shape::new(hero.width(), hero.height(), hero.diameter);
        self.x.clear();
        if let Art::Image(image) = frame_art {
            for x in hx..hr {
                self.x
                    .push(Sample::new(x - hero.edges[0], image.size[0], hero.width()));
            }
        }
        for y in dy..db {
            let row = y as usize * stride;
            let span = row + dx as usize * 4..row + dr as usize * 4;
            if !(py..pb).contains(&y) || px >= pr {
                canvas[span.clone()].copy_from_slice(&gallery[span]);
                continue;
            }
            // Direct row spans, not a full-screen copy, rescale, and panel-wide
            // alpha blend. Detail remains in the live page's coordinates.
            let (from, left, right, to) = (
                row + dx as usize * 4,
                row + px as usize * 4,
                row + pr as usize * 4,
                row + dr as usize * 4,
            );
            canvas[from..left].copy_from_slice(&gallery[from..left]);
            canvas[left..right].copy_from_slice(&detail[left..right]);
            canvas[right..to].copy_from_slice(&gallery[right..to]);
            let local_y = y - panel.edges[1];
            if local_y < panel_radius || local_y >= panel.height() - panel_radius {
                let inner_l = (panel.edges[0] + panel_radius).clamp(px, pr);
                let inner_r = (panel.edges[2] - panel_radius).clamp(px, pr);
                for x in (px..inner_l).chain(inner_r..pr) {
                    let i = row + x as usize * 4;
                    canvas[i..i + 4].copy_from_slice(&gallery[i..i + 4]);
                    blend(
                        &mut canvas[i..i + 4],
                        &detail[i..i + 4],
                        panel_shape.coverage(x - panel.edges[0], local_y),
                    );
                }
            }
            if !(hy..hb).contains(&y) || hx >= hr {
                continue;
            }
            let local_y = y - hero.edges[1];
            let sy = match frame_art {
                Art::Image(image) => Some(Sample::new(local_y, image.size[1], hero.height())),
                Art::Placeholder(_) => None,
            };
            for (column, x) in (hx..hr).enumerate() {
                let lx = x - hero.edges[0];
                let alpha = if lx >= hero_radius
                    && lx < hero.width() - hero_radius
                    && local_y >= hero_radius
                    && local_y < hero.height() - hero_radius
                {
                    255
                } else {
                    hero_shape.coverage(lx, local_y)
                };
                if alpha == 0 {
                    continue;
                }
                let c = match (frame_art, sy) {
                    (Art::Placeholder(c), _) => c,
                    (Art::Image(image), Some(sy)) => {
                        let sx = self.x[column];
                        let row_a = sy.a * image.size[0] as usize * 4;
                        let row_b = sy.b * image.size[0] as usize * 4;
                        std::array::from_fn(|channel| {
                            let i = sx.a * 4 + channel;
                            let j = sx.b * 4 + channel;
                            let px = |row: usize| {
                                u32::from(image.bgra[row + i]) * (256 - sx.weight)
                                    + u32::from(image.bgra[row + j]) * sx.weight
                            };
                            ((px(row_a) * (256 - sy.weight) + px(row_b) * sy.weight + 32768) >> 16)
                                as u8
                        })
                    }
                    _ => unreachable!(),
                };
                let i = row + x as usize * 4;
                let clip =
                    if y < panel.edges[1] + panel_radius || y >= panel.edges[3] - panel_radius {
                        panel_shape.coverage(x - panel.edges[0], y - panel.edges[1])
                    } else {
                        255
                    };
                blend(&mut canvas[i..i + 4], &c, alpha.min(clip));
            }
        }
        dirty
    }
}

#[cfg(test)]
mod tests {
    use super::super::cover_motion::{self, CoverFrames, Shot};
    use super::*;
    use std::{hint::black_box, time::Instant};

    fn frame(edges: [i32; 4], diameter: i32) -> Frame {
        Frame { edges, diameter }
    }
    fn rgba(size: [i32; 2], pixel: impl Fn(i32, i32) -> [u8; 4]) -> Vec<u8> {
        let mut data = Vec::with_capacity((size[0] * size[1] * 4) as usize);
        for y in 0..size[1] {
            for x in 0..size[0] {
                data.extend(pixel(x, y));
            }
        }
        data
    }
    fn px(bytes: &[u8], size: [i32; 2], [x, y]: [i32; 2]) -> [u8; 3] {
        let i = ((y * size[0] + x) * 4) as usize;
        bytes[i..i + 3].try_into().unwrap()
    }

    #[test]
    fn content_pixels_remain_static_and_all_four_borders_reveal_inward_exactly() {
        let size = [600, 382];
        let body = frame([0, 0, size[0], size[1]], 0);
        let tile = frame([292, 164, 420, 292], 20);
        let target = frame([26, 19, 228, 221], 22);
        let card = CoverFrames {
            visible: tile,
            full: tile,
        };
        let background = rgba(size, |_, _| [21, 31, 41, 255]);
        let detail = rgba(size, |x, y| [(x % 173) as u8, (y % 151) as u8, 32, 255]);
        let artwork = rgba([64, 64], |x, y| {
            [
                (if x < 32 { 72 } else { 214 }),
                (if y < 32 { 50 } else { 246 }),
                199,
                255,
            ]
        });
        let art = Art::Image(Picture {
            size: [64, 64],
            bgra: &artwork,
        });
        let mut surface = background.clone();
        let mut compositor = Composer::default();
        compositor.reserve(target.width() as usize);
        let Shot::Panel {
            frame: panel,
            artwork: hero,
        } = cover_motion::shot(card, body, target, 0.5)
        else {
            panic!()
        };
        compositor.render(
            size,
            &mut surface,
            &background,
            &detail,
            tile.edges,
            panel,
            hero,
            art,
        );
        let [l, t, r, b] = panel.edges;
        let (cx, cy) = ((l + r) / 2, (t + b) / 2);
        for (outside, inside) in [
            ([cx, t - 2], [cx, t + 2]),
            ([r + 2, cy], [r - 2, cy]),
            ([cx, b + 2], [cx, b - 2]),
            ([l - 2, b - 32], [l + 2, b - 32]),
        ] {
            assert_eq!(px(&surface, size, outside), px(&background, size, outside));
            assert_eq!(px(&surface, size, inside), px(&detail, size, inside));
        }
        let [a, c] = [hero.edges[0], hero.edges[1]];
        let (w, h) = (hero.width(), hero.height());
        assert!(w > tile.width() && h > tile.height());
        assert!(a < tile.edges[0] && c < tile.edges[1]);
        for (position, expected) in [
            ([a + w / 4, c + h / 4], [72, 50, 199]),
            ([a + 3 * w / 4, c + h / 4], [214, 50, 199]),
            ([a + w / 4, c + 3 * h / 4], [72, 246, 199]),
            ([a + 3 * w / 4, c + 3 * h / 4], [214, 246, 199]),
        ] {
            assert_eq!(
                px(&surface, size, position),
                expected,
                "all four source artwork quadrants must remain visible"
            );
        }

        let Shot::Panel {
            frame: earlier,
            artwork: earlier_hero,
        } = cover_motion::shot(card, body, target, 0.24)
        else {
            panic!()
        };
        compositor.render(
            size,
            &mut surface,
            &background,
            &detail,
            panel.edges,
            earlier,
            earlier_hero,
            art,
        );
        let mut never_opened = background.clone();
        compositor.render(
            size,
            &mut never_opened,
            &background,
            &detail,
            tile.edges,
            earlier,
            earlier_hero,
            art,
        );
        assert_eq!(
            surface, never_opened,
            "reversing restores the original gallery and the same cover pixels"
        );
    }

    #[test]
    #[ignore = "CPU rendering benchmark; run with rustc -O, not a GPU or monitor FPS claim"]
    fn time_actual_release_pixel_compositor_at_laptop_viewport_sizes() {
        for size in [[1060, 574], [2464, 1432]] {
            let [w, h] = size;
            let body = frame([0, 0, w, h], 0);
            let tile = frame([w / 2, h / 4, w / 2 + w / 6, h / 4 + w / 6], 24);
            let hero = frame([30, 12, 30 + w / 5, 12 + w / 5], 24);
            let card = CoverFrames {
                visible: tile,
                full: tile,
            };
            let gallery = rgba(size, |x, y| [(x % 255) as u8, (y % 255) as u8, 72, 255]);
            let detail = rgba(size, |x, y| [(y % 255) as u8, 111, (x % 255) as u8, 255]);
            let image = rgba([256, 256], |x, y| {
                [(x % 255) as u8, (y % 255) as u8, 210, 255]
            });
            let art = Art::Image(Picture {
                size: [256, 256],
                bgra: &image,
            });
            let mut canvas = gallery.clone();
            let mut c = Composer::default();
            c.reserve(hero.width() as usize);
            let mut times = Vec::new();
            let mut pixels = 0u64;
            let mut previous = tile.edges;
            for run in 0..3 {
                for index in 1..60 {
                    let q = if run == 1 {
                        1.0 - (f64::from(index) / 60.0)
                    } else {
                        f64::from(index) / 60.0
                    };
                    let Shot::Panel { frame, artwork } = cover_motion::shot(card, body, hero, q)
                    else {
                        panic!()
                    };
                    let start = Instant::now();
                    let dirty = black_box(c.render(
                        size,
                        &mut canvas,
                        &gallery,
                        &detail,
                        previous,
                        frame,
                        artwork,
                        art,
                    ));
                    let elapsed = start.elapsed();
                    previous = frame.edges;
                    pixels += ((dirty[2] - dirty[0]) * (dirty[3] - dirty[1])) as u64;
                    if run != 0 {
                        times.push(elapsed.as_secs_f64() * 1000.0);
                    }
                }
            }
            times.sort_by(|a, b| a.total_cmp(b));
            println!(
                "{w}×{h}: n={}, median={:.3} ms, p95={:.3} ms, max={:.3} ms; total updated pixels={pixels}",
                times.len(),
                times[times.len() / 2],
                times[times.len() * 95 / 100],
                times[times.len() - 1]
            );
            black_box(canvas);
        }
    }
}
