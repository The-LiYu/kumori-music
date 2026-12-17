//! Pixel and timing calculations independent of the Win32 drawing context.
use std::time::Duration;

#[derive(Clone, Copy)]
pub(crate) struct SheetSurfaces {
    pub(crate) canvas: u32,
    pub(crate) card: u32,
    pub(crate) control: u32,
}

/// Same solid surfaces for the settings and listening-room sheets. The
/// outer silhouette is visible against the player without a stroke, while
/// the caption controls still sit directly on the existing header card.
pub(crate) const fn sheet_surfaces(dark: bool) -> SheetSurfaces {
    if dark {
        SheetSurfaces {
            canvas: rgb(53, 54, 60),
            card: rgb(40, 41, 47),
            control: rgb(32, 33, 39),
        }
    } else {
        SheetSurfaces {
            canvas: rgb(228, 240, 237),
            card: rgb(248, 252, 251),
            control: LIGHT_CONTROL,
        }
    }
}

const LIGHT_CONTROL: u32 = rgb(219, 235, 231);

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}

#[derive(Clone, Copy)]
pub(crate) struct PlayerSurfaces {
    pub(crate) canvas: u32,
    pub(crate) list_slot: u32,
    pub(crate) footer: u32,
    pub(crate) control: u32,
    pub(crate) hover: u32,
    pub(crate) divider: u32,
}

