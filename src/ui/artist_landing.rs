//! An artist has its own editorial header rather than the album/playlist
//! metadata panel. The dimensions are shared with native button layout.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Hero {
    pub height: i32,
    pub text_x: i32,
    pub art_x: i32,
    pub art_size: i32,
}

impl Hero {
    pub fn new(g: Geometry) -> Self {
        let room = g.right - g.main;
        let height = (room * 29 / 100).clamp(186, 252);
        let art_size = (height - 24).min((room * 37 / 100).max(1));
        Self {
            height,
            text_x: g.main + 24,
            art_x: g.right - art_size - 12,
            art_size,
        }
    }

    pub fn actions(self, intro: i32) -> i32 {
        intro + self.height - 55
    }

    pub fn rows(self, intro: i32) -> i32 {
        intro + self.height + 64
    }
}

pub(super) unsafe fn paint(hdc: HDC, state: &Visual, detail: &Detail, intro: i32) {
    let g = state.layout;
    let hero = Hero::new(g);
    let p = |px| px * state.dpi / 96;
    let rect = |x, y, w, h| page_rect(state, x, y, w, h);
    rounded(
        hdc,
        rect(g.main, intro, g.right - g.main, hero.height),
        p(24),
        PANEL,
    );
    let art = rect(
        hero.art_x,
        intro + (hero.height - hero.art_size) / 2,
        hero.art_size,
        hero.art_size,
    );
    if let Some(image) = detail
        .cover
        .as_ref()
        .or_else(|| state.covers.get(&detail.art_id).map(|(_, image)| image))
    {
        cover_image(hdc, image, art, p(21));
    } else {
        rounded(hdc, art, p(21), CONTROL);
        draw_mark(
            hdc,
            hero.art_x + hero.art_size / 2,
            intro + hero.height / 2,
            46,
            state.dpi,
            "\u{e77b}",
            MUTED,
        );
    }
    let w = hero.art_x - hero.text_x - 18;
    text(
        hdc,
        "艺人",
        rect(hero.text_x, intro + 19, w, 23),
        state.small,
        PINK,
        0,
    );
    text(
        hdc,
        &detail.info.title,
        rect(hero.text_x, intro + 43, w, 49),
        state.large,
        TEXT,
        0,
    );
    let summary = match &detail.phase {
        DetailPhase::Loading => "正在加载歌手资料…".to_owned(),
        DetailPhase::Failed(error) => error.clone(),
        DetailPhase::Ready => {
            let tracks = detail.tracks.len();
            if tracks == 0 {
                "暂无热门歌曲".into()
            } else {
                format!("{tracks} 首热门歌曲")
            }
        }
    };
    text(
        hdc,
        &summary,
        rect(hero.text_x, intro + 93, w, 26),
        state.font,
        MUTED,
        0,
    );
    if hero.height >= 215 && matches!(detail.phase, DetailPhase::Ready) {
        let description = detail.info.description.lines().next().unwrap_or("");
        text(
            hdc,
            description,
            rect(hero.text_x, intro + 125, w, 22),
            state.small,
            MUTED,
            0,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hero_keeps_title_art_and_playback_controls_in_separate_slots() {
        for room in [634, 720, 812, 958, 1240, 1750] {
            let g = Geometry {
                main: 200,
                right: 200 + room,
                ..Geometry::default()
            };
            let h = Hero::new(g);
            assert!(h.text_x + 250 + 10 <= h.art_x);
            assert!(h.art_x + h.art_size <= g.right - 12);
            assert!(h.actions(75) >= 75 + 119);
            assert!(h.actions(75) + 40 < 75 + h.height);
            assert!(h.rows(75) >= 75 + h.height + 60);
        }
    }
}
