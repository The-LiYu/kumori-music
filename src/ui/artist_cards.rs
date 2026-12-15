//! Artist collections use the same rounded artwork and centered labels as
//! artist search, not the generic table for playable songs.
use super::*;

const TOP: i32 = 143;
const GAP: i32 = 22;
const ROW_GAP: i32 = 19;
pub(super) const COLUMNS: i32 = 5;

pub(super) fn artwork_size(width: i32) -> i32 {
    (width * 82 / 100).max(1)
}

pub(super) fn card_height(width: i32) -> i32 {
    artwork_size(width) + 41
}

struct Layout {
    left: i32,
    right: i32,
    bottom: i32,
    width: i32,
    height: i32,
    step: i32,
}

impl Layout {
    fn new(g: Geometry) -> Self {
        let width = ((g.right - g.main - 11 - GAP * (COLUMNS - 1)) / COLUMNS).max(1);
        let height = card_height(width);
        Self {
            left: g.main,
            right: g.right,
            bottom: g.footer - 9,
            width,
            height,
            step: height + ROW_GAP,
        }
    }

    fn position(&self, index: usize, scroll: i32) -> (i32, i32) {
        let index = index as i32;
        (
            self.left + index % COLUMNS * (self.width + GAP),
            TOP + index / COLUMNS * self.step - scroll,
        )
    }

    fn limit(&self, count: usize) -> i32 {
        (TOP + count.div_ceil(COLUMNS as usize) as i32 * self.step - self.bottom).max(0)
    }

    fn visible_rows(&self, count: usize, scroll: i32, margin: i32) -> std::ops::Range<usize> {
        let first = ((scroll - margin).max(0) / self.step) * COLUMNS;
        let rows = ((self.bottom - TOP + scroll + margin).max(0) / self.step + 1) * COLUMNS;
        (first as usize).min(count)..(rows as usize).min(count)
    }

    fn hit(&self, x: i32, y: i32, count: usize, scroll: i32) -> Option<usize> {
        if !(TOP..self.bottom).contains(&y) || x < self.left || x >= self.right {
            return None;
        }
        let dx = x - self.left;
        let dy = y - TOP + scroll;
        let col = dx / (self.width + GAP);
        let row = dy / self.step;
        let index = (row * COLUMNS + col) as usize;
        (col < COLUMNS
            && index < count
            && dx % (self.width + GAP) < self.width
            && dy % self.step < self.height)
            .then_some(index)
    }
}

#[derive(Default)]
pub(super) struct Artists {
    active: bool,
    tiles: Vec<covers::Tile>,
    scroll: i32,
    hovered: Option<usize>,
    focused: Option<usize>,
}

pub(super) fn active(state: &Visual) -> bool {
    state.view == View::Online
        && state.artists.active
        && state.detail.is_none()
        && !state.layout.lyrics
}

pub(super) fn visible(state: &Visual) -> Vec<covers::Tile> {
    let artists = &state.artists;
    let layout = Layout::new(state.layout);
    artists.tiles[layout.visible_rows(artists.tiles.len(), artists.scroll, 140)].to_vec()
}

pub(super) fn fit(state: &mut Visual) {
    let artists = &mut state.artists;
    artists.scroll = artists
        .scroll
        .min(Layout::new(state.layout).limit(artists.tiles.len()));
}

pub(super) fn release(state: &mut Visual) {
    state.artists.hovered = None;
}

fn bounds(state: &Visual) -> RECT {
    let g = state.layout;
    let p = |v| v * state.dpi / 96;
    RECT {
        left: p(g.main),
        right: p(g.right),
        top: p(TOP),
        bottom: p(g.footer - 9),
    }
}

pub(super) unsafe fn invalidate(window: HWND, state: &Visual) {
    InvalidateRect(window, &bounds(state), 0);
}

