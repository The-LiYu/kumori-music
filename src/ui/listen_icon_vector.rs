//! Analytical vector art for the 42-DIP Together Listen button. The circle,
//! headset, focus ring and optional unread badge share one coverage rasterizer.
//! No fonts, bitmaps, window handles or platform calls are needed here.

const VIEW_BOX: f64 = 42.0;
// Balance the dome's -8.9 DIP top and the cups' 7.5 DIP bottom about y=0.
// The circle and its status marks are intentionally separate.
const HEADSET_Y_OFFSET: f64 = 0.70;
const SUBPIXELS: usize = 8;
const SAMPLES: usize = SUBPIXELS * SUBPIXELS;

const BACKDROP: usize = 0;
const FACE: usize = 1;
const GLYPH: usize = 2;
const DOT: usize = 3;
const FOCUS: usize = 4;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Palette {
    // Inputs are Win32 COLORREFs (0x00BBGGRR).
    pub(super) backdrop: u32,
    pub(super) face: u32,
    pub(super) glyph: u32,
    pub(super) dot: u32,
    pub(super) focus: u32,
}

fn circle(x: f64, y: f64, r: f64) -> bool {
    x * x + y * y <= r * r
}

fn rounded_cup(x: f64, y: f64) -> bool {
    // Symmetric rounded rectangle (full width 3.8, full height 6.8 DIP).
    // Intersect the softened ends with the straight earpiece sides.
    let radius = 1.65;
    let dx = ((x.abs() - 7.05).abs() - (1.9 - radius)).max(0.0);
    let dy = ((y - 4.1).abs() - (3.4 - radius)).max(0.0);
    circle(dx, dy, radius)
}

fn headset(x: f64, y: f64) -> bool {
    let dome_y = y + 0.45;
    let rad2 = x * x + dome_y * dome_y;
    let dome = dome_y <= 0.0 && (6.45_f64.powi(2)..=8.45_f64.powi(2)).contains(&rad2);
    // Round-ended dome extension, underlying the two cups for a clean join.
    let leg = circle(x.abs() - 7.45, y - y.clamp(-0.45, 3.7), 1.0);
    dome || leg || rounded_cup(x, y)
}

fn sample(x: f64, y: f64, unread: bool, focused: bool) -> usize {
    if unread && circle(x - 12.55, y + 12.5, 4.25) {
        // A matching backdrop gap separates the red badge and the circular face.
        return if circle(x - 12.55, y + 12.5, 3.35) {
            DOT
        } else {
            BACKDROP
        };
    }
    let rad2 = x * x + y * y;
    if rad2 <= 16.0 * 16.0 {
        if headset(x, y - HEADSET_Y_OFFSET) {
            GLYPH
        } else {
            FACE
        }
    } else if focused && (17.55_f64.powi(2)..=18.85_f64.powi(2)).contains(&rad2) {
        FOCUS
    } else {
        BACKDROP
    }
}

fn srgb_to_linear(c: u32) -> f64 {
    let v = f64::from(c) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f64) -> u32 {
    let srgb = if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (255.0 * srgb).round().clamp(0.0, 255.0) as u32
}

fn pixel(color: u32) -> u32 {
    let r = color & 0xff;
    let g = (color >> 8) & 0xff;
    let b = (color >> 16) & 0xff;
    (r << 16) | (g << 8) | b
}

