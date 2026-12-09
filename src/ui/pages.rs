use super::*;
use std::collections::HashSet;
use std::ops::Range;

const TOP: i32 = 66;
const ROW: i32 = 64;

pub(super) struct Detail {
    info: music::Collection,
    art_id: u64,
    tracks: Vec<Track>,
    cover: Option<Cover>,
    thumbnails: HashMap<u64, Option<Cover>>,
    liked: HashSet<u64>,
    selected: Option<usize>,
    scroll: i32,
    hover: Option<usize>,
}

pub struct DetailHit {
    pub row: usize,
    pub favorite: bool,
    pub cover: bool,
}

struct DetailLayout {
    cover: i32,
    info_x: i32,
    actions_y: i32,
    intro: i32,
    rows: i32,
    limit: i32,
}

impl DetailLayout {
    fn new(g: Geometry, detail: &Detail) -> Self {
        let cover = ((g.right - g.main) * 3 / 10).clamp(155, 288);
        let intro = TOP + 9 - detail.scroll;
        let rows = intro + cover + 62;
        let limit =
            (rows + detail.scroll + detail.tracks.len() as i32 * ROW + 18 - (g.footer - 25)).max(0);
        Self {
            cover,
            intro,
            rows,
            limit,
            info_x: g.main + cover + 55,
            actions_y: intro + cover - 70,
        }
    }

    fn visible(&self, g: Geometry, count: usize, extra: usize) -> Range<usize> {
        let start = ((TOP - self.rows) / ROW).max(0) as usize;
        let end = ((g.footer - 25 - self.rows).div_euclid(ROW) + 1).max(0) as usize;
        start.saturating_sub(extra).min(count)..(end + extra).min(count)
    }
}

pub(super) fn detail_visible(state: &Visual) -> bool {
    state.view == View::Online && state.detail.is_some() && !state.layout.lyrics
}

fn mouse(state: &Visual, lp: LPARAM) -> (i32, i32) {
    (
        lp as u16 as i16 as i32 * 96 / state.dpi,
        (lp >> 16) as u16 as i16 as i32 * 96 / state.dpi,
    )
}

fn page_rect(state: &Visual, x: i32, y: i32, w: i32, h: i32) -> RECT {
    let p = |px| px * state.dpi / 96;
    RECT {
        left: p(x),
        top: p(y),
        right: p(x + w),
        bottom: p(y + h),
    }
}

impl Native {
    pub unsafe fn set_detail(&self, info: music::Collection, art_id: u64, tracks: &[Track]) {
        VISUAL.with_borrow_mut(|state| {
            state.detail = Some(Detail {
                info,
                art_id,
                tracks: tracks.to_vec(),
                cover: None,
                thumbnails: HashMap::new(),
                liked: HashSet::new(),
                selected: None,
                scroll: 0,
                hover: None,
            });
        });
        self.layout();
    }

    pub unsafe fn close_detail(&self) {
        if VISUAL.with_borrow_mut(|state| state.detail.take().is_some()) {
            self.layout();
        }
    }

    pub fn detail_open(&self) -> bool {
        VISUAL.with_borrow(detail_visible)
    }

