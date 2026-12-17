use super::*;
use crate::ui::search::{self, Batch, SearchHit, SearchState};
use std::collections::HashSet;

const TOP: i32 = 226;
pub(super) const FIELD_Y: i32 = 120;
pub(super) const FIELD_H: i32 = 40;
pub(super) const TABS_Y: i32 = 174;

#[derive(Default)]
pub(super) struct SearchVisual {
    results: SearchState,
    covers: HashMap<String, Option<Cover>>,
    liked: HashSet<Origin>,
    scroll: i32,
    hover: Option<SearchHit>,
    focus: Option<SearchHit>,
}

#[derive(Clone, Copy)]
struct Item {
    kind: SearchType,
    index: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    art: i32,
}

struct Group {
    kind: SearchType,
    heading: Option<i32>,
    y: i32,
    items: Vec<Item>,
}

impl SearchVisual {
    fn layout(&self, g: Geometry) -> (Vec<Group>, i32) {
        if self.results.term.is_empty() {
            return (Vec::new(), 0);
        }
        let combined = self.results.tab.is_none();
        let mut y = TOP - self.scroll;
        let room = g.right - g.main;
        let mut groups = Vec::new();
        for &kind in self.results.visible_kinds() {
            let tracks = self.results.tracks(kind);
            if combined
                && matches!(self.results.results[search::slot(kind)], Batch::Ready(_))
                && tracks.is_empty()
            {
                continue;
            }
            let heading = combined.then_some(y);
            if combined {
                y += 42;
            }
            let first_y = y;
            let mut items = Vec::new();
            let limit = if !combined {
                tracks.len()
            } else if kind == SearchType::Song {
                6
            } else {
                5
            };
            if kind == SearchType::Song {
                for index in 0..tracks.len().min(limit) {
                    items.push(Item {
                        kind,
                        index,
                        x: g.main,
                        y,
                        w: room - 11,
                        h: 60,
                        art: 43,
                    });
                    y += 60;
                }
            } else {
                let columns = 5;
                let gap = 22;
                let w = (room - 11 - gap * (columns as i32 - 1)) / columns as i32;
                let art = match kind {
                    SearchType::Artist => artist_cards::artwork_size(w),
                    _ => w,
                };
                let h = if kind == SearchType::Artist {
                    artist_cards::card_height(w)
                } else {
                    art + 53
                };
                for index in 0..tracks.len().min(limit) {
                    items.push(Item {
                        kind,
                        index,
                        x: g.main + (index % columns) as i32 * (w + gap),
                        y: y + (index / columns) as i32 * (h + 19),
                        w,
                        h,
                        art,
                    });
                }
                y += items.len().div_ceil(columns) as i32 * (h + 19);
            }
            if items.is_empty() {
                y += 43;
            }
            groups.push(Group {
                kind,
                heading,
                y: first_y,
                items,
            });
            if combined {
                y += 28;
            }
        }
        (groups, (y + self.scroll + 8 - result_bottom(g)).max(0))
    }

    fn image_requests(&self, g: Geometry, preload: i32) -> Vec<(&str, u32)> {
        let mut seen = HashSet::new();
        self.layout(g)
            .0
            .into_iter()
            .flat_map(|group| group.items)
            .filter(|item| item.y < result_bottom(g) + preload && item.y + item.h > TOP - preload)
            .filter_map(|item| {
                let url = self.results.tracks(item.kind)[item.index].art.as_deref()?;
                seen.insert(url).then_some((
                    url,
                    if item.kind == SearchType::Song {
                        80
                    } else {
                        256
                    },
                ))
            })
            .collect()
    }
}

fn result_bottom(g: Geometry) -> i32 {
    g.footer - 25
}

fn rect(state: &Visual, x: i32, y: i32, w: i32, h: i32) -> RECT {
    let p = |n| n * state.dpi / 96;
    RECT {
        left: p(x),
        top: p(y),
        right: p(x + w),
        bottom: p(y + h),
    }
}

pub(super) fn active_tab(state: &Visual) -> Option<SearchType> {
    state.search.results.tab
}

impl Native {
    pub unsafe fn search_results(&self, results: &SearchState, favorites: HashSet<Origin>) {
        VISUAL.with_borrow_mut(|state| {
            let g = state.layout;
            let search = &mut state.search;
            if search.results.generation != results.generation {
                search.covers = HashMap::new();
            }
            if search.results.generation != results.generation || search.results.tab != results.tab
            {
                search.scroll = 0;
                search.hover = None;
                search.focus = None;
            }
            search.results = results.clone();
            search.liked = favorites;
            search.scroll = search.scroll.min(search.layout(g).1);
        });
        InvalidateRect(self.window, null(), 0);
        for id in SEARCH_TABS {
            InvalidateRect(self.button(id), null(), 0);
        }
    }

