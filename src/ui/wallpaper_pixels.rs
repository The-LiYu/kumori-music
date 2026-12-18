//! User backgrounds are separate from song artwork. Preserve more of the
//! image than album-derived frost; bound colors where native text is drawn.
use crate::appearance::Profile;
use crate::covers::Cover;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Material {
    Gallery,
    Lyrics,
    Preview,
}

fn tone(base: u32, p: [u8; 4], light: bool, material: Material, amount: u32) -> u32 {
    let opacity = amount.min(255) * u32::from(p[3]) / 255;
    let (black, white) = match (light, material) {
        (_, Material::Lyrics) => (8, 96),
        (true, _) => (147, 255),
        (false, _) => (9, 101),
    };
    // Keep per-channel color distinctions (not just luminance) over a much
    // wider range. Stronger foreground ink is only used with this material.
    let blend = |b, c: u8| {
        (b * (255 - opacity) + (black + u32::from(c) * (white - black) / 255) * opacity + 127) / 255
    };
    let b = blend((base >> 16) & 255, p[0]);
    let g = blend((base >> 8) & 255, p[1]);
    let r = blend(base & 255, p[2]);
    (r << 16) | (g << 8) | b
}

fn rise(p: u32, size: u32) -> u32 {
    let x = p.min(size) * 255 / size;
    x * x * (3 * 255 - 2 * x) / (255 * 255)
}

fn feather_controls(x_to_safe_edge: u32, y: u32, top: u32, bottom: u32) -> u32 {
    let distance = top.saturating_sub(y).max(y.saturating_sub(bottom));
    let release = rise(distance, 76);
    release + (255 - release) * rise(x_to_safe_edge, 56) / 255
}

fn source_rect(sw: u32, sh: u32, w: u32, h: u32) -> (u32, u32, u32, u32) {
    let width = (u64::from(sh) * u64::from(w) / u64::from(h)).clamp(1, u64::from(sw)) as u32;
    let height = (u64::from(sw) * u64::from(h) / u64::from(w)).clamp(1, u64::from(sh)) as u32;
    ((sw - width) / 2, (sh - height) / 2, width, height)
}