    pub(super) unsafe fn layout_detail(&self) {
        let pos = VISUAL.with_borrow_mut(|state| {
            if !detail_visible(state) {
                return None;
            }
            let g = state.layout;
            let detail = state.detail.as_mut()?;
            detail.scroll = detail.scroll.min(DetailLayout::new(g, detail).limit);
            let page = DetailLayout::new(g, detail);
            (page.actions_y >= TOP && page.actions_y + 40 <= g.footer - 25).then_some((
                page.info_x,
                page.actions_y,
                state.dpi,
                !detail.tracks.is_empty(),
            ))
        });
        for (id, offset, width) in [(DETAIL_PLAY, 0, 92), (DETAIL_MENU, 108, 40)] {
            let button = self.button(id);
            if let Some((x, y, dpi, can_play)) = pos {
                let px = |n| n * dpi / 96;
                SetWindowPos(
                    button,
                    null_mut(),
                    px(x + offset),
                    px(y),
                    px(width),
                    px(40),
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                EnableWindow(button, i32::from(id != DETAIL_PLAY || can_play));
            } else {
                ShowWindow(button, SW_HIDE);
            }
        }
    }

    pub unsafe fn scroll_detail(&self, delta: i32) {
        self.offset_detail(-delta.signum() * 3 * ROW);
    }

    unsafe fn offset_detail(&self, delta: i32) {
        VISUAL.with_borrow_mut(|state| {
            let g = state.layout;
            if let Some(detail) = state.detail.as_mut() {
                detail.scroll =
                    (detail.scroll + delta).clamp(0, DetailLayout::new(g, detail).limit);
                detail.hover = None;
            }
        });
        self.layout_detail();
        self.invalidate_detail();
    }

    unsafe fn invalidate_detail(&self) {
        let rect = VISUAL.with_borrow(|state| {
            page_rect(
                state,
                0,
                TOP,
                state.layout.width,
                state.layout.footer - 25 - TOP,
            )
        });
        InvalidateRect(self.window, &rect, 0);
    }

    pub unsafe fn detail_cover(&self, cover: Cover) {
        VISUAL.with_borrow_mut(|state| {
            if let Some(detail) = state.detail.as_mut() {
                detail.cover = Some(cover);
            }
        });
        if self.detail_open() {
            self.invalidate_detail();
        }
    }

    pub(super) fn release_detail(state: &mut Visual) {
        if let Some(detail) = state.detail.as_mut() {
            detail.cover = None;
            detail.thumbnails = HashMap::new();
        }
    }

    pub fn detail_image_jobs(&self) -> Vec<(u64, String)> {
        VISUAL.with_borrow(|state| {
            let Some(detail) = state.detail.as_ref().filter(|_| detail_visible(state)) else {
                return Vec::new();
            };
            let g = state.layout;
            let mut seen = HashSet::new();
            DetailLayout::new(g, detail)
                .visible(g, detail.tracks.len(), 4)
                .filter_map(|index| match &detail.tracks[index] {
                    Track {
                        origin: Origin::NetEase(id),
                        art: Some(url),
                        ..
                    } if !detail.thumbnails.contains_key(id) && seen.insert(*id) => {
                        Some((*id, url.clone()))
                    }
                    _ => None,
                })
                .take(12)
                .collect()
        })
    }

    pub unsafe fn detail_thumbnails(&self, images: Vec<(u64, Option<Cover>)>) {
        VISUAL.with_borrow_mut(|state| {
            let g = state.layout;
            let Some(detail) = state.detail.as_mut() else {
                return;
            };
            let retained = DetailLayout::new(g, detail)
                .visible(g, detail.tracks.len(), 20)
                .filter_map(|row| match detail.tracks[row].origin {
                    Origin::NetEase(id) => Some(id),
                    _ => None,
                })
                .collect::<HashSet<_>>();
            detail.thumbnails.retain(|id, _| retained.contains(id));
            detail
                .thumbnails
                .extend(images.into_iter().filter(|(id, _)| retained.contains(id)));
        });
        if self.detail_open() {
            self.invalidate_detail();
        }
    }

    pub unsafe fn detail_likes(&self, favorites: &[Track]) {
        let changed = VISUAL.with_borrow_mut(|state| {
            let Some(detail) = &mut state.detail else {
                return false;
            };
            let liked = favorites
                .iter()
                .filter_map(|track| match track.origin {
                    Origin::NetEase(id) => Some(id),
                    _ => None,
                })
                .collect();
            if liked == detail.liked {
                return false;
            }
            detail.liked = liked;
            true
        });
        if changed && self.detail_open() {
            self.invalidate_detail();
        }
    }

    pub(super) fn detail_selected(state: &Visual) -> Option<usize> {
        state.detail.as_ref().and_then(|d| d.selected)
    }

    pub fn detail_hit(&self, lp: LPARAM) -> Option<DetailHit> {
        VISUAL.with_borrow(|state| detail_hit(state, mouse(state, lp)))
    }

    pub unsafe fn select_index(&self, row: usize) {
        let changed = VISUAL.with_borrow_mut(|state| {
            if let Some(detail) = state.detail.as_mut().filter(|d| row < d.tracks.len()) {
                return detail.selected.replace(row) != Some(row);
            }
            false
        });
        if changed {
            self.invalidate_detail();
        }
    }

    pub unsafe fn move_detail_selection(&self, delta: isize) {
        let position = VISUAL.with_borrow(|state| {
            let detail = state.detail.as_ref()?;
            let g = state.layout;
            let end = detail.tracks.len().checked_sub(1)?;
            let row = detail
                .selected
                .map_or(0, |row| row.saturating_add_signed(delta))
                .min(end);
            let top = DetailLayout::new(g, detail).rows + row as i32 * ROW;
            let movement = if top < TOP {
                top - TOP
            } else {
                (top + ROW - (g.footer - 25)).max(0)
            };
            Some((row, movement))
        });
        if let Some((row, movement)) = position {
            self.select_index(row);
            if movement != 0 {
                self.offset_detail(movement);
            }
        }
    }

    pub unsafe fn detail_menu(&self, labels: &[&str]) -> Option<usize> {
        self.cursor_menu(labels.iter().copied())
    }

    pub fn detail_has_description(&self) -> bool {
        VISUAL.with_borrow(|s| {
            s.detail
                .as_ref()
                .is_some_and(|d| !d.info.description.is_empty())
        })
    }

    pub unsafe fn detail_description(&self) {
        let description =
            VISUAL.with_borrow(|s| s.detail.as_ref().map(|d| d.info.description.clone()));
        if let Some(description) = description {
            MessageBoxW(
                self.window,
                wide(&description).as_ptr(),
                windows_sys::w!("简介"),
                MB_OK,
            );
        }
    }

    pub fn lyrics_open(&self) -> bool {
        self.show_lyrics
    }

    pub unsafe fn toggle_lyrics_if_open(&mut self) -> bool {
        if !self.show_lyrics {
            return false;
        }
        self.toggle_lyrics();
        true
    }

    pub unsafe fn toggle_lyrics_maximized(&self) {
        ShowWindow(
            self.window,
            if IsZoomed(self.window) != 0 {
                SW_RESTORE
            } else {
                SW_MAXIMIZE
            },
        );
        self.layout();
    }

    pub fn footer_cover_hit(&self, lp: LPARAM) -> bool {
        VISUAL.with_borrow(|state| {
            let (x, y) = mouse(state, lp);
            let g = state.layout;
            !g.lyrics
                && !state.provider.is_empty()
                && (g.main..g.main + 44).contains(&x)
                && (g.footer + 10..g.footer + 54).contains(&y)
        })
    }

    pub unsafe fn scroll_lyrics(&self, delta: i32) {
        VISUAL.with_borrow_mut(|state| {
            if !state.lyrics.is_empty() {
                let anchor = state.lyric_scroll.or(state.lyric_active).unwrap_or(0);
                let offset = if delta > 0 { -3 } else { 3 };
                state.lyric_scroll = Some(
                    anchor
                        .saturating_add_signed(offset)
                        .min(state.lyrics.len() - 1),
                );
                state.lyric_hover = None;
            }
        });
        SetTimer(self.window, LYRICS_FOLLOW_TIMER, 4000, None);
        self.invalidate_lyrics_column();
    }

    pub unsafe fn follow_lyrics(&self) {
        KillTimer(self.window, LYRICS_FOLLOW_TIMER);
        VISUAL.with_borrow_mut(|state| state.lyric_scroll = None);
        self.invalidate_lyrics_column();
    }

    pub fn lyric_hit(&self, lp: LPARAM) -> Option<u64> {
        VISUAL.with_borrow(|state| {
            state
                .lyrics
                .get(lyric_hit(state, mouse(state, lp))?)
                .map(|line| line.milliseconds)
        })
    }

    pub unsafe fn hover_page(&self, lp: LPARAM) {
        let (changed, hit, lyric) = VISUAL.with_borrow_mut(|state| {
            let point = mouse(state, lp);
            if state.layout.lyrics {
                let hit = lyric_hit(state, point);
                let old = std::mem::replace(&mut state.lyric_hover, hit);
                (old != hit, hit.is_some(), true)
            } else {
                let hit = detail_hit(state, point).map(|hit| hit.row);
                let Some(detail) = state.detail.as_mut() else {
                    return (false, false, false);
                };
                let old = std::mem::replace(&mut detail.hover, hit);
                (old != hit, hit.is_some(), false)
            }
        });
        if hit {
            SetCursor(LoadCursorW(null_mut(), IDC_HAND));
        }
        if changed {
            if lyric {
                self.invalidate_lyrics_column();
            } else {
                self.invalidate_detail();
            }
            let mut event = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.window,
                ..zeroed()
            };
            TrackMouseEvent(&mut event);
        }
    }

