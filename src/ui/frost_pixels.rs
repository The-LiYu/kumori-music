//! The backdrop uses the app's own artwork, not a capture of the desktop.
pub(super) const WIDTH: usize = 64;
pub(super) const HEIGHT: usize = 44;

pub(super) fn should_blur(enabled: bool, high_contrast: bool) -> bool {
    enabled && !high_contrast
}

type Channels = [u8; 3];

fn soften(mut pixels: Vec<Channels>) -> Vec<Channels> {
    // Three separable passes approximate a wide Gaussian; 64×44 is small
    // enough that a source change can be rendered without a background task.
    let mut temporary = vec![[0; 3]; WIDTH * HEIGHT];
    let radius = 6;
    for _ in 0..3 {
        for axis in [false, true] {
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    let (cx, cy) = (x as isize, y as isize);
                    let mut sum = [0u32; 3];
                    for d in -radius..=radius {
                        let sx = (cx + if axis { 0 } else { d }).clamp(0, WIDTH as isize - 1);
                        let sy = (cy + if axis { d } else { 0 }).clamp(0, HEIGHT as isize - 1);
                        for (total, v) in sum
                            .iter_mut()
                            .zip(pixels[sy as usize * WIDTH + sx as usize])
                        {
                            *total += u32::from(v);
                        }
                    }
                    temporary[y * WIDTH + x] = sum.map(|n| (n / (2 * radius + 1) as u32) as u8);
                }
            }
            std::mem::swap(&mut pixels, &mut temporary);
        }
    }
    pixels
}

fn glaze_color(base: Channels, source: Channels, strength: u32, light: bool) -> Channels {
    std::array::from_fn(|i| {
        let matte = if light {
            // Pale sea-glass, not sepia: dark or saturated artwork only adds
            // a trace of its low-frequency detail. Bias the matte toward cyan
            // to prevent naturally warm covers from browning the interface.
            let luminance =
                (u32::from(source[0]) * 7 + u32::from(source[1]) * 72 + u32::from(source[2]) * 21)
                    / 100;
            let neutral = 231 + luminance as i32 * 21 / 255;
            let cool = [2, 5, -3]; // B, G, R
            (neutral + cool[i] + (i32::from(source[i]) - luminance as i32) / 42).clamp(228, 255)
                as u32
        } else {
            14 + u32::from(source[i]) * 60 / 255
        };
        ((u32::from(base[i]) * (255 - strength) + matte * strength + 127) / 255) as u8
    })
}

fn rise(distance: u32, ramp: u32) -> u32 {
    let t = distance.min(ramp) * 255 / ramp;
    t * t * (3 * 255 - 2 * t) / (255 * 255)
}