/// Produce top-down 32-bit BI_RGB pixels (packed 0x00RRGGBB). The actual
/// output dimensions come from the DPI-scaled paint bounds, not a cached icon
/// asset. Proportions remain circular for rectangular bounds.
pub(super) fn render(
    width: u32,
    height: u32,
    palette: Palette,
    unread: bool,
    focused: bool,
) -> Vec<u32> {
    // Normal window DPIs give about 42–168 px. Reject nonsensical bounds instead
    // of allocating an unexpectedly large buffer during paint.
    if !(1..=512).contains(&width) || !(1..=512).contains(&height) {
        return Vec::new();
    }
    let width = width as usize;
    let height = height as usize;
    let colors = [
        palette.backdrop,
        palette.face,
        palette.glyph,
        palette.dot,
        palette.focus,
    ];
    let packed = colors.map(pixel);
    let linear = packed.map(|v| {
        [
            srgb_to_linear((v >> 16) & 0xff),
            srgb_to_linear((v >> 8) & 0xff),
            srgb_to_linear(v & 0xff),
        ]
    });
    let mut output = vec![packed[BACKDROP]; width * height];
    let scale = width.min(height) as f64 / VIEW_BOX;
    let origin_x = width as f64 * 0.5;
    let origin_y = height as f64 * 0.5;
    let unit_per_pixel = 1.0 / scale;
    let offsets = std::array::from_fn::<f64, SUBPIXELS, _>(|n| {
        (n as f64 + 0.5) * unit_per_pixel / SUBPIXELS as f64
    });
    // Pixel extent contains the full focus ring, face and badge. Letterbox
    // pixels remain the exact backdrop and don't need coverage samples.
    let x0 = (origin_x - 19.0 * scale).floor().max(0.0) as usize;
    let x1 = (origin_x + 19.0 * scale).ceil().min(width as f64) as usize;
    let y0 = (origin_y - 19.0 * scale).floor().max(0.0) as usize;
    let y1 = (origin_y + 19.0 * scale).ceil().min(height as f64) as usize;

    for j in y0..y1 {
        let y = (j as f64 - origin_y) * unit_per_pixel;
        for i in x0..x1 {
            let x = (i as f64 - origin_x) * unit_per_pixel;
            let mut counts = [0; 5];
            for dy in offsets {
                for dx in offsets {
                    counts[sample(x + dx, y + dy, unread, focused)] += 1;
                }
            }
            // Source samples are opaque. Coverage-weighting the samples is
            // equivalent to premultiplying by coverage before compositing onto
            // the panel; only convert back to sRGB after averaging in linear light.
            let val = if let Some(solid) = counts.iter().position(|&n| n == SAMPLES) {
                packed[solid]
            } else {
                let mut mixed = [0.0; 3];
                for (n, color) in counts.into_iter().zip(linear) {
                    let opacity = n as f64 / SAMPLES as f64;
                    for k in 0..3 {
                        mixed[k] += opacity * color[k];
                    }
                }
                let [r, g, b] = mixed.map(linear_to_srgb);
                (r << 16) | (g << 8) | b
            };
            output[j * width + i] = val;
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn rgb(r: u32, g: u32, b: u32) -> u32 {
        r | (g << 8) | (b << 16)
    }

    fn palettes() -> [Palette; 3] {
        [
            Palette {
                backdrop: rgb(250, 250, 251),
                face: rgb(231, 233, 236),
                glyph: rgb(80, 86, 93),
                dot: rgb(240, 66, 88),
                focus: rgb(51, 94, 234),
            },
            Palette {
                backdrop: rgb(34, 34, 34),
                face: rgb(50, 50, 50),
                glyph: rgb(176, 176, 176),
                dot: rgb(240, 66, 88),
                focus: rgb(140, 171, 248),
            },
            Palette {
                backdrop: rgb(56, 25, 36),
                face: rgb(83, 52, 64),
                glyph: rgb(232, 220, 225),
                dot: rgb(240, 66, 88),
                focus: rgb(233, 154, 185),
            },
        ]
    }

    #[test]
    fn accurate_tinted_backdrop_and_subpixel_circle_at_real_monitor_scales() {
        for pal in palettes() {
            for dpi in [96, 120, 144, 192, 288, 384] {
                let w = 42 * dpi / 96;
                let h = w + 3; // integer rounding/slightly non-square owner bounds
                let a = render(w as u32, h as u32, pal, false, false);
                let bg = pixel(pal.backdrop);
                let fg = pixel(pal.face);
                assert_eq!(a.len(), w * h);
                for corner in [0, w - 1, w * (h - 1), w * h - 1] {
                    assert_eq!(a[corner], bg);
                }
                assert_eq!(a[(h / 2) * w + w / 2], fg);
                // At about 13 DIP above centre this is the background/face
                // edge only, never the headset. Verify actual blended pixels.
                let scan = h / 2 - 13 * w / 42;
                let row = &a[scan * w..(scan + 1) * w];
                assert!(row.iter().any(|&v| v != bg && v != fg));
                assert!(
                    row.iter().eq(row.iter().rev()),
                    "circular scan asymmetric at {dpi} DPI"
                );
                assert!(a.iter().all(|v| v >> 24 == 0));
            }
        }
    }

    #[test]
    fn vector_crown_and_both_earpieces_exist_without_raster_text() {
        let pal = palettes()[1];
        let w = 84;
        let a = render(w, w, pal, false, false);
        let at = |x: usize, y: usize| a[y * w as usize + x];
        assert_eq!(at(42, 26), pixel(pal.glyph));
        assert_eq!(at(28, 52), pixel(pal.glyph));
        assert_eq!(at(55, 52), pixel(pal.glyph));
        assert_eq!(at(42, 52), pixel(pal.face));
        assert_eq!(at(42, 35), pixel(pal.face));
    }

    #[test]
    fn keyboard_focus_and_chat_badge_are_independent_and_not_rectangles() {
        let pal = palettes()[2];
        let w = 63;
        let ordinary = render(w, w, pal, false, false);
        let badge = render(w, w, pal, true, false);
        let focus = render(w, w, pal, false, true);
        let both = render(w, w, pal, true, true);
        let red = pixel(pal.dot);
        let ring = pixel(pal.focus);
        assert!(!ordinary.contains(&red) && !ordinary.contains(&ring));
        assert!(badge.contains(&red) && !badge.contains(&ring));
        assert!(focus.contains(&ring) && !focus.contains(&red));
        assert!(both.contains(&red) && both.contains(&ring));
        for (i, (&plain, &alert)) in ordinary.iter().zip(&badge).enumerate() {
            if plain != alert {
                assert!(i % (w as usize) > w as usize / 2);
                assert!(i / (w as usize) < w as usize / 2);
            }
        }
        for corner in [0, w - 1, w * (w - 1), w * w - 1] {
            assert_eq!(both[corner as usize], pixel(pal.backdrop));
        }
    }

    #[test]
    fn centred_headphone_mask_is_independent_of_badge_and_focus() {
        let pal = palettes()[2];
        let no_glyph = Palette {
            glyph: pal.face,
            ..pal
        };
        for dpi in [96, 120, 144, 192, 288, 384] {
            let w = 42 * dpi / 96;
            let h = w + 3;
            let glyph_mask = |unread, focused| {
                render(w, h, pal, unread, focused)
                    .into_iter()
                    .zip(render(w, h, no_glyph, unread, focused))
                    .map(|(headset, bare)| headset != bare)
                    .collect::<Vec<_>>()
            };
            let reference = glyph_mask(false, false);
            assert_eq!(reference, glyph_mask(true, false));
            assert_eq!(reference, glyph_mask(false, true));
            assert_eq!(reference, glyph_mask(true, true));

            let mut bounds = (w, h, 0, 0);
            for (i, &ink) in reference.iter().enumerate() {
                if ink {
                    let x = i as u32 % w;
                    let y = i as u32 / w;
                    bounds.0 = bounds.0.min(x);
                    bounds.1 = bounds.1.min(y);
                    bounds.2 = bounds.2.max(x);
                    bounds.3 = bounds.3.max(y);
                }
            }
            let (left, top, right, bottom) = bounds;
            assert!(left < right && top < bottom);
            assert!(
                left.abs_diff(w - 1 - right) <= 1,
                "left/right headset margins diverged at {dpi} DPI: {bounds:?}"
            );
            assert!(
                top.abs_diff(h - 1 - bottom) <= 1,
                "top/bottom headset margins diverged at {dpi} DPI: {bounds:?}"
            );
        }
    }

    #[test]
    fn rejects_empty_or_impossible_bounds() {
        let pal = palettes()[0];
        assert!(render(0, 42, pal, false, false).is_empty());
        assert!(render(42, 0, pal, true, true).is_empty());
        assert!(render(u32::MAX, 42, pal, false, false).is_empty());
    }
}