    pub unsafe fn leave_page(&self) {
        let (lyric, detail) = VISUAL.with_borrow_mut(|state| {
            (
                state.lyric_hover.take().is_some(),
                state
                    .detail
                    .as_mut()
                    .is_some_and(|detail| detail.hover.take().is_some()),
            )
        });
        if lyric {
            self.invalidate_lyrics_column();
        }
        if detail {
            self.invalidate_detail();
        }
    }

    pub(super) unsafe fn invalidate_lyrics_column(&self) {
        let rect = VISUAL.with_borrow(|state| {
            let x = LyricsLayout::new(state.layout).lyrics_x;
            page_rect(
                state,
                x - 12,
                50,
                state.layout.width - x + 12,
                state.layout.height - 50,
            )
        });
        InvalidateRect(self.window, &rect, 0);
    }
}

fn detail_hit(state: &Visual, (x, y): (i32, i32)) -> Option<DetailHit> {
    let detail = state.detail.as_ref()?;
    let g = state.layout;
    let page = DetailLayout::new(g, detail);
    if !detail_visible(state)
        || !(g.main..g.right).contains(&x)
        || !(page.rows.max(TOP)..g.footer - 25).contains(&y)
    {
        return None;
    }
    let row = ((y - page.rows) / ROW) as usize;
    (row < detail.tracks.len()).then_some(DetailHit {
        row,
        favorite: (g.right - 106..g.right - 64).contains(&x),
        cover: (g.main + 8..g.main + 54).contains(&x),
    })
}

