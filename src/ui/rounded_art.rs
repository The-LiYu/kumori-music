//! Pixel coverage for thumbnail corners. GDI clipping regions have no subpixel alpha.
pub(super) struct Shape {
    pub width: i32,
    pub height: i32,
    radius: f32,
    ellipse: bool,
}

impl Shape {
    pub(super) fn new(width: i32, height: i32, diameter: i32) -> Self {
        Self {
            width,
            height,
            radius: (diameter.max(0) as f32 / 2.0).min(width.min(height) as f32 / 2.0),
            ellipse: diameter >= width.max(height),
        }
    }

    #[inline]
    fn inside(&self, x: f32, y: f32) -> bool {
        let w = self.width as f32;
        let h = self.height as f32;
        if self.ellipse {
            let nx = 2.0 * x / w - 1.0;
            let ny = 2.0 * y / h - 1.0;
            return nx * nx + ny * ny <= 1.0;
        }
        let r = self.radius;
        let dx = (r - x).max(x - (w - r)).max(0.0);
        let dy = (r - y).max(y - (h - r)).max(0.0);
        dx * dx + dy * dy <= r * r
    }

    #[inline]
    pub(super) fn coverage(&self, x: i32, y: i32) -> u8 {
        let x = x.min(self.width - 1 - x) as f32;
        let y = y.min(self.height - 1 - y) as f32;
        // In each mirrored quadrant, coverage only grows toward the center.
        if self.inside(x, y) {
            return 255;
        }
        if !self.inside(x + 1.0, y + 1.0) {
            return 0;
        }
        let mut covered = 0u16;
        for row in 0..4 {
            for col in 0..4 {
                covered += u16::from(
                    self.inside(x + (col as f32 + 0.5) / 4.0, y + (row as f32 + 0.5) / 4.0),
                );
            }
        }
        ((covered * 255 + 8) / 16) as u8
    }

    pub(super) fn mask_bgra(&self, surface: &mut [u8], stride: usize) {
        for y in 0..self.height {
            let row = &mut surface[y as usize * stride..][..self.width as usize * 4];
            for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                let alpha = self.coverage(x as i32, y);
                if alpha != 255 {
                    for color in &mut pixel[..3] {
                        *color = ((*color as u16 * alpha as u16 + 127) / 255) as u8;
                    }
                }
                pixel[3] = alpha;
            }
        }
    }
    /// Large moving panels only need coverage calculations in four corners.
    #[cfg(test)]
    pub(super) fn mask_panel_bgra(&self, surface: &mut [u8], stride: usize) {
        if self.ellipse {
            self.mask_bgra(surface, stride);
            return;
        }
        let corner = (self.radius.ceil() as usize).min(self.width as usize / 2);
        let w = self.width as usize;
        let h = self.height as usize;
        let attenuate = |rgba: &mut [u8], alpha: u8| {
            for c in &mut rgba[..3] {
                *c = ((*c as u16 * alpha as u16 + 127) / 255) as u8;
            }
            rgba[3] = alpha;
        };
        for y in 0..h {
            let row = &mut surface[y * stride..][..w * 4];
            if y >= corner && y < h - corner {
                row.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
            } else {
                let (left, rest) = row.split_at_mut(corner * 4);
                let (middle, right) = rest.split_at_mut((w - 2 * corner) * 4);
                middle.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
                for (x, pixel) in left.chunks_exact_mut(4).enumerate() {
                    attenuate(pixel, self.coverage(x as i32, y as i32));
                }
                for (x, pixel) in right.chunks_exact_mut(4).enumerate() {
                    attenuate(pixel, self.coverage((w - corner + x) as i32, y as i32));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_panel_fast_mask_matches_full_pixel_coverage() {
        for (w, h, d) in [(444, 287, 44), (31, 29, 21), (59, 42, 0), (38, 33, 38)] {
            let s = Shape::new(w, h, d);
            let stride = (w + 4) as usize * 4;
            let mut slow = vec![119; h as usize * stride];
            let mut fast = slow.clone();
            s.mask_bgra(&mut slow, stride);
            s.mask_panel_bgra(&mut fast, stride);
            assert_eq!(fast, slow);
        }
    }

    #[test]
    fn thumbnails_preserve_center_and_have_soft_symmetric_edges() {
        for (w, h, d) in [(32, 32, 13), (199, 172, 19), (60, 40, 60), (31, 31, 31)] {
            let s = Shape::new(w, h, d);
            assert_eq!(s.coverage(w / 2, h / 2), 255);
            assert_eq!(s.coverage(0, 0), 0);
            assert!((0..h).any(|y| (0..w).any(|x| (1..255).contains(&s.coverage(x, y)))));
            for y in 0..h {
                for x in 0..w {
                    assert_eq!(s.coverage(x, y), s.coverage(w - 1 - x, h - 1 - y));
                }
            }
        }
    }

    #[test]
    fn premultiplies_only_drawn_pixels_with_padded_rows() {
        let s = Shape::new(20, 16, 16);
        let mut bytes = vec![200; 96 * 16];
        s.mask_bgra(&mut bytes, 96);
        assert_eq!(&bytes[0..4], [0, 0, 0, 0]);
        assert_eq!(&bytes[7 * 96 + 36..7 * 96 + 40], [200, 200, 200, 255]);
        assert_eq!(&bytes[80..96], [200; 16]);
        for alpha in bytes[0..80].chunks_exact(4) {
            assert!(alpha[0] <= alpha[3]);
        }
    }
}