impl Native {
    pub unsafe fn followed_artists(&self, tracks: Option<&[Track]>) -> bool {
        VISUAL.with_borrow_mut(|state| {
            let artists = &mut state.artists;
            let entering = !artists.active && tracks.is_some();
            artists.active = tracks.is_some();
            artists.hovered = None;
            let Some(tracks) = tracks else { return false };
            // Leaving for an artist detail keeps its collection and position.
            // A new feed or changed contents clamps the focus and scroll.
            if artists.tiles.len() != tracks.len()
                || artists.tiles.iter().zip(tracks).any(|(tile, track)| {
                    tile.target.origin().as_ref() != Some(&track.origin)
                        || tile.title != track.name
                        || tile.art != track.art
                })
            {
                artists.tiles = tracks
                    .iter()
                    .filter_map(|track| {
                        let Origin::Artist(id) = track.origin else {
                            return None;
                        };
                        Some(covers::Tile {
                            id,
                            title: track.name.clone(),
                            caption: String::new(),
                            art: track.art.clone(),
                            target: TileTarget::Artist(id),
                        })
                    })
                    .collect();
                artists.focused = None;
            }
            artists.scroll = artists
                .scroll
                .min(Layout::new(state.layout).limit(artists.tiles.len()));
            entering
        })
    }

    pub unsafe fn artist_scroll(&self, delta: i32) {
        VISUAL.with_borrow_mut(|state| {
            let layout = Layout::new(state.layout);
            let artists = &mut state.artists;
            let next =
                (artists.scroll - delta.signum() * 174).clamp(0, layout.limit(artists.tiles.len()));
            if next == artists.scroll {
                return;
            }
            artists.scroll = next;
            artists.hovered = None;
            invalidate(self.window, state);
        });
    }

    pub fn artist_hit(&self, lp: LPARAM) -> Option<u64> {
        VISUAL.with_borrow(|state| {
            let index = hit(state, lp)?;
            state.artists.tiles.get(index).map(|tile| tile.id)
        })
    }

    pub unsafe fn artist_hover(&self, lp: LPARAM) {
        let changed = VISUAL.with_borrow_mut(|state| {
            let item = hit(state, lp);
            if item.is_some() {
                SetCursor(LoadCursorW(null_mut(), IDC_HAND));
            }
            if item == state.artists.hovered {
                return false;
            }
            state.artists.hovered = item;
            invalidate(self.window, state);
            true
        });
        if changed {
            let mut event = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.window,
                ..zeroed()
            };
            TrackMouseEvent(&mut event);
        }
    }

    pub unsafe fn artist_unhover(&self) {
        VISUAL.with_borrow_mut(|state| {
            if state.artists.hovered.take().is_some() {
                invalidate(self.window, state);
            }
        });
    }

    pub unsafe fn artist_move_focus(&self, step: isize) {
        VISUAL.with_borrow_mut(|state| {
            let layout = Layout::new(state.layout);
            let artists = &mut state.artists;
            let Some(last) = artists.tiles.len().checked_sub(1) else {
                return;
            };
            let target = artists
                .focused
                .map_or(0, |i| i.saturating_add_signed(step).min(last));
            artists.focused = Some(target);
            let (_, y) = layout.position(target, artists.scroll);
            let shift = if y < TOP {
                y - TOP
            } else {
                (y + layout.height - layout.bottom).max(0)
            };
            artists.scroll = (artists.scroll + shift).clamp(0, layout.limit(artists.tiles.len()));
            invalidate(self.window, state);
        });
    }

    pub fn focused_artist(&self) -> Option<u64> {
        VISUAL.with_borrow(|state| {
            state
                .artists
                .focused
                .and_then(|index| state.artists.tiles.get(index))
                .map(|tile| tile.id)
        })
    }
}

fn hit(state: &Visual, lp: LPARAM) -> Option<usize> {
    let x = (lp as u16 as i16 as i32) * 96 / state.dpi;
    let y = ((lp >> 16) as u16 as i16 as i32) * 96 / state.dpi;
    active(state).then_some(())?;
    Layout::new(state.layout).hit(x, y, state.artists.tiles.len(), state.artists.scroll)
}