pub(super) unsafe fn paint_detail(hdc: HDC, state: &Visual) {
    let Some(detail) = state.detail.as_ref() else {
        return;
    };
    let g = state.layout;
    let page = DetailLayout::new(g, detail);
    let p = |px| px * state.dpi / 96;
    let rect = |x, y, w, h| page_rect(state, x, y, w, h);
    let saved = SaveDC(hdc);
    IntersectClipRect(
        hdc,
        p(g.main - 14),
        p(TOP),
        p(g.right + 6),
        p(g.footer - 25),
    );
    let art = rect(g.main, page.intro, page.cover, page.cover);
    if let Some(cover) = detail
        .cover
        .as_ref()
        .or_else(|| state.covers.get(&detail.art_id))
    {
        cover_image(hdc, cover, art, p(22));
    } else {
        rounded(hdc, art, p(22), CONTROL);
        draw_mark(
            hdc,
            g.main + page.cover / 2,
            page.intro + page.cover / 2,
            34,
            state.dpi,
            "\u{e8d6}",
            MUTED,
        );
    }
    let remaining = g.right - page.info_x;
    let y = page.intro + (page.cover / 5).min(40);
    text(
        hdc,
        &detail.info.title,
        rect(page.info_x, y, remaining, 46),
        state.large,
        TEXT,
        0,
    );
    text(
        hdc,
        &detail.info.creator,
        rect(page.info_x, y + 56, remaining, 23),
        state.bold,
        TEXT,
        0,
    );
    let count = format!("{} 首歌", detail.tracks.len());
    let subtitle = if detail.info.updated.is_empty() {
        count
    } else {
        format!("最后更新于 {} · {count}", detail.info.updated)
    };
    text(
        hdc,
        &subtitle,
        rect(page.info_x, y + 80, remaining, 22),
        state.font,
        MUTED,
        0,
    );
    if page.actions_y > y + 126 {
        let description = detail.info.description.lines().next().unwrap_or("");
        text(
            hdc,
            description,
            rect(page.info_x, y + 105, remaining, 22),
            state.font,
            MUTED,
            0,
        );
    }
    if detail.tracks.is_empty() {
        text(
            hdc,
            "歌单中暂无歌曲",
            rect(g.main, page.rows, remaining, 32),
            state.font,
            MUTED,
            0,
        );
    }
    let content_w = g.right - g.main;
    let album_x = g.main + content_w * 47 / 100;
    for index in page.visible(g, detail.tracks.len(), 0) {
        let track = &detail.tracks[index];
        let y = page.rows + index as i32 * ROW;
        if detail.selected == Some(index) || detail.hover == Some(index) {
            rounded(hdc, rect(g.main, y + 2, content_w, ROW - 4), p(14), CONTROL);
        }
        let thumbnail = rect(g.main + 8, y + 9, 46, 46);
        let id = if let Origin::NetEase(id) = track.origin {
            Some(id)
        } else {
            None
        };
        if let Some(cover) = id
            .and_then(|id| detail.thumbnails.get(&id))
            .and_then(Option::as_ref)
        {
            cover_image(hdc, cover, thumbnail, p(12));
        } else {
            rounded(hdc, thumbnail, p(12), HOVER);
            draw_mark(
                hdc,
                g.main + 31,
                y + 32,
                15,
                state.dpi,
                "\u{e8d6}",
                DISABLED,
            );
        }
        if detail.hover == Some(index) {
            circle(hdc, p(g.main + 18), p(y + 19), p(26), rgb(74, 57, 101));
            triangle(hdc, p(g.main + 28), p(y + 26), p(12), TEXT);
        }
        let name_x = g.main + 75;
        text(
            hdc,
            &track.name,
            rect(name_x, y + 9, album_x - name_x - 18, 26),
            state.bold,
            TEXT,
            0,
        );
        text(
            hdc,
            &track.artist,
            rect(name_x, y + 36, album_x - name_x - 18, 20),
            state.small,
            MUTED,
            0,
        );
        text(
            hdc,
            &track.album,
            rect(album_x, y + 14, g.right - 116 - album_x, 36),
            state.font,
            MUTED,
            0,
        );
        let liked = id.is_some_and(|id| detail.liked.contains(&id));
        if liked || detail.hover == Some(index) || detail.selected == Some(index) {
            draw_mark(
                hdc,
                g.right - 85,
                y + 32,
                14,
                state.dpi,
                if liked { "\u{eb52}" } else { "\u{eb51}" },
                if liked { PINK } else { MUTED },
            );
        }
        text(
            hdc,
            &music::time(track.milliseconds),
            rect(g.right - 54, y + 14, 44, 36),
            state.font,
            MUTED,
            DT_CENTER,
        );
    }
    if page.limit > 0 {
        let viewport = (g.footer - TOP - 25).max(16);
        let thumb = (i64::from(viewport).pow(2) / i64::from(viewport + page.limit)).max(16) as i32;
        let y = TOP
            + (i64::from(viewport - thumb) * i64::from(detail.scroll) / i64::from(page.limit))
                as i32;
        rounded(hdc, rect(g.right + 1, y, 5, thumb), p(5), BORDER);
    }
    RestoreDC(hdc, saved);
}