    pub fn search_art_jobs(&self) -> Vec<(String, u32)> {
        VISUAL.with_borrow(|state| {
            let search = &state.search;
            search
                .image_requests(state.layout, 110)
                .into_iter()
                .filter(|(url, _)| !search.covers.contains_key(*url))
                .take(15)
                .map(|(url, size)| (url.to_owned(), size))
                .collect()
        })
    }

    pub unsafe fn search_art(&self, images: Vec<(String, Option<Cover>)>) {
        let g = VISUAL.with_borrow_mut(|state| {
            let g = state.layout;
            let search = &mut state.search;
            search.covers.extend(images);
            if search.covers.len() > 64 {
                let keep = search
                    .image_requests(g, 230)
                    .into_iter()
                    .map(|(url, _)| url.to_owned())
                    .collect::<HashSet<_>>();
                search.covers.retain(|url, _| keep.contains(url));
            }
            state.view == View::Search && !g.lyrics
        });
        if g {
            self.repaint_search();
        }
    }

    pub(super) fn release_search_art(state: &mut Visual) {
        state.search.covers = HashMap::new();
        state.search.hover = None;
    }

    unsafe fn repaint_search(&self) {
        let rect = VISUAL.with_borrow(|state| {
            rect(
                state,
                state.layout.main,
                TOP,
                state.layout.right - state.layout.main,
                result_bottom(state.layout) - TOP,
            )
        });
        InvalidateRect(self.window, &rect, 0);
    }

    pub unsafe fn search_scroll(&self, delta: i32) {
        let changed = VISUAL.with_borrow_mut(|state| {
            let search = &mut state.search;
            let next =
                (search.scroll - delta.signum() * 174).clamp(0, search.layout(state.layout).1);
            if next == search.scroll {
                return false;
            }
            search.scroll = next;
            search.hover = None;
            true
        });
        if changed {
            self.repaint_search();
        }
    }

    pub fn search_hit(&self, lp: LPARAM) -> Option<SearchHit> {
        VISUAL.with_borrow(|state| {
            let x = lp as u16 as i16 as i32 * 96 / state.dpi;
            let y = (lp >> 16) as u16 as i16 as i32 * 96 / state.dpi;
            let g = state.layout;
            if !(TOP..result_bottom(g)).contains(&y) {
                return None;
            }
            for group in state.search.layout(g).0 {
                if group
                    .heading
                    .is_some_and(|top| (top..top + 36).contains(&y))
                    && (g.main..g.main + 120).contains(&x)
                {
                    return Some(SearchHit::Section(group.kind));
                }
                for item in group.items {
                    if (item.x..item.x + item.w).contains(&x)
                        && (item.y..item.y + item.h).contains(&y)
                    {
                        let favorite = item.kind == SearchType::Song
                            && (item.x + item.w - 93..item.x + item.w - 55).contains(&x);
                        return Some(SearchHit::Track(item.kind, item.index, favorite));
                    }
                }
            }
            None
        })
    }

    pub unsafe fn search_link(&self, lp: LPARAM) -> Option<(Origin, String)> {
        let SearchHit::Track(SearchType::Song, index, _) = self.search_hit(lp)? else {
            return None;
        };
        VISUAL.with_borrow(|state| {
            let g = state.layout;
            let point = (
                lp as u16 as i16 as i32 * 96 / state.dpi,
                (lp >> 16) as u16 as i16 as i32 * 96 / state.dpi,
            );
            let item = state
                .search
                .layout(g)
                .0
                .into_iter()
                .flat_map(|group| group.items)
                .find(|item| item.kind == SearchType::Song && item.index == index)?;
            let (artist, album) = song_links(state, item);
            track_metadata_link(
                self.window,
                point,
                state.search.results.tracks(SearchType::Song).get(index)?,
                artist,
                album,
                state,
            )
        })
    }

