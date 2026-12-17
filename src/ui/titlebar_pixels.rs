//! Title geometry and raster coverage, in physical pixels. No window handles here.
use super::rounded_art::Shape;

/// The same radius as the Settings sheet and Listen Together cards, in DIPs.
pub(crate) const CORNER: i32 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Button {
    Minimize,
    Maximize,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Metrics {
    pub dpi: i32,
    pub maximized: bool,
    pub bar: i32,
    pub side: i32,
    pub radius: i32,
    pub button: i32,
    pub inset: i32,
}

impl Metrics {
    pub fn new(dpi: i32, maximized: bool) -> Self {
        let dpi = dpi.clamp(48, 768);
        let px = |n| (n * dpi + 48) / 96;
        let radius = if maximized { 0 } else { px(CORNER) };
        Self {
            dpi,
            maximized,
            bar: px(38),
            // Keep all four corners of a rectangular transition overlay inside
            // the opaque part of the frame, even at fractional display scales.
            side: (radius + 2) / 3,
            radius,
            button: px(38),
            inset: if maximized { 0 } else { px(7) },
        }
    }
    pub fn px(self, logical: i32) -> i32 {
        (logical * self.dpi + 48) / 96
    }
    /// Use the exact same mask for pointer hit-testing as for the solid HWND.
    /// The translucent coverage outside it is decorative, never a click target.
    pub fn contains(self, w: i32, h: i32, x: i32, y: i32) -> bool {
        if x < 0 || y < 0 || x >= w || y >= h {
            return false;
        }
        let dx = x.min(w - 1 - x);
        let dy = y.min(h - 1 - y);
        let r = self.radius.min(w / 2).min(h / 2);
        dx >= r || dy >= r || Shape::new(2 * r, 2 * r, 2 * r).coverage(dx, dy) == 255
    }
    pub fn left(self, width: i32, index: usize) -> i32 {
        width - self.inset - (index as i32 + 1) * self.button
    }
    pub fn button_at(self, width: i32, x: i32, y: i32, buttons: &[Button]) -> Option<Button> {
        if y < 0 || y >= self.bar || x < 0 || x >= width - self.inset {
            return None;
        }
        let index = (width - self.inset - x - 1) / self.button;
        buttons.get(index as usize).copied()
    }
}

/// The main navigation and the sheet heading host the controls directly.
/// Controls and hit rectangles use the exact same metrics, including when a
/// sheet must be scaled down further than Windows' display DPI to fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placement {
    Caption,
    Player,
    Sheet(i32),
}

impl Placement {
    pub fn top(self, m: Metrics) -> i32 {
        if self == Self::Caption { m.bar } else { m.side }
    }
    pub fn controls(self, mut m: Metrics, width: i32) -> (Metrics, i32) {
        let top = match self {
            Self::Caption => 0,
            Self::Player => m.side + m.px(11),
            Self::Sheet(logical) => {
                let dpi = ((width - 2 * m.side) * 96 + logical / 2) / logical;
                let side = m.side;
                m = Metrics::new(dpi, false);
                m.inset = side + m.px(26);
                side + m.px(24)
            }
        };
        (m, top)
    }
}

/// A maximized inline frame owns the entire top client band. The system's
/// hidden caption does not own part of this width, even on focus changes.
pub(super) fn player_header_bottom(m: Metrics, client_width: i32) -> i32 {
    let (controls, top) = Placement::Player.controls(m, client_width + 2 * m.side);
    top - m.side + controls.bar
}

pub(super) fn header_exposed(top: i32, bottom: i32, header_bottom: i32) -> bool {
    bottom > 0 && top < header_bottom && top < bottom
}

/// Only the top toolbar moves. Preserve the original right inset when it
/// already provides enough room for all three controls on a wide screen.
pub(super) fn toolbar_right(width: i32, right: i32) -> i32 {
    right.min(width - 136)
}

/// Only wholly opaque pixels belong to the GDI surface. A tiny transparent
/// tile at each corner carries the remaining subpixel coverage.
pub(super) fn solid_inset(shape: &Shape, radius: i32, y: i32) -> i32 {
    (0..radius)
        .find(|&x| shape.coverage(x, y) == 255)
        .unwrap_or(radius)
}

pub(super) fn corner_pixel(shape: &Shape, x: i32, y: i32, rgb: u32) -> u32 {
    let a = shape.coverage(x, y) as u32;
    if a == 255 {
        return 0; // the HWND already supplies this pixel
    }
    let component = |v: u32| ((v & 255) * a + 127) / 255;
    (a << 24) | (component(rgb) << 16) | (component(rgb >> 8) << 8) | component(rgb >> 16)
}

