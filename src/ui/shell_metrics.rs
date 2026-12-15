//! Logical-pixel geometry shared by native HWND placement and GDI painting.
#[derive(Clone, Copy)]
pub(super) struct Shell {
    pub sidebar: i32,
    pub main: i32,
    pub right: i32,
    pub player_left: i32,
}

pub(super) const HEADER: i32 = 57;
pub(super) const SEARCH_Y: i32 = 56;
pub(super) const SEARCH_H: i32 = 34;
pub(super) const SIDEBAR_INSET: i32 = 12;
pub(super) const NAV_H: i32 = 34;

impl Shell {
    pub fn new(width: i32, lyrics: bool) -> Self {
        let old_margin = if width <= 1336 {
            (width / 20).max(62)
        } else {
            width / 10
        };
        if lyrics {
            return Self {
                sidebar: 0,
                main: old_margin,
                right: width - old_margin,
                player_left: old_margin,
            };
        }
        let (sidebar, pad) = if width < 1110 {
            (158, 24)
        } else if width < 1500 {
            (182, 30)
        } else {
            (206, 34)
        };
        Self {
            sidebar,
            main: sidebar + pad,
            right: width - pad,
            player_left: pad,
        }
    }

    pub fn nav_y(index: usize) -> i32 {
        match index {
            0..=2 => 124 + index as i32 * 39,
            _ => 270 + (index as i32 - 3) * 36,
        }
    }

    pub fn favorite_x(self, width: i32) -> i32 {
        (width / 2 - 118).max(self.player_left + 112)
    }

    pub fn track_text_w(self, width: i32) -> i32 {
        (self.favorite_x(width) - self.player_left - 67).max(40)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_and_wide_layouts_keep_a_usable_body_and_player() {
        for width in [1000, 1054, 1080, 1120, 1440, 1920, 2560] {
            let s = Shell::new(width, false);
            assert!(s.sidebar < s.main);
            assert!(s.main - 18 > s.sidebar + 1);
            assert!(s.right - s.main >= 790);
            assert!(s.player_left + 56 + s.track_text_w(width) < s.favorite_x(width));
            assert!(s.favorite_x(width) + 36 <= width / 2 - 74);
            assert!(s.right - 288 >= width / 2 + 74);
            assert!(Shell::nav_y(7) + NAV_H < 511 - 9);
            let full_lyrics = Shell::new(width, true);
            assert_eq!(full_lyrics.sidebar, 0);
            assert_eq!(full_lyrics.main, width - full_lyrics.right);
        }
    }
}