    pub unsafe fn search_hover(&self, lp: LPARAM) {
        let hit = self.search_hit(lp);
        if hit.is_some() {
            SetCursor(LoadCursorW(null_mut(), IDC_HAND));
        }
        let changed = VISUAL.with_borrow_mut(|state| {
            if state.search.hover == hit {
                return false;
            }
            state.search.hover = hit;
            true
        });
        if changed {
            self.repaint_search();
            let mut tracking = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.window,
                ..zeroed()
            };
            TrackMouseEvent(&mut tracking);
        }
    }

    pub unsafe fn search_unhover(&self) {
        if VISUAL.with_borrow_mut(|state| state.search.hover.take().is_some()) {
            self.repaint_search();
        }
    }

    pub fn focused_search_hit(&self) -> Option<SearchHit> {
        VISUAL.with_borrow(|state| state.search.focus)
    }

    pub unsafe fn move_search_focus(&self, delta: isize) {
        VISUAL.with_borrow_mut(|state| {
            let g = state.layout;
            let search = &mut state.search;
            let (groups, limit) = search.layout(g);
            let items = groups
                .into_iter()
                .flat_map(|group| group.items)
                .collect::<Vec<_>>();
            let Some(last) = items.len().checked_sub(1) else {
                return;
            };
            let index = items
                .iter()
                .position(|item| {
                    search.focus == Some(SearchHit::Track(item.kind, item.index, false))
                })
                .map_or(0, |index| index.saturating_add_signed(delta).min(last));
            let item = items[index];
            search.focus = Some(SearchHit::Track(item.kind, item.index, false));
            let shift = if item.y < TOP {
                item.y - TOP
            } else {
                (item.y + item.h - result_bottom(g)).max(0)
            };
            search.scroll = (search.scroll + shift).clamp(0, limit);
        });
        self.repaint_search();
    }
}

pub(super) unsafe fn paint_search(hdc: HDC, state: &Visual) {
    let g = state.layout;
    let search = &state.search;
    let p = |n| n * state.dpi / 96;
    let write = |value: &str, x, y, w, h, font, color, flags| {
        text(hdc, value, rect(state, x, y, w, h), font, color, flags);
    };
    let heading = if search.results.term.is_empty() {
        "搜索".into()
    } else {
        format!("搜索：{}", search.results.term)
    };
    write(
        &heading,
        g.main,
        66,
        g.right - g.main,
        46,
        state.large,
        TEXT,
        0,
    );
    rounded(
        hdc,
        rect(state, g.main, FIELD_Y, g.right - g.main, FIELD_H),
        p(34),
        CONTROL,
    );
    rounded(
        hdc,
        rect(state, g.main, TABS_Y, g.right - g.main, 34),
        p(28),
        CONTROL,
    );

    let saved = SaveDC(hdc);
    IntersectClipRect(hdc, p(g.main), p(TOP), p(g.right), p(result_bottom(g)));
    let (groups, limit) = search.layout(g);
    if search.results.term.is_empty() {
        write(
            "输入歌名、歌手、专辑或歌单名称",
            g.main,
            TOP + 17,
            g.right - g.main,
            32,
            state.font,
            MUTED,
            0,
        );
    } else if groups.is_empty() {
        write(
            "没有找到相关内容，可以换个关键词搜索。",
            g.main,
            TOP + 17,
            g.right - g.main,
            32,
            state.font,
            MUTED,
            0,
        );
    }
    for group in groups {
        if group.y > result_bottom(g) {
            break;
        }
        if let Some(y) = group.heading {
            let hover = search.hover == Some(SearchHit::Section(group.kind));
            write(
                &format!("{}  ›", search::title(group.kind)),
                g.main,
                y,
                132,
                32,
                state.bold,
                if hover { PINK } else { TEXT },
                0,
            );
        }
        if group.items.is_empty() {
            let label = match search.results.results[search::slot(group.kind)] {
                Batch::Failed => "加载失败，按 Enter 重试。",
                Batch::Ready(_) => "没有找到相关内容，可以换个关键词搜索。",
                Batch::Idle | Batch::Loading => "正在搜索…",
            };
            write(
                label,
                g.main,
                group.y,
                g.right - g.main,
                28,
                state.font,
                MUTED,
                0,
            );
        }
        for item in group.items {
            if item.y + item.h <= TOP || item.y >= result_bottom(g) {
                continue;
            }
            paint_result(hdc, state, item);
        }
    }
    if limit > 0 {
        let viewport = (result_bottom(g) - TOP).max(18);
        let height = (i64::from(viewport).pow(2) / i64::from(viewport + limit)).max(18) as i32;
        let y = TOP
            + (i64::from(viewport - height) * i64::from(search.scroll) / i64::from(limit)) as i32;
        rounded(hdc, rect(state, g.right - 5, y, 4, height), p(5), BORDER);
    }
    RestoreDC(hdc, saved);
}