/// Return opaque BGRA, with a color-matched clear strip at native controls
/// and a smooth falloff before the caption/footer and near floating buttons.
pub(super) fn backdrop(
    bitmap: &[u8],
    art_size: (usize, usize),
    viewport_dip: (u32, u32),
    base: u32,
    light: bool,
) -> Option<Vec<u32>> {
    let (aw, ah) = art_size;
    if aw == 0 || ah == 0 || aw.checked_mul(ah)?.checked_mul(4)? != bitmap.len() {
        return None;
    }
    let (w, h) = viewport_dip;
    if w < 180 || h < 170 {
        return None;
    }
    let base = [
        ((base >> 16) & 255) as u8,
        ((base >> 8) & 255) as u8,
        (base & 255) as u8,
    ];
    let mut sample = Vec::with_capacity(WIDTH * HEIGHT);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let mut sum = [0u16; 3];
            for (dx, dy) in [(1, 1), (3, 1), (1, 3), (3, 3)] {
                let y = ((4 * y + dy) * ah / (4 * HEIGHT)).min(ah - 1);
                let x = ((4 * x + dx) * aw / (4 * WIDTH)).min(aw - 1);
                let pixel = &bitmap[4 * (y * aw + x)..][..4];
                for (i, total) in sum.iter_mut().enumerate() {
                    let a = u16::from(pixel[3]);
                    *total += (u16::from(pixel[i]) * a + u16::from(base[i]) * (255 - a)) / 255;
                }
            }
            sample.push(sum.map(|x| (x / 4) as u8));
        }
    }
    let pixels = soften(sample);
    Some(
        pixels
            .into_iter()
            .enumerate()
            .map(|(i, color)| {
                let (x, y) = (
                    (i % WIDTH) as u32 * w / (WIDTH - 1) as u32,
                    (i / WIDTH) as u32 * h / (HEIGHT - 1) as u32,
                );
                let right = super::visual_metrics::player_margin(w as i32) as u32 / 2
                    + 24
                    + w.div_ceil(WIDTH as u32);
                let from_edge = x.saturating_sub(58).min((w - x).saturating_sub(right));
                let fx = rise(from_edge, 190);
                let fy = rise(y.saturating_sub(67), 128).min(rise(h.saturating_sub(y + 105), 110));
                let weight = fx.min(fy) * if light { 148 } else { 153 } / 255;
                let [b, g, r] = glaze_color(base, color, weight, light);
                (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparency_preference_and_high_contrast_win_over_glass() {
        assert!(should_blur(true, false));
        assert!(!should_blur(false, false));
        assert!(!should_blur(true, true));
        assert!(!should_blur(false, true));
    }

    #[test]
    fn no_artwork_or_malformed_artwork_falls_back() {
        assert!(backdrop(&[], (0, 0), (1120, 740), 0xEEEEEE, true).is_none());
        assert!(backdrop(&[0; 3], (1, 1), (1120, 740), 0xEEEEEE, true).is_none());
        assert!(backdrop(&[0; 4], (1, 1), (10, 740), 0xEEEEEE, true).is_none());
    }

    #[test]
    fn edges_and_controls_land_exactly_on_the_opaque_theme_color() {
        let b = backdrop(&[120, 90, 60, 255], (1, 1), (1120, 740), 0xF4F1ED, true).unwrap();
        let color = 0xEDF1F4;
        assert!(b.iter().take(WIDTH * 4).all(|&p| p == color));
        assert!(b.iter().rev().take(WIDTH * 6).all(|&p| p == color));
        for y in 0..HEIGHT {
            assert_eq!(b[y * WIDTH], color);
            assert_eq!(b[y * WIDTH + WIDTH - 1], color);
        }
        assert_ne!(b[(HEIGHT / 2) * WIDTH + WIDTH / 2], color);
    }

    #[test]
    fn opaque_artwork_retains_hue_but_loses_fine_detail() {
        let split: Vec<_> = (0..WIDTH * HEIGHT)
            .flat_map(|p| {
                if p % WIDTH < WIDTH / 2 {
                    [20, 70, 250, 255]
                } else {
                    [240, 130, 40, 255]
                }
            })
            .collect();
        let bg = backdrop(&split, (WIDTH, HEIGHT), (1120, 740), 0xEEE9E8, true).unwrap();
        assert_ne!(bg[22 * WIDTH + 21], bg[22 * WIDTH + 45]);
        let checker: Vec<_> = (0..WIDTH * HEIGHT)
            .flat_map(|i| {
                let v = if ((i / WIDTH) + (i % WIDTH)) % 2 == 0 {
                    0
                } else {
                    255
                };
                [v, v, v, 255]
            })
            .collect();
        let bg = backdrop(&checker, (WIDTH, HEIGHT), (1120, 740), 0xEEEEEE, true).unwrap();
        let row = 22 * WIDTH;
        assert!(
            (30..34)
                .all(|x| (i64::from(bg[row + x]) - i64::from(bg[row + x + 1])).abs() <= 0x010101)
        );
    }

    #[test]
    fn darkest_and_most_saturated_covers_stay_light_and_low_chroma() {
        for source in [[0; 3], [255; 3], [255, 0, 0], [0, 255, 0], [0, 0, 255]] {
            let matte = glaze_color([249, 250, 244], source, 148, true);
            let min = *matte.iter().min().unwrap();
            let max = *matte.iter().max().unwrap();
            assert!(
                min >= 232 && max - min <= 13 && matte[1] > matte[2],
                "{source:?} => {matte:?}"
            );
        }
    }

    #[test]
    fn normal_text_has_contrast_at_both_palette_extremes() {
        fn luminance(color: Channels) -> f64 {
            let linear = |n: u8| {
                let x = f64::from(n) / 255.0;
                if x <= 0.04045 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                }
            };
            0.0722 * linear(color[0]) + 0.7152 * linear(color[1]) + 0.2126 * linear(color[2])
        }
        for (light, base, text) in [
            (true, [238, 234, 235], [93, 86, 80]),
            (false, [49, 43, 44], [176; 3]),
        ] {
            for source in [[0; 3], [255; 3], [255, 0, 0], [0, 255, 0], [0, 0, 255]] {
                let a = luminance(glaze_color(base, source, 153, light)) + 0.05;
                let b = luminance(text) + 0.05;
                assert!(
                    a.max(b) / a.min(b) >= 4.5,
                    "{light}: {}",
                    a.max(b) / a.min(b)
                );
            }
        }
    }
}
