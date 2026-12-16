use super::*;

pub const KINDS: [SearchType; 4] = [
    SearchType::Song,
    SearchType::Artist,
    SearchType::Album,
    SearchType::Playlist,
];

pub fn slot(kind: SearchType) -> usize {
    match kind {
        SearchType::Song => 0,
        SearchType::Artist => 1,
        SearchType::Album => 2,
        SearchType::Playlist => 3,
        SearchType::Video => unreachable!("MV is outside global search"),
    }
}

pub fn title(kind: SearchType) -> &'static str {
    if kind == SearchType::Song {
        "单曲"
    } else {
        kind.label()
    }
}

#[derive(Clone, Default)]
pub enum Batch {
    #[default]
    Idle,
    Loading,
    Ready(Arc<[Track]>),
    Failed,
}

#[derive(Clone, Default)]
pub struct SearchState {
    pub generation: u64,
    pub term: String,
    pub tab: Option<SearchType>,
    pub results: [Batch; 4],
}

impl SearchState {
    pub fn tracks(&self, kind: SearchType) -> &[Track] {
        if let Batch::Ready(tracks) = &self.results[slot(kind)] {
            tracks
        } else {
            &[]
        }
    }

    pub fn visible_kinds(&self) -> &[SearchType] {
        if let Some(kind) = self.tab.as_ref() {
            std::slice::from_ref(kind)
        } else {
            &KINDS
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum SearchHit {
    Section(SearchType),
    Track(SearchType, usize, bool),
}

impl App {
    pub(super) unsafe fn submit_search(&mut self) {
        let query = self.ui.query();
        let term = query.trim();
        if term.is_empty() {
            if self.screen == View::Search {
                self.reset_search(String::new());
                self.render_search();
            } else {
                self.view(View::Search);
            }
            SetFocus(self.ui.query);
            return;
        }
        if let Some(id) = term.parse().ok().or_else(|| music::playlist_id(term)) {
            self.back = None;
            self.open_collection(Origin::Playlist(id), "歌单".into());
            return;
        }
        if term != self.search.term {
            self.reset_search(term.to_owned());
        } else {
            // Submitting again retries categories that failed.
            for batch in &mut self.search.results {
                if matches!(batch, Batch::Failed) {
                    *batch = Batch::Idle;
                }
            }
        }
        self.view(View::Search);
        self.ui.set_query(term);
        self.set_status("");
        self.load_search_tab();
    }

    fn reset_search(&mut self, term: String) {
        self.search = SearchState {
            generation: self.search.generation + 1,
            term,
            ..Default::default()
        };
        self.search_art_pending = false;
    }

    pub(super) unsafe fn clear_search(&mut self) {
        self.reset_search(String::new());
        self.ui.set_query("");
        self.render_search();
        SetFocus(self.ui.query);
    }

    pub(super) unsafe fn choose_search_tab(&mut self, tab: Option<SearchType>) {
        let query = self.ui.query();
        let term = query.trim();
        if tab != self.search.tab || term != self.search.term {
            self.ui.begin_page_transition();
        }
        if term != self.search.term {
            self.reset_search(term.to_owned());
        }
        self.search.tab = tab;
        self.load_search_tab();
    }

    pub(super) unsafe fn load_search_tab(&mut self) {
        if self.search.term.is_empty() {
            self.render_search();
            return;
        }
        let kinds = self.search.visible_kinds().to_vec();
        for kind in kinds {
            let batch = &mut self.search.results[slot(kind)];
            if !matches!(batch, Batch::Idle | Batch::Failed) {
                continue;
            }
            *batch = Batch::Loading;
            let term = self.search.term.clone();
            let generation = self.search.generation;
            let account = self.session.clone();
            let catalog = self.catalog.clone();
            // Show local matches immediately; provider latency must not block them.
            if kind == SearchType::Song {
                let local = catalog_tracks::search(catalog.as_deref(), &term, 150);
                if !local.is_empty() {
                    *batch = Batch::Ready(local.into());
                }
            }
            self.send_work(move |tx, hwnd| {
                let result =
                    netease::search(&term, kind, account.as_ref()).map(|(_, tracks)| tracks);
                let result = if kind == SearchType::Song {
                    catalog_tracks::merge_search(catalog.as_deref(), &term, result)
                } else {
                    result
                };
                complete(tx, hwnd, Work::SearchResults(generation, kind, result));
            });
        }
        self.render_search();
    }

    pub(super) unsafe fn render_search(&mut self) {
        if self.screen != View::Search {
            return;
        }
        self.ui.search_results(&self.search, self.heart_origins());
        self.request_search_art();
    }

    pub(super) fn request_search_art(&mut self) {
        if self.suspended
            || self.screen != View::Search
            || self.search_art_pending
            || self.ui.lyrics_open()
        {
            return;
        }
        let requests = self.ui.search_art_jobs();
        if requests.is_empty() {
            return;
        }
        self.search_art_pending = true;
        let generation = self.search.generation;
        self.send_work(move |tx, hwnd| {
            let mut images = Vec::new();
            thread::scope(|scope| {
                let jobs = requests
                    .chunks(3)
                    .map(|chunk| {
                        scope.spawn(move || {
                            chunk
                                .iter()
                                .map(|(url, size)| (url.clone(), covers::fetch(url, *size)))
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect::<Vec<_>>();
                for job in jobs {
                    if let Ok(batch) = job.join() {
                        images.extend(batch);
                    }
                }
            });
            complete(tx, hwnd, Work::SearchArt(generation, images));
        });
    }

    pub(super) unsafe fn open_search_hit(&mut self, hit: SearchHit) {
        let SearchHit::Track(kind, index, favorite) = hit else {
            if let SearchHit::Section(kind) = hit {
                self.choose_search_tab(Some(kind));
            }
            return;
        };
        let Some(track) = self.search.tracks(kind).get(index).cloned() else {
            return;
        };
        match track.origin {
            Origin::NetEase(_) | Origin::Authorized(_) if favorite => self.favorite_track(track),
            Origin::NetEase(_) | Origin::Authorized(_) => {
                if self.lan_guest() {
                    self.request_track(&track);
                    return;
                }
                self.queue.radio = false;
                self.queue.source_id = 0;
                self.queue.collection = None;
                self.queue.collection_epoch = None;
                self.queue.tracks = self.search.tracks(kind).to_vec();
                self.start(index);
            }
            Origin::Playlist(_) | Origin::Artist(_) | Origin::Album(_) => {
                self.back = None;
                self.open_collection(track.origin, track.name);
            }
            _ => {}
        }
    }

    pub(super) unsafe fn search_context(&mut self, hit: SearchHit) {
        if let SearchHit::Track(kind, index, _) = hit
            && let Some(track) = self.search.tracks(kind).get(index).cloned()
        {
            self.row_context(index, track);
        }
    }
}
