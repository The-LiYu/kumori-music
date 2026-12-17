use super::*;
#[path = "detail_compact.rs"]
mod detail_compact;
use std::collections::HashSet;
use std::ops::Range;

const TOP: i32 = 66;

fn detail_cover_size(g: Geometry) -> i32 {
    detail_compact::compact_cover_size(g.right - g.main)
}

const ROW: i32 = 64;
const ALBUM_COLUMNS: usize = 5;
const ALBUM_GAP: i32 = 24;
const SONG_ART_SIZE: u32 = 80;
const ALBUM_ART_SIZE: u32 = 256;

enum DetailPhase {
    Loading,
    Ready,
    Failed(String),
}

struct ArtistAlbums {
    cards: Vec<covers::Tile>,
    status: ArtistAlbumState,
    covers: HashMap<String, Option<Cover>>,
    hover: Option<usize>,
}

pub(super) struct Detail {
    phase: DetailPhase,
    compact: Option<View>,
    info: music::Collection,
    art_id: u64,
    tracks: Vec<Track>,
    cover: Option<Cover>,
    thumbnails: HashMap<String, Option<Cover>>,
    albums: Option<ArtistAlbums>,
    liked: HashSet<Origin>,
    empty: String,
    selected: Option<usize>,
    scroll: i32,
    hover: Option<usize>,
}

pub struct DetailHit {
    pub row: usize,
    pub favorite: bool,
    pub cover: bool,
}

#[derive(Clone, Copy)]
struct AlbumGrid {
    heading: i32,
    cards_y: i32,
    width: i32,
    stride: i32,
    count: usize,
}

impl AlbumGrid {
    fn new(g: Geometry, heading: i32, count: usize) -> Self {
        let width = ((g.right - g.main - ALBUM_GAP * (ALBUM_COLUMNS as i32 - 1))
            / ALBUM_COLUMNS as i32)
            .max(30);
        Self {
            heading,
            cards_y: heading + 49,
            width,
            stride: width + 67,
            count,
        }
    }

    fn bottom(self) -> i32 {
        if self.count == 0 {
            self.cards_y + 38
        } else {
            self.cards_y + self.count.div_ceil(ALBUM_COLUMNS) as i32 * self.stride
        }
    }

    fn visible(self, g: Geometry, preload: i32) -> Range<usize> {
        let start = ((TOP - self.cards_y).div_euclid(self.stride) - preload).max(0);
        let end = ((g.footer - 25 - self.cards_y).div_euclid(self.stride) + 1 + preload).max(0);
        (start as usize * ALBUM_COLUMNS).min(self.count)
            ..(end as usize * ALBUM_COLUMNS).min(self.count)
    }

    fn position(self, g: Geometry, index: usize) -> (i32, i32) {
        (
            g.main + (index % ALBUM_COLUMNS) as i32 * (self.width + ALBUM_GAP),
            self.cards_y + (index / ALBUM_COLUMNS) as i32 * self.stride,
        )
    }

    fn hit(self, g: Geometry, (x, y): (i32, i32)) -> Option<usize> {
        let rel_x = x - g.main;
        let rel_y = y - self.cards_y;
        if x < g.main || x >= g.right || y < TOP || y >= g.footer - 25 || rel_y < 0 {
            return None;
        }
        let column = rel_x / (self.width + ALBUM_GAP);
        if column >= ALBUM_COLUMNS as i32
            || rel_x % (self.width + ALBUM_GAP) >= self.width
            || rel_y % self.stride >= self.width + 48
        {
            return None;
        }
        let index = rel_y as usize / self.stride as usize * ALBUM_COLUMNS + column as usize;
        (index < self.count).then_some(index)
    }
}

struct DetailLayout {
    cover: i32,
    top: i32,
    info_x: i32,
    actions_y: i32,
    intro: i32,
    rows: i32,
    albums: Option<AlbumGrid>,
    limit: i32,
}

impl DetailLayout {
    fn new(g: Geometry, detail: &Detail, library: bool) -> Self {
        let artist = detail.albums.is_some();
        let (cover, intro) = detail_cover_layout(g, artist, detail.scroll);
        let top = if detail.compact.is_some() {
            if library { 183 } else { 145 }
        } else {
            TOP
        };
        let rows = if detail.compact.is_some() {
            top - detail.scroll
        } else if artist {
            intro + cover + 62
        } else {
            detail_compact::compact_rows_top(intro, cover)
        };
        let songs_end = rows + detail.tracks.len() as i32 * ROW;
        let albums = detail.albums.as_ref().map(|section| {
            let heading = songs_end + if detail.tracks.is_empty() { 76 } else { 36 };
            AlbumGrid::new(g, heading, section.cards.len())
        });
        let end = albums.map_or(songs_end, AlbumGrid::bottom);
        // Keep the albums heading reachable even before the first page arrives.
        let album_start = albums.map_or(0, |grid| grid.heading + detail.scroll - TOP);
        let limit = (end + detail.scroll + 18 - (g.footer - 25)).max(album_start);
        Self {
            cover,
            top,
            intro,
            rows,
            albums,
            limit,
            info_x: g.main + cover + if artist { 55 } else { 38 },
            actions_y: intro + cover - if artist { 70 } else { 40 },
        }
    }

    fn visible(&self, g: Geometry, count: usize, extra: usize) -> Range<usize> {
        let start = ((self.top - self.rows) / ROW).max(0) as usize;
        let end = ((g.footer - 25 - self.rows).div_euclid(ROW) + 1).max(0) as usize;
        start.saturating_sub(extra).min(count)..(end + extra).min(count)
    }
}

fn detail_cover_layout(g: Geometry, artist: bool, scroll: i32) -> (i32, i32) {
    let size = if artist {
        let previous = ((g.right - g.main) * 3 / 10).clamp(155, 288);
        (previous * 88 + 50) / 100
    } else {
        detail_cover_size(g)
    };
    // Keep the compact default at ordinary sizes. On a wide window the
    // grid can have a larger square than the old fixed 188 px detail cover.
    // Grow just the hero enough to land larger, leaving room for song rows.
    let columns = if artist { 6 } else { 5 };
    let grid_edge = ((g.right - g.main - (columns - 1) * 24) / columns).max(26);
    let y_limit = (g.height - (TOP + 9) - 28 - 64 - 25 - 3 * ROW).max(size);
    let x_limit = (g.right - g.main - 282).max(size);
    let responsive = (grid_edge + (grid_edge / 5).max(22))
        .min(y_limit)
        .min(x_limit);
    (size.max(responsive), TOP + 9 - scroll)
}