#[derive(Clone, Copy)]
pub(super) struct LyricsLayout {
    pub artwork_x: i32,
    pub artwork_y: i32,
    pub artwork: i32,
    pub lyrics_x: i32,
    pub lyrics_w: i32,
}

impl LyricsLayout {
    pub fn new(g: Geometry) -> Self {
        let artwork = ((g.width * 36 / 100).min(g.height - 215)).max(130);
        let artwork_x = (g.width * 31 / 100 - artwork / 2).max(32);
        let artwork_y = ((g.height - artwork - 194) / 2).max(49);
        let lyrics_x = g.width * 56 / 100;
        Self {
            artwork_x,
            artwork_y,
            artwork,
            lyrics_x,
            lyrics_w: g.width - lyrics_x - g.width / 20,
        }
    }

    pub fn metadata_y(self) -> i32 {
        self.artwork_y + self.artwork + 24
    }
    pub fn seek_y(self) -> i32 {
        self.metadata_y() + 71
    }
    pub fn playback_y(self) -> i32 {
        self.seek_y() + 27
    }
}

pub(super) fn lyrics_color(cover: Option<&Cover>) -> u32 {
    let Some(cover) = cover else {
        return rgb(66, 61, 72);
    };
    let mut sum = [0_u32; 3];
    let mut pixels = 0;
    for pixel in cover.bgra.chunks_exact(4).step_by(97) {
        for (sum, channel) in sum.iter_mut().zip([pixel[2], pixel[1], pixel[0]]) {
            *sum += u32::from(channel);
        }
        pixels += 1;
    }
    let tint = sum.map(|channel| 31 + (channel / pixels.max(1)) * 3 / 10);
    rgb(tint[0], tint[1], tint[2])
}

fn lyric_rows(state: &Visual) -> Vec<(usize, i32, i32)> {
    if state.lyrics.is_empty() {
        return Vec::new();
    }
    let anchor = state
        .lyric_scroll
        .or(state.lyric_active)
        .unwrap_or(0)
        .min(state.lyrics.len() - 1);
    let height = |index: usize| {
        if state.lyric_translation && !state.lyrics[index].translation.is_empty() {
            80
        } else {
            64
        }
    };
    let mut start = anchor;
    let mut y = state.layout.height * 56 / 100;
    while start > 0 && y > 54 {
        start -= 1;
        y -= height(start);
    }
    let mut rows = Vec::new();
    for index in start..state.lyrics.len() {
        let h = height(index);
        rows.push((index, y, h));
        y += h;
        if y >= state.layout.height {
            break;
        }
    }
    rows
}