/// The outer frame and the body share one tinted canvas; secondary surfaces
/// step away from it without adding an outline or a separate caption band.
/// Lyrics retains its own artwork-derived colors.
pub(crate) const fn player_surfaces(dark: bool) -> PlayerSurfaces {
    if dark {
        PlayerSurfaces {
            canvas: rgb(44, 43, 49),
            list_slot: rgb(51, 50, 56),
            footer: rgb(35, 34, 39),
            control: rgb(61, 60, 69),
            hover: rgb(68, 66, 76),
            divider: rgb(85, 82, 98),
        }
    } else {
        PlayerSurfaces {
            canvas: rgb(244, 250, 249),
            list_slot: rgb(237, 246, 244),
            footer: rgb(236, 246, 244),
            control: LIGHT_CONTROL,
            hover: rgb(210, 231, 226),
            divider: rgb(189, 216, 210),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ThemePreset {
    pub(crate) ink: u32,
    pub(crate) dot: u32,
    pub(crate) selected: u32,
    pub(crate) pressed: u32,
    pub(crate) player: PlayerSurfaces,
    pub(crate) sheet: SheetSurfaces,
}

/// The names correspond to curated palettes, not a free color picker or
/// an operating-system accent. Use the same pigment across all native sheets.
pub(crate) fn theme_preset(dark: bool, index: usize) -> ThemePreset {
    let (pigment, day, night) = match index {
        1 => (rgb(213, 119, 65), rgb(65, 29, 10), rgb(255, 226, 198)),
        2 => (rgb(100, 145, 208), rgb(10, 39, 72), rgb(218, 235, 255)),
        3 => (rgb(100, 151, 107), rgb(12, 48, 21), rgb(204, 244, 211)),
        _ => (rgb(63, 157, 145), rgb(6, 44, 38), rgb(191, 241, 229)),
    };
    let mix = |base: u32, t: u32| {
        let blend = |shift: u32| {
            (((base >> shift) & 255) * (255 - t) + ((pigment >> shift) & 255) * t + 127) / 255
        };
        rgb(blend(0), blend(8), blend(16))
    };
    let base = player_surfaces(dark);
    let sheet = sheet_surfaces(dark);
    let player = PlayerSurfaces {
        canvas: mix(base.canvas, if dark { 14 } else { 8 }),
        list_slot: mix(base.list_slot, 13),
        footer: mix(base.footer, if dark { 19 } else { 9 }),
        control: mix(base.control, 22),
        hover: mix(base.hover, 33),
        divider: mix(base.divider, 36),
    };
    let sheet = SheetSurfaces {
        canvas: mix(sheet.canvas, 16),
        card: mix(sheet.card, if dark { 14 } else { 7 }),
        control: mix(sheet.control, 23),
    };
    ThemePreset {
        ink: if dark { night } else { day },
        dot: pigment,
        selected: mix(sheet.card, if dark { 56 } else { 57 }),
        pressed: mix(sheet.control, if dark { 66 } else { 72 }),
        player,
        sheet,
    }
}

/// Position the visible artwork and its own controls as one group; a
/// transient status line sits outside the optical envelope.
pub(crate) fn lyrics_artwork(height: i32, width_target: i32) -> (i32, i32) {
    const TOP_SAFE: i32 = 49;
    const VISIBLE_TAIL: i32 = 150;
    let available = (height - VISIBLE_TAIL - 2 * TOP_SAFE).max(1);
    let size = width_target.max(130).min(available);
    let top = ((height - size - VISIBLE_TAIL) / 2).max(TOP_SAFE);
    (size, top)
}

/// Ease from the compact to proportional side margins without a discrete
/// 67-DIP jump in every native child position during live window resizing.
pub(crate) fn player_margin(width: i32) -> i32 {
    (width / 20)
        .max(62)
        .max(((width - 1088) / 3).min(width / 10))
}

/// Device-pixel center of the visible footer, below the stationary seek
/// rail and down to the outer edge. The ordinary window's rounded frame
/// paints the thin bottom gutter in the exact same footer color.
pub(crate) fn footer_icon_axis(dpi: i32, footer: i32, client_bottom: i32, gutter: i32) -> i32 {
    let px = |d| d * dpi / 96;
    let y0 = px(footer - 9) + px(20) / 2 + px(3);
    (y0 + client_bottom + gutter.max(0)) / 2
}

/// Center a half-open ink interval (or control extent) on a doubled device
/// pixel center, honoring the signed offset between baseline and ink.
pub(crate) fn ink_origin(center_twice: i32, extent: i32, offset: i32) -> i32 {
    (center_twice - extent).div_euclid(2) - offset
}

/// Trailing edge of a half-open fill interval. Round once in device pixels.
pub(crate) fn volume_edge(left: i32, right: i32, volume: i32) -> i32 {
    let width = (right - left).max(0);
    left + (width * volume.clamp(0, 100) + 50) / 100
}

/// Fraction of the initial press offset remaining. Use elapsed time, not
/// timer ticks: the Windows message pump can coalesce or delay WM_TIMER.
pub(crate) fn release(elapsed: Duration) -> f32 {
    (1.0 - elapsed.as_secs_f32() / 0.16).max(0.0).powi(3)
}

/// Finite, zero-bounce critical response. Ease in the first few milliseconds
/// to keep a long shared-element move visually anchored on a 60Hz display.
pub(crate) fn spring(elapsed: Duration, duration: Duration) -> f64 {
    if elapsed >= duration {
        return 1.0;
    }
    let t = elapsed.as_secs_f64() / duration.as_secs_f64();
    let response = |x: f64| 1.0 - (1.0 + x) * (-x).exp();
    response(8.0 * t.powf(1.40)) / response(8.0)
}

/// The outgoing surface crossfades without relocating any controls.
pub(crate) fn page_opacity(elapsed: Duration) -> u8 {
    let t = (elapsed.as_secs_f32() / 0.210).clamp(0.0, 1.0);
    (255.0 * (1.0 - t * t * (3.0 - 2.0 * t))).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset_contrast(c: u32, background: u32) -> f64 {
        fn luminance(c: u32) -> f64 {
            let linear = |s: u32| {
                let v = f64::from((c >> s) & 255) / 255.;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(0) + 0.7152 * linear(8) + 0.0722 * linear(16)
        }
        let (a, b) = (luminance(c), luminance(background));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn curated_presets_are_distinct_and_readable_in_both_themes() {
        for dark in [false, true] {
            let limit = if dark {
                rgb(101, 101, 101)
            } else {
                rgb(147, 147, 147)
            };
            let mut dots = Vec::new();
            for i in 0..4 {
                let skin = theme_preset(dark, i);
                assert!(!dots.contains(&skin.dot));
                dots.push(skin.dot);
                for surface in [
                    limit,
                    skin.player.canvas,
                    skin.player.footer,
                    skin.sheet.card,
                    skin.sheet.control,
                    skin.selected,
                    skin.pressed,
                ] {
                    assert!(
                        preset_contrast(skin.ink, surface) >= 4.5,
                        "{dark}/{i}: {surface:#x} {:.2}",
                        preset_contrast(skin.ink, surface)
                    );
                }
            }
        }
    }
    #[test]
    fn centers_the_visible_lyrics_artwork_and_transport_together() {
        for height in 260..=2160 {
            for target in [230, 330, 366, 512, 930, 1440] {
                let (size, top) = lyrics_artwork(height, target);
                assert!(top >= 49 && size > 0 && top + size + 183 <= height);
                assert!((2 * top + size + 150 - height).abs() <= 1);
            }
        }
    }
    #[test]
    fn only_the_play_ink_is_centered_in_the_existing_hit_rectangle() {
        for dpi in [96i32, 120, 144, 168, 192, 240, 288, 384] {
            let px = |dip| dip * dpi / 96;
            let button = px(45);
            for extent in [18, 20, 24] {
                let ink = px(extent);
                for offset in [-px(21), -px(14), px(4)] {
                    let draw_y = ink_origin(button, ink, offset);
                    assert!((2 * (draw_y + offset) + ink - button).abs() <= 1);
                    assert!(draw_y + offset >= 0 && draw_y + offset + ink <= button);
                }
            }
        }
    }

    fn luminance(c: u32) -> f64 {
        let linear = |shift: u32| {
            let v = ((c >> shift) & 255) as f64 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(0) + 0.7152 * linear(8) + 0.0722 * linear(16)
    }

    fn contrast(first: u32, second: u32) -> f64 {
        let (a, b) = (luminance(first), luminance(second));
        (f64::max(a, b) + 0.05) / (f64::min(a, b) + 0.05)
    }

    #[test]
    fn side_and_caption_positions_remain_stable_through_dpi_and_width_changes() {
        for dpi in [96, 120, 144, 168, 192, 288, 384] {
            let px = |dip| dip * dpi / 96;
            let margin = |device_width| px(player_margin(device_width * 96 / dpi));
            let mut last = margin(px(1080));
            for w in px(1080) + 1..px(2150) {
                let next = margin(w);
                assert!((last..=last + (dpi + 95) / 96).contains(&next));
                last = next;
            }
        }
        assert_eq!(player_margin(1200), 62);
        assert_eq!(player_margin(1920), 192);
    }

    #[test]
    fn bottom_icons_share_the_visible_panels_center_at_all_scales() {
        for dpi in [96, 120, 144, 168, 192, 288, 384] {
            let px = |n| n * dpi / 96;
            for height in [601, 732, 933, 1432] {
                let footer = height - 64;
                for gutter in [0, (px(12) + 2) / 3] {
                    let center = footer_icon_axis(dpi, footer, px(height), gutter);
                    let rail_end = px(footer - 9) + px(20) / 2 + px(3);
                    assert!((2 * center - rail_end - px(height) - gutter).abs() <= 1);
                    for h in [38, 45] {
                        let extent = px(h);
                        let top = ink_origin(center * 2, extent, 0);
                        assert!(top > rail_end);
                        assert!(top + extent < px(height) + gutter);
                        assert!((2 * top + extent - center * 2).abs() <= 1);
                    }
                }
            }
        }
        // Screenshot: physical y=676 after the rail, bottom at 740, no
        // horizontal offset or relocation of the rail itself.
        assert_eq!(footer_icon_axis(96, 668, 732, 4) + 4, 708);
    }

    #[test]
    fn player_surfaces_separate_the_window_without_compromising_text() {
        for dark in [false, true] {
            let theme = player_surfaces(dark);
            let other = if dark { 0x202020 } else { 0xFFFFFF };
            let muted = if dark { 0xB0B0B0 } else { 0x5D5650 };
            let body = if dark { 0xFFFFFF } else { 0x25221F };
            assert!(contrast(theme.canvas, other) >= if dark { 1.15 } else { 1.05 });
            assert!(contrast(theme.canvas, sheet_surfaces(dark).canvas) >= 1.04);
            assert!(contrast(theme.canvas, theme.footer) >= if dark { 1.08 } else { 1.035 });
            assert!(contrast(theme.canvas, theme.control) >= 1.15);
            for ground in [
                theme.canvas,
                theme.footer,
                theme.list_slot,
                theme.control,
                theme.hover,
            ] {
                assert!(contrast(ground, body) >= 4.5);
            }
            for ground in [theme.canvas, theme.footer, theme.list_slot, theme.control] {
                assert!(contrast(ground, muted) >= 4.5);
            }
        }
    }

    #[test]
    fn sheet_solids_have_distinct_layers_and_readable_muted_text() {
        for (dark, player, muted) in [(false, 0xFBFAFA, 0x5D5650), (true, 0x222222, 0xB0B0B0)] {
            let p = sheet_surfaces(dark);
            assert!(contrast(p.canvas, player) >= 1.08);
            assert!(contrast(p.card, p.canvas) >= 1.09);
            assert!(contrast(p.control, p.card) >= 1.09);
            for tone in [p.canvas, p.card, p.control] {
                assert!(contrast(muted, tone) >= 4.5);
            }
        }
    }

    #[test]
    fn critical_spring_starts_and_stops_without_overshoot() {
        let total = Duration::from_millis(285);
        assert_eq!(spring(Duration::ZERO, total), 0.0);
        assert_eq!(spring(total, total), 1.0);
        assert_eq!(spring(total * 2, total), 1.0);
        let mut before = 0.0;
        for ms in 0..=305 {
            let next = spring(Duration::from_millis(ms), total);
            assert!((before..=1.0).contains(&next));
            before = next;
        }
        assert!(spring(Duration::from_millis(16), total) < 0.013);
    }

    #[test]
    fn page_fade_settles_monotonically_even_with_dropped_ticks() {
        let mut opacity = page_opacity(Duration::ZERO);
        assert_eq!(opacity, 255);
        for tick in [16, 32, 49, 65, 105, 170, 200, 210, 213, 2000] {
            let next = page_opacity(Duration::from_millis(tick));
            assert!(next <= opacity);
            opacity = next;
        }
        assert_eq!(opacity, 0);
        assert_eq!(page_opacity(Duration::from_millis(105)), 128);
    }

    #[test]
    fn both_volume_layouts_cover_the_rail_at_fractional_scale() {
        for dpi in [96, 120, 144, 168, 192, 240, 288] {
            for width in [58, 92] {
                let left = 6 * dpi / 96;
                let right = width * dpi / 96 - left;
                assert_eq!(volume_edge(left, right, -1), left);
                assert_eq!(volume_edge(left, right, 0), left);
                assert_eq!(volume_edge(left, right, 100), right);
                assert_eq!(volume_edge(left, right, 101), right);
                let mut previous = left;
                for volume in 0..=100 {
                    let edge = volume_edge(left, right, volume);
                    assert!((previous..=right).contains(&edge));
                    assert!(((edge - left) * 100 - (right - left) * volume).abs() <= 50);
                    previous = edge;
                }
            }
        }
    }

    #[test]
    fn delayed_ticks_settle_without_overshoot() {
        assert_eq!(release(Duration::ZERO), 1.0);
        assert_eq!(release(Duration::from_millis(80)), 0.125);
        assert_eq!(release(Duration::from_millis(160)), 0.0);
        assert_eq!(release(Duration::from_secs(3)), 0.0);
        let mut previous = 1.0;
        for ms in [4, 16, 45, 102, 154, 177] {
            let next = release(Duration::from_millis(ms));
            assert!((0.0..=previous).contains(&next));
            previous = next;
        }
    }
}