pub(super) fn arriving_art_frame(state: &Visual, artist: bool) -> cover_motion::Frame {
    art_frame(state, artist, 0)
}

fn art_frame(state: &Visual, artist: bool, scroll: i32) -> cover_motion::Frame {
    let (edge, top) = detail_cover_layout(state.layout, artist, scroll);
    let x = state.layout.main;
    let p = |n| n * state.dpi / 96;
    cover_motion::Frame {
        edges: [p(x), p(top), p(x + edge), p(top + edge)],
        diameter: p(22),
    }
}

pub(super) fn departing_art(state: &Visual) -> Option<(cover_motion::Frame, Option<Cover>)> {
    let detail = active_detail(state)?;
    if detail.compact.is_some() || state.layout.lyrics {
        return None;
    }
    let frame = art_frame(state, detail.albums.is_some(), detail.scroll);
    let art = detail
        .cover
        .as_ref()
        .or_else(|| state.covers.get(&detail.art_id).map(|(_, cover)| cover));
    Some((frame, art.cloned()))
}

pub(super) fn library_navigation(state: &Visual) -> bool {
    matches!(state.view, View::Library | View::Local | View::Favorites)
        || (state.view == View::Online && state.library_feed.is_some())
}

fn active_detail(state: &Visual) -> Option<&Detail> {
    state
        .detail
        .as_ref()
        .filter(|_| state.view == View::Online)
        .or_else(|| {
            state
                .song_list
                .as_ref()
                .filter(|detail| detail.compact == Some(state.view))
        })
}

fn active_detail_mut(state: &mut Visual) -> Option<&mut Detail> {
    if state.view == View::Online && state.detail.is_some() {
        state.detail.as_mut()
    } else {
        state
            .song_list
            .as_mut()
            .filter(|detail| detail.compact == Some(state.view))
    }
}

pub(super) fn frosted_cover(state: &Visual) -> Option<&Cover> {
    let detail = active_detail(state)?;
    if detail.compact.is_some() {
        return None;
    }
    detail
        .cover
        .as_ref()
        .or_else(|| state.covers.get(&detail.art_id).map(|(_, cover)| cover))
}

pub(super) fn detail_visible(state: &Visual) -> bool {
    !state.layout.lyrics && active_detail(state).is_some()
}