fn song_links(state: &Visual, item: Item) -> (RECT, RECT) {
    let Item { x, y, w, h, .. } = item;
    let album_x = x + w * 61 / 100;
    (
        rect(state, x + 95, y + 33, album_x - x - 108, 18),
        rect(state, album_x, y, x + w - 107 - album_x, h),
    )
}

unsafe fn paint_result(hdc: HDC, state: &Visual, item: Item) {
    let search = &state.search;
    let Item {
        kind,
        index,
        x,
        y,
        w,
        h,
        art,
    } = item;
    let track = &search.results.tracks(kind)[index];
    let p = |n| n * state.dpi / 96;
    let write = |value: &str, x, y, w, h, font, color, flags| {
        text(hdc, value, rect(state, x, y, w, h), font, color, flags);
    };
    let hovered = matches!(search.hover, Some(SearchHit::Track(k, i, _)) if k == kind && i == index)
        || search.focus == Some(SearchHit::Track(kind, index, false));
    let cover = track
        .art
        .as_ref()
        .and_then(|url| search.covers.get(url))
        .and_then(Option::as_ref);
    if kind == SearchType::Song {
        if hovered {
            rounded(hdc, rect(state, x, y + 2, w, h - 4), p(12), CONTROL);
        }
        write(
            &(index + 1).to_string(),
            x + 2,
            y,
            28,
            h,
            state.small,
            MUTED,
            DT_CENTER,
        );
        let artwork = rect(state, x + 38, y + 8, art, art);
        if let Some(cover) = cover {
            cover_image(hdc, cover, artwork, p(10));
        } else {
            rounded(hdc, artwork, p(10), CONTROL);
            draw_mark(
                hdc,
                x + 38 + art / 2,
                y + 8 + art / 2,
                16,
                state.dpi,
                "\u{e8d6}",
                MUTED,
            );
        }
        let text_x = x + 95;
        let external = matches!(track.origin, Origin::Authorized(_));
        if external {
            let tag = rect(state, text_x, y + 12, 38, 18);
            rounded(hdc, tag, p(6), CONTROL);
            text(hdc, "授权", tag, state.small, PINK, DT_CENTER);
        }
        let text_x = text_x + if external { 45 } else { 0 };
        let album_x = x + w * 61 / 100;
        write(
            &track.name,
            text_x,
            y + 9,
            album_x - text_x - 13,
            23,
            state.bold,
            TEXT,
            0,
        );
        let (artist_rect, album_rect) = song_links(state, item);
        draw_artist_credits(hdc, track, artist_rect, state.small, hovered);
        text(
            hdc,
            &track.album,
            album_rect,
            state.font,
            if hovered && track.album_id.is_some() {
                PINK
            } else {
                MUTED
            },
            0,
        );
        let liked = search.liked.contains(&track.origin);
        if liked || hovered {
            draw_mark(
                hdc,
                x + w - 75,
                y + h / 2,
                14,
                state.dpi,
                if liked { "\u{eb52}" } else { "\u{eb51}" },
                if liked { PINK } else { MUTED },
            );
        }
        let time = music::time(track.milliseconds);
        if track.milliseconds > 0 {
            write(&time, x + w - 49, y, 40, h, state.small, MUTED, DT_RIGHT);
        }
        return;
    }
    if kind == SearchType::Artist {
        artist_cards::paint_card(hdc, state, &track.name, cover, [x, y, w], hovered);
        return;
    }
    let artwork = rect(state, x, y, w, art);
    if let Some(cover) = cover {
        cover_image(hdc, cover, artwork, p(15));
    } else {
        rounded(hdc, artwork, p(15), CONTROL);
        draw_mark(
            hdc,
            x + w / 2,
            y + art / 2,
            25,
            state.dpi,
            "\u{e8d6}",
            MUTED,
        );
    }
    if hovered {
        let cx = x + w / 2;
        let cy = y + art / 2;
        circle(hdc, p(cx - 22), p(cy - 22), p(44), rgb(82, 65, 116));
        triangle(hdc, p(cx - 6), p(cy - 8), p(16), rgb(255, 255, 255));
    }
    write(
        &track.name,
        x,
        y + art + 6,
        w,
        23,
        state.bold,
        if hovered { PINK } else { TEXT },
        0,
    );
    write(&track.artist, x, y + art + 29, w, 18, state.small, MUTED, 0);
}