pub(super) fn mix(bg: u32, fg: u32, alpha: u8) -> u32 {
    let a = u32::from(alpha);
    let channel =
        |n: u32| ((((bg >> n) & 255) * (255 - a) + ((fg >> n) & 255) * a + 127) / 255) << n;
    channel(0) | channel(8) | channel(16)
}

/// Antialiased monoline icons. The glyphs use geometry, not a font, so
/// Segoe MDL2/Fluent availability cannot change their alignment or scale.
fn glyph(button: Button, restored: bool, x: f32, y: f32) -> bool {
    let line = 0.72;
    let rounded_box = |x: f32, y: f32, half: f32| {
        let u = x.abs() - half + 1.6;
        let v = y.abs() - half + 1.6;
        (u.max(0.0).hypot(v.max(0.0)) + u.max(v).min(0.0) - 1.6).abs() <= line
    };
    match button {
        Button::Minimize => (x.abs() - 5.1).max(0.0).hypot(y) <= line,
        Button::Maximize if !restored => rounded_box(x, y, 5.0),
        Button::Maximize => {
            rounded_box(x + 1.3, y - 1.3, 4.0)
                || ((x > 3.0 || y < -3.0) && rounded_box(x - 1.3, y + 1.3, 4.0))
        }
        Button::Close => {
            let (x, y) = (x.abs(), y.abs());
            let t = ((x + y) * 0.5).min(4.8);
            (x - t).hypot(y - t) <= line
        }
    }
}