pub(super) fn compact_visible(state: &Visual) -> bool {
    !state.layout.lyrics && active_detail(state).is_some_and(|detail| detail.compact.is_some())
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
    pub unsafe fn begin_detail(&self, title: &str, art_id: u64, artist: bool) {
        let info = music::Collection::from_payload(&serde_json::Value::Null, title, Vec::new());
        self.show_detail(info, art_id, &[], DetailPhase::Loading, artist);
    }

    pub unsafe fn fail_detail(&self, message: String) {
        VISUAL.with_borrow_mut(|state| {
            if let Some(detail) = &mut state.detail {
                detail.phase = DetailPhase::Failed(message);
            }
        });
        if self.detail_open() {
            self.invalidate_detail();
        }
    }

    pub unsafe fn set_detail(
        &self,
        info: music::Collection,
        art_id: u64,
        tracks: &[Track],
        artist: bool,
    ) {
        self.show_detail(info, art_id, tracks, DetailPhase::Ready, artist);
    }

    unsafe fn show_detail(
        &self,
        info: music::Collection,
        art_id: u64,
        tracks: &[Track],
        phase: DetailPhase,
        artist: bool,
    ) {
        VISUAL.with_borrow_mut(|state| {
            state.detail = Some(Detail {
                phase,
                compact: None,
                info,
                art_id,
                tracks: tracks.to_vec(),
                cover: None,
                thumbnails: HashMap::new(),
                albums: artist.then(|| ArtistAlbums {
                    cards: Vec::new(),
                    status: ArtistAlbumState::Loading,
                    covers: HashMap::new(),
                    hover: None,
                }),
                liked: HashSet::new(),
                empty: "歌单中暂无歌曲".to_owned(),
                selected: None,
                scroll: 0,
                hover: None,
            });
        });
        if self.detail_open() {
            self.layout();
        }
    }

    pub unsafe fn song_list<'a>(
        &self,
        view: View,
        title: &str,
        empty: &str,
        selected: Option<usize>,
        feed: Option<Feed>,
        tracks: impl Iterator<Item = &'a Track> + Clone,
    ) {
        VISUAL.with_borrow_mut(|state| {
            state.library_feed = feed.filter(|feed| matches!(feed, Feed::Cloud | Feed::Recent));
            let compact = matches!(view, View::Local | View::Favorites | View::Queue)
                || (view == View::Online
                    && state.detail.is_none()
                    && (matches!(
                        feed,
                        Some(Feed::Cloud | Feed::Recent | Feed::Daily | Feed::Radio)
                    ) || (tracks.clone().next().is_some()
                        && tracks.clone().all(|track| {
                            matches!(
                                track.origin,
                                Origin::Local(_) | Origin::NetEase(_) | Origin::Authorized(_)
                            )
                        }))));
            if !compact {
                state.song_list = None;
                return;
            }
            let detail = if let Some(detail) = state
                .song_list
                .as_mut()
                .filter(|detail| detail.compact == Some(view) && detail.info.title == title)
            {
                detail
            } else {
                state.song_list.insert(Detail {
                    phase: DetailPhase::Ready,
                    compact: Some(view),
                    info: music::Collection::from_payload(
                        &serde_json::Value::Null,
                        title,
                        Vec::new(),
                    ),
                    art_id: 0,
                    tracks: Vec::new(),
                    cover: None,
                    thumbnails: HashMap::new(),
                    albums: None,
                    liked: HashSet::new(),
                    empty: empty.to_owned(),
                    selected: None,
                    scroll: 0,
                    hover: None,
                })
            };
            detail.tracks.clear();
            detail.tracks.extend(tracks.cloned());
            detail.empty.clear();
            detail.empty.push_str(empty);
            detail.selected = selected;
            detail.hover = None;
        });
    }

    pub unsafe fn close_detail(&self) {
        if VISUAL.with_borrow_mut(|state| state.detail.take().is_some()) {
            self.layout();
        }
    }

    pub fn detail_open(&self) -> bool {
        VISUAL.with_borrow(detail_visible)
    }

    pub(super) unsafe fn layout_detail(&self, batch: Option<&RefCell<ChildBatch>>) {
        let pos = VISUAL.with_borrow_mut(|state| {
            if !detail_visible(state) {
                return None;
            }
            let g = state.layout;
            let library = library_navigation(state);
            let dpi = state.dpi;
            let detail = active_detail_mut(state)?;
            let page = DetailLayout::new(g, detail, library);
            detail.scroll = detail.scroll.min(page.limit);
            if detail.compact.is_some() || !matches!(detail.phase, DetailPhase::Ready) {
                return None;
            }
            let page = DetailLayout::new(g, detail, library);
            (page.actions_y >= TOP && page.actions_y + 40 <= g.footer - 25).then_some((
                page.info_x,
                page.actions_y,
                dpi,
                !detail.tracks.is_empty(),
                detail.albums.is_some(),
            ))
        });
        for (id, offset, width) in [
            (DETAIL_PLAY, 0, 92),
            (DETAIL_MENU, 108, 40),
            (DETAIL_ALBUMS, 163, 87),
        ] {
            let button = self.button(id);
            if let Some((x, y, dpi, can_play, _)) = pos.filter(|p| id != DETAIL_ALBUMS || p.4) {
                let px = |n| n * dpi / 96;
                if let Some(batch) = batch {
                    let mut batch = batch.borrow_mut();
                    batch.position(button, [px(x + offset), px(y), px(width), px(40)]);
                    batch.show(button, true);
                } else {
                    SetWindowPos(
                        button,
                        null_mut(),
                        px(x + offset),
                        px(y),
                        px(width),
                        px(40),
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS | SWP_SHOWWINDOW,
                    );
                }
                let enabled = id != DETAIL_PLAY || can_play;
                if (IsWindowEnabled(button) != 0) != enabled {
                    EnableWindow(button, i32::from(enabled));
                }
            } else if let Some(batch) = batch {
                batch.borrow_mut().show(button, false);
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
            let library = library_navigation(state);
            if let Some(detail) = active_detail_mut(state) {
                detail.scroll =
                    (detail.scroll + delta).clamp(0, DetailLayout::new(g, detail, library).limit);
                detail.hover = None;
                if let Some(albums) = &mut detail.albums {
                    albums.hover = None;
                }
            }
        });
        self.layout_detail(None);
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
            for id in [DETAIL_PLAY, DETAIL_MENU, DETAIL_ALBUMS] {
                InvalidateRect(self.button(id), null(), 0);
            }
        }
    }

    pub(super) fn release_detail(state: &mut Visual) {
        for detail in state.detail.iter_mut().chain(state.song_list.iter_mut()) {
            detail.cover = None;
            detail.thumbnails = HashMap::new();
            if let Some(albums) = &mut detail.albums {
                albums.covers = HashMap::new();
                albums.hover = None;
            }
        }
    }

    pub fn detail_image_jobs(&self) -> Vec<(String, u32)> {
        VISUAL.with_borrow(|state| {
            let Some(detail) = active_detail(state).filter(|_| detail_visible(state)) else {
                return Vec::new();
            };
            let g = state.layout;
            let page = DetailLayout::new(g, detail, library_navigation(state));
            let mut jobs = Vec::new();
            let mut seen = HashSet::new();
            for preload in [0, 1] {
                for index in page.visible(g, detail.tracks.len(), preload * 3) {
                    if let Some(url) = &detail.tracks[index].art
                        && !detail.thumbnails.contains_key(url)
                        && seen.insert((url.as_str(), SONG_ART_SIZE))
                    {
                        jobs.push((url.clone(), SONG_ART_SIZE));
                    }
                }
                if let Some((grid, albums)) = page.albums.zip(detail.albums.as_ref()) {
                    for index in grid.visible(g, preload as i32) {
                        if let Some(url) = &albums.cards[index].art
                            && !albums.covers.contains_key(url)
                            && seen.insert((url.as_str(), ALBUM_ART_SIZE))
                        {
                            jobs.push((url.clone(), ALBUM_ART_SIZE));
                        }
                    }
                }
            }
            jobs
        })
    }

    pub unsafe fn detail_thumbnail(&self, (url, size): (String, u32), cover: Option<Cover>) {
        VISUAL.with_borrow_mut(|state| {
            let g = state.layout;
            let library = library_navigation(state);
            let Some(detail) = active_detail_mut(state) else {
                return;
            };
            let page = DetailLayout::new(g, detail, library);
            if size == ALBUM_ART_SIZE {
                if let Some((grid, albums)) = page.albums.zip(detail.albums.as_mut()) {
                    albums.covers.insert(url, cover);
                    if albums.covers.len() > 42 {
                        let retained = grid
                            .visible(g, 2)
                            .filter_map(|index| albums.cards[index].art.as_deref())
                            .collect::<HashSet<_>>();
                        albums
                            .covers
                            .retain(|url, _| retained.contains(url.as_str()));
                    }
                }
                return;
            }
            detail.thumbnails.insert(url, cover);
            if detail.thumbnails.len() > 84 {
                let retained = page
                    .visible(g, detail.tracks.len(), 7)
                    .filter_map(|row| detail.tracks[row].art.as_deref())
                    .collect::<HashSet<_>>();
                detail
                    .thumbnails
                    .retain(|url, _| retained.contains(url.as_str()));
            }
        });
        if self.detail_open() {
            self.invalidate_detail();
        }
    }

    pub unsafe fn append_artist_albums(&self, cards: Vec<covers::Tile>, status: ArtistAlbumState) {
        VISUAL.with_borrow_mut(|state| {
            if let Some(albums) = state
                .detail
                .as_mut()
                .and_then(|detail| detail.albums.as_mut())
            {
                albums.cards.extend(cards);
                albums.status = status;
            }
        });
        if self.detail_open() {
            self.invalidate_detail();
        }
    }

    pub unsafe fn reveal_artist_albums(&self) {
        let offset = VISUAL.with_borrow(|state| {
            let detail = state.detail.as_ref()?;
            Some(
                DetailLayout::new(state.layout, detail, false)
                    .albums?
                    .heading
                    - TOP,
            )
        });
        if let Some(offset) = offset {
            self.offset_detail(offset);
        }
    }

    pub unsafe fn append_detail(&self, tracks: &[Track]) {
        if tracks.is_empty() {
            return;
        }
        let count = VISUAL.with_borrow_mut(|state| {
            let detail = state.detail.as_mut()?;
            detail.tracks.extend_from_slice(tracks);
            if state.view != View::Online {
                return None;
            }
            state.count = detail.tracks.len();
            Some(state.count)
        });
        if let Some(count) = count {
            ROWS.with_borrow_mut(|rows| rows.extend(tracks.iter().map(Row::new)));
            SendMessageW(self.list, LVM_SETITEMCOUNT, count, 0);
            self.layout_detail(None);
            self.invalidate_detail();
        }
    }

    pub fn detail_scroll(&self) -> i32 {
        VISUAL.with_borrow(|state| state.detail.as_ref().map_or(0, |detail| detail.scroll))
    }

    pub unsafe fn restore_detail_scroll(&self, scroll: i32) -> bool {
        let current = self.detail_scroll();
        if current != scroll {
            self.offset_detail(scroll - current);
        }
        self.detail_scroll() == scroll
    }

    pub unsafe fn detail_likes(&self, favorites: HashSet<Origin>) {
        let changed = VISUAL.with_borrow_mut(|state| {
            let Some(detail) = active_detail_mut(state) else {
                return false;
            };
            if favorites == detail.liked {
                return false;
            }
            detail.liked = favorites;
            true
        });
        if changed && self.detail_open() {
            self.invalidate_detail();
        }
    }

    pub(super) fn detail_selected(state: &Visual) -> Option<usize> {
        active_detail(state).and_then(|d| d.selected)
    }

    pub fn detail_hit(&self, lp: LPARAM) -> Option<DetailHit> {
        VISUAL.with_borrow(|state| detail_hit(state, mouse(state, lp)))
    }

    pub unsafe fn detail_link(&self, lp: LPARAM) -> Option<(Origin, String)> {
        VISUAL.with_borrow(|state| {
            let point = mouse(state, lp);
            let detail = active_detail(state)?;
            if let Some(index) = album_hit(state, point) {
                let card = &detail.albums.as_ref()?.cards[index];
                return Some((Origin::Album(card.id), card.title.clone()));
            }
            let hit = detail_hit(state, point)?;
            let g = state.layout;
            let y =
                DetailLayout::new(g, detail, library_navigation(state)).rows + hit.row as i32 * ROW;
            let (artist, album) = detail_links(state, y);
            track_metadata_link(
                self.window,
                point,
                &detail.tracks[hit.row],
                artist,
                album,
                state,
            )
        })
    }

    pub unsafe fn select_index(&self, row: usize) {
        let changed = VISUAL.with_borrow_mut(|state| {
            if let Some(detail) = active_detail_mut(state).filter(|d| row < d.tracks.len()) {
                return detail.selected.replace(row) != Some(row);
            }
            false
        });
        if changed {
            self.invalidate_detail();
        }
    }

    pub unsafe fn move_detail_selection(&self, delta: isize) {
        let row = VISUAL.with_borrow(|state| {
            let detail = active_detail(state)?;
            let end = detail.tracks.len().checked_sub(1)?;
            Some(
                detail
                    .selected
                    .map_or(0, |row| row.saturating_add_signed(delta))
                    .min(end),
            )
        });
        if let Some(row) = row {
            self.scroll_song_row(row, false);
        }
    }

    pub unsafe fn reveal_song_row(&self, row: usize) {
        self.scroll_song_row(row, true);
    }

    unsafe fn scroll_song_row(&self, row: usize, center: bool) {
        let position = VISUAL.with_borrow(|state| {
            let detail = active_detail(state)?;
            if row >= detail.tracks.len() {
                return None;
            }
            let g = state.layout;
            let page = DetailLayout::new(g, detail, library_navigation(state));
            let top = page.rows + row as i32 * ROW;
            let bottom = g.footer - 25;
            let movement = if top >= page.top && top + ROW <= bottom {
                0
            } else if center {
                top - (page.top + (bottom - page.top - ROW).max(0) / 2)
            } else if top < page.top {
                top - page.top
            } else {
                top + ROW - bottom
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

    pub unsafe fn detail_menu(&self, labels: &[&'static str]) {
        const ICONS: [&str; 4] = ["\u{e93c}", "\u{eb51}", "\u{e8d9}", "\u{e946}"];
        let items = labels
            .iter()
            .copied()
            .zip(ICONS)
            .enumerate()
            .map(|(index, (label, icon))| {
                account_menu::Item::new(POPUP_DETAIL_FIRST + index as i32, label, icon)
            })
            .collect();
        account_menu::open(
            self.window,
            self.button(DETAIL_MENU),
            "歌单选项",
            211,
            items,
        );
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

    pub fn lyrics_fullscreen(&self) -> bool {
        self.fullscreen.is_some()
    }

    pub unsafe fn toggle_lyrics_fullscreen(&mut self) {
        let hwnd = self.window;
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if let Some((frame, placement)) = self.fullscreen.take() {
            SetWindowLongW(
                hwnd,
                GWL_STYLE,
                ((style & !WS_OVERLAPPEDWINDOW) | frame) as i32,
            );
            SetWindowPlacement(hwnd, &placement);
            SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        } else if self.lyrics_open() {
            let mut monitor = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..zeroed()
            };
            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..zeroed()
            };
            if GetMonitorInfoW(
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            ) == 0
                || GetWindowPlacement(hwnd, &mut placement) == 0
            {
                return;
            }
            self.fullscreen = Some((style & WS_OVERLAPPEDWINDOW, placement));
            if IsZoomed(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetWindowLongW(
                hwnd,
                GWL_STYLE,
                (style & !(WS_OVERLAPPEDWINDOW | WS_MAXIMIZE)) as i32,
            );
            let rect = monitor.rcMonitor;
            SetWindowPos(
                hwnd,
                HWND_TOP,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
            );
        } else {
            return;
        }
        self.scale();
        self.layout();
    }

    pub unsafe fn fit_fullscreen(&self) {
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..zeroed()
        };
        if GetMonitorInfoW(
            MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        ) != 0
        {
            let rect = monitor.rcMonitor;
            SetWindowPos(
                self.window,
                null_mut(),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOCOPYBITS,
            );
        }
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
        let previous = VISUAL.with_borrow_mut(|state| {
            let before = lyric_anchor(state)?;
            let delta = state.lyric_wheel + delta;
            let notches = (delta / WHEEL_DELTA as i32).clamp(-7, 7);
            state.lyric_wheel = delta % WHEEL_DELTA as i32;
            if notches == 0 {
                return None;
            }
            state.lyric_scroll = Some(
                before
                    .saturating_add_signed((-notches * 3) as isize)
                    .min(state.lyrics.len() - 1),
            );
            state.lyric_hover = None;
            Some(before)
        });
        if previous.is_some() {
            animate_lyric_anchor(self.window, previous, Duration::from_millis(255));
            SetTimer(self.window, LYRICS_FOLLOW_TIMER, 4000, None);
            self.invalidate_lyrics_column();
        }
    }

    pub unsafe fn follow_lyrics(&self) {
        KillTimer(self.window, LYRICS_FOLLOW_TIMER);
        let previous = VISUAL.with_borrow_mut(|state| {
            let before = lyric_anchor(state);
            state.lyric_scroll = None;
            state.lyric_wheel = 0;
            state.lyric_hover = None;
            before
        });
        animate_lyric_anchor(self.window, previous, Duration::from_millis(340));
        self.invalidate_lyrics_column();
    }

    pub unsafe fn reset_lyric_follow(&self) {
        KillTimer(self.window, LYRICS_FOLLOW_TIMER);
        VISUAL.with_borrow_mut(|state| {
            state.lyric_scroll = None;
            state.lyric_wheel = 0;
            state.lyric_hover = None;
        });
        lyric_follow::settle(self.window);
        if self.show_lyrics {
            self.invalidate_lyrics_column();
        }
    }

    pub unsafe fn lyric_hit(&self, lp: LPARAM) -> Option<u64> {
        VISUAL.with_borrow(|state| {
            state
                .lyrics
                .get(lyric_hit(self.window, state, mouse(state, lp))?)
                .map(|line| line.milliseconds)
        })
    }

    pub unsafe fn hover_page(&self, lp: LPARAM) {
        // Measuring uncached lyrics may look up CJK fonts in VISUAL. Finish hit
        // testing before taking the mutable borrow for the hover state.
        let (hit, album, lyric) = VISUAL.with_borrow(|state| {
            let point = mouse(state, lp);
            if state.layout.lyrics {
                (lyric_hit(self.window, state, point), None, true)
            } else {
                (
                    detail_hit(state, point).map(|hit| hit.row),
                    album_hit(state, point),
                    false,
                )
            }
        });
        let changed = VISUAL.with_borrow_mut(|state| {
            if lyric {
                std::mem::replace(&mut state.lyric_hover, hit) != hit
            } else if let Some(detail) = active_detail_mut(state) {
                let old = std::mem::replace(&mut detail.hover, hit);
                let album_changed = detail
                    .albums
                    .as_mut()
                    .is_some_and(|section| std::mem::replace(&mut section.hover, album) != album);
                old != hit || album_changed
            } else {
                false
            }
        });
        if hit.is_some() || album.is_some() {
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
                active_detail_mut(state).is_some_and(|detail| {
                    let row = detail.hover.take().is_some();
                    let album = detail
                        .albums
                        .as_mut()
                        .is_some_and(|album| album.hover.take().is_some());
                    row || album
                }),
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
        invalidate_lyrics_column(self.window);
    }
}

pub(super) unsafe fn invalidate_lyrics_column(owner: HWND) {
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
    InvalidateRect(owner, &rect, 0);
}

fn album_hit(state: &Visual, point: (i32, i32)) -> Option<usize> {
    let detail = state.detail.as_ref().filter(|_| detail_visible(state))?;
    DetailLayout::new(state.layout, detail, false)
        .albums?
        .hit(state.layout, point)
}

fn detail_hit(state: &Visual, (x, y): (i32, i32)) -> Option<DetailHit> {
    let detail = active_detail(state)?;
    let g = state.layout;
    let page = DetailLayout::new(g, detail, library_navigation(state));
    if !detail_visible(state)
        || !(g.main..g.right).contains(&x)
        || !(page.rows.max(page.top)..g.footer - 25).contains(&y)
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

fn detail_links(state: &Visual, y: i32) -> (RECT, RECT) {
    let g = state.layout;
    let name_x = g.main + 75;
    let album_x = g.main + (g.right - g.main) * 47 / 100;
    (
        page_rect(state, name_x, y + 36, album_x - name_x - 18, 20),
        page_rect(state, album_x, y + 14, g.right - 116 - album_x, 36),
    )
}

pub(super) unsafe fn paint_detail(hdc: HDC, state: &Visual, show_art: bool) {
    let Some(detail) = active_detail(state) else {
        return;
    };
    let g = state.layout;
    let page = DetailLayout::new(g, detail, library_navigation(state));
    let p = |px| px * state.dpi / 96;
    let rect = |x, y, w, h| page_rect(state, x, y, w, h);
    if detail.compact.is_some() {
        text(
            hdc,
            &state.title,
            rect(g.main, 78, g.right - g.main - 184, 48),
            state.large,
            TEXT,
            0,
        );
    }
    let saved = SaveDC(hdc);
    IntersectClipRect(
        hdc,
        p(g.main - 14),
        p(page.top),
        p(g.right + 6),
        p(g.footer - 25),
    );
    if detail.compact.is_none() {
        if show_art {
            let art = rect(g.main, page.intro, page.cover, page.cover);
            if let Some(cover) = detail
                .cover
                .as_ref()
                .or_else(|| state.covers.get(&detail.art_id).map(|(_, cover)| cover))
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
        }
        let remaining = g.right - page.info_x;
        let artist = detail.albums.is_some();
        let y = page.intro + if artist { (page.cover / 5).min(40) } else { 6 };
        let (title_h, owner_offset, count_offset, description_offset) = if artist {
            (46, 56, 80, 105)
        } else {
            (36, 39, 63, 85)
        };
        text(
            hdc,
            &detail.info.title,
            rect(page.info_x, y, remaining, title_h),
            state.large,
            TEXT,
            0,
        );
        let status = match &detail.phase {
            DetailPhase::Loading => Some("正在加载歌曲…"),
            DetailPhase::Failed(message) => Some(message.as_str()),
            DetailPhase::Ready => None,
        };
        if let Some(status) = status {
            text(
                hdc,
                status,
                rect(page.info_x, y + owner_offset, remaining, 29),
                state.font,
                MUTED,
                0,
            );
            RestoreDC(hdc, saved);
            return;
        }
        text(
            hdc,
            &detail.info.creator,
            rect(page.info_x, y + owner_offset, remaining, 23),
            state.bold,
            TEXT,
            0,
        );
        let shown = detail.tracks.len();
        let count = if shown < detail.info.total {
            format!("已加载 {shown} / {} 首歌", detail.info.total)
        } else {
            format!("{shown} 首歌")
        };
        let subtitle = if detail.info.updated.is_empty() {
            count
        } else {
            format!("最后更新于 {} · {count}", detail.info.updated)
        };
        text(
            hdc,
            &subtitle,
            rect(page.info_x, y + count_offset, remaining, 22),
            state.font,
            MUTED,
            0,
        );
        if page.actions_y > y + description_offset + 22 {
            let description = detail.info.description.lines().next().unwrap_or("");
            text(
                hdc,
                description,
                rect(page.info_x, y + description_offset, remaining, 22),
                state.font,
                MUTED,
                0,
            );
        }
        if detail.tracks.is_empty() {
            text(
                hdc,
                &detail.empty,
                rect(g.main, page.rows, remaining, 32),
                state.font,
                MUTED,
                0,
            );
        }
    } else if detail.tracks.is_empty() {
        let message = if state.status.starts_with("正在请求") {
            &state.status
        } else {
            &detail.empty
        };
        text(
            hdc,
            message,
            rect(g.main, page.top + 20, g.right - g.main, 34),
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
        if let Some(cover) = track
            .art
            .as_ref()
            .and_then(|url| detail.thumbnails.get(url))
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
        let (artist_rect, album_rect) = detail_links(state, y);
        let hovered = detail.hover == Some(index);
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
        let liked = detail.liked.contains(&track.origin);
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
    if let Some((grid, albums)) = page.albums.zip(detail.albums.as_ref()) {
        paint_artist_albums(hdc, state, grid, albums);
    }
    if page.limit > 0 {
        let viewport = (g.footer - page.top - 25).max(16);
        let thumb = (i64::from(viewport).pow(2) / i64::from(viewport + page.limit)).max(16) as i32;
        let y = page.top
            + (i64::from(viewport - thumb) * i64::from(detail.scroll) / i64::from(page.limit))
                as i32;
        rounded(hdc, rect(g.right + 1, y, 5, thumb), p(5), BORDER);
    }
    RestoreDC(hdc, saved);
}

unsafe fn paint_artist_albums(hdc: HDC, state: &Visual, grid: AlbumGrid, albums: &ArtistAlbums) {
    let g = state.layout;
    let p = |n| n * state.dpi / 96;
    let rect = |x, y, w, h| page_rect(state, x, y, w, h);
    if grid.heading >= g.footer - 25 || grid.bottom() <= TOP {
        return;
    }
    text(
        hdc,
        "专辑",
        rect(g.main, grid.heading, g.right - g.main, 35),
        state.large,
        TEXT,
        0,
    );
    if !albums.cards.is_empty() {
        text(
            hdc,
            &format!("{} 张", albums.cards.len()),
            rect(g.main + 72, grid.heading + 3, 86, 32),
            state.font,
            MUTED,
            0,
        );
    }
    if albums.cards.is_empty() || albums.status == ArtistAlbumState::Failed {
        let status = match albums.status {
            ArtistAlbumState::Loading => "正在加载专辑…",
            ArtistAlbumState::Ready => "暂无专辑",
            ArtistAlbumState::Failed => "专辑加载失败",
        };
        let y = if albums.cards.is_empty() {
            grid.cards_y
        } else {
            grid.bottom() - 21
        };
        text(
            hdc,
            status,
            rect(g.main, y, g.right - g.main, 24),
            state.font,
            MUTED,
            0,
        );
    }
    for index in grid.visible(g, 0) {
        let card = &albums.cards[index];
        let (x, y) = grid.position(g, index);
        let image = rect(x, y, grid.width, grid.width);
        let clicked = albums.hover == Some(index);
        if let Some(cover) = card
            .art
            .as_ref()
            .and_then(|url| albums.covers.get(url))
            .and_then(Option::as_ref)
        {
            cover_image(hdc, cover, image, p(16));
        } else {
            rounded(hdc, image, p(16), CONTROL);
            draw_mark(
                hdc,
                x + grid.width / 2,
                y + grid.width / 2,
                24,
                state.dpi,
                "\u{e8d6}",
                MUTED,
            );
        }
        text(
            hdc,
            &card.title,
            rect(x, y + grid.width + 7, grid.width, 24),
            state.bold,
            if clicked { PINK } else { TEXT },
            0,
        );
        text(
            hdc,
            &card.caption,
            rect(x, y + grid.width + 31, grid.width, 18),
            state.small,
            MUTED,
            0,
        );
    }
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
        let compact = g.width < 1250;
        let target = g.width * if compact { 33 } else { 36 } / 100;
        let (artwork, artwork_y) = visual_metrics::lyrics_artwork(g.height, target);
        let artwork_x = (g.width * if compact { 27 } else { 31 } / 100 - artwork / 2).max(32);
        let lyrics_x = g.width * if compact { 49 } else { 56 } / 100;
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

#[derive(Default)]
pub(super) struct LyricCache {
    size: (i32, i32),
    rows: HashMap<usize, LyricRow>,
    line_height: i32,
}

impl LyricCache {
    pub fn clear(&mut self) {
        self.rows.clear();
        self.line_height = 0;
    }

    unsafe fn measure(&mut self, hdc: HDC, state: &Visual) {
        let column = LyricsLayout::new(state.layout);
        let width = ((column.lyrics_w - 10) * state.dpi / 96).max(1);
        let size = (width, state.dpi);
        if self.size != size {
            self.clear();
            self.size = size;
        }
        if self.line_height == 0 {
            self.line_height = wrapped_height(hdc, "あ", state.large, width).max(1);
        }
    }

    unsafe fn row(&mut self, hdc: HDC, state: &Visual, index: usize) -> &LyricRow {
        self.rows
            .entry(index)
            .or_insert_with(|| layout_lyric_row(hdc, state, &state.lyrics[index], self.size.0))
    }

    unsafe fn resting_top(&mut self, hdc: HDC, state: &Visual, index: usize) -> i32 {
        let base_height = self.line_height;
        let row = self.row(hdc, state, index);
        let focus = if let Some(ruby) = &row.ruby {
            ruby.reading_height + ruby.text_height / 2
        } else {
            row.blocks[0] + base_height.min(row.blocks[1]) / 2
        };
        lyric_follow::curve::resting_top(
            52 * state.dpi / 96,
            state.layout.height * state.dpi / 96,
            base_height + row_gap(state),
            focus,
        )
    }
}

struct RubyCell {
    x: i32,
    row: i32,
    width: i32,
}

struct RubyLayout {
    cells: Vec<RubyCell>,
    text_height: i32,
    reading_height: i32,
    rows: i32,
}

struct LyricRow {
    blocks: [i32; 3],
    ruby: Option<RubyLayout>,
    gap: i32,
}

impl LyricRow {
    fn height(&self) -> i32 {
        self.blocks.iter().sum::<i32>() + self.gap
    }
}

fn lyric_reading<'a>(state: &Visual, line: &'a LyricLine) -> &'a str {
    if !line.japanese {
        return if state.other_lyric_reading {
            &line.reading
        } else {
            ""
        };
    }
    match state.lyric_reading {
        LyricReading::Off => "",
        LyricReading::Kana => &line.kana,
        LyricReading::Romaji => &line.reading,
    }
}

fn span_reading(span: &music::LyricReadingSpan, reading: LyricReading) -> &str {
    match reading {
        LyricReading::Kana => &span.kana,
        LyricReading::Romaji => &span.romaji,
        LyricReading::Off => "",
    }
}

const WRAP_LYRIC: u32 = DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX;

unsafe fn wrapped_height(hdc: HDC, value: &str, font: HFONT, width: i32) -> i32 {
    if value.is_empty() {
        return 0;
    }
    let old = SelectObject(hdc, text_font(value, font));
    let contents = wide(value);
    let mut rect = RECT {
        right: width,
        ..Default::default()
    };
    DrawTextW(
        hdc,
        contents.as_ptr(),
        -1,
        &mut rect,
        WRAP_LYRIC | DT_CALCRECT,
    );
    SelectObject(hdc, old);
    rect.bottom
}

unsafe fn lyric_text(hdc: HDC, value: &str, mut rect: RECT, font: HFONT, color: u32, flags: u32) {
    if value.is_empty() || rect.bottom <= rect.top {
        return;
    }
    let old = SelectObject(hdc, text_font(value, font));
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, color);
    let contents = wide(value);
    DrawTextW(hdc, contents.as_ptr(), -1, &mut rect, DT_NOPREFIX | flags);
    SelectObject(hdc, old);
}

unsafe fn ruby_layout(
    hdc: HDC,
    state: &Visual,
    line: &LyricLine,
    width: i32,
) -> Option<RubyLayout> {
    let mut x = 0;
    let mut row = 0;
    let mut cells = Vec::with_capacity(line.spans.len());
    for span in &line.spans {
        let annotation = span_reading(span, state.lyric_reading);
        let w = measure(hdc, &span.text, state.large).max(measure(hdc, annotation, state.font));
        if w > width {
            return None;
        }
        if x + w > width {
            row += 1;
            x = 0;
        }
        cells.push(RubyCell { x, row, width: w });
        x += w;
    }
    Some(RubyLayout {
        cells,
        text_height: wrapped_height(hdc, "あ", state.large, width),
        reading_height: wrapped_height(hdc, "あ", state.font, width) + (state.dpi / 48).max(1),
        rows: row + 1,
    })
}

fn row_gap(state: &Visual) -> i32 {
    (17 * state.dpi / 96).max(1)
}

unsafe fn layout_lyric_row(hdc: HDC, state: &Visual, line: &LyricLine, width: i32) -> LyricRow {
    let reading = lyric_reading(state, line);
    let ruby = if !reading.is_empty() && !line.spans.is_empty() {
        ruby_layout(hdc, state, line, width)
    } else {
        None
    };
    let gap = row_gap(state);
    let translation = if state.lyric_translation {
        wrapped_height(hdc, &line.translation, state.bold, width)
    } else {
        0
    };
    let blocks = if let Some(ruby) = &ruby {
        [
            0,
            ruby.rows * (ruby.text_height + ruby.reading_height),
            translation,
        ]
    } else {
        [
            wrapped_height(hdc, reading, state.font, width),
            wrapped_height(hdc, &line.text, state.large, width),
            translation,
        ]
    };
    LyricRow {
        blocks,
        ruby,
        gap: if line.text.is_empty() && translation == 0 {
            gap * 2
        } else {
            gap
        },
    }
}

pub(super) fn lyric_anchor(state: &Visual) -> Option<usize> {
    (!state.lyrics.is_empty()).then(|| {
        state
            .lyric_scroll
            .or(state.lyric_active)
            .unwrap_or(0)
            .min(state.lyrics.len() - 1)
    })
}

pub(super) unsafe fn animate_lyric_anchor(
    owner: HWND,
    previous: Option<usize>,
    duration: Duration,
) {
    if !client_motion_enabled()
        || IsWindowVisible(owner) == 0
        || IsIconic(owner) != 0
        || lyrics_transition::running(owner)
    {
        lyric_follow::settle(owner);
        return;
    }
    let Some(previous) = previous else {
        lyric_follow::settle(owner);
        return;
    };
    let dc = GetDC(owner);
    if dc.is_null() {
        lyric_follow::settle(owner);
        return;
    }
    let move_to = VISUAL.with_borrow(|state| {
        if !state.layout.lyrics || previous >= state.lyrics.len() {
            return Some(None);
        }
        let Some(target) = lyric_anchor(state) else {
            return Some(None);
        };
        if target == previous {
            // Updating a highlighted line while manually scrolled shouldn't
            // interrupt the user's existing scroll or move the viewport.
            return None;
        }
        let mut cache = state.lyric_layout.borrow_mut();
        cache.measure(dc, state);
        let from = cache.resting_top(dc, state, previous);
        let to = cache.resting_top(dc, state, target);
        let height = (state.layout.height - 52) * state.dpi / 96;
        let pixels = lyric_follow::curve::rebase_offset(
            lyric_follow::offset(),
            from,
            to,
            previous,
            target,
            height,
            |i| cache.row(dc, state, i).height(),
        );
        Some(pixels.map(|pixels| {
            (
                pixels,
                SIZE {
                    cx: cache.size.0,
                    cy: height,
                },
            )
        }))
    });
    ReleaseDC(owner, dc);
    match move_to {
        Some(Some((pixels, size))) => lyric_follow::start(owner, pixels, size, duration),
        Some(None) => lyric_follow::settle(owner),
        None => (),
    }
}

unsafe fn lyric_rows(hdc: HDC, state: &Visual, cache: &mut LyricCache) -> Vec<(usize, i32)> {
    let Some(anchor) = lyric_anchor(state) else {
        return Vec::new();
    };
    let p = |n| n * state.dpi / 96;
    cache.measure(hdc, state);
    let mut y = cache.resting_top(hdc, state, anchor) + lyric_follow::offset();
    let mut start = anchor;
    let top = p(52);
    let bottom = p(state.layout.height);
    while start > 0 && y > top {
        start -= 1;
        y -= cache.row(hdc, state, start).height();
    }
    let mut rows = Vec::new();
    for index in start..state.lyrics.len() {
        let h = cache.row(hdc, state, index).height();
        if y + h > top && y < bottom {
            rows.push((index, y));
        }
        y += h;
        if y >= bottom {
            break;
        }
    }
    rows
}

unsafe fn lyric_hit(hwnd: HWND, state: &Visual, (x, y): (i32, i32)) -> Option<usize> {
    let column = LyricsLayout::new(state.layout);
    if !(column.lyrics_x - 10..column.lyrics_x + column.lyrics_w).contains(&x) || y < 52 {
        return None;
    }
    let dc = GetDC(hwnd);
    if dc.is_null() {
        return None;
    }
    let mut cache = state.lyric_layout.borrow_mut();
    let rows = lyric_rows(dc, state, &mut cache);
    ReleaseDC(hwnd, dc);
    let y = y * state.dpi / 96;
    rows.into_iter().find_map(|(index, top)| {
        (top..top + cache.rows[&index].height())
            .contains(&y)
            .then_some(index)
    })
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
    let surface = lyrics_base(state);
    let with_image = frost_canvas::has_wallpaper();
    fill(hdc, &dirty, surface);
    if with_image {
        frost_canvas::paint(hdc, state, &dirty, POINT::default());
    }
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
    let highlight = rgb(255, 254, 253);
    let soft = if with_image {
        rgb(236, 236, 241)
    } else {
        rgb(218, 214, 222)
    };
    if dirty.left < p(lyrics_x - 12) {
        let metadata_y = geometry.metadata_y();
        let seek_y = geometry.seek_y();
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
            rect(x, seek_y, 34, 20),
            state.small,
            soft,
            0,
        );
        text(
            hdc,
            &state.duration,
            rect(x + size - 38, seek_y, 38, 20),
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
    }
    if dirty.right <= p(lyrics_x - 12) || dirty.bottom <= p(52) {
        return;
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
    let mut cache = state.lyric_layout.borrow_mut();
    let rows = lyric_rows(hdc, state, &mut cache);
    let left = p(lyrics_x + 5);
    let width = p(lyrics_w - 10);
    for (index, top) in rows {
        let line = &state.lyrics[index];
        let row = &cache.rows[&index];
        if state.lyric_hover == Some(index) {
            rounded(
                hdc,
                RECT {
                    left: p(lyrics_x - 6),
                    top: top - p(3),
                    right: left + width + p(6),
                    bottom: top + row.height() - p(5),
                },
                p(21),
                surface + rgb(18, 18, 18),
            );
        }
        let active =
            state.lyric_active == Some(index) || (state.lyric_active.is_none() && index == 0);
        let color = if active {
            highlight
        } else if with_image {
            rgb(222, 220, 228)
        } else {
            rgb(188, 182, 193)
        };
        if let Some(ruby) = &row.ruby {
            for (span, cell) in line.spans.iter().zip(&ruby.cells) {
                let top = top + cell.row * (ruby.reading_height + ruby.text_height);
                let x = left + cell.x;
                let bounds = RECT {
                    left: x,
                    top,
                    right: x + cell.width,
                    bottom: top + ruby.reading_height,
                };
                lyric_text(
                    hdc,
                    span_reading(span, state.lyric_reading),
                    bounds,
                    state.font,
                    color,
                    DT_SINGLELINE | DT_CENTER,
                );
                lyric_text(
                    hdc,
                    &span.text,
                    RECT {
                        top: bounds.bottom,
                        bottom: bounds.bottom + ruby.text_height,
                        ..bounds
                    },
                    state.large,
                    color,
                    DT_SINGLELINE | DT_CENTER,
                );
            }
        }
        let mut y = top;
        for (i, (value, font)) in [
            (lyric_reading(state, line), state.font),
            (line.text.as_str(), state.large),
            (line.translation.as_str(), state.bold),
        ]
        .into_iter()
        .enumerate()
        {
            let h = row.blocks[i];
            if h > 0 && (row.ruby.is_none() || i == 2) {
                lyric_text(
                    hdc,
                    value,
                    RECT {
                        left,
                        top: y,
                        right: left + width,
                        bottom: y + h,
                    },
                    font,
                    color,
                    WRAP_LYRIC,
                );
            }
            y += h;
        }
    }
    RestoreDC(hdc, clip);
}

#[cfg(test)]
mod lyric_tests {
    use super::*;

    #[test]
    fn measured_wrapping_ruby_and_translation_use_the_same_highlight_band() {
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            assert!(!dc.is_null());
            let font = GetStockObject(DEFAULT_GUI_FONT) as HFONT;
            for (dpi, width, height) in [(96, 1104, 690), (144, 1152, 750), (192, 1440, 910)] {
                let lyrics = (0..9)
                    .map(|i| LyricLine {
                        milliseconds: i * 3000,
                        text: (if i == 4 {
                            "風の先へ、小さな灯りが見える。"
                        } else {
                            "This wide sample tests several wrapped screen lines without clipping the highlight. "
                        })
                        .repeat(if i == 4 { 1 } else { 5 }),
                        translation: "这里是自行编写的多行翻译样例。".repeat(4),
                        reading: String::new(),
                        kana: if i == 4 { "かぜのさきへ".into() } else { String::new() },
                        japanese: i == 4,
                        spans: if i == 4 {
                            vec![music::LyricReadingSpan {
                                text: "風の先へ".into(),
                                kana: "かぜのさきへ".into(),
                                romaji: "kaze no saki e".into(),
                            }]
                        } else {
                            Vec::new()
                        },
                    })
                    .collect();
                let mut state = Visual {
                    dpi,
                    font,
                    large: font,
                    bold: font,
                    lyric_reading: LyricReading::Kana,
                    lyric_translation: true,
                    lyric_active: Some(4),
                    lyrics,
                    layout: Geometry {
                        width,
                        height,
                        main: 62,
                        right: width - 62,
                        footer: height - 64,
                        lyrics: true,
                    },
                    ..Visual::default()
                };
                let mut cache = LyricCache::default();
                let mut expected_targets = Vec::new();
                for active in [4, 5] {
                    state.lyric_active = Some(active);
                    for translated in [true, false] {
                        state.lyric_translation = translated;
                        cache.clear();
                        let rows = lyric_rows(dc, &state, &mut cache);
                        let top = rows
                            .iter()
                            .find_map(|&(id, y)| (id == active).then_some(y))
                            .unwrap();
                        let row = &cache.rows[&active];
                        assert_eq!(row.blocks[2] > 0, translated);
                        let center = row.ruby.as_ref().map_or(
                            row.blocks[0] + cache.line_height.min(row.blocks[1]) / 2,
                            |ruby| ruby.reading_height + ruby.text_height / 2,
                        );
                        let focus = top + center;
                        let expected = (state.layout.height * dpi / 96) / 2
                            - cache.line_height
                            - row_gap(&state);
                        assert_eq!(focus, expected);
                        expected_targets.push(focus);
                        assert!(rows.windows(2).all(|w| {
                            w[1].0 == w[0].0 + 1 && w[1].1 - w[0].1 == cache.rows[&w[0].0].height()
                        }));
                    }
                }
                assert!(expected_targets.windows(2).all(|w| w[0] == w[1]));
            }
            DeleteDC(dc);
        }
    }
}