pub(super) fn render(
    wallpaper: &Cover,
    logical: (u32, u32),
    base: u32,
    light: bool,
    look: Profile,
    material: Material,
    soften: bool,
) -> Option<((i32, i32), Vec<u32>)> {
    let (lw, lh) = logical;
    if lw == 0 || lh == 0 || wallpaper.width <= 0 || wallpaper.height <= 0 {
        return None;
    }
    let q = if material == Material::Preview {
        416
    } else {
        720
    };
    let extent = lw.max(lh);
    let (w, h) = (
        (lw as u64 * q / extent as u64).max(1) as u32,
        (lh as u64 * q / extent as u64).max(1) as u32,
    );
    let (sw, sh) = (wallpaper.width as u32, wallpaper.height as u32);
    // Crop first: resize_to_fill() can allocate >1 GiB before it crops a
    // permitted panoramic/portrait strip. This path has bounded allocations.
    let raw = image::RgbaImage::from_raw(sw, sh, wallpaper.bgra.to_vec())?;
    let (x, y, cw, ch) = source_rect(sw, sh, w, h);
    let input = image::imageops::crop_imm(&raw, x, y, cw, ch).to_image();
    let crop = image::imageops::resize(&input, w, h, image::imageops::FilterType::Triangle);
    let sigma = look.mist.radius()
        * if material == Material::Preview {
            0.55
        } else {
            1.0
        };
    let picture = if soften && sigma > 0.0 {
        image::imageops::blur(&crop, sigma)
    } else {
        crop
    };
    // Preserve old saved choice IDs, but give the default much more detail.
    let strength = match look.visibility {
        0..=45 => u32::from(look.visibility) + 12,
        46..=75 => 57 + u32::from(look.visibility - 45) * 35 / 30,
        76..=100 => 92 + u32::from(look.visibility - 75) * 8 / 25,
        _ => 100,
    };
    let rail = super::visual_metrics::player_margin(lw as i32) as u32 / 2 + 24;
    let pixels = picture
        .pixels()
        .enumerate()
        .map(|(idx, p)| {
            let x = (idx as u32 % w) * lw / w;
            let y = (idx as u32 / w) * lh / h;
            let edge = lw.saturating_sub(1 + x).min(x);
            let fade = match material {
                Material::Preview => 255,
                Material::Lyrics => {
                    let side = rise(edge.saturating_sub(4), 63);
                    let top = rise(y.saturating_sub(48), 82);
                    let bottom = rise(lh.saturating_sub(y + 3), 55);
                    let anchor = feather_controls(
                        lw.saturating_sub(x + rail),
                        y,
                        lh.saturating_sub(228),
                        lh.saturating_sub(98),
                    );
                    side * top * bottom * anchor / (255 * 255 * 255)
                }
                Material::Gallery => {
                    let side = rise(edge.saturating_sub(5), 76);
                    let top = rise(y.saturating_sub(57), 74);
                    let bottom = rise(lh.saturating_sub(y + 88), 78);
                    let anchors = feather_controls(
                        lw.saturating_sub(x + rail),
                        y,
                        lh.saturating_sub(221),
                        lh.saturating_sub(88),
                    );
                    side * top * bottom * anchors / (255 * 255 * 255)
                }
            };
            tone(base, p.0, light, material, fade * strength / 100)
        })
        .collect();
    Some(((w as i32, h as i32), pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray_stripe(width: i32, height: i32) -> Cover {
        Cover {
            width,
            height,
            bgra: (0..width * height)
                .flat_map(|i| {
                    let c = if i % width < width / 2 { 0 } else { 255 };
                    [c, c, c, 255]
                })
                .collect::<Vec<_>>()
                .into(),
        }
    }

    #[test]
    fn improves_wallpaper_visibility_in_light_dark_and_lyrics() {
        let wall = gray_stripe(200, 100);
        for (light, base, material, expected) in [
            (true, 0xFAFBF4, Material::Gallery, 95),
            (false, 0x312b2c, Material::Gallery, 80),
            (true, 0x484242, Material::Lyrics, 76),
        ] {
            let look = Profile {
                image: true,
                ..Profile::default()
            };
            let ((w, h), visible) =
                render(&wall, (1120, 740), base, light, look, material, true).unwrap();
            let i = |x, y| (y * w + x) as usize;
            let c = |x| visible[i(x, h / 2)] & 255;
            assert_eq!(
                visible[0],
                ((base & 255) << 16) | (base & 0xff00) | (base >> 16)
            );
            assert!(
                c(2 * w / 3) - c(w / 3) >= expected,
                "{material:?}: {}",
                c(2 * w / 3) - c(w / 3)
            );
        }
    }

    #[test]
    fn wallpaper_feathers_to_native_anchor_without_rectangular_seams() {
        for x in 0..180 {
            let weights: Vec<_> = (0..740).map(|y| feather_controls(x, y, 518, 639)).collect();
            assert_eq!(weights[300], 255);
            if x == 0 {
                assert!(weights[518..=639].iter().all(|&weight| weight == 0));
            }
            assert!(weights.windows(2).all(|w| w[0].abs_diff(w[1]) <= 7));
        }
    }

    #[test]
    fn panoramas_and_portraits_crop_before_bounded_resampling() {
        for (w, h) in [(1440, 1), (1, 1440), (1, 1), (1440, 80), (160, 900)] {
            let wall = gray_stripe(w, h);
            let ((a, b), pixels) = render(
                &wall,
                (1120, 740),
                0x313132,
                false,
                Profile::default(),
                Material::Gallery,
                false,
            )
            .unwrap();
            assert_eq!(pixels.len(), (a * b) as usize);
            assert_eq!((a, b), (720, 475));
        }
    }
}