pub(super) fn paint_button(
    pixels: &mut [u32],
    stride: usize,
    m: Metrics,
    button: Button,
    bg: u32,
    fill: u32,
    ink: u32,
) {
    let w = m.button;
    let h = m.bar;
    let mx = m.px(2);
    let my = m.px(5);
    let shape = Shape::new(w - 2 * mx, h - 2 * my, m.px(CORNER) * 2);
    let scale = 96.0 / m.dpi as f32;
    for y in my..h - my {
        for x in mx..w - mx {
            let base = mix(bg, fill, shape.coverage(x - mx, y - my));
            let ox = (x as f32 - w as f32 * 0.5) * scale;
            let oy = (y as f32 - h as f32 * 0.5) * scale;
            let mut samples = 0;
            if ox.abs() < 8.0 && oy.abs() < 8.0 {
                for sy in 0..4 {
                    for sx in 0..4 {
                        samples += u32::from(glyph(
                            button,
                            m.maximized,
                            ox + (sx as f32 + 0.5) * scale * 0.25,
                            oy + (sy as f32 + 0.5) * scale * 0.25,
                        ));
                    }
                }
            }
            let color = mix(base, ink, ((samples * 255 + 8) / 16) as u8);
            pixels[y as usize * stride + x as usize] = color.swap_bytes() >> 8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maximized_title_repair_covers_caption_not_song_or_lyrics_content() {
        for dpi in [96, 120, 144, 168, 192, 240, 288] {
            let m = Metrics::new(dpi, true);
            assert_eq!(m.radius, 0);
            for width in [860, 1280, 1920, 2560, 3840, 7680] {
                let end = player_header_bottom(m, width);
                assert!(end >= m.px(47) && end <= m.px(51));
                assert!(header_exposed(0, 1, end));
                assert!(header_exposed(end - 1, end + 2, end));
                assert!(!header_exposed(end, end + 30, end));
                assert!(!header_exposed(0, 0, end));
            }
        }
    }
    #[test]
    fn alpha_fringe_and_opaque_window_are_exactly_the_card_curve() {
        for dpi in [96, 120, 144, 168, 192, 240, 288, 384] {
            let m = Metrics::new(dpi, false);
            let r = m.radius;
            let shape = Shape::new(r * 2, r * 2, r * 2);
            let card = Shape::new(901, 817, r * 2);
            let mut soft = 0;
            for y in 0..r {
                let inset = solid_inset(&shape, r, y);
                for x in 0..r {
                    let pixel = corner_pixel(&shape, x, y, 0x00ff8040);
                    let alpha = pixel >> 24;
                    assert!((pixel & 255) <= alpha);
                    assert_eq!(
                        alpha + 255 * u32::from(x >= inset),
                        card.coverage(x, y) as u32
                    );
                    soft += i32::from(alpha > 0);
                }
            }
            assert!(soft > 0);
            assert_eq!(card.coverage(m.side, m.side), 255);
            let full = Metrics::new(dpi, true);
            assert_eq!((full.radius, full.side, full.inset), (0, 0, 0));
            assert!(full.maximized);
        }
    }

    #[test]
    fn hits_match_the_normal_curve_and_maximized_rectangle() {
        for dpi in [96, 120, 144, 168, 192, 240, 288, 384] {
            let m = Metrics::new(dpi, false);
            let (w, h) = (1919, 1033);
            let expanded = Metrics::new(dpi, true);
            assert!(expanded.contains(w, h, 0, 0) && expanded.contains(w, h, w - 1, h - 1));
            let card = Shape::new(w, h, 2 * m.radius);
            for y in 0..=m.radius {
                for x in 0..=m.radius {
                    for (i, j) in [
                        (x, y),
                        (w - 1 - x, y),
                        (x, h - 1 - y),
                        (w - 1 - x, h - 1 - y),
                    ] {
                        assert_eq!(m.contains(w, h, i, j), card.coverage(i, j) == 255);
                    }
                }
            }
            assert!(!m.contains(w, h, -1, h / 2));
            assert!(!m.contains(w, h, w / 2, h));
            assert!(m.contains(w, h, w / 2, 0));
            assert!(m.contains(w, h, w - 1, h / 2));
        }
    }

    #[test]
    fn buttons_keep_their_original_window_capabilities() {
        use Button::*;
        for dpi in [96, 120, 144, 192, 384] {
            for zoom in [false, true] {
                let m = Metrics::new(dpi, zoom);
                let width = m.px(760);
                for buttons in [
                    &[Close][..],
                    &[Close, Minimize],
                    &[Close, Maximize, Minimize],
                ] {
                    for (i, &button) in buttons.iter().enumerate() {
                        let x = m.left(width, i);
                        for pos in [x, x + m.button / 2, x + m.button - 1] {
                            assert_eq!(m.button_at(width, pos, m.bar / 2, buttons), Some(button));
                        }
                        assert_eq!(m.button_at(width, x, m.bar, buttons), None);
                    }
                    assert_eq!(m.button_at(width, width / 2, 10, buttons), None);
                    assert_eq!(
                        m.button_at(width, width - 1, 0, buttons),
                        zoom.then_some(Close)
                    );
                }
            }
        }
    }

    #[test]
    fn merged_header_fits_the_existing_controls_at_all_scales() {
        for dpi in [96, 120, 144, 168, 192, 240, 288, 384] {
            for zoom in [false, true] {
                let m = Metrics::new(dpi, zoom);
                for width in [1064, 1072, 1120, 1280, 1337, 1920] {
                    let w = m.px(width) + 2 * m.side;
                    let right = toolbar_right(width, width - 62);
                    let (b, y) = Placement::Player.controls(m, w);
                    assert!(m.side + m.px(right) < b.left(w, 2));
                    assert!(right - 240 > width / 2 + 132);
                    assert!((y + b.bar / 2 - m.side - m.px(30)).abs() <= 1);
                    assert_eq!(Placement::Player.top(m), m.side);
                }
            }
            for fit in [48, 72, 96, dpi] {
                let m = Metrics::new(dpi, false);
                for (width, last) in [(760, 686), (856, 780)] {
                    let w = width * fit / 96 + 2 * m.side;
                    let (b, y) = Placement::Sheet(width).controls(m, w);
                    assert_eq!(b.dpi, fit);
                    assert!(b.left(w, 0) > m.side + last * fit / 96);
                    assert_eq!(y - m.side, b.px(24));
                }
            }
        }
    }

    #[test]
    fn all_icons_have_soft_ink_and_restore_is_distinct() {
        use Button::*;
        for dpi in [96, 120, 144, 192, 288] {
            let draw = |button, zoom| {
                let m = Metrics::new(dpi, zoom);
                let mut p = vec![0; (m.button * m.bar) as usize];
                paint_button(&mut p, m.button as usize, m, button, 0, 0, 0xffffff);
                assert!(p.iter().any(|&v| v > 0 && v < 0xffffff));
                assert!(p.iter().any(|&v| v >= 0x888888));
                p
            };
            for b in [Close, Maximize, Minimize] {
                draw(b, false);
            }
            assert_ne!(draw(Maximize, false), draw(Maximize, true));
        }
    }
}