fn lyric_hit(state: &Visual, (x, y): (i32, i32)) -> Option<usize> {
    let geometry = LyricsLayout::new(state.layout);
    if !(geometry.lyrics_x - 10..geometry.lyrics_x + geometry.lyrics_w).contains(&x) || y < 54 {
        return None;
    }
    lyric_rows(state)
        .into_iter()
        .find_map(|(index, top, height)| (top..top + height).contains(&y).then_some(index))
}

pub(super) unsafe fn paint_lyrics(hdc: HDC, state: &Visual, dirty: RECT) {
    let g = state.layout;
    let geometry = LyricsLayout::new(g);
    let p = |px| px * state.dpi / 96;
    let rect = |x, y, w, h| page_rect(state, x, y, w, h);
    let LyricsLayout {
        artwork_x: x,
        artwork_y: y,
        artwork: size,
        lyrics_x,
        lyrics_w,
    } = geometry;
    fill(hdc, &dirty, state.lyrics_surface);
    let artwork = rect(x, y, size, size);
    if dirty.left < artwork.right
        && dirty.right > artwork.left
        && dirty.bottom > artwork.top
        && dirty.top < artwork.bottom
    {
        if let Some(cover) = &state.track_cover {
            cover_image(hdc, cover, artwork, p(24));
        } else {
            rounded(hdc, artwork, p(24), rgb(85, 79, 91));
            draw_mark(
                hdc,
                x + size / 2,
                y + size / 2,
                40,
                state.dpi,
                "\u{e8d6}",
                rgb(186, 177, 192),
            );
        }
    }
    let metadata_y = geometry.metadata_y();
    let seek_y = geometry.seek_y();
    let highlight = rgb(255, 254, 253);
    let soft = rgb(218, 214, 222);
    text(
        hdc,
        &state.now,
        rect(x, metadata_y, size - 154, 28),
        state.bold,
        highlight,
        0,
    );
    let artist = if state.album.is_empty() {
        state.artist.clone()
    } else {
        format!("{} - {}", state.artist, state.album)
    };
    text(
        hdc,
        &artist,
        rect(x, metadata_y + 27, size, 20),
        state.font,
        soft,
        0,
    );
    draw_mark(
        hdc,
        x + size - 146,
        metadata_y + 14,
        15,
        state.dpi,
        "\u{e767}",
        highlight,
    );
    text(
        hdc,
        &state.position,
        rect(x, seek_y, 34, 18),
        state.small,
        soft,
        0,
    );
    text(
        hdc,
        &state.duration,
        rect(x + size - 38, seek_y, 38, 18),
        state.small,
        soft,
        DT_RIGHT,
    );
    if !state.status.is_empty() {
        text(
            hdc,
            &state.status,
            rect(x, geometry.playback_y() + 38, size, 23),
            state.small,
            soft,
            0,
        );
    }
    let clip = SaveDC(hdc);
    IntersectClipRect(
        hdc,
        p(lyrics_x - 12),
        p(52),
        p(lyrics_x + lyrics_w + 3),
        p(g.height),
    );
    if state.lyrics.is_empty() {
        text(
            hdc,
            if state.provider.is_empty() {
                "播放一首歌后查看歌词"
            } else {
                "暂无同步歌词"
            },
            rect(lyrics_x, g.height * 49 / 100, lyrics_w, 36),
            state.large,
            soft,
            0,
        );
    }
    for (index, y, height) in lyric_rows(state) {
        let line = &state.lyrics[index];
        let active =
            state.lyric_active == Some(index) || (state.lyric_active.is_none() && index == 0);
        if state.lyric_hover == Some(index) {
            rounded(
                hdc,
                rect(lyrics_x - 10, y + 2, lyrics_w + 10, height - 5),
                p(21),
                state.lyrics_surface + rgb(14, 14, 14),
            );
        }
        let color = if active {
            highlight
        } else {
            rgb(188, 182, 193)
        };
        let translation = state.lyric_translation && !line.translation.is_empty();
        let line_height = if translation { 43 } else { height - 3 };
        text(
            hdc,
            &line.text,
            rect(lyrics_x + 5, y, lyrics_w - 10, line_height),
            state.large,
            color,
            0,
        );
        if translation {
            text(
                hdc,
                &line.translation,
                rect(lyrics_x + 5, y + 42, lyrics_w - 10, 23),
                state.bold,
                color,
                0,
            );
        }
    }
    RestoreDC(hdc, clip);
}