pub(super) unsafe fn paint_card(
    hdc: HDC,
    state: &Visual,
    label: &str,
    cover: Option<&Cover>,
    [x, y, w]: [i32; 3],
    marked: bool,
) {
    let p = |v| v * state.dpi / 96;
    let art = artwork_size(w);
    let left = x + (w - art) / 2;
    let image = RECT {
        left: p(left),
        top: p(y),
        right: p(left + art),
        bottom: p(y + art),
    };
    if let Some(cover) = cover {
        cover_image(hdc, cover, image, p(24));
    } else {
        rounded(hdc, image, p(24), CONTROL);
        draw_mark(
            hdc,
            left + art / 2,
            y + art / 2,
            25,
            state.dpi,
            "\u{e77b}",
            MUTED,
        );
    }
    let label_rect = RECT {
        left: p(x),
        top: p(y + art + 6),
        right: p(x + w),
        bottom: p(y + art + 29),
    };
    text(
        hdc,
        label,
        label_rect,
        state.bold,
        if marked { PINK } else { TEXT },
        DT_CENTER,
    );
}

pub(super) unsafe fn paint(hdc: HDC, state: &Visual) {
    let g = state.layout;
    let artists = &state.artists;
    let layout = Layout::new(g);
    let p = |v| v * state.dpi / 96;
    let text_rect = |top, height| RECT {
        left: p(g.main),
        top: p(top),
        right: p(g.right),
        bottom: p(top + height),
    };
    text(hdc, "关注的歌手", text_rect(69, 40), state.large, TEXT, 0);
    if artists.tiles.is_empty() {
        let message = if state.status.is_empty() {
            &state.empty
        } else {
            &state.status
        };
        text(hdc, message, text_rect(TOP, 32), state.font, MUTED, 0);
        return;
    }
    text(
        hdc,
        &format!("{} 位歌手", artists.tiles.len()),
        text_rect(110, 24),
        state.small,
        MUTED,
        0,
    );
    let saved = SaveDC(hdc);
    if saved == 0 {
        return;
    };
    IntersectClipRect(
        hdc,
        p(layout.left),
        p(TOP),
        p(layout.right),
        p(layout.bottom),
    );
    for index in layout.visible_rows(artists.tiles.len(), artists.scroll, 0) {
        let tile = &artists.tiles[index];
        let cover = state
            .covers
            .get(&tile.id)
            .and_then(|(url, cover)| (tile.art.as_deref() == Some(url.as_str())).then_some(cover));
        let (x, y) = layout.position(index, artists.scroll);
        paint_card(
            hdc,
            state,
            &tile.title,
            cover,
            [x, y, layout.width],
            artists.hovered == Some(index) || artists.focused == Some(index),
        );
    }
    let limit = layout.limit(artists.tiles.len());
    if limit > 0 {
        let height = (layout.bottom - TOP).max(1);
        let thumb = (height * height / (height + limit)).clamp(height.min(24), height);
        let pos = TOP + (height - thumb) * artists.scroll / limit;
        rounded(
            hdc,
            RECT {
                left: p(layout.right - 5),
                top: p(pos),
                right: p(layout.right - 1),
                bottom: p(pos + thumb),
            },
            p(4),
            BORDER,
        );
    }
    RestoreDC(hdc, saved);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artist_grid_positions_hits_and_total_match_across_widths() {
        for width in [994, 1104, 1440, 2100] {
            let layout = Layout::new(Geometry {
                main: 62,
                right: width - 62,
                footer: 562,
                ..Geometry::default()
            });
            let count = 42;
            let limit = layout.limit(count);
            for index in 0..count {
                let scroll = ((index / COLUMNS as usize) as i32 * layout.step).min(limit);
                let (x, y) = layout.position(index, scroll);
                assert_eq!(
                    layout.hit(x + layout.width / 2, y + layout.height / 2, count, scroll),
                    Some(index)
                );
                assert!(layout.visible_rows(count, scroll, 0).contains(&index));
                assert_eq!(
                    layout.hit(x + layout.width, y + layout.height / 2, count, scroll),
                    None
                );
            }
        }
    }
}
