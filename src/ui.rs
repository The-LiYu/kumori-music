mod auth_state;
mod authorized_link;
mod catalog;
use crate::appearance::{self, Slot as ThemeSlot};
use crate::catalog_tracks;
mod forward_port;
mod lan_badge_state;
mod lan_playback;
mod lan_room;
mod listen_icon_vector;
mod media_keys;
mod native;
mod port_split_window;
mod prefetch;
mod search;
mod video;

use crate::covers::{self, Cover, Section, TileTarget};
use crate::netease::{self, Feed, HomeFeed, Login, QrCheck, SearchType, Session};
use crate::{
    lastfm,
    music::{
        self, Accent, AnimationMode, Appearance, Library, LyricLine, LyricReading,
        NETEASE_IDLE_TIMEOUT, Origin, Player, Quality, Shortcut, Track,
    },
};
use native::*;
use rand::Rng;
use search::{Batch, SearchState};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs::File,
    mem::{size_of, zeroed},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{
        Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
        Gdi::*,
    },
    System::{
        Com::*, DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW, SystemServices::*,
        Threading::CreateMutexW,
    },
    UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
};

const WORK: u32 = WM_APP + 1;
const OPEN_REQUEST: usize = 0x4b4d_4f50;
const MAX_OPEN_REQUEST_BYTES: usize = 1024 * 1024;
const INSTANCE_START_TIMEOUT: Duration = Duration::from_secs(5);
const STREAM_BUFFERING: &str = "网络较慢，正在缓冲当前歌曲…";
const SEEK_CANCEL: u32 = 0xfffe;
const TRAY: u32 = WM_APP + 2;
const MEDIA: u32 = WM_APP + 3;
const TIMER: usize = 1;
const QR_TIMER: usize = 2;
const QR_POLL_MS: u32 = 2300;
const LYRICS_FOLLOW_TIMER: usize = 4;
const GALLERY_RETRY_TIMER: usize = 5;
const SAVE_TIMER: usize = 11;
const POPUP_ONLINE_FIRST: i32 = 400;
const POPUP_DETAIL_FIRST: i32 = 430;
// Home covers expose Daily and Radio. The Library bar already exposes
// the playlist gallery, Cloud and Recent; keep only distinct entry points here.
const ONLINE_FEEDS: [Feed; 3] = [Feed::LikedAlbums, Feed::LikedArtists, Feed::LikedVideos];
const POPUP_CREATE_PLAYLIST: i32 = POPUP_ONLINE_FIRST + ONLINE_FEEDS.len() as i32;
const POPUP_DETAIL_LAST: i32 = POPUP_DETAIL_FIRST + 3;
const POPUP_HEART_MODE: i32 = 420;

const LOCAL: i32 = 110;
const NETEASE: i32 = 111;
const FAVORITES: i32 = 112;
const QUEUE: i32 = 113;
const ACCOUNT: i32 = 114;
const SETTINGS: i32 = 115;
const QUERY: i32 = 120;
const FIND: i32 = 121;
const FOLDER: i32 = 122;
const ADD_FILES: i32 = 123;
const LIST: i32 = 124;
const PLAY_ROW: i32 = 125;
const SAVE_ROW: i32 = 126;
const ONLINE_MENU: i32 = 127;
const SEARCH_CLEAR: i32 = 182;
const SEARCH_TABS: [i32; 5] = [183, 184, 185, 186, 187];
const PREVIOUS: i32 = 130;
const TOGGLE: i32 = 131;
const NEXT: i32 = 132;
const MODE: i32 = 133;
const SEEK: i32 = 134;
const VOLUME: i32 = 135;
const LYRICS: i32 = 136;
const HOME: i32 = 160;
const EXPLORE: i32 = 161;
const NAV_BACK: i32 = 162;
const NAV_FORWARD: i32 = 163;
const PROFILE: i32 = 164;
const FAVORITE_NOW: i32 = 165;
const SHUFFLE: i32 = 166;
const LIB_PLAYLISTS: i32 = 167;
const LIB_CLOUD: i32 = 168;
const LIB_RECENT: i32 = 169;
const DISCOVER_CHARTS: i32 = 170;
const DISCOVER_RECOMMENDED: i32 = 171;
const LIB_LOCAL: i32 = 172;
const LIB_SIGN_IN: i32 = 176;
const AUDIO_SIGN_IN: i32 = 177;
const DETAIL_PLAY: i32 = 178;
const DETAIL_MENU: i32 = 179;
const DETAIL_ALBUMS: i32 = 189;
const LOCATE_TRACK: i32 = 190;
const LYRICS_ADD: i32 = 180;
const LYRICS_EXPAND: i32 = 181;
const DISCOVER_ARTISTS: i32 = 173;
const DISCOVER_ALBUMS: i32 = 174;
const CLOUD_UPLOAD: i32 = 175;
const TRAY_RESTORE: i32 = 140;
const TRAY_QUIT: i32 = 141;
const QR: i32 = 150;
const PHONE: i32 = 151;
const EMAIL: i32 = 152;
const ACCOUNT_NAME: i32 = 153;
const PASSWORD: i32 = 154;
const CODE: i32 = 155;
const AUTH_SUBMIT: i32 = 156;
const SEND_CODE: i32 = 157;
const AUTH_LOGOUT: i32 = 158;

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Home,
    Explore,
    Local,
    Online,
    Search,
    Favorites,
    Queue,
    Account,
    Library,
}

impl View {
    fn id(self) -> i32 {
        match self {
            Self::Local => LIB_LOCAL,
            Self::Library => LOCAL,
            Self::Online | Self::Search => NETEASE,
            Self::Favorites => FAVORITES,
            Self::Queue => QUEUE,
            Self::Account => ACCOUNT,
            Self::Home => HOME,
            Self::Explore => EXPLORE,
        }
    }

    fn gallery(self) -> bool {
        matches!(self, Self::Home | Self::Explore | Self::Library)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum LoginMethod {
    Phone,
    #[default]
    Email,
}

#[derive(Clone, Copy)]
enum OnlineCommand {
    Feed(Feed),
    CreatePlaylist,
}

#[derive(Clone, Copy)]
enum RowAction {
    SaveOriginal,
    Next,
    Enqueue,
    LanRequest,
    Remove,
    Favorite,
    Follow,
    Unfollow,
    Delete,
    AddToPlaylist,
    RemoveFromPlaylist,
    ArtistAlbums,
    ArtistVideos,
    CloudDelete,
}

#[derive(Clone, Copy)]
enum Setting {
    CatalogLxImport,
    CatalogLxToggle,
    LxQuality(Quality),
    SoloLxFirst,
    CatalogBuiltin,
    CatalogOpen,
    Appearance(Appearance),
    Accent(Accent),
    Quality(Quality),
    ReplayGain,
    Translation,
    Reading(LyricReading),
    OtherReading,
    Global,
    CloseBehavior(bool),
    Animation(AnimationMode),
    Shortcut(usize, bool),
    ResetShortcuts,
    CacheLimit,
    ClearCache,
    LastFmAuthorize,
    LastFmFinish,
    LastFmDisconnect,
}

const HOTKEY_BASE: i32 = 300;
const KEY_NAMES: [&str; 7] = [
    "播放 / 暂停",
    "下一首",
    "上一首",
    "调高音量",
    "调低音量",
    "收藏当前歌曲",
    "隐藏 / 打开",
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Sequential,
    Loop,
    Repeat,
    Shuffle,
}

impl Mode {
    fn cycle(self) -> Self {
        match self {
            Self::Sequential => Self::Loop,
            Self::Loop => Self::Repeat,
            Self::Repeat => Self::Shuffle,
            Self::Shuffle => Self::Sequential,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Sequential => "顺序",
            Self::Loop => "列表循环",
            Self::Repeat => "单曲循环",
            Self::Shuffle => "随机",
        }
    }
}

enum Work {
    Link(authorized_link::Event),
    Catalog(catalog::Event),
    Imported(Vec<Track>, bool),
    Search(u64, music::Result<(String, Vec<Track>)>),
    SearchResults(u64, SearchType, music::Result<Vec<Track>>),
    SearchArt(u64, Vec<(String, Option<Cover>)>),
    Collection(u64, Origin, music::Result<music::Collection>),
    DetailCover(u64, Option<Cover>),
    DetailThumbnail(u64, (String, u32), Option<Cover>),
    ArtistAlbums(u64, Vec<covers::Tile>, ArtistAlbumState),
    CollectionBatch(u64, music::Result<Vec<Track>>),
    CollectionComplete(u64),
    CloudLikes(u64, music::Result<HashSet<u64>>),
    Audio(u64, std::result::Result<music::Prepared, music::AudioError>),
    LxAudio(u64, crate::lan_room::RoomAudio, bool),
    SoloLxFallback(u64, &'static str),
    Prefetched(u64),
    LanMetadata(u64, Track),
    LanQueueBatch(u64, Vec<Track>),
    LanRequestTitle(u64, u64, Option<String>),
    Lyrics(u64, Vec<LyricLine>),
    Qr(u64, music::Result<(String, qrcode::QrCode)>),
    QrState(u64, music::Result<QrCheck>),
    Login(u64, music::Result<Session>),
    Sms(u64, music::Result<()>),
    Liked(u64, u64, bool, music::Result<()>),
    Video(u64, String, music::Result<String>),
    Radio(music::Result<(String, Vec<Track>)>),
    Intelligence(
        (u64, u64),
        music::Result<netease::intelligence::IntelligenceList>,
    ),
    Edited(music::Result<()>, bool),
    PickPlaylist(u64, music::Result<Vec<(String, u64)>>),
    CloudUpload(usize, Vec<String>),
    LastFmStart(u64, music::Result<(lastfm::Pending, url::Url)>),
    LastFmFinish(u64, music::Result<lastfm::Account>),
    HomeSection(u64, HomeFeed, music::Result<Section>),
    GalleryCover(u64, String, Option<Cover>),
    TrackCover(u64, Cover),
    ThemeImageLoaded(ThemeSlot, u64, Option<Cover>),
    ThemeImageImported(ThemeSlot, u64, Result<appearance::PendingImage, String>),
    ProfileAvatar(u64, Cover, String),
    LibraryPlaylists(u64, music::Result<netease::LibraryPlaylists>),
    LibraryPlaylistEdit(u64, u64, music::Result<()>),
}

#[derive(Clone)]
struct Queue {
    tracks: Vec<Track>,
    index: Option<usize>,
    radio: bool,
    pub source_id: u64,
    collection: Option<(Origin, String)>,
    collection_epoch: Option<u64>,
}

impl Queue {
    fn step(&self, forward: bool, automatic: bool, mode: Mode) -> Option<usize> {
        let n = self.tracks.len();
        let current = self.index?;
        if automatic && matches!(mode, Mode::Repeat) {
            return Some(current);
        }
        if n > 1 && matches!(mode, Mode::Shuffle) {
            let offset = rand::rng().random_range(1..n);
            return Some((current + offset) % n);
        }
        if forward {
            let next = current + 1;
            (next < n)
                .then_some(next)
                .or_else(|| (!automatic || matches!(mode, Mode::Loop | Mode::Shuffle)).then_some(0))
        } else {
            Some(current.checked_sub(1).unwrap_or(n - 1))
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ArtistAlbumState {
    Loading,
    Ready,
    Failed,
}

type PrefetchKey = (u64, u64, Mode, Option<u64>, Quality);
type OnlineAttempt = prefetch::Attempt<music::Prepared>;

const SAVE_DELAY: Duration = Duration::from_millis(400);

#[derive(Default)]
struct SaveTimer {
    due: Option<Instant>,
}

impl SaveTimer {
    fn touch(&mut self, now: Instant) {
        self.due = Some(now + SAVE_DELAY);
    }

    fn due(&self, now: Instant) -> bool {
        self.due.is_some_and(|due| now >= due)
    }

    fn clear(&mut self) {
        self.due = None;
    }
}

struct App {
    catalog: Option<Arc<crate::authorized::Catalog>>,
    links: authorized_link::State,
    catalog_state: catalog::State,
    ui: Native,
    state_file: PathBuf,
    theme_epoch: [u64; 2],
    theme_import: Option<ThemeSlot>,
    library: Library,
    screen: View,
    filter: String,
    online: Vec<Track>,
    online_title: String,
    search: SearchState,
    search_art_pending: bool,
    feed: Option<Feed>,
    back: Option<(String, Vec<Track>, Option<Feed>)>,
    playlist: Option<u64>,
    collection: Option<Origin>,
    detail_cover_url: Option<String>,
    detail_thumbnails_pending: HashSet<(String, u32)>,
    collection_cancel: Option<Arc<AtomicBool>>,
    linked_back: Vec<(Origin, String, i32)>,
    saved_detail_scroll: Option<i32>,
    gallery_cover_back: Option<cover_transition::Anchor>,
    collection_motion: cover_motion::Route,
    cloud_likes: Option<HashSet<u64>>,
    likes_loading: bool,
    likes_pending: HashSet<u64>,
    session: Option<Session>,
    avatar_generation: u64,
    intelligence_request: Option<(u64, u64)>,
    auth_method: LoginMethod,
    qr_request: auth_state::Request,
    form_request: auth_state::Request,
    qr_key: Option<String>,
    video_generation: u64,
    visible_tracks: Vec<usize>,
    queue: Queue,
    lan: lan_playback::Controller,
    prefetch: prefetch::Prefetch<PrefetchKey, music::Prepared>,
    prefetch_revision: u64,
    timer_interval: Cell<u32>,
    mode: Mode,
    player: Option<Player>,
    pending: Option<Arc<AtomicBool>>,
    generation: u64,
    search_generation: u64,
    source_lyrics: Vec<LyricLine>,
    lyric_index: Option<usize>,
    tx: mpsc::Sender<Work>,
    rx: mpsc::Receiver<Work>,
    status: String,
    tray: bool,
    suspended: bool,
    scrub: bool,
    volume_dirty: bool,
    volume_wheel_delta: i32,
    save_timer: SaveTimer,
    media_keys: Option<media_keys::MediaKeys>,
    listened: std::time::Duration,
    listening_since: Option<std::time::Instant>,
    listen_track: Option<(Session, u64, u64)>,
    lastfm: Option<lastfm::Account>,
    lastfm_pending: Option<lastfm::Pending>,
    lastfm_generation: u64,
    lastfm_track: Option<(Track, u64, u64)>,
    sections: Vec<Option<Section>>,
    my_playlists: Option<netease::LibraryPlaylists>,
    library_generation: u64,
    library_loading: bool,
    gallery_pending: HashSet<(u64, String)>,
    gallery_retry: HashMap<(u64, String), (u8, Instant)>,
    explore_feed: HomeFeed,
    home_generation: u64,
    past: Vec<View>,
    forward: Vec<View>,
    shuffle: bool,
    play_on_arrival: bool,
    collection_loading: bool,
    locate_pending: Option<Origin>,
    restore_at: u64,
    login_return: Option<View>,
    retry_after_login: bool,
    auto_skip: usize,
}

fn can_navigate_back(online: bool, history: bool, linked: bool, previous_feed: bool) -> bool {
    history || (online && (linked || previous_feed))
}

impl App {
    unsafe fn new(window: HWND) -> Self {
        let state_file = music::data_path();
        covers::init(state_file.with_file_name("covers"));
        let (mut library, status) = match File::open(&state_file) {
            Ok(file) => match serde_json::from_reader(std::io::BufReader::new(file)) {
                Ok(library) => (library, String::new()),
                Err(_) => (Library::default(), "无法读取保存的曲库。".into()),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (Library::default(), String::new())
            }
            Err(_) => (Library::default(), "无法打开保存的曲库。".into()),
        };
        library.volume = library.volume.clamp(0, 100);
        native::set_animation_preference(library.preferences.animation_mode());
        let session = Session::read(&state_file);
        let lastfm = lastfm::Account::load(&state_file);
        let playback = library
            .catalog_playback
            .take()
            .filter(|_| library.preferences.catalog_digest.is_some())
            .or_else(|| library.playback.clone())
            .filter(|playback| playback.index < playback.tracks.len());
        let ui = Native::new(window, library.volume);
        let (tx, rx) = mpsc::channel();
        let mut app = Self {
            catalog: None,
            links: Default::default(),
            catalog_state: Default::default(),
            ui,
            state_file,
            theme_epoch: [0; 2],
            theme_import: None,
            library,
            screen: View::Home,
            filter: String::new(),
            online: Vec::new(),
            online_title: "搜索网易云".into(),
            search: SearchState::default(),
            search_art_pending: false,
            feed: None,
            back: None,
            playlist: None,
            collection: None,
            detail_cover_url: None,
            detail_thumbnails_pending: HashSet::new(),
            collection_cancel: None,
            linked_back: Vec::new(),
            saved_detail_scroll: None,
            gallery_cover_back: None,
            collection_motion: cover_motion::Route::Page,
            cloud_likes: None,
            likes_loading: false,
            likes_pending: HashSet::new(),
            session,
            avatar_generation: 0,
            intelligence_request: None,
            auth_method: LoginMethod::default(),
            qr_request: auth_state::Request::default(),
            form_request: auth_state::Request::default(),
            qr_key: None,
            video_generation: 0,
            visible_tracks: Vec::new(),
            queue: Queue {
                tracks: Vec::new(),
                index: None,
                radio: false,
                source_id: 0,
                collection: None,
                collection_epoch: None,
            },
            lan: Default::default(),
            prefetch: Default::default(),
            prefetch_revision: 0,
            timer_interval: Cell::new(0),
            mode: Mode::default(),
            player: None,
            pending: None,
            generation: 0,
            search_generation: 0,
            source_lyrics: Vec::new(),
            lyric_index: None,
            tx,
            rx,
            status,
            tray: false,
            suspended: false,
            scrub: false,
            volume_dirty: false,
            volume_wheel_delta: 0,
            save_timer: SaveTimer::default(),
            media_keys: None,
            listened: std::time::Duration::ZERO,
            listening_since: None,
            listen_track: None,
            lastfm,
            lastfm_pending: None,
            lastfm_generation: 0,
            lastfm_track: None,
            sections: vec![
                Some(covers::apple_music()),
                None,
                Some(covers::for_you()),
                None,
                None,
                None,
            ],
            explore_feed: HomeFeed::Recommended,
            my_playlists: None,
            library_generation: 0,
            library_loading: false,
            gallery_pending: HashSet::new(),
            gallery_retry: HashMap::new(),
            home_generation: 0,
            past: Vec::new(),
            forward: Vec::new(),
            shuffle: false,
            play_on_arrival: false,
            collection_loading: false,
            locate_pending: None,
            restore_at: 0,
            login_return: None,
            retry_after_login: false,
            auto_skip: 0,
        };
        if let Some(playback) = playback {
            app.queue.tracks = playback.tracks;
            app.queue.index = Some(playback.index);
            app.queue.source_id = playback.source_id;
            app.queue.collection = playback.collection.or_else(|| {
                (playback.source_id > 0)
                    .then(|| (Origin::Playlist(playback.source_id), "歌单".to_owned()))
            });
            app.mode = match playback.mode {
                1 => Mode::Loop,
                2 => Mode::Repeat,
                _ => Mode::Sequential,
            };
            app.shuffle = playback.shuffle;
            app.restore_at = playback.position_ms;
            app.ui.shuffle(playback.shuffle);
        }
        app.tray = app.ui.tray_add();
        app.ui.account(
            app.auth_method,
            app.session
                .as_ref()
                .map(|session| session.nickname.as_str()),
        );
        app.load_avatar();
        app.load_cloud_likes();
        app.ui.theme(&app.library.preferences);
        for slot in [ThemeSlot::Light, ThemeSlot::Dark] {
            if app.library.preferences.themes.get(slot).image {
                let path = app.state_file.clone();
                let epoch = app.theme_epoch[slot.index()];
                app.send_work(move |tx, hwnd| {
                    complete(
                        tx,
                        hwnd,
                        Work::ThemeImageLoaded(slot, epoch, appearance::stored(&path, slot)),
                    );
                });
            }
        }
        app.ui.navigation(false, false);
        app.register_shortcuts();
        app.rebuild(None);
        app.load_home();
        app.restore_catalog();
        app.refresh_player();
        app
    }

    fn send_work(&self, f: impl FnOnce(mpsc::Sender<Work>, usize) + Send + 'static) {
        let tx = self.tx.clone();
        let hwnd = self.ui.window as usize;
        thread::spawn(move || f(tx, hwnd));
    }

    unsafe fn refresh_appearance(&mut self) {
        page_transition::cancel(self.ui.window);
        cover_transition::cancel(self.ui.window);
        lyrics_transition::cancel(self.ui.window);
        self.ui.theme(&self.library.preferences);
        settings::theme();
        self.save_soon();
    }

    unsafe fn import_theme_image(&mut self, slot: ThemeSlot, owner: HWND) -> String {
        if self.theme_import.is_some() {
            return "正在导入另一张背景图。".into();
        }
        let Some(image) = self.ui.theme_image_file(owner) else {
            return String::new();
        };
        self.theme_import = Some(slot);
        let epoch = self.theme_epoch[slot.index()].wrapping_add(1);
        self.theme_epoch[slot.index()] = epoch;
        let state = self.state_file.clone();
        self.send_work(move |tx, hwnd| {
            let pending = appearance::import(&image, &state, slot);
            complete(tx, hwnd, Work::ThemeImageImported(slot, epoch, pending));
        });
        "正在导入本地背景图…".into()
    }

    unsafe fn remove_theme_image(&mut self, slot: ThemeSlot, reset: bool) -> String {
        if self.theme_import == Some(slot) {
            return "请等当前图片导入完再移除。".into();
        }
        if appearance::remove(&self.state_file, slot).is_err() {
            return "无法移除本地背景副本，请稍后再试。".into();
        }
        self.theme_epoch[slot.index()] = self.theme_epoch[slot.index()].wrapping_add(1);
        let p = self.library.preferences.themes.edit(slot);
        if reset {
            *p = appearance::Profile::default();
        } else {
            p.image = false;
        }
        native::theme_background(slot, None);
        self.refresh_appearance();
        if reset {
            "已恢复这套主题的默认图片设置与封面磨砂。".into()
        } else {
            "已移除应用里的背景副本，原图未改动。".into()
        }
    }

    fn source(&self) -> &[Track] {
        match self.screen {
            View::Home | View::Explore | View::Library | View::Search => &[],
            View::Local => &self.library.local,
            View::Online => &self.online,
            View::Favorites => &self.library.favorites,
            View::Queue => &self.queue.tracks,
            View::Account => &[],
        }
    }

    fn followed_artist_view(&self) -> bool {
        self.screen == View::Online && self.feed == Some(Feed::LikedArtists)
    }

    unsafe fn open_followed_artist(&mut self, id: u64) {
        if let Some(track) = self
            .online
            .iter()
            .find(|track| track.origin == Origin::Artist(id))
        {
            self.open_track_link(track.origin.clone(), track.name.clone());
        }
    }

    fn current(&self) -> Option<&Track> {
        self.queue
            .index
            .and_then(|index| self.queue.tracks.get(index))
    }

    unsafe fn rebuild(&mut self, selected: Option<usize>) {
        let filter = self.filter.trim().to_lowercase();
        self.visible_tracks = self
            .source()
            .iter()
            .enumerate()
            .filter_map(|(index, track)| {
                let visible = self.screen == View::Online
                    || filter.is_empty()
                    || [&track.name, &track.artist, &track.album]
                        .iter()
                        .any(|field| field.to_lowercase().contains(&filter));
                visible.then_some(index)
            })
            .collect();
        let track_rows = self
            .visible_tracks
            .iter()
            .map(|&index| Row::new(&self.source()[index]))
            .collect();
        let selected =
            selected.and_then(|index| self.visible_tracks.iter().position(|&pos| pos == index));
        let title = match self.screen {
            View::Home => "首页",
            View::Explore => "发现",
            View::Library => "音乐库",
            View::Local => "本地曲库",
            View::Online => &self.online_title,
            View::Search => "搜索",
            View::Favorites => "收藏",
            View::Queue if self.lan_guest() => "一起听 · 房主队列",
            View::Queue => "播放队列",
            View::Account => "网易云账号",
        };
        let empty = match self.screen {
            View::Local if self.library.local.is_empty() => {
                "添加文件或文件夹，也可把音乐拖进窗口。"
            }
            View::Favorites if self.library.favorites.is_empty() => {
                "选中歌曲后点「收藏」，即可在这里找到它。"
            }
            View::Queue
                if self.lan_guest() && self.lan_catalog() && self.queue.tracks.is_empty() =>
            {
                "等待房主选择已授权录音。"
            }
            View::Queue if self.lan_guest() && self.queue.tracks.is_empty() => {
                "等待房主选择网易云歌曲。"
            }
            View::Queue if self.queue.tracks.is_empty() => "播放一首歌后，所在列表会成为播放队列。",
            View::Online if self.followed_artist_view() => "没有关注的歌手。",
            View::Online if self.online_title == "搜索网易云" => {
                "输入歌曲、歌手，或粘贴网易云公开歌单链接。"
            }
            _ => "没有找到歌曲。",
        };
        self.ui
            .cloud_tools(self.screen == View::Online && self.feed == Some(Feed::Cloud));
        let enter_artists = self.ui.followed_artists(
            self.followed_artist_view()
                .then_some(self.online.as_slice()),
        );
        self.ui.song_list(
            self.screen,
            title,
            empty,
            selected,
            self.feed,
            self.visible_tracks
                .iter()
                .map(|&index| &self.source()[index]),
        );
        self.ui
            .rows(track_rows, selected, title, empty, self.screen);
        self.request_detail_thumbnails();
        self.refresh_navigation();
        self.refresh_detail_likes();
        if self.screen.gallery() {
            self.render_sections();
        }
        self.refresh_commands();
        if self.followed_artist_view() {
            if enter_artists && GetForegroundWindow() == self.ui.window && !self.ui.lyrics_open() {
                SetFocus(self.ui.window);
            }
            self.request_gallery_covers();
        }
    }

    unsafe fn view(&mut self, screen: View) {
        self.view_with_motion(screen, cover_motion::Route::Page);
    }

    unsafe fn view_with_motion(&mut self, screen: View, motion: cover_motion::Route) {
        if self.screen == screen {
            return;
        }
        self.past.push(self.screen);
        if self.past.len() > 24 {
            self.past.remove(0);
        }
        self.forward.clear();
        self.set_view_with_motion(screen, motion);
    }

    unsafe fn set_view(&mut self, screen: View) {
        self.set_view_with_motion(screen, cover_motion::Route::Page);
    }

    unsafe fn set_view_with_motion(&mut self, screen: View, motion: cover_motion::Route) {
        if self.screen == screen {
            return;
        }
        if motion.uses_page_fade() {
            self.ui.begin_page_transition();
        } else {
            page_transition::cancel(self.ui.window);
            if motion == cover_motion::Route::CollectionInstant {
                cover_transition::cancel(self.ui.window);
            }
        }
        if self.screen == View::Account {
            self.clear_auth();
            self.ui.clear_credentials();
            self.login_return = None;
            self.retry_after_login = false;
        }
        if self.screen == View::Online {
            self.linked_back.clear();
            self.gallery_cover_back = None;
        }
        self.screen = screen;
        self.locate_pending = None;
        self.gallery_retry.clear();
        KillTimer(self.ui.window, GALLERY_RETRY_TIMER);
        self.refresh_navigation();
        self.filter.clear();
        self.ui.clear_query();
        if screen == View::Search {
            self.ui.set_query(&self.search.term);
        }
        self.ui.account(
            self.auth_method,
            self.session
                .as_ref()
                .map(|session| session.nickname.as_str()),
        );
        self.rebuild(if screen == View::Queue {
            self.queue.index
        } else {
            None
        });
        if screen == View::Search {
            self.render_search();
        } else if screen == View::Library {
            self.open_library();
        } else if screen == View::Account && self.session.is_none() {
            self.refresh_qr();
        }
    }

    unsafe fn refresh_navigation(&self) {
        self.ui.navigation(
            can_navigate_back(
                self.screen == View::Online,
                !self.past.is_empty(),
                !self.linked_back.is_empty(),
                self.back.is_some(),
            ),
            !self.forward.is_empty(),
        );
    }

    unsafe fn step_navigation(&mut self, forward: bool) {
        let leaving_collection =
            self.screen == View::Online && !self.collection_motion.uses_page_fade();
        if !forward
            && self.screen == View::Online
            && let Some((origin, name, scroll)) = self.linked_back.pop()
        {
            self.open_collection(origin, name);
            self.saved_detail_scroll = Some(scroll);
            return;
        }
        if !forward
            && self.screen == View::Online
            && let Some((title, tracks, feed)) = self.back.take()
        {
            if leaving_collection {
                page_transition::cancel(self.ui.window);
                cover_transition::cancel(self.ui.window);
            } else {
                self.ui.begin_page_transition();
            }
            self.search_generation += 1;
            self.clear_collection();
            self.playlist = None;
            self.feed = feed;
            self.ui.cloud_tools(feed == Some(Feed::Cloud));
            self.online_title = title;
            self.online = tracks;
            self.set_status("");
            self.rebuild(None);
            return;
        }
        let (from, to) = if forward {
            (&mut self.forward, &mut self.past)
        } else {
            (&mut self.past, &mut self.forward)
        };
        if let Some(screen) = from.pop() {
            to.push(self.screen);
            let anchor = (!forward && self.screen == View::Online)
                .then(|| self.gallery_cover_back.take())
                .flatten()
                .filter(|anchor| {
                    anchor.view == screen
                        && self
                            .collection
                            .as_ref()
                            .is_none_or(|origin| *origin == anchor.origin)
                });
            if let Some(anchor) = &anchor {
                self.ui.begin_return_cover(anchor);
            }
            let motion = cover_motion::Route::back_to_gallery(anchor.is_some(), leaving_collection);
            self.set_view_with_motion(screen, motion);
            if let Some(anchor) = &anchor {
                self.ui.restore_gallery_cover_scroll(anchor);
                self.request_gallery_covers();
            }
        }
    }

    unsafe fn load_home(&mut self) {
        self.home_generation += 1;
        let epoch = self.home_generation;
        self.render_sections();
        for feed in [
            HomeFeed::Recommended,
            HomeFeed::Artists,
            HomeFeed::Albums,
            HomeFeed::Charts,
        ] {
            let session = self.session.clone();
            self.send_work(move |tx, hwnd| {
                complete(
                    tx,
                    hwnd,
                    Work::HomeSection(epoch, feed, netease::home(feed, session.as_ref())),
                )
            });
        }
    }

    unsafe fn request_gallery_covers(&mut self) {
        KillTimer(self.ui.window, GALLERY_RETRY_TIMER);
        if self.suspended
            || (!self.screen.gallery() && !self.followed_artist_view())
            || self.ui.lyrics_open()
        {
            return;
        }
        let mut next_retry: Option<Instant> = None;
        let now = Instant::now();
        for tile in self.ui.visible_gallery_tiles() {
            if self.gallery_pending.len() >= 8 {
                break;
            }
            let Some(art) = tile.art else {
                continue;
            };
            let key = (tile.id, art);
            if self.ui.has_cover(key.0, &key.1) || self.gallery_pending.contains(&key) {
                continue;
            }
            if let Some(&(count, retry_at)) = self.gallery_retry.get(&key) {
                if count >= 3 {
                    continue;
                }
                if retry_at > now {
                    next_retry = Some(next_retry.map_or(retry_at, |time| time.min(retry_at)));
                    continue;
                }
            }
            let (id, url) = key.clone();
            self.gallery_pending.insert(key);
            self.send_work(move |tx, hwnd| {
                let cover = covers::fetch(&url, 320);
                complete(tx, hwnd, Work::GalleryCover(id, url, cover));
            });
        }
        if let Some(retry_at) = next_retry {
            let milliseconds = retry_at
                .saturating_duration_since(now)
                .as_millis()
                .clamp(50, 8000) as u32;
            SetTimer(self.ui.window, GALLERY_RETRY_TIMER, milliseconds, None);
        }
    }

    unsafe fn render_sections(&mut self) {
        let sections = if self.screen == View::Library {
            self.my_playlists
                .iter()
                .map(|library| library.section.clone())
                .collect()
        } else if self.screen == View::Explore {
            let index = self.explore_feed.section();
            self.sections
                .get(index)
                .and_then(Option::as_ref)
                .into_iter()
                .cloned()
                .collect()
        } else {
            self.sections.iter().flatten().cloned().collect()
        };
        self.ui.sections(sections, self.explore_feed);
        self.request_gallery_covers();
    }

    unsafe fn open_library(&mut self) {
        if !self.library_loading
            && let Some(session) = self.session.clone().filter(|_| self.my_playlists.is_none())
        {
            self.library_loading = true;
            let generation = self.library_generation;
            self.set_status("正在读取我的歌单…");
            self.send_work(move |tx, hwnd| {
                complete(
                    tx,
                    hwnd,
                    Work::LibraryPlaylists(generation, netease::library_playlists(&session)),
                )
            });
        }
        self.request_gallery_covers();
    }

    unsafe fn library_playlist_context(
        &mut self,
        id: u64,
        title: String,
        anchor: Option<cover_transition::Anchor>,
    ) {
        let kind = self
            .my_playlists
            .as_ref()
            .and_then(|library| library.kinds.get(&id))
            .copied();
        let mut labels = vec!["打开歌单", "播放歌单"];
        match kind {
            Some(netease::LibraryPlaylistKind::Custom) => labels.push("删除自建歌单…"),
            Some(netease::LibraryPlaylistKind::Subscribed) => labels.push("取消收藏…"),
            _ => {}
        }
        match self.ui.library_card_menu(&labels) {
            Some(choice @ 0..=1) => {
                self.tile_action(TileTarget::Playlist(id), title, choice == 1, anchor)
            }
            Some(2) => {
                let Some(session) = self.session.clone() else {
                    return;
                };
                let (prompt, action) = match kind {
                    Some(netease::LibraryPlaylistKind::Custom) => (
                        format!("删除网易云歌单「{title}」？"),
                        netease::Edit::Delete(id),
                    ),
                    Some(netease::LibraryPlaylistKind::Subscribed) => (
                        format!("取消收藏歌单「{title}」？"),
                        netease::Edit::Follow(Origin::Playlist(id), false),
                    ),
                    _ => return,
                };
                if self.ui.confirm(&prompt) {
                    self.set_status("正在同步网易云歌单…");
                    let epoch = self.avatar_generation;
                    self.send_work(move |tx, hwnd| {
                        complete(
                            tx,
                            hwnd,
                            Work::LibraryPlaylistEdit(epoch, id, netease::edit(&session, action)),
                        )
                    });
                }
            }
            _ => {}
        }
    }

    unsafe fn tile_action(
        &mut self,
        target: TileTarget,
        title: String,
        play: bool,
        anchor: Option<cover_transition::Anchor>,
    ) {
        if let Some(origin) = target.origin() {
            self.back = None;
            if let Some(anchor) = &anchor {
                self.ui.begin_gallery_cover(anchor);
            }
            let motion = cover_motion::Route::collection(anchor.is_some());
            self.open_collection_with_motion(origin, title, motion);
            self.gallery_cover_back = anchor;
            self.play_on_arrival = play;
        } else {
            self.view(View::Online);
            self.online_command(OnlineCommand::Feed(
                if matches!(target, TileTarget::Daily) {
                    Feed::Daily
                } else {
                    Feed::Radio
                },
            ));
            self.play_on_arrival = play;
        }
    }

    fn selection(&self) -> Option<usize> {
        self.ui
            .selected()
            .and_then(|row| self.visible_tracks.get(row).copied())
    }

    unsafe fn refresh_commands(&self) {
        let item = self.selection().and_then(|index| self.source().get(index));
        self.ui.selection_state(
            item.is_some(),
            item.is_some_and(|track| {
                matches!(
                    track.origin,
                    Origin::Local(_) | Origin::NetEase(_) | Origin::Authorized(_)
                )
            }),
            item.is_some_and(|track| {
                !matches!(
                    track.origin,
                    Origin::Local(_)
                        | Origin::NetEase(_)
                        | Origin::Authorized(_)
                        | Origin::Video(_)
                )
            }),
            item.is_some_and(|track| self.is_liked(&track.origin)),
        );
    }

    unsafe fn set_status(&mut self, status: impl Into<String>) {
        self.status = status.into();
        self.ui.status(&self.status);
    }

    unsafe fn save_soon(&mut self) {
        self.save_timer.touch(Instant::now());
        if SetTimer(
            self.ui.window,
            SAVE_TIMER,
            SAVE_DELAY.as_millis() as u32,
            None,
        ) == 0
        {
            self.save();
        }
    }

    unsafe fn flush_save(&mut self) {
        if !self.save_timer.due(Instant::now()) {
            return;
        }
        self.save();
    }

    unsafe fn save(&mut self) {
        let (queue, position_ms) = self.lan.personal.as_ref().map_or_else(
            || {
                (
                    &self.queue,
                    self.player.as_ref().map_or(self.restore_at, |player| {
                        player.position().as_millis() as u64
                    }),
                )
            },
            |personal| (&personal.queue, personal.position_ms),
        );
        // v0.1.16 must still be able to parse the user's library after a preview.
        // Keep source entries and temporary room metadata out of the legacy queue.
        let saved = |tracks: Vec<Track>, index: usize| music::SavedPlayback {
            tracks,
            index,
            source_id: queue.source_id,
            collection: queue.collection.clone(),
            position_ms,
            shuffle: self.shuffle,
            mode: match self.mode {
                Mode::Loop => 1,
                Mode::Repeat => 2,
                _ => 0,
            },
        };
        if let Some(index) = queue.index
            && queue
                .tracks
                .get(index)
                .is_some_and(|t| matches!(t.origin, Origin::Authorized(_)))
        {
            self.library.catalog_playback = Some(saved(queue.tracks.clone(), index));
        } else {
            self.library.catalog_playback = None;
            if let Some((tracks, index)) = catalog_tracks::saved_queue(&queue.tracks, queue.index) {
                self.library.playback = Some(saved(tracks, index));
            } else if self.library.preferences.catalog_digest.is_none() && !queue.tracks.is_empty()
            {
                self.library.playback = None;
            }
        }
        if music::save(&self.state_file, &self.library).is_err() {
            self.set_status("曲库或音量设置保存失败。");
        } else {
            if self.save_timer.due.is_some() {
                KillTimer(self.ui.window, SAVE_TIMER);
                self.save_timer.clear();
            }
            self.volume_dirty = false;
        }
    }

    unsafe fn add(&mut self, paths: Vec<PathBuf>, auto: bool) {
        if paths.is_empty() {
            return;
        }
        self.set_status("正在读取本地音乐…");
        self.send_work(move |tx, hwnd| {
            complete(tx, hwnd, Work::Imported(music::import(paths), auto))
        });
    }

    fn reset_collection_request(&mut self) {
        if let Some(cancel) = self.collection_cancel.take()
            && self.queue.collection_epoch != Some(self.search_generation)
        {
            cancel.store(true, Ordering::Relaxed);
        }
        self.collection = None;
        self.collection_motion = cover_motion::Route::Page;
        self.detail_cover_url = None;
        self.detail_thumbnails_pending.clear();
        self.saved_detail_scroll = None;
        self.collection_loading = false;
        self.locate_pending = None;
    }

    unsafe fn clear_collection(&mut self) {
        self.reset_collection_request();
        self.ui.close_detail();
    }

    unsafe fn open_track_link(&mut self, origin: Origin, name: String) {
        if self.collection.as_ref() == Some(&origin) && self.screen == View::Online {
            return;
        }
        if let Some(current) = self
            .collection
            .clone()
            .filter(|_| self.screen == View::Online)
        {
            if self.linked_back.len() == 12 {
                self.linked_back.remove(0);
            }
            self.linked_back
                .push((current, self.online_title.clone(), self.ui.detail_scroll()));
        } else if self.screen == View::Online {
            self.back = Some((self.online_title.clone(), self.online.clone(), self.feed));
        } else {
            self.back = None;
        }
        self.open_collection(origin, name);
    }

    unsafe fn open_collection(&mut self, origin: Origin, title: String) {
        self.open_collection_with_motion(origin, title, cover_motion::Route::CollectionInstant);
    }

    unsafe fn open_collection_with_motion(
        &mut self,
        origin: Origin,
        title: String,
        motion: cover_motion::Route,
    ) {
        page_transition::cancel(self.ui.window);
        if motion == cover_motion::Route::CollectionInstant {
            cover_transition::cancel(self.ui.window);
        }
        self.reset_collection_request();
        self.collection_motion = motion;
        self.feed = None;
        self.playlist = match origin {
            Origin::Playlist(id) => Some(id),
            _ => None,
        };
        let art_id = match origin {
            Origin::Playlist(id) | Origin::Album(id) | Origin::Artist(id) => id,
            _ => 0,
        };
        self.online.clear();
        self.online_title.clone_from(&title);
        self.play_on_arrival = false;
        self.ui
            .begin_detail(&title, art_id, matches!(origin, Origin::Artist(_)));
        if self.screen == View::Online {
            self.rebuild(None);
        } else {
            self.view_with_motion(View::Online, motion);
        }
        self.set_status("");
        self.search_generation += 1;
        let generation = self.search_generation;
        let session = self.session.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.collection_cancel = Some(cancel.clone());
        self.collection_loading = true;
        self.send_work(move |tx, hwnd| {
            let mut result = netease::open_collection(&origin, &title, session.as_ref());
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let ids = result
                .as_mut()
                .ok()
                .map(|page| std::mem::take(&mut page.remaining_ids))
                .unwrap_or_default();
            complete(
                tx.clone(),
                hwnd,
                Work::Collection(generation, origin, result),
            );
            for batch in ids.chunks(netease::PLAYLIST_BATCH) {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let tracks = netease::collection_tracks(batch, session.as_ref()).or_else(|error| {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(error);
                    }
                    netease::collection_tracks(batch, session.as_ref())
                });
                let failed = tracks.is_err();
                complete(tx.clone(), hwnd, Work::CollectionBatch(generation, tracks));
                if failed {
                    break;
                }
            }
            complete(tx, hwnd, Work::CollectionComplete(generation));
        });
    }

    fn request_detail_cover(&self) {
        if let Some(url) = self.detail_cover_url.clone() {
            let generation = self.search_generation;
            self.send_work(move |tx, hwnd| {
                complete(
                    tx,
                    hwnd,
                    Work::DetailCover(generation, covers::fetch(&url, 432)),
                );
            });
        }
    }

    fn request_detail_thumbnails(&mut self) {
        if self.suspended {
            return;
        }
        let generation = self.search_generation;
        let available = 6_usize.saturating_sub(self.detail_thumbnails_pending.len());
        let jobs = self
            .ui
            .detail_image_jobs()
            .into_iter()
            .filter(|key| !self.detail_thumbnails_pending.contains(key))
            .take(available)
            .collect::<Vec<_>>();
        for key in jobs {
            self.detail_thumbnails_pending.insert(key.clone());
            self.send_work(move |tx, hwnd| {
                let cover = covers::fetch(&key.0, key.1);
                complete(tx, hwnd, Work::DetailThumbnail(generation, key, cover));
            });
        }
    }

    fn request_artist_albums(&self, id: u64, generation: u64) {
        let session = self.session.clone();
        let Some(cancel) = self.collection_cancel.clone() else {
            return;
        };
        self.send_work(move |tx, hwnd| {
            let mut offset = 0;
            let mut seen = HashSet::new();
            while !cancel.load(Ordering::Relaxed) {
                let page = netease::artist_album_page(id, offset, session.as_ref());
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(mut page) = page else {
                    complete(
                        tx,
                        hwnd,
                        Work::ArtistAlbums(generation, Vec::new(), ArtistAlbumState::Failed),
                    );
                    break;
                };
                page.cards.retain(|card| seen.insert(card.id));
                let next = page.next_offset.filter(|_| !page.cards.is_empty());
                let status = if next.is_some() {
                    ArtistAlbumState::Loading
                } else {
                    ArtistAlbumState::Ready
                };
                complete(
                    tx.clone(),
                    hwnd,
                    Work::ArtistAlbums(generation, page.cards, status),
                );
                let Some(next) = next else {
                    break;
                };
                offset = next;
            }
        });
    }

    fn heart_origins(&self) -> HashSet<Origin> {
        let mut liked = self
            .library
            .favorites
            .iter()
            .filter(|track| matches!(track.origin, Origin::Local(_)))
            .map(|track| track.origin.clone())
            .collect::<HashSet<_>>();
        if let Some(ids) = &self.cloud_likes {
            liked.extend(ids.iter().copied().map(Origin::NetEase));
        }
        self.linked_hearts(&mut liked);
        liked
    }

    unsafe fn refresh_detail_likes(&self) {
        if self.ui.detail_open() || self.ui.lyrics_open() {
            self.ui.detail_likes(self.heart_origins());
        }
    }

    fn is_liked(&self, origin: &Origin) -> bool {
        if let Origin::Authorized(id) = origin {
            return self.linked_id(*id).is_some_and(|song| {
                self.cloud_likes
                    .as_ref()
                    .is_some_and(|ids| ids.contains(&song))
            });
        }
        if let Origin::NetEase(id) = origin {
            return self
                .cloud_likes
                .as_ref()
                .is_some_and(|ids| ids.contains(id));
        }
        self.library
            .favorites
            .iter()
            .any(|track| &track.origin == origin)
    }

    fn load_cloud_likes(&mut self) {
        let Some(session) = self.session.clone().filter(|_| !self.likes_loading) else {
            return;
        };
        self.likes_loading = true;
        let generation = self.avatar_generation;
        self.send_work(move |tx, hwnd| {
            complete(
                tx,
                hwnd,
                Work::CloudLikes(generation, netease::liked_ids(&session)),
            );
        });
    }

    unsafe fn reset_cloud_likes(&mut self) {
        self.cloud_likes = None;
        self.likes_loading = false;
        self.likes_pending.clear();
        self.load_cloud_likes();
        self.refresh_detail_likes();
        self.render_search();
        self.refresh_player();
    }

    unsafe fn detail_menu(&mut self) {
        if self.collection.is_none() {
            return;
        }
        let mut labels = vec!["加入播放队列", "收藏 / 关注", "取消收藏 / 关注"];
        if self.ui.detail_has_description() {
            labels.push("查看简介");
        }
        self.ui.detail_menu(&labels);
    }

    unsafe fn detail_menu_action(&mut self, choice: i32) {
        let Some(origin) = self.collection.clone() else {
            return;
        };
        if !self.ui.detail_open() {
            return;
        }
        match choice {
            0 if self.lan_guest() => {
                self.set_status("一起听期间请选中单曲向房主点歌。");
            }
            0 if self.queue.tracks.is_empty() && !self.online.is_empty() => {
                self.ui.select_index(0);
                self.play_selected(true);
            }
            0 => {
                self.clear_prefetch();
                self.queue.tracks.extend(self.online.iter().cloned());
                self.set_status("已添加到播放队列。");
                self.save_soon();
            }
            1 => self.edit_playlist(netease::Edit::Follow(origin, true), false),
            2 => self.edit_playlist(netease::Edit::Follow(origin, false), false),
            3 => self.ui.detail_description(),
            _ => {}
        }
    }

    unsafe fn online_request(
        &mut self,
        request: impl FnOnce() -> music::Result<(String, Vec<Track>)> + Send + 'static,
    ) {
        self.clear_collection();
        self.ui.cloud_tools(self.feed == Some(Feed::Cloud));
        self.play_on_arrival = false;
        self.set_status("正在请求网易云…");
        self.search_generation += 1;
        let generation = self.search_generation;
        self.send_work(move |tx, hwnd| complete(tx, hwnd, Work::Search(generation, request())));
    }

    unsafe fn online_command(&mut self, command: OnlineCommand) {
        match command {
            OnlineCommand::Feed(feed) => {
                if self.session.is_none() {
                    self.view(View::Account);
                    self.set_status("登录后即可使用此功能。");
                    return;
                }
                self.ui.begin_page_transition();
                page_transition::hold_for_content(self.ui.window);
                let session = self.session.clone();
                self.back = None;
                self.gallery_cover_back = None;
                self.playlist = None;
                self.feed = Some(feed);
                self.online.clear();
                self.online_title = feed.title().to_owned();
                self.online_request(move || netease::feed(feed, session.as_ref()));
                if self.screen == View::Online {
                    self.rebuild(None);
                } else {
                    self.view(View::Online);
                }
            }
            OnlineCommand::CreatePlaylist => {
                if self.session.is_none() {
                    self.require_login();
                    return;
                }
                if let Some(name) = self
                    .ui
                    .prompt("新建网易云歌单", "")
                    .filter(|name| !name.trim().is_empty())
                {
                    self.view(View::Online);
                    self.edit_playlist(netease::Edit::Create(name.trim().to_owned()), true);
                }
            }
        }
    }

    unsafe fn start_intelligence(&mut self) {
        if self.lan_guest() {
            self.set_status("一起听期间由房主选歌，请先退出房间再开启心动模式。");
            return;
        }
        let Some(session) = self.session.clone() else {
            self.require_login();
            self.set_status("心动模式需要登录网易云。");
            return;
        };
        let request = (self.avatar_generation, self.generation);
        if self.intelligence_request == Some(request) {
            return;
        }
        self.intelligence_request = Some(request);
        self.set_status("正在从「我喜欢的音乐」获取心动推荐…");
        self.send_work(move |tx, hwnd| {
            complete(
                tx,
                hwnd,
                Work::Intelligence(request, netease::intelligence::recommendations(&session)),
            );
        });
    }

    unsafe fn play_row(&mut self) {
        self.play_selected(false);
    }

    unsafe fn play_selected(&mut self, allow_skip: bool) {
        let Some(index) = self.selection() else {
            return;
        };
        let item = self.source()[index].clone();
        match item.origin {
            Origin::Playlist(_) | Origin::Album(_) | Origin::Artist(_) => {
                if self.screen == View::Online {
                    self.back = Some((self.online_title.clone(), self.online.clone(), self.feed));
                }
                self.open_collection(item.origin, item.name);
                return;
            }
            Origin::Video(id) => {
                self.play_video(id, item.name);
                return;
            }
            _ => {}
        }
        if self.lan_guest() {
            match item.origin {
                Origin::NetEase(_) | Origin::Authorized(_) => self.request_track(&item),
                _ => self.set_status("请从房间所用的曲库点歌，不会共享本地文件。"),
            }
            return;
        }
        if self.screen == View::Queue {
            self.start(index);
        } else if let Some(row) = self.visible_tracks.iter().position(|&i| i == index) {
            let key = self.prefetch_key();
            let prepared = self
                .prefetch
                .next_index(&key)
                .filter(|&next| {
                    self.queue
                        .tracks
                        .get(next)
                        .is_some_and(|track| track.origin == item.origin)
                })
                .and_then(|next| self.prefetch.take_for(&key, next));
            self.queue.radio = self.screen == View::Online && self.feed == Some(Feed::Radio);
            self.queue.collection_epoch = (self.screen == View::Online
                && self.collection.is_some())
            .then_some(self.search_generation);
            self.queue.source_id = if self.screen == View::Online {
                self.playlist.unwrap_or(0)
            } else {
                0
            };
            self.queue.collection = self
                .collection
                .clone()
                .filter(|_| self.screen == View::Online)
                .map(|origin| (origin, self.online_title.clone()));
            self.clear_prefetch();
            self.queue.tracks = self
                .visible_tracks
                .iter()
                .map(|&i| self.source()[i].clone())
                .collect();
            let remaining = if allow_skip {
                self.queue.tracks.len().saturating_sub(1).min(8)
            } else {
                0
            };
            self.start_with_prepared(row, remaining, prepared);
        }
    }

    unsafe fn locate_track(&mut self) {
        let Some(track) = self.current().map(|track| track.origin.clone()) else {
            return;
        };
        if self.screen != View::Queue && self.reveal_track(&track) {
            return;
        }
        if let Some((collection, title)) = self.queue.collection.clone() {
            let already_loading = self.screen == View::Online
                && self.collection_loading
                && (self.collection.as_ref() == Some(&collection)
                    || self.locate_pending.as_ref() == Some(&track));
            if !already_loading {
                self.open_track_link(collection, title);
            }
            if self.collection_loading {
                self.locate_pending = Some(track);
                self.set_status("正在定位当前歌曲…");
                return;
            }
        }
        self.locate_in_queue();
    }

    unsafe fn reveal_track(&mut self, track: &Origin) -> bool {
        if !self.ui.detail_open() {
            return false;
        }
        let row = self.visible_tracks.iter().position(|&index| {
            self.source()
                .get(index)
                .is_some_and(|item| &item.origin == track)
        });
        if let Some(row) = row {
            self.ui.reveal_song_row(row);
            self.request_detail_thumbnails();
            self.refresh_commands();
        }
        row.is_some()
    }

    unsafe fn locate_in_queue(&mut self) {
        self.view(View::Queue);
        if let Some(row) = self.queue.index {
            self.ui.reveal_song_row(row);
            self.request_detail_thumbnails();
            self.refresh_commands();
        }
    }

    unsafe fn resolve_track_location(&mut self) {
        let Some(track) = self.locate_pending.take() else {
            return;
        };
        if self.reveal_track(&track) {
            self.set_status("");
        } else if self.collection_loading {
            self.locate_pending = Some(track);
        } else {
            self.locate_in_queue();
            self.set_status("已在播放队列定位当前歌曲。");
        }
    }

    unsafe fn play_video(&mut self, id: u64, name: String) {
        if self.lan_guest() {
            self.set_status("请先离开一起听房间，再单独播放 MV。");
            return;
        }
        let session = self.session.clone();
        self.video_generation += 1;
        let generation = self.video_generation;
        self.set_status("正在获取 MV…");
        self.send_work(move |tx, hwnd| {
            complete(
                tx,
                hwnd,
                Work::Video(generation, name, netease::mv_url(id, session.as_ref())),
            )
        });
    }

    unsafe fn favorite_row(&mut self) {
        let Some(index) = self.selection() else {
            return;
        };
        let track = self.source()[index].clone();
        self.favorite_track(track);
    }

    unsafe fn favorite_track(&mut self, track: Track) {
        if let Origin::Authorized(id) = track.origin {
            self.link_favorite(id);
            return;
        }
        let liked = self.is_liked(&track.origin);
        if let Origin::NetEase(id) = track.origin {
            let Some(session) = self.session.clone() else {
                self.require_login();
                return;
            };
            if self.cloud_likes.is_none() {
                self.load_cloud_likes();
                self.set_status("正在读取网易云喜欢列表，请稍后再试。");
                return;
            }
            if !self.likes_pending.insert(id) {
                return;
            }
            let generation = self.avatar_generation;
            self.send_work(move |tx, hwnd| {
                let result = netease::like(&session, id, !liked);
                complete(tx, hwnd, Work::Liked(generation, id, !liked, result));
            });
        } else if matches!(track.origin, Origin::Local(_)) {
            self.update_favorite(track, !liked);
        }
    }

    unsafe fn update_favorite(&mut self, track: Track, enabled: bool) {
        let index = self.selection();
        self.library
            .favorites
            .retain(|item| item.origin != track.origin);
        if enabled {
            self.library.favorites.push(track);
            self.set_status("已添加到收藏。");
        } else {
            self.set_status("已取消收藏。");
        }
        self.save_soon();
        self.refresh_detail_likes();
        self.render_search();
        self.refresh_player();
        if self.screen == View::Favorites {
            self.rebuild(index)
        } else {
            self.refresh_commands()
        }
    }

    unsafe fn start(&mut self, index: usize) {
        self.start_with_fallback(index, 0);
    }

    unsafe fn start_with_fallback(&mut self, index: usize, remaining: usize) {
        self.start_with_prepared(index, remaining, None);
    }

    unsafe fn start_with_prepared(
        &mut self,
        index: usize,
        remaining: usize,
        prepared: Option<OnlineAttempt>,
    ) {
        if self.lan_guest() {
            return;
        }
        let key = self.prefetch_key();
        let prepared = prepared.or_else(|| self.prefetch.take_for(&key, index));
        self.start_audio_in_queue(index, remaining, prepared);
    }

    unsafe fn start_audio_in_queue(
        &mut self,
        index: usize,
        remaining: usize,
        prepared: Option<OnlineAttempt>,
    ) {
        self.start_audio_with_source(index, remaining, prepared, true);
    }

    unsafe fn start_audio_with_source(
        &mut self,
        index: usize,
        remaining: usize,
        prepared: Option<OnlineAttempt>,
        allow_lx: bool,
    ) {
        use crate::lan_room::RoomAudio;
        self.clear_prefetch();
        if !self.allow_room_selection(index) {
            return;
        }
        let Some(track) = self.queue.tracks.get(index).cloned() else {
            return;
        };
        self.finish_listen();
        self.locate_pending = None;
        self.auto_skip = remaining;
        self.ui.audio_sign_in(false);
        self.restore_at = 0;
        if let Some(pending) = self.pending.take() {
            pending.store(true, Ordering::Relaxed);
        }
        self.player = None;
        self.scrub = false;
        self.queue.index = Some(index);
        self.source_lyrics.clear();
        self.ui.track_cover(None);
        self.lyric_index = None;
        self.ui.lyrics(&[], None);
        self.generation += 1;
        let generation = self.generation;
        if !self.suspended {
            let item = track.clone();
            let size = if self.ui.lyrics_open() { 512 } else { 192 };
            let catalog = self.catalog.clone();
            self.send_work(move |tx, hwnd| {
                if let Some(art) = catalog::cover(catalog.as_deref(), &item, size) {
                    complete(tx, hwnd, Work::TrackCover(generation, art));
                }
            });
        }
        let pending = Arc::new(AtomicBool::new(false));
        self.pending = Some(pending.clone());
        let lyric_origin = track.origin.clone();
        let lx_host = self.lan_lx() && !self.lan_guest();
        if self.lan_lx() {
            self.lan.lx_audio = None;
        }
        let lx_selection = if allow_lx && matches!(lyric_origin, Origin::NetEase(_)) {
            self.library.preferences.active_lx()
        } else {
            None
        };
        let solo = !self.lan_active();
        let solo_lx_first = solo && self.library.preferences.prefer_lx_for_solo();
        let lx_source = if lx_host || solo_lx_first {
            lx_selection.cloned()
        } else {
            None
        };
        let solo_lx = if solo && !solo_lx_first {
            lx_selection.cloned()
        } else {
            None
        };
        let shared_lx = if allow_lx && self.lan_lx() && self.lan_guest() {
            match &self.lan.follow_audio {
                Some(RoomAudio::Lx(url)) => Some(url.clone()),
                _ => None,
            }
        } else {
            None
        };
        let attempting_lx = lx_source.is_some() || shared_lx.is_some();
        self.catalog_state.lx_playing = attempting_lx;
        self.catalog_state.solo_lx_reason = None;
        if self.screen == View::Queue {
            self.rebuild(Some(index));
        }
        self.set_status(match track.origin {
            Origin::Authorized(_) => "正在核对授权曲目与原始音频…",
            Origin::Local(_) => "正在打开音频…",
            Origin::NetEase(_) if attempting_lx => "正在通过 LX 音源获取音频…",
            _ => "正在缓冲在线音频…",
        });
        self.refresh_player();
        self.lan_publish(true);
        if let Origin::Authorized(id) = lyric_origin {
            self.start_catalog_audio(generation, id, pending);
            return;
        }
        let session = self.session.clone();
        let quality = self.library.preferences.quality;
        let lx_quality = self.library.preferences.lx_quality;
        let cache = music::Cache::new(&self.state_file, self.library.preferences.cache_mib);
        let catalog = self.catalog.clone();
        self.send_work(move |tx, hwnd| match &lyric_origin {
            Origin::Local(path) => {
                complete(
                    tx.clone(),
                    hwnd,
                    Work::Audio(generation, music::open_local(path)),
                );
                complete(
                    tx,
                    hwnd,
                    Work::Lyrics(generation, music::local_lyrics(path)),
                );
            }
            Origin::NetEase(id) => {
                let id = *id;
                let lyric_tx = tx.clone();
                let lyric_track = track.clone();
                thread::spawn(move || {
                    complete(
                        lyric_tx,
                        hwnd,
                        Work::Lyrics(
                            generation,
                            catalog::lyrics_or_else(
                                catalog.as_deref(),
                                &lyric_track,
                                music::online_lyrics(id),
                            ),
                        ),
                    )
                });
                if let Some(selection) = solo_lx {
                    let primary = wait_for_netease(
                        prepared,
                        &pending,
                        NETEASE_IDLE_TIMEOUT,
                        move |cancelled, progress| {
                            get_online_audio(
                                id,
                                cancelled,
                                session.as_ref(),
                                quality,
                                cache,
                                Some(progress),
                            )
                        },
                    );
                    let audio = match primary {
                        Ok(audio) => Ok(audio),
                        Err(_) if pending.load(Ordering::Acquire) => return,
                        Err(error @ music::AudioError::Other(_)) => Err(error),
                        Err(netease_error) => {
                            let reason = if matches!(netease_error, music::AudioError::Unavailable)
                            {
                                "网易云未提供可播音源"
                            } else {
                                "网易云音源响应超时"
                            };
                            complete(tx.clone(), hwnd, Work::SoloLxFallback(generation, reason));
                            match crate::lx_source::enabled::play(
                                selection,
                                &track,
                                id,
                                lx_quality,
                                pending.clone(),
                            ) {
                                Ok((audio, url)) => {
                                    complete(
                                        tx.clone(),
                                        hwnd,
                                        Work::LxAudio(generation, RoomAudio::Lx(url), false),
                                    );
                                    Ok(audio)
                                }
                                Err(lx_error) => Err(music::AudioError::Other(format!(
                                    "网易云：{}；LX：{}",
                                    netease_error.message(),
                                    lx_error.message(),
                                ))),
                            }
                        }
                    };
                    if !pending.load(Ordering::Acquire) {
                        complete(tx, hwnd, Work::Audio(generation, audio));
                    }
                    return;
                }
                let lx = if let Some(selection) = lx_source {
                    Some(crate::lx_source::enabled::play(
                        selection,
                        &track,
                        id,
                        lx_quality,
                        pending.clone(),
                    ))
                } else {
                    shared_lx.map(|url| {
                        crate::lx_source::enabled::open_shared(&url, pending.clone())
                            .map(|audio| (audio, url))
                    })
                };
                if pending.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(Ok((audio, url))) = lx {
                    complete(
                        tx.clone(),
                        hwnd,
                        Work::LxAudio(generation, RoomAudio::Lx(url), false),
                    );
                    complete(tx, hwnd, Work::Audio(generation, Ok(audio)));
                    return;
                }
                if lx_host || attempting_lx {
                    complete(
                        tx.clone(),
                        hwnd,
                        Work::LxAudio(generation, RoomAudio::NetEase, attempting_lx || !allow_lx),
                    );
                }
                let audio = if prepared.is_some() {
                    wait_for_netease(
                        prepared,
                        &pending,
                        NETEASE_IDLE_TIMEOUT,
                        move |cancelled, progress| {
                            get_online_audio(
                                id,
                                cancelled,
                                session.as_ref(),
                                quality,
                                cache,
                                Some(progress),
                            )
                        },
                    )
                } else {
                    get_online_audio(id, pending, session.as_ref(), quality, cache, None)
                };
                complete(tx, hwnd, Work::Audio(generation, audio));
            }
            _ => {}
        });
    }

    unsafe fn retry_lx_with_netease(&mut self, position_ms: u64) -> bool {
        if !self.catalog_state.lx_playing {
            return false;
        }
        let Some(index) = self.queue.index else {
            return false;
        };
        self.start_audio_with_source(index, self.auto_skip, None, false);
        self.restore_at = position_ms;
        self.set_status("LX 音源不可用，正在切换到网易云…");
        true
    }

    unsafe fn require_login(&mut self) {
        self.view(View::Account);
        self.set_status("登录后即可使用此功能。");
    }

    unsafe fn edit_playlist(&mut self, change: netease::Edit, refresh: bool) {
        let Some(session) = self.session.clone() else {
            self.require_login();
            return;
        };
        self.set_status("正在同步网易云歌单…");
        self.send_work(move |tx, hwnd| {
            complete(
                tx,
                hwnd,
                Work::Edited(netease::edit(&session, change), refresh),
            )
        });
    }

    unsafe fn add_now_to_playlist(&mut self) {
        match self.current().map(|track| track.origin.clone()) {
            Some(Origin::NetEase(id)) => self.pick_song_playlist(id),
            Some(Origin::Authorized(id)) => self.link_playlist(id),
            _ => {}
        }
    }

    unsafe fn pick_song_playlist(&mut self, id: u64) {
        let Some(session) = self.session.clone() else {
            self.ui.toggle_lyrics_if_open();
            self.require_login();
            return;
        };
        self.set_status("正在读取你的歌单…");
        self.send_work(move |tx, hwnd| {
            complete(
                tx,
                hwnd,
                Work::PickPlaylist(id, netease::own_playlists(&session)),
            );
        });
    }

    unsafe fn row_menu(&mut self) {
        let Some(index) = self.selection() else {
            return;
        };
        self.row_context(index, self.source()[index].clone());
    }

    unsafe fn row_context(&mut self, index: usize, track: Track) {
        let audio = matches!(
            track.origin,
            Origin::Local(_) | Origin::NetEase(_) | Origin::Authorized(_)
        );
        let mut actions = Vec::new();
        if audio {
            if self.lan_guest() {
                if matches!(track.origin, Origin::NetEase(_) | Origin::Authorized(_)) {
                    actions.push(("向房主点这首歌", RowAction::LanRequest));
                }
            } else {
                actions.extend([
                    ("下一首播放", RowAction::Next),
                    ("加入队列末尾", RowAction::Enqueue),
                ]);
            }
            actions.push(("切换收藏", RowAction::Favorite));
            if !self.lan_guest() && self.screen == View::Queue && self.queue.index != Some(index) {
                actions.push(("从队列移除", RowAction::Remove));
            }
            if let Origin::Authorized(id) = track.origin {
                actions.push(("添加到我的歌单…", RowAction::AddToPlaylist));
                if self
                    .catalog
                    .as_ref()
                    .and_then(|cat| cat.get(id))
                    .is_some_and(|r| r.allow_download)
                {
                    actions.push(("保存授权原音频…", RowAction::SaveOriginal));
                }
            }
            if matches!(track.origin, Origin::NetEase(_)) {
                actions.push(("添加到我的歌单…", RowAction::AddToPlaylist));
                if self.playlist.is_some() && self.screen == View::Online {
                    actions.push(("从当前歌单移除", RowAction::RemoveFromPlaylist));
                }
                if self.feed == Some(Feed::Cloud) && self.screen == View::Online {
                    actions.push(("从云盘删除…", RowAction::CloudDelete));
                }
            }
        } else {
            actions.extend([
                ("收藏 / 关注", RowAction::Follow),
                ("取消收藏 / 关注", RowAction::Unfollow),
            ]);
            if matches!(track.origin, Origin::Playlist(_))
                && self.screen == View::Online
                && self.feed == Some(Feed::MyPlaylists)
            {
                actions.push(("删除自建歌单…", RowAction::Delete));
            }
            if matches!(track.origin, Origin::Artist(_)) {
                actions.extend([
                    ("打开歌手专辑", RowAction::ArtistAlbums),
                    ("打开歌手 MV", RowAction::ArtistVideos),
                ]);
            }
        }
        let Some(action) = self.ui.row_menu(&actions) else {
            return;
        };
        match action {
            RowAction::Next | RowAction::Enqueue | RowAction::Remove if self.lan_guest() => return,
            RowAction::Remove
                if self.queue.tracks.get(index).map(|t| &t.origin) != Some(&track.origin) =>
            {
                return;
            }
            RowAction::LanRequest => self.request_track(&track),
            RowAction::SaveOriginal => {
                if let Origin::Authorized(id) = track.origin {
                    self.save_catalog_audio(id);
                }
            }
            RowAction::Next | RowAction::Enqueue => {
                self.clear_prefetch();
                let first = matches!(action, RowAction::Next);
                if self.queue.tracks.is_empty() {
                    self.queue.tracks.push(track);
                    self.start(0);
                } else {
                    let insert = if first {
                        self.queue.index.map_or(0, |i| i + 1)
                    } else {
                        self.queue.tracks.len()
                    };
                    self.queue.tracks.insert(insert, track);
                    self.set_status("已添加到播放队列。");
                    if self.screen == View::Queue {
                        self.rebuild(Some(insert));
                    }
                }
            }
            RowAction::Remove => {
                self.clear_prefetch();
                self.queue.tracks.remove(index);
                self.queue.index = self
                    .queue
                    .index
                    .map(|current| current - usize::from(index < current));
                self.rebuild(Some(index));
            }
            RowAction::Favorite => self.favorite_track(track),
            RowAction::Follow | RowAction::Unfollow => self.edit_playlist(
                netease::Edit::Follow(track.origin, matches!(action, RowAction::Follow)),
                false,
            ),
            RowAction::Delete => {
                if let Origin::Playlist(id) = track.origin {
                    if self
                        .ui
                        .confirm(&format!("删除网易云歌单「{}」？", track.name))
                    {
                        self.edit_playlist(netease::Edit::Delete(id), true);
                    }
                }
            }
            RowAction::AddToPlaylist => match track.origin {
                Origin::NetEase(id) => self.pick_song_playlist(id),
                Origin::Authorized(id) => self.link_playlist(id),
                _ => {}
            },
            RowAction::RemoveFromPlaylist => {
                if let (Some(playlist), Origin::NetEase(song)) = (self.playlist, track.origin) {
                    if self
                        .ui
                        .confirm(&format!("从当前歌单移除「{}」？", track.name))
                    {
                        self.edit_playlist(
                            netease::Edit::Tracks {
                                playlist,
                                song,
                                add: false,
                            },
                            true,
                        );
                    }
                }
            }
            RowAction::ArtistAlbums | RowAction::ArtistVideos => {
                if let Origin::Artist(id) = track.origin {
                    let session = self.session.clone();
                    let videos = matches!(action, RowAction::ArtistVideos);
                    if self.screen == View::Online {
                        self.back =
                            Some((self.online_title.clone(), self.online.clone(), self.feed));
                    } else {
                        self.view(View::Online);
                        self.back = None;
                    }
                    self.feed = None;
                    self.playlist = None;
                    self.online_request(move || {
                        netease::artist_catalog(id, videos, session.as_ref())
                    });
                }
            }
            RowAction::CloudDelete => {
                if let Origin::NetEase(id) = track.origin {
                    if self
                        .ui
                        .confirm(&format!("从网易云盘删除「{}」？", track.name))
                    {
                        self.edit_playlist(netease::Edit::CloudDelete(id), true);
                    }
                }
            }
        }
    }

    unsafe fn clear_qr(&mut self) {
        self.qr_request.invalidate();
        self.qr_key = None;
        KillTimer(self.ui.window, QR_TIMER);
        self.ui.qr(None);
        self.ui.qr_status("");
    }

    unsafe fn clear_auth(&mut self) {
        self.clear_qr();
        self.form_request.invalidate();
        self.ui.account_status("");
    }

    unsafe fn auth_method(&mut self, method: LoginMethod) {
        if self.auth_method == method || self.session.is_some() || self.screen != View::Account {
            return;
        }
        // Do not regenerate a valid QR code merely because the right-hand
        // form changed. Only that form's in-flight response is stale.
        self.form_request.invalidate();
        self.auth_method = method;
        self.ui.clear_credentials();
        self.ui.account(method, None);
        self.ui.account_status("");
    }

    unsafe fn refresh_qr(&mut self) {
        if self.screen != View::Account || self.session.is_some() || self.suspended {
            return;
        }
        // A poll can be replaced by a refresh. Repeated clicks during the
        // initial network request are ignored to avoid a request storm.
        if self.qr_request.is_busy() && self.qr_key.is_none() {
            return;
        }
        self.clear_qr();
        let Some(epoch) = self.qr_request.start() else {
            return;
        };
        self.ui.qr_status("正在获取二维码…");
        self.send_work(move |tx, hwnd| complete(tx, hwnd, Work::Qr(epoch, netease::qr_start())));
    }

    unsafe fn authenticate(&mut self) {
        if self.screen != View::Account
            || self.session.is_some()
            || self.suspended
            || self.form_request.is_busy()
        {
            return;
        }
        let (name, password, code) = self.ui.credentials();
        let credentials = match login_input(self.auth_method, name, password, code) {
            Ok(credentials) => credentials,
            Err(error) => {
                self.ui.account_status(error);
                return;
            }
        };
        let Some(epoch) = self.form_request.start() else {
            return;
        };
        self.ui.clear_secret_fields();
        self.ui.account_status("正在登录…");
        self.send_work(move |tx, hwnd| {
            complete(tx, hwnd, Work::Login(epoch, netease::login(credentials)))
        });
    }

    unsafe fn check_qr(&mut self) {
        if self.suspended || self.screen != View::Account || self.session.is_some() {
            return;
        }
        let Some(key) = self.qr_key.clone() else {
            return;
        };
        let Some(epoch) = self.qr_request.start() else {
            return;
        };
        self.send_work(move |tx, hwnd| {
            complete(tx, hwnd, Work::QrState(epoch, netease::qr_check(&key)))
        });
    }

    unsafe fn sms(&mut self) {
        if self.screen != View::Account
            || self.auth_method != LoginMethod::Phone
            || self.session.is_some()
            || self.suspended
            || self.form_request.is_busy()
        {
            return;
        }
        let phone = self.ui.account_name().trim().to_owned();
        if !valid_phone(&phone) {
            self.ui.account_status("请输入 11 位中国大陆手机号。");
            return;
        }
        let Some(epoch) = self.form_request.start() else {
            return;
        };
        self.ui.account_status("正在申请发送验证码…");
        self.send_work(move |tx, hwnd| {
            complete(tx, hwnd, Work::Sms(epoch, netease::send_code(&phone)))
        });
    }

    unsafe fn load_avatar(&mut self) {
        self.avatar_generation += 1;
        self.ui.avatar(None);
        if let Some(session) = self.session.clone() {
            let generation = self.avatar_generation;
            self.send_work(move |tx, hwnd| {
                if let Some((avatar, url)) = netease::profile_avatar(&session) {
                    complete(tx, hwnd, Work::ProfileAvatar(generation, avatar, url));
                }
            });
        }
    }

    unsafe fn signed_in(&mut self, session: Session) {
        self.clear_auth();
        self.ui.clear_credentials();
        let saved = session.save(&self.state_file).is_ok();
        self.ui.account(self.auth_method, Some(&session.nickname));
        self.clear_prefetch();
        self.session = Some(session);
        self.load_avatar();
        self.load_links();
        self.reset_cloud_likes();
        self.library_generation += 1;
        self.library_loading = false;
        self.gallery_retry.clear();
        self.my_playlists = None;
        let return_to = self.login_return.take();
        let retry = std::mem::take(&mut self.retry_after_login);
        if let Some(screen) = return_to {
            self.set_view(screen);
        }
        self.load_home();
        self.set_status(if saved {
            "已登录网易云。"
        } else {
            "已登录，但无法在本机保存登录状态。"
        });
        self.lan_retry_after_login();
        if retry && let Some(index) = self.queue.index {
            self.start(index);
        }
    }

    unsafe fn logout(&mut self) {
        if Session::remove(&self.state_file).is_err() {
            self.set_status("无法删除保存的登录状态。");
            return;
        }
        self.clear_prefetch();
        if let Some(session) = self.session.take() {
            thread::spawn(move || netease::logout(session));
        }
        self.load_avatar();
        self.load_links();
        self.reset_cloud_likes();
        self.library_generation += 1;
        self.library_loading = false;
        self.my_playlists = None;
        self.gallery_retry.clear();
        self.search_generation += 1;
        self.online.clear();
        self.feed = None;
        self.back = None;
        self.clear_auth();
        self.ui.clear_credentials();
        self.auth_method = LoginMethod::default();
        self.ui.account(self.auth_method, None);
        self.refresh_qr();
        self.set_status("已退出本机的网易云账号。");
    }

    fn clear_prefetch(&mut self) {
        self.prefetch_revision = self.prefetch_revision.wrapping_add(1);
        self.prefetch.clear();
    }

    fn effective_mode(&self) -> Mode {
        if self.shuffle && !matches!(self.mode, Mode::Repeat) {
            Mode::Shuffle
        } else {
            self.mode
        }
    }

    fn prefetch_key(&self) -> PrefetchKey {
        (
            self.generation,
            self.prefetch_revision,
            self.effective_mode(),
            self.session.as_ref().map(Session::id),
            self.library.preferences.quality,
        )
    }

    fn prefetch_next(&mut self) {
        if self.lan_guest() || self.lan_catalog() {
            return;
        }
        let Some(player) = self.player.as_ref() else {
            return;
        };
        if !player.playing()
            || player.buffering()
            || player.duration.is_zero()
            || player.duration.saturating_sub(player.position()) > Duration::from_secs(40)
            || self.library.preferences.cache_mib == 0
            || self.lan_lx()
            || !self.lan_active() && self.library.preferences.prefer_lx_for_solo()
            || self.queue.radio && self.queue.index == self.queue.tracks.len().checked_sub(1)
        {
            return;
        }
        let key = self.prefetch_key();
        let next = if let Some(next) = self.prefetch.next_index(&key) {
            next
        } else {
            let Some(next) = self.queue.step(true, true, key.2) else {
                return;
            };
            self.prefetch.reserve(key, next);
            next
        };
        let Some(Track {
            origin: Origin::NetEase(id),
            ..
        }) = self.queue.tracks.get(next)
        else {
            return;
        };
        let id = *id;
        if self
            .current()
            .is_some_and(|track| track.origin == Origin::NetEase(id))
        {
            return;
        }
        let Some(fetch) = self.prefetch.begin(&key) else {
            return;
        };
        let session = self.session.clone();
        let cache = music::Cache::new(&self.state_file, self.library.preferences.cache_mib);
        self.send_work(move |tx, hwnd| {
            let attempt_id = fetch.id;
            let ready = get_online_audio(
                id,
                fetch.cancel.clone(),
                session.as_ref(),
                key.4,
                cache,
                Some(fetch.progress.clone()),
            );
            fetch.finish(ready);
            complete(tx, hwnd, Work::Prefetched(attempt_id));
        });
    }

    unsafe fn move_queue(&mut self, forward: bool, automatic: bool) {
        if self.lan_guest() {
            if !automatic {
                self.set_status("一起听的下一首由房主控制，你可以点歌。");
            }
            return;
        }
        if forward && self.lan_play_approved() {
            return;
        }
        if forward
            && self.queue.radio
            && self
                .queue
                .index
                .is_some_and(|index| index + 1 == self.queue.tracks.len())
        {
            let Some(session) = self.session.clone() else {
                self.queue.radio = false;
                return;
            };
            self.clear_prefetch();
            self.finish_listen();
            self.player = None;
            self.queue.radio = false;
            self.refresh_player();
            self.set_status("正在获取更多私人 FM 歌曲…");
            self.send_work(move |tx, hwnd| {
                complete(
                    tx,
                    hwnd,
                    Work::Radio(netease::feed(Feed::Radio, Some(&session))),
                )
            });
            return;
        }
        let mode = self.effective_mode();
        let prepared = if forward && automatic {
            let key = self.prefetch_key();
            self.prefetch.take(&key)
        } else {
            None
        };
        let next =
            prepared.or_else(|| self.queue.step(forward, automatic, mode).map(|i| (i, None)));
        if let Some((index, prepared)) = next {
            let remaining = if automatic && !matches!(mode, Mode::Repeat) {
                self.queue.tracks.len().saturating_sub(1).min(8)
            } else {
                0
            };
            self.start_with_prepared(index, remaining, prepared);
        } else if automatic {
            self.finish_listen();
            self.player = None;
            self.set_status("队列播放完毕。");
            self.refresh_player();
        }
    }

    unsafe fn toggle(&mut self) {
        if self.lan_guest() {
            self.set_status("一起听的播放和暂停由房主控制，可调整本机音量。");
            return;
        }
        if let Some(player) = &mut self.player {
            if player.playing() {
                player.pause();
                self.clear_prefetch();
                self.pause_listen();
            } else if let Err(error) = player.resume() {
                self.set_status(error);
            } else if self.listen_track.is_some() || self.lastfm_track.is_some() {
                self.listening_since = Some(std::time::Instant::now());
            }
        } else if let Some(pending) = self.pending.take() {
            pending.store(true, Ordering::Relaxed);
            self.generation += 1;
            self.set_status("已取消缓冲。");
        } else if let Some(index) = self.queue.index {
            let position = self.restore_at;
            self.start(index);
            self.restore_at = position;
            return;
        } else {
            self.play_row();
            return;
        }
        if !self.player.as_ref().is_some_and(Player::playing) {
            lyric_follow::settle(self.ui.window);
        }
        self.refresh_player();
        self.lan_publish(false);
    }

    fn pause_listen(&mut self) {
        if let Some(start) = self.listening_since.take() {
            self.listened += start.elapsed();
        }
    }

    fn finish_listen(&mut self) {
        self.pause_listen();
        let elapsed = std::mem::take(&mut self.listened).as_secs();
        if let Some((session, id, source)) = self.listen_track.take().filter(|_| elapsed >= 5) {
            thread::spawn(move || netease::played(&session, id, source, elapsed));
        }
        if let (Some(account), Some((track, duration, time))) =
            (self.lastfm.clone(), self.lastfm_track.take())
        {
            thread::spawn(move || account.scrobble(&track, duration, elapsed, time));
        }
    }

    unsafe fn refresh_player(&self) {
        self.ui.player(
            self.current(),
            self.player.as_ref().is_some_and(Player::playing),
            self.pending.is_some(),
            self.mode,
            self.current()
                .is_some_and(|track| self.is_liked(&track.origin)),
        );
        self.ui.status(&self.status);
        if let Some(controls) = &self.media_keys {
            controls.update(self.current(), self.player.as_ref());
        }
        self.refresh_timeline();
        self.reset_playback_timer();
    }

    unsafe fn reset_playback_timer(&self) {
        let interval = if let Some(player) = self.player.as_ref().filter(|p| p.playing()) {
            if !player.duration.is_zero()
                && !player.buffering()
                && player.duration.saturating_sub(player.position()) <= Duration::from_secs(1)
            {
                20 // Only briefly near the boundary, including while in the tray.
            } else if self.suspended {
                600
            } else if self.ui.lyrics_open() {
                60
            } else {
                250
            }
        } else {
            0
        };
        if self.timer_interval.replace(interval) != interval {
            KillTimer(self.ui.window, TIMER);
            if interval > 0 {
                SetTimer(self.ui.window, TIMER, interval, None);
            }
        }
    }

    unsafe fn refresh_timeline(&self) {
        let duration = self
            .player
            .as_ref()
            .map_or(0, |p| p.duration.as_millis() as u64);
        let position = self
            .player
            .as_ref()
            .map_or(0, |p| p.position().as_millis() as u64);
        self.ui.progress(position, duration, self.scrub);
    }

    unsafe fn tick(&mut self) {
        if let Some(player) = self.player.as_ref().filter(|p| p.finished()) {
            if let Some(error) = player.stream_error() {
                let position = player.position().as_millis() as u64;
                if self.retry_lx_with_netease(position) {
                    return;
                }
                self.lan_audio_failed(&format!("本机音频中断：{error} 等待下一首。"));
                let position_ms = self
                    .player
                    .as_ref()
                    .map_or(0, |p| p.position().as_millis() as u64);
                self.restore_at = position_ms;
                self.clear_prefetch();
                self.finish_listen();
                self.player = None;
                if self.lan_guest() {
                    self.set_status(format!("{error} 等待房主下一首。"));
                } else {
                    self.set_status(format!("{error} 已保留播放位置，按播放键可重试。"));
                }
                self.refresh_player();
            } else {
                self.move_queue(true, true);
            }
        } else {
            let buffering = self.player.as_ref().is_some_and(Player::buffering);
            if buffering && self.status.is_empty() {
                self.set_status(STREAM_BUFFERING);
            } else if !buffering && self.status == STREAM_BUFFERING {
                self.set_status("");
            }
            self.prefetch_next();
        }
        self.reset_playback_timer();
        if !self.suspended {
            self.refresh_timeline();
            if !self.scrub {
                self.update_lyrics(false);
            }
        }
    }

    unsafe fn update_lyrics(&mut self, force: bool) {
        let position = self
            .player
            .as_ref()
            .map_or(0, |p| p.position().as_millis() as u64);
        let index = self
            .source_lyrics
            .partition_point(|line| line.milliseconds <= position)
            .checked_sub(1);
        if force || index != self.lyric_index {
            self.lyric_index = index;
            self.ui.update_lyrics(
                &self.source_lyrics,
                index,
                self.library.preferences.translation,
                self.library.preferences.lyric_reading,
                self.library.preferences.show_other_lyric_reading(),
                force,
            );
        }
    }

    unsafe fn seek(&mut self, code: u32) {
        if self.lan_guest() {
            self.scrub = false;
            self.refresh_timeline();
            return;
        }
        if code == TB_THUMBTRACK {
            self.scrub = true;
            self.refresh_timeline();
            return;
        }
        self.scrub = false;
        let mut sought = false;
        if code != SEEK_CANCEL
            && let Some(player) = &mut self.player
        {
            let position = player
                .duration
                .mul_f64(f64::from(self.ui.seek_position()) / 10_000.0);
            match player.seek(position) {
                Ok(()) => {
                    sought = true;
                    self.ui.reset_lyric_follow();
                }
                Err(error) => self.set_status(error),
            }
        }
        self.refresh_timeline();
        self.update_lyrics(sought);
        if sought {
            self.lan_publish(true);
        }
    }

    unsafe fn seek_lyric(&mut self, milliseconds: u64) {
        if self.lan_guest() {
            return;
        }
        if let Some(player) = &mut self.player {
            let position = std::time::Duration::from_millis(milliseconds).min(player.duration);
            match player.seek(position) {
                Ok(()) => self.lan_publish(true),
                Err(error) => self.set_status(error),
            }
        }
        self.ui.reset_lyric_follow();
        self.refresh_timeline();
        self.update_lyrics(true);
    }

    unsafe fn drain(&mut self) {
        while let Ok(work) = self.rx.try_recv() {
            match work {
                Work::Link(ev) => self.on_link(ev),
                Work::Catalog(ev) => self.on_catalog(ev),
                Work::Imported(tracks, auto) => {
                    let first = tracks.first().cloned();
                    let mut existing: HashSet<_> = self
                        .library
                        .local
                        .iter()
                        .map(|track| track.origin.clone())
                        .collect();
                    let before = self.library.local.len();
                    self.library.local.extend(
                        tracks
                            .into_iter()
                            .filter(|track| existing.insert(track.origin.clone())),
                    );
                    let added = self.library.local.len() - before;
                    self.set_status(if first.is_none() {
                        "没有找到支持的音频文件。".into()
                    } else if added == 0 {
                        "所选音乐已在曲库中。".into()
                    } else {
                        format!("已添加 {added} 首歌曲。")
                    });
                    if added > 0 {
                        self.save_soon();
                    }
                    if self.screen == View::Library {
                        self.render_sections();
                        self.request_gallery_covers();
                    }
                    if self.screen == View::Local {
                        self.rebuild(None);
                    }
                    if !self.lan_guest()
                        && let (true, Some(track)) = (auto, first)
                    {
                        self.view(View::Local);
                        let index = self
                            .library
                            .local
                            .iter()
                            .position(|item| item.origin == track.origin)
                            .unwrap_or(0);
                        self.clear_prefetch();
                        self.queue.tracks = self.library.local.clone();
                        self.queue.collection = None;
                        self.queue.source_id = 0;
                        self.queue.collection_epoch = None;
                        self.queue.radio = false;
                        self.start(index);
                    }
                }
                Work::Collection(generation, origin, result)
                    if generation == self.search_generation =>
                {
                    match result {
                        Ok(mut collection) => {
                            catalog_tracks::enrich(self.catalog.as_deref(), &mut collection.tracks);
                            self.online = std::mem::take(&mut collection.tracks);
                            self.online_title.clone_from(&collection.title);
                            self.detail_cover_url.clone_from(&collection.art);
                            let art_id = match origin {
                                Origin::Playlist(id) | Origin::Album(id) | Origin::Artist(id) => id,
                                _ => 0,
                            };
                            let artist = matches!(origin, Origin::Artist(_));
                            self.collection = Some(origin);
                            self.ui.set_detail(collection, art_id, &self.online, artist);
                            if artist {
                                self.request_artist_albums(art_id, generation);
                            }
                            self.set_status("");
                            if self.screen == View::Online {
                                let autoplay = std::mem::take(&mut self.play_on_arrival);
                                self.rebuild(autoplay.then_some(0));
                                if let Some(scroll) = self.saved_detail_scroll
                                    && self.ui.restore_detail_scroll(scroll)
                                {
                                    self.saved_detail_scroll = None;
                                }
                                self.request_detail_thumbnails();
                                self.resolve_track_location();
                                if autoplay {
                                    self.play_selected(true);
                                }
                            }
                            self.request_detail_cover();
                        }
                        Err(error) => self.ui.fail_detail(error),
                    }
                }
                Work::DetailCover(epoch, cover)
                    if epoch == self.search_generation && !self.suspended =>
                {
                    if let Some(cover) = cover {
                        self.ui.detail_cover(cover);
                    }
                }
                Work::ArtistAlbums(epoch, cards, status) if epoch == self.search_generation => {
                    self.ui.append_artist_albums(cards, status);
                    if self.screen == View::Online {
                        if let Some(scroll) = self.saved_detail_scroll
                            && self.ui.restore_detail_scroll(scroll)
                        {
                            self.saved_detail_scroll = None;
                        }
                        self.request_detail_thumbnails();
                    }
                }
                Work::DetailThumbnail(epoch, key, cover) if epoch == self.search_generation => {
                    self.detail_thumbnails_pending.remove(&key);
                    if !self.suspended {
                        self.ui.detail_thumbnail(key, cover);
                        self.request_detail_thumbnails();
                    }
                }
                Work::CollectionBatch(epoch, result) => {
                    if let Ok(mut tracks) = result {
                        catalog_tracks::enrich(self.catalog.as_deref(), &mut tracks);
                        if self.queue.collection_epoch == Some(epoch) {
                            self.clear_prefetch();
                            self.queue.tracks.extend_from_slice(&tracks);
                        }
                        if epoch == self.search_generation && self.collection.is_some() {
                            let start = self.online.len();
                            self.online.extend_from_slice(&tracks);
                            self.ui.append_detail(&tracks);
                            if self.screen == View::Online {
                                self.visible_tracks.extend(start..self.online.len());
                                self.resolve_track_location();
                                if let Some(scroll) = self.saved_detail_scroll
                                    && self.ui.restore_detail_scroll(scroll)
                                {
                                    self.saved_detail_scroll = None;
                                }
                                self.request_detail_thumbnails();
                            }
                        }
                    } else if epoch == self.search_generation && self.screen == View::Online {
                        self.set_status("剩余歌曲加载失败。已加载的歌曲仍可播放。");
                    }
                }
                Work::CollectionComplete(epoch) if epoch == self.search_generation => {
                    self.collection_loading = false;
                    self.resolve_track_location();
                }
                Work::SearchResults(generation, kind, result)
                    if generation == self.search.generation =>
                {
                    self.search.results[search::slot(kind)] = match result {
                        Ok(tracks) => Batch::Ready(tracks.into()),
                        Err(_) => Batch::Failed,
                    };
                    self.render_search();
                }
                Work::SearchArt(generation, images) if generation == self.search.generation => {
                    self.search_art_pending = false;
                    if !self.suspended {
                        self.ui.search_art(images);
                        self.request_search_art();
                    }
                }
                Work::Search(generation, result) if generation == self.search_generation => {
                    if self.followed_artist_view() && !page_transition::running(self.ui.window) {
                        self.ui.begin_page_transition();
                    }
                    match result {
                        Ok((title, mut tracks)) => {
                            catalog_tracks::enrich(self.catalog.as_deref(), &mut tracks);
                            self.online = tracks;
                            self.online_title = title;
                            self.ui.cloud_tools(self.feed == Some(Feed::Cloud));
                            self.set_status(if self.followed_artist_view() {
                                if self.online.is_empty() {
                                    "没有关注的歌手。"
                                } else {
                                    "点击歌手查看详情。"
                                }
                            } else if self.online.is_empty() {
                                "没有找到歌曲。"
                            } else {
                                "双击歌曲即可播放。"
                            });
                            if self.screen == View::Online {
                                self.rebuild(
                                    (self.play_on_arrival
                                        || matches!(self.feed, Some(Feed::Radio | Feed::Daily)))
                                    .then_some(0),
                                );
                                if std::mem::take(&mut self.play_on_arrival) {
                                    self.play_selected(true);
                                }
                            }
                        }
                        Err(error) => self.set_status(error),
                    }
                    page_transition::content_ready(self.ui.window);
                }
                Work::LanQueueBatch(epoch, tracks) => self.lan_queue_details(epoch, tracks),
                Work::LanRequestTitle(room, song, title) => {
                    self.lan_request_title(room, song, title)
                }
                Work::Prefetched(id) => self.prefetch.complete(id),
                Work::LanMetadata(generation, track) if generation == self.generation => {
                    if let Some(index) = self.queue.index
                        && self
                            .queue
                            .tracks
                            .get(index)
                            .is_some_and(|t| t.origin == track.origin)
                    {
                        if let Some(player) = self.player.as_mut()
                            && player.duration.is_zero()
                        {
                            player.duration = Duration::from_millis(track.milliseconds);
                        }
                        self.queue.tracks[index] = track.clone();
                        if self.screen == View::Queue {
                            self.rebuild(Some(index));
                        }
                        self.refresh_player();
                        let catalog = self.catalog.clone();
                        self.send_work(move |tx, hwnd| {
                            if let Some(art) = catalog::cover(catalog.as_deref(), &track, 192) {
                                complete(tx, hwnd, Work::TrackCover(generation, art));
                            }
                        });
                    }
                }
                Work::LxAudio(generation, choice, fallback) if generation == self.generation => {
                    self.catalog_state.lx_playing =
                        matches!(choice, crate::lan_room::RoomAudio::Lx(_));
                    if self.lan_lx() {
                        self.lan.lx_audio = Some(choice);
                        if !self.lan_guest() {
                            self.lan_publish(false);
                        }
                    }
                    if fallback {
                        self.set_status("LX 音源不可用，正在切换到网易云…");
                    }
                }
                Work::SoloLxFallback(generation, reason) if generation == self.generation => {
                    self.catalog_state.solo_lx_reason = Some(reason);
                    self.set_status(format!("{reason}，正在尝试 LX…"));
                }
                Work::Audio(generation, result) if generation == self.generation => {
                    self.pending = None;
                    let duration = self.current().map_or(0, |track| track.milliseconds);
                    let position = std::mem::take(&mut self.restore_at);
                    let output = self.library.preferences.output_device.clone();
                    let guest_open = self.lan_guest_open();
                    if self.lan_guest() && guest_open.is_none() {
                        continue;
                    }
                    match result.and_then(|source| {
                        if let Some((target, playing)) = guest_open {
                            // Do not open an output stream on a paused room, nor
                            // let Player wrap to zero near the end of a shorter edition.
                            let start = playing
                                && (duration == 0 || duration.saturating_sub(target) >= 120);
                            Player::open_with_state(
                                source,
                                duration,
                                self.library.volume,
                                target.min(if duration == 0 { u64::MAX } else { duration }),
                                output,
                                self.library.preferences.equalizer,
                                self.library.preferences.replay_gain,
                                start,
                            )
                        } else {
                            Player::open(
                                source,
                                duration,
                                self.library.volume,
                                position,
                                output,
                                self.library.preferences.equalizer,
                                self.library.preferences.replay_gain,
                            )
                        }
                        .map_err(music::AudioError::Other)
                    }) {
                        Ok(player) => {
                            let duration = player.duration.as_secs();
                            let playing = player.playing();
                            self.player = Some(player);
                            if let (Some(session), Some(Origin::NetEase(id))) = (
                                self.session.clone(),
                                self.current().map(|track| &track.origin),
                            ) {
                                self.listen_track = Some((session, *id, self.queue.source_id));
                                self.listening_since = playing.then(Instant::now);
                            }
                            if let (Some(account), Some(track)) =
                                (self.lastfm.clone(), self.current().cloned())
                            {
                                let time = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map_or(0, |time| time.as_secs());
                                self.lastfm_track = Some((track.clone(), duration, time));
                                self.listening_since = playing.then(Instant::now);
                                if playing {
                                    thread::spawn(move || account.now_playing(&track, duration));
                                }
                            }
                            if self.media_keys.is_none() {
                                self.media_keys = media_keys::MediaKeys::new(self.ui.window).ok();
                            }
                            if matches!(
                                self.current().map(|t| &t.origin),
                                Some(Origin::Authorized(_))
                            ) {
                                self.set_status(self.catalog_state.audio_label.clone());
                            } else if self.catalog_state.lx_playing && !self.lan_active() {
                                let status = self.catalog_state.solo_lx_reason.map_or_else(
                                    || "正在使用 LX 音源。".to_owned(),
                                    |reason| format!("{reason}，正在使用 LX 备用音源。"),
                                );
                                self.set_status(status);
                            } else {
                                self.set_status("");
                            }
                        }
                        Err(music::AudioError::Unavailable) => {
                            self.lan_audio_failed(
                                "本机没有这首歌的播放权限。可登录后重试；也会继续等房主下一首。",
                            );
                            let next = self.queue.index.and_then(|index| {
                                (index + 1 < self.queue.tracks.len()).then_some(index + 1)
                            });
                            if self.auto_skip > 0
                                && let Some(next) = next
                            {
                                self.start_with_fallback(next, self.auto_skip - 1);
                                continue;
                            }
                            if self.session.is_some() {
                                self.set_status(
                                    "网易云未向此账号提供完整音源，可能需要会员或受地区限制。",
                                );
                            } else {
                                self.set_status(
                                    "网易云未向游客提供这首歌的音源，可登录后重试或切歌。",
                                );
                                self.ui.audio_sign_in(true);
                            }
                        }
                        Err(music::AudioError::TimedOut) => {
                            self.lan_audio_failed("等待在线音源响应超时。");
                            self.set_status("等待在线音源响应超时。");
                        }
                        Err(music::AudioError::Other(error)) => {
                            if self.retry_lx_with_netease(position) {
                                continue;
                            }
                            self.lan_audio_failed(&format!("本机音频打开失败：{error}"));
                            self.set_status(error);
                        }
                    }
                    self.refresh_player();
                    self.lan_publish(false);
                }
                Work::Lyrics(generation, lyrics) if generation == self.generation => {
                    self.source_lyrics = lyrics;
                    self.update_lyrics(true);
                }
                Work::Qr(epoch, result) if self.qr_request.complete(epoch) => match result {
                    Ok((key, matrix)) => {
                        self.qr_key = Some(key);
                        self.ui.qr(Some(&matrix));
                        self.ui.qr_status("用网易云音乐 App 扫码并确认。");
                        if !self.suspended {
                            SetTimer(self.ui.window, QR_TIMER, QR_POLL_MS, None);
                        }
                    }
                    Err(error) => self.ui.qr_status(&error),
                },
                Work::QrState(epoch, result) if self.qr_request.complete(epoch) => match result {
                    Ok(QrCheck::Waiting) => self.ui.qr_status("用网易云音乐 App 扫码并确认。"),
                    Ok(QrCheck::Scanned) => self.ui.qr_status("已扫码，请在手机上确认。"),
                    Ok(QrCheck::Expired) => {
                        self.clear_qr();
                        self.ui.qr_status("二维码已过期，请刷新。");
                    }
                    Ok(QrCheck::Authenticated(session)) => self.signed_in(session),
                    Err(_) => self.ui.qr_status("暂时无法查询，稍后自动重试。"),
                },
                Work::Login(epoch, result) if self.form_request.complete(epoch) => match result {
                    Ok(session) => self.signed_in(session),
                    Err(error) => self.ui.account_status(&error),
                },
                Work::Sms(epoch, result) if self.form_request.complete(epoch) => match result {
                    Ok(()) => self.ui.account_status("验证码已发送。"),
                    Err(error) => self.ui.account_status(&error),
                },
                Work::CloudLikes(epoch, result) if epoch == self.avatar_generation => {
                    self.likes_loading = false;
                    if let Ok(ids) = result {
                        self.cloud_likes = Some(ids);
                        self.refresh_detail_likes();
                        self.render_search();
                        self.refresh_player();
                        self.refresh_commands();
                        if self.status == "正在读取网易云喜欢列表，请稍后再试。" {
                            self.set_status("");
                        }
                    } else if self.status.contains("正在读取网易云喜欢列表") {
                        self.set_status("读取网易云喜欢列表失败。请检查网络后再次点击收藏。");
                    }
                }
                Work::Liked(epoch, id, liked, result) if epoch == self.avatar_generation => {
                    self.likes_pending.remove(&id);
                    match result {
                        Ok(()) => {
                            if let Some(ids) = &mut self.cloud_likes {
                                if liked {
                                    ids.insert(id);
                                } else {
                                    ids.remove(&id);
                                }
                            }
                            self.refresh_detail_likes();
                            self.render_search();
                            self.refresh_commands();
                            self.refresh_player();
                            self.set_status(if liked {
                                "已添加到网易云喜欢。"
                            } else {
                                "已从网易云喜欢移除。"
                            });
                        }
                        Err(error) => self.set_status(error),
                    }
                }
                Work::Video(generation, name, result) if generation == self.video_generation => {
                    match result {
                        Ok(url) => {
                            if let Some(player) = &mut self.player {
                                player.pause();
                            }
                            self.pause_listen();
                            self.set_status("");
                            self.refresh_player();
                            if let Err(error) = video::open(self.ui.window, &url, &name) {
                                self.set_status(error);
                            }
                        }
                        Err(error) => self.set_status(error),
                    }
                }
                Work::Radio(result)
                    if !self.lan_guest()
                        && self
                            .queue
                            .index
                            .is_some_and(|index| index + 1 == self.queue.tracks.len())
                        && self.player.is_none() =>
                {
                    match result {
                        Ok((_, tracks)) if !tracks.is_empty() => {
                            let next = self.queue.tracks.len();
                            self.clear_prefetch();
                            self.queue.tracks.extend(tracks);
                            self.queue.radio = true;
                            self.start(next);
                        }
                        Ok(_) => self.set_status("私人 FM 暂无更多歌曲。"),
                        Err(error) => self.set_status(error),
                    }
                }
                Work::Intelligence(request, result)
                    if self.intelligence_request == Some(request) =>
                {
                    self.intelligence_request = None;
                    // Ignore stale responses rather than replacing playback
                    // chosen after the request or coming from a signed-out account.
                    if self.lan_guest() || request != (self.avatar_generation, self.generation) {
                        continue;
                    }
                    match result {
                        Ok(list) => {
                            let count = list.tracks.len();
                            self.clear_prefetch();
                            self.queue.tracks = list.tracks;
                            self.queue.radio = false;
                            self.queue.source_id = list.playlist_id;
                            // The suggested songs are not necessarily present
                            // in the source playlist, so locate them in Queue.
                            self.queue.collection = None;
                            self.queue.collection_epoch = None;
                            self.start_with_fallback(0, count.saturating_sub(1).min(8));
                            self.set_status(format!("心动模式 · 正在缓冲，已推荐 {count} 首。"));
                        }
                        Err(error) => self.set_status(error),
                    }
                }
                Work::Edited(result, refresh) => match result {
                    Ok(()) if refresh && self.screen == View::Online => {
                        if self.feed == Some(Feed::Cloud) {
                            self.online_command(OnlineCommand::Feed(Feed::Cloud));
                        } else if let Some(id) = self.playlist {
                            self.open_collection(Origin::Playlist(id), "歌单".into());
                        } else {
                            self.online_command(OnlineCommand::Feed(Feed::MyPlaylists));
                        }
                    }
                    Ok(()) => self.set_status("已同步到网易云。"),
                    Err(error) => self.set_status(error),
                },
                Work::PickPlaylist(song, result) => match result {
                    Ok(playlists) if playlists.is_empty() => {
                        self.set_status("暂无可编辑的自建歌单，可从发现菜单新建。")
                    }
                    Ok(playlists) => {
                        if let Some(playlist) = self.ui.pick_playlist(&playlists) {
                            self.edit_playlist(
                                netease::Edit::Tracks {
                                    playlist,
                                    song,
                                    add: true,
                                },
                                false,
                            );
                        } else {
                            self.set_status("");
                        }
                    }
                    Err(error) => self.set_status(error),
                },
                Work::LastFmStart(generation, result) if generation == self.lastfm_generation => {
                    match result {
                        Ok((pending, address)) => {
                            self.lastfm_pending = Some(pending);
                            self.ui.open_url(address.as_str());
                            self.set_status("在浏览器中授权，然后选择「完成 Last.fm 授权」。");
                        }
                        Err(error) => self.set_status(error),
                    }
                }
                Work::CloudUpload(count, errors) => {
                    if !errors.is_empty() {
                        self.set_status(format!(
                            "已上传 {count} 首，有 {} 首失败。{}",
                            errors.len(),
                            errors[0]
                        ));
                    } else if self.screen == View::Online && self.feed == Some(Feed::Cloud) {
                        self.online_command(OnlineCommand::Feed(Feed::Cloud));
                    } else {
                        self.set_status(format!("已上传 {count} 首到网易云盘。"));
                    }
                }
                Work::LastFmFinish(generation, result) if generation == self.lastfm_generation => {
                    match result {
                        Ok(account) => {
                            self.lastfm_pending = None;
                            let name = account.name.clone();
                            let saved = account.save(&self.state_file).is_ok();
                            self.lastfm = Some(account);
                            self.set_status(if saved {
                                format!("已连接 Last.fm · {name}")
                            } else {
                                "已连接 Last.fm，本次授权未能写入本机。".into()
                            });
                        }
                        Err(error) => self.set_status(error),
                    }
                }
                Work::HomeSection(epoch, feed, Ok(section)) if epoch == self.home_generation => {
                    self.sections[feed.section()] = Some(section);
                    if matches!(self.screen, View::Home | View::Explore) {
                        self.render_sections();
                    }
                }
                Work::GalleryCover(id, url, cover) => {
                    let key = (id, url);
                    self.gallery_pending.remove(&key);
                    if !self.suspended {
                        if let Some(cover) = cover {
                            self.gallery_retry.remove(&key);
                            self.ui.cover(id, key.1, cover);
                        } else {
                            let failure =
                                self.gallery_retry.entry(key).or_insert((0, Instant::now()));
                            failure.0 += 1;
                            failure.1 =
                                Instant::now() + Duration::from_secs(u64::from(failure.0) * 2);
                        }
                        self.request_gallery_covers();
                    }
                }
                Work::ProfileAvatar(epoch, cover, url) if epoch == self.avatar_generation => {
                    if let Some(session) = &mut self.session {
                        session.cache_avatar_url(url);
                    }
                    self.ui.avatar(Some(cover));
                }
                Work::TrackCover(epoch, cover) if epoch == self.generation && !self.suspended => {
                    self.ui.track_cover(Some(cover))
                }
                Work::ThemeImageLoaded(slot, epoch, cover)
                    if epoch == self.theme_epoch[slot.index()] =>
                {
                    native::theme_background(slot, cover);
                    self.ui.theme(&self.library.preferences);
                    settings::appearance_image_result(self, slot, "");
                }
                Work::ThemeImageImported(slot, epoch, result)
                    if epoch == self.theme_epoch[slot.index()] =>
                {
                    self.theme_import = None;
                    let note = match result.and_then(|pending| {
                        appearance::apply_import(&self.state_file, slot, pending)
                    }) {
                        Ok(cover) => {
                            self.library.preferences.themes.edit(slot).image = true;
                            native::theme_background(slot, Some(cover));
                            self.refresh_appearance();
                            "背景已保存在本机，只用于这套主题。".to_owned()
                        }
                        Err(e) => e,
                    };
                    settings::appearance_image_result(self, slot, &note);
                }
                Work::LibraryPlaylistEdit(epoch, id, result) if epoch == self.avatar_generation => {
                    match result {
                        Ok(()) => {
                            if let Some(library) = self.my_playlists.as_mut() {
                                library.kinds.remove(&id);
                                library.section.tiles.retain(|tile| tile.id != id);
                            }
                            if self.screen == View::Library {
                                self.render_sections();
                            }
                            self.set_status("已同步到网易云。");
                        }
                        Err(error) => self.set_status(error),
                    }
                }
                Work::LibraryPlaylists(epoch, result) if epoch == self.library_generation => {
                    self.library_loading = false;
                    match result {
                        Ok(section) => {
                            self.my_playlists = Some(section);
                            if self.screen == View::Library {
                                self.set_status("");
                                self.render_sections();
                                self.request_gallery_covers();
                            }
                        }
                        Err(error) if self.screen == View::Library => self.set_status(error),
                        Err(_) => {}
                    }
                }
                _ => {}
            }
        }
    }

    unsafe fn command(&mut self, id: i32) {
        match id {
            HOME => self.view(View::Home),
            EXPLORE => self.view(View::Explore),
            NAV_BACK => self.step_navigation(false),
            NAV_FORWARD => self.step_navigation(true),
            PROFILE => self.ui.profile_menu(self.session.is_some()),
            LOCAL => self.view(View::Library),
            LIB_LOCAL => self.view(View::Local),
            LIB_PLAYLISTS => {
                if self.screen != View::Library {
                    self.view(View::Library);
                }
                if self.session.is_none() {
                    self.set_status("登录网易云后，账号歌单和封面会在此显示。");
                } else if self.my_playlists.is_some() {
                    self.ui.reveal_playlists();
                    self.request_gallery_covers();
                } else {
                    self.open_library();
                }
            }
            LIB_SIGN_IN | AUDIO_SIGN_IN => {
                self.login_return = Some(self.screen);
                self.retry_after_login = id == AUDIO_SIGN_IN;
                self.view(View::Account);
                self.ui.audio_sign_in(false);
                self.set_status(if id == AUDIO_SIGN_IN {
                    "登录完成后将重试当前歌曲。"
                } else {
                    "登录后会加载歌单和封面。"
                });
            }
            LIB_CLOUD | LIB_RECENT => {
                let feed = match id {
                    LIB_CLOUD => Feed::Cloud,
                    _ => Feed::Recent,
                };
                self.online_command(OnlineCommand::Feed(feed));
            }
            DISCOVER_RECOMMENDED | DISCOVER_CHARTS | DISCOVER_ARTISTS | DISCOVER_ALBUMS => {
                let category = match id {
                    DISCOVER_CHARTS => HomeFeed::Charts,
                    DISCOVER_ARTISTS => HomeFeed::Artists,
                    DISCOVER_ALBUMS => HomeFeed::Albums,
                    _ => HomeFeed::Recommended,
                };
                if self.explore_feed != category {
                    self.ui.begin_page_transition();
                    self.gallery_retry.clear();
                    self.explore_feed = category;
                }
                self.render_sections();
            }
            CLOUD_UPLOAD => {
                let Some(session) = self.session.clone() else {
                    self.require_login();
                    return;
                };
                let files = self.ui.pick_files();
                self.drain();
                if !files.is_empty() {
                    self.set_status("正在上传到你的网易云盘…");
                    self.send_work(move |tx, hwnd| {
                        let mut count = 0;
                        let mut errors = Vec::new();
                        for file in files {
                            match netease::upload(&session, &file) {
                                Ok(()) => count += 1,
                                Err(error) => errors.push(error),
                            }
                        }
                        complete(tx, hwnd, Work::CloudUpload(count, errors));
                    });
                }
            }
            NETEASE => self.view(View::Online),
            FAVORITES => self.view(View::Favorites),
            QUEUE => self.view(View::Queue),
            ACCOUNT => self.view(View::Account),
            SETTINGS => {
                if !settings::open(self.ui.window, &self.library.preferences) {
                    self.set_status("无法打开设置窗口。");
                }
                self.drain();
            }
            FIND => self.submit_search(),
            SEARCH_CLEAR => self.clear_search(),
            id if SEARCH_TABS.contains(&id) => {
                let tab = SEARCH_TABS
                    .iter()
                    .position(|&candidate| id == candidate)
                    .unwrap();
                self.choose_search_tab(tab.checked_sub(1).map(|index| search::KINDS[index]));
            }
            ONLINE_MENU => self.ui.online_menu(),
            POPUP_ONLINE_FIRST..=POPUP_CREATE_PLAYLIST if self.screen == View::Library => {
                let command = ONLINE_FEEDS
                    .get((id - POPUP_ONLINE_FIRST) as usize)
                    .copied()
                    .map(OnlineCommand::Feed)
                    .unwrap_or(OnlineCommand::CreatePlaylist);
                self.online_command(command);
            }
            POPUP_HEART_MODE if self.screen == View::Library => self.start_intelligence(),
            LISTEN_ROOM => self.lan_window(),
            LISTEN_ACCEPT | LISTEN_DENY | LISTEN_DISMISS => {
                if let Some((review, approve)) = self.ui.take_listen_decision() {
                    self.lan_badge_decide(review, approve);
                }
            }
            POPUP_DETAIL_FIRST..=POPUP_DETAIL_LAST => {
                self.detail_menu_action(id - POPUP_DETAIL_FIRST)
            }
            ADD_FILES => {
                let paths = self.ui.pick_files();
                self.add(paths, false);
                self.drain();
            }
            FOLDER => {
                let paths = self.ui.pick_folder().into_iter().collect();
                self.add(paths, false);
                self.drain();
            }
            DETAIL_ALBUMS => {
                self.saved_detail_scroll = None;
                self.ui.reveal_artist_albums();
                self.request_detail_thumbnails();
            }
            DETAIL_PLAY => {
                self.ui.select_index(0);
                self.play_selected(true);
            }
            DETAIL_MENU => self.detail_menu(),
            PLAY_ROW => self.play_row(),
            SAVE_ROW => self.favorite_row(),
            PREVIOUS => self.move_queue(false, false),
            TOGGLE => self.toggle(),
            NEXT => self.move_queue(true, false),
            MODE | SHUFFLE if self.lan_guest() => self.set_status("播放顺序跟随房主。"),
            MODE => {
                self.clear_prefetch();
                self.mode = self.mode.cycle();
                self.refresh_player();
            }
            SHUFFLE => {
                self.clear_prefetch();
                self.shuffle = !self.shuffle;
                self.ui.shuffle(self.shuffle);
            }
            FAVORITE_NOW => self.keyboard_action(5),
            LYRICS => {
                let slide = !self.ui.lyrics_fullscreen()
                    && lyrics_transition::begin(self.ui.window, !self.ui.lyrics_open());
                self.ui.toggle_lyrics();
                self.update_lyrics(true);
                self.reset_playback_timer();
                if slide {
                    lyrics_transition::finish(self.ui.window);
                }
                if self.ui.lyrics_open() && !self.ui.has_large_track_cover() {
                    if let Some(track) = self.current().cloned() {
                        let epoch = self.generation;
                        let catalog = self.catalog.clone();
                        self.send_work(move |tx, hwnd| {
                            if let Some(cover) = catalog::cover(catalog.as_deref(), &track, 512) {
                                complete(tx, hwnd, Work::TrackCover(epoch, cover));
                            }
                        });
                    }
                } else {
                    self.request_detail_thumbnails();
                    self.request_search_art();
                    self.request_gallery_covers();
                }
            }
            LYRICS_ADD => self.add_now_to_playlist(),
            LYRICS_EXPAND => {
                lyrics_transition::cancel(self.ui.window);
                self.ui.toggle_lyrics_fullscreen();
            }
            LOCATE_TRACK => self.locate_track(),
            TRAY_RESTORE => self.restore(),
            TRAY_QUIT => self.quit(),
            QR => self.refresh_qr(),
            PHONE => self.auth_method(LoginMethod::Phone),
            EMAIL => self.auth_method(LoginMethod::Email),
            AUTH_SUBMIT => self.authenticate(),
            SEND_CODE => self.sms(),
            AUTH_LOGOUT => self.logout(),
            _ => {}
        }
    }

    unsafe fn setting(&mut self, setting: Setting) {
        if matches!(
            setting,
            Setting::Quality(_) | Setting::SoloLxFirst | Setting::CacheLimit | Setting::ClearCache
        ) {
            self.clear_prefetch();
        }
        if let Setting::Appearance(appearance) = setting {
            self.library.preferences.appearance = appearance;
            self.refresh_appearance();
            return;
        }
        let preferences = &mut self.library.preferences;
        match setting {
            Setting::CatalogLxImport
            | Setting::CatalogLxToggle
            | Setting::CatalogBuiltin
            | Setting::CatalogOpen => {
                self.catalog_setting(setting);
                return;
            }
            Setting::Appearance(_) => unreachable!("handled before preferences are borrowed"),
            Setting::Accent(accent) => preferences.accent = accent,
            Setting::Quality(quality) => preferences.quality = quality,
            Setting::LxQuality(quality) => preferences.lx_quality = quality,
            Setting::SoloLxFirst => preferences.solo_lx_first = !preferences.solo_lx_first,
            Setting::ReplayGain => {
                preferences.replay_gain = !preferences.replay_gain;
                if let Some(player) = &self.player {
                    player.set_replay_gain(preferences.replay_gain);
                }
            }
            Setting::Translation => preferences.translation = !preferences.translation,
            Setting::Reading(reading) => {
                preferences.other_lyric_reading = Some(preferences.show_other_lyric_reading());
                preferences.lyric_reading = reading;
            }
            Setting::OtherReading => {
                preferences.other_lyric_reading = Some(!preferences.show_other_lyric_reading());
            }
            Setting::Global => preferences.global_shortcuts = !preferences.global_shortcuts,
            Setting::CloseBehavior(to_tray) => preferences.close_to_tray = to_tray,
            Setting::Animation(mode) => {
                preferences.set_animation_mode(mode);
                native::set_animation_preference(mode);
                if !native::client_motion_enabled() {
                    page_transition::cancel(self.ui.window);
                    lyrics_transition::cancel(self.ui.window);
                    cover_transition::cancel(self.ui.window);
                    lyric_follow::settle(self.ui.window);
                    native::stop_button_motion();
                    native::account_menu::settle_motion();
                    settings::settle_motion();
                }
                self.save_soon();
                return;
            }
            Setting::ResetShortcuts => {
                let current = music::Preferences::default();
                preferences.local_keys = current.local_keys;
                preferences.global_keys = current.global_keys;
            }
            Setting::CacheLimit => {
                let Some(value) = self.ui.prompt(
                    "缓存上限（MiB，输入 0 关闭）",
                    &preferences.cache_mib.to_string(),
                ) else {
                    return;
                };
                let Some(value) = value
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|value| *value <= 8192)
                else {
                    self.set_status("请输入 0 到 8192 之间的整数。");
                    return;
                };
                preferences.cache_mib = value;
                let cache = music::Cache::new(&self.state_file, value);
                thread::spawn(move || {
                    let _ = cache.trim(false);
                });
            }
            Setting::ClearCache => {
                if self.ui.confirm("清除轻音下载的在线音频缓存？") {
                    let cache = music::Cache::new(&self.state_file, preferences.cache_mib);
                    self.set_status(if cache.trim(true).is_ok() {
                        "已清除音频缓存。"
                    } else {
                        "无法清除部分音频缓存。"
                    });
                }
                return;
            }
            Setting::LastFmAuthorize => {
                let Some(key) = self.ui.prompt("Last.fm API Key", "") else {
                    return;
                };
                let Some(secret) = self.ui.secret_prompt("Last.fm Shared Secret") else {
                    return;
                };
                self.lastfm_generation += 1;
                let generation = self.lastfm_generation;
                self.set_status("正在向 Last.fm 申请授权…");
                self.send_work(move |tx, hwnd| {
                    complete(
                        tx,
                        hwnd,
                        Work::LastFmStart(
                            generation,
                            lastfm::start(key.trim().to_owned(), secret.trim().to_owned()),
                        ),
                    )
                });
                return;
            }
            Setting::LastFmFinish => {
                if let Some(pending) = self.lastfm_pending.clone() {
                    self.lastfm_generation += 1;
                    let generation = self.lastfm_generation;
                    self.send_work(move |tx, hwnd| {
                        complete(tx, hwnd, Work::LastFmFinish(generation, pending.finish()))
                    });
                } else {
                    self.set_status("请先选择「连接 Last.fm」。");
                }
                return;
            }
            Setting::LastFmDisconnect => {
                self.lastfm_generation += 1;
                self.lastfm_pending = None;
                self.lastfm_track = None;
                self.lastfm = None;
                let removed = std::fs::remove_file(self.state_file.with_file_name("lastfm.dat"));
                self.set_status(
                    if removed.is_ok()
                        || removed.is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                    {
                        "已断开 Last.fm。"
                    } else {
                        "已断开本次连接，但无法删除本机授权文件。"
                    },
                );
                return;
            }
            Setting::Shortcut(index, global) => {
                let keys = if global {
                    &mut preferences.global_keys
                } else {
                    &mut preferences.local_keys
                };
                let Some(text) = self.ui.prompt(
                    &format!("{}，例如 Ctrl+Alt+P", KEY_NAMES[index]),
                    &shortcut_text(keys[index]),
                ) else {
                    return;
                };
                let Some(parsed) = parse_shortcut(&text) else {
                    self.set_status("请输入有效的组合键，例如 Ctrl+Alt+P。");
                    return;
                };
                if keys
                    .iter()
                    .enumerate()
                    .any(|(other, &key)| other != index && key == parsed)
                {
                    self.set_status("该快捷键已分配给另一个操作。");
                    return;
                }
                keys[index] = parsed;
            }
        }
        self.ui.theme(preferences);
        self.update_lyrics(true);
        self.register_shortcuts();
        self.save_soon();
    }

    unsafe fn settings_output(&mut self, device: Option<String>) -> bool {
        if let Some(player) = &mut self.player
            && let Err(error) = player.set_device(device.clone())
        {
            self.set_status(error);
            self.refresh_player();
            return false;
        }
        self.library.preferences.output_device = device;
        self.refresh_player();
        self.save_soon();
        true
    }

    unsafe fn register_shortcuts(&mut self) {
        let mut conflict = false;
        for (index, key) in self.library.preferences.global_keys.iter().enumerate() {
            let id = HOTKEY_BASE + index as i32;
            UnregisterHotKey(self.ui.window, id);
            if self.library.preferences.global_shortcuts
                && RegisterHotKey(self.ui.window, id, key.modifiers | MOD_NOREPEAT, key.key) == 0
            {
                conflict = true;
            }
        }
        if conflict {
            self.set_status("部分全局快捷键已被其他程序占用。");
        }
    }

    unsafe fn keyboard_action(&mut self, index: usize) {
        match index {
            0 => self.toggle(),
            1 => self.move_queue(true, false),
            2 => self.move_queue(false, false),
            3 => self.change_volume(5),
            4 => self.change_volume(-5),
            5 => {
                if let Some(track) = self.current().cloned() {
                    self.favorite_track(track);
                }
            }
            6 if self.suspended || IsIconic(self.ui.window) != 0 => self.restore(),
            6 => {
                PostMessageW(self.ui.window, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0);
            }
            _ => {}
        }
    }

    unsafe fn change_volume(&mut self, amount: i32) {
        let volume = (self.library.volume + amount).clamp(0, 100);
        self.library.volume = volume;
        self.ui.set_volume(volume);
        if let Some(player) = &mut self.player {
            player.set_volume(volume);
        }
        self.save_soon();
    }

    unsafe fn scroll_volume(&mut self, delta: i32) {
        let delta = self.volume_wheel_delta + delta;
        let step = WHEEL_DELTA as i32;
        self.volume_wheel_delta = delta % step;
        let notches = delta / step;
        if notches != 0 {
            self.change_volume(notches * 5);
        }
    }

    unsafe fn suspend_window(&mut self) {
        if self.suspended {
            return;
        }
        settings::close(self);
        self.suspended = true;
        KillTimer(self.ui.window, QR_TIMER);
        KillTimer(self.ui.window, LYRICS_FOLLOW_TIMER);
        lyric_follow::settle(self.ui.window);
        cover_transition::discard_prepared(self.ui.window);
        KillTimer(self.ui.window, GALLERY_RETRY_TIMER);
        self.ui.release_covers();
        self.refresh_player();
    }

    unsafe fn quit(&mut self) {
        self.lan_leave("已离开局域网房间。");
        lan_room::close(self.ui.window);
        self.save();
        if let Some(pending) = self.pending.take() {
            pending.store(true, Ordering::Relaxed);
        }
        self.player = None;
        video::close();
        self.ui.tray_remove();
        PostQuitMessage(0);
    }

    unsafe fn restore(&mut self) {
        let show = if IsIconic(self.ui.window) != 0 {
            SW_RESTORE
        } else {
            SW_SHOW
        };
        ShowWindow(self.ui.window, show);
        SetForegroundWindow(self.ui.window);
        self.resume_window();
    }

    unsafe fn resume_window(&mut self) {
        self.suspended = false;
        self.ui.layout();
        self.refresh_player();
        self.update_lyrics(true);
        self.request_search_art();
        if self.screen == View::Account && self.session.is_none() && self.qr_key.is_some() {
            SetTimer(self.ui.window, QR_TIMER, QR_POLL_MS, None);
        }
        if self.screen == View::Online && self.collection.is_some() {
            self.request_detail_cover();
        }
        self.request_detail_thumbnails();
        self.gallery_retry.clear();
        self.request_gallery_covers();
        if let Some(track) = self
            .current()
            .cloned()
            .filter(|_| !self.ui.has_track_cover())
        {
            let epoch = self.generation;
            let catalog = self.catalog.clone();
            self.send_work(move |tx, hwnd| {
                if let Some(cover) = catalog::cover(catalog.as_deref(), &track, 192) {
                    complete(tx, hwnd, Work::TrackCover(epoch, cover));
                }
            });
        }
    }
}

fn wait_for_netease<T: Send + 'static>(
    prefetched: Option<prefetch::Attempt<T>>,
    cancelled: &AtomicBool,
    idle_timeout: Duration,
    open: impl FnOnce(Arc<AtomicBool>, Arc<music::AudioProgress>) -> Result<T, music::AudioError>
    + Send
    + 'static,
) -> Result<T, music::AudioError> {
    if cancelled.load(Ordering::Acquire) {
        return Err("已取消播放。".into());
    }
    if let Some(mut attempt) = prefetched {
        match attempt.take_ready() {
            None => return attempt.wait(cancelled, idle_timeout),
            Some(result @ (Ok(_) | Err(music::AudioError::Unavailable))) => return result,
            // A speculative request can fail before the user reaches this song.
            Some(Err(_)) => {}
        }
    }
    let (attempt, fetch) = prefetch::Attempt::pair(0);
    thread::Builder::new()
        .name("kumori-netease-start".into())
        .spawn(move || {
            let result = open(fetch.cancel.clone(), fetch.progress.clone());
            fetch.finish(result);
        })
        .map_err(|_| music::AudioError::Other("无法启动网易云取音请求。".into()))?;
    attempt.wait(cancelled, idle_timeout)
}

fn get_online_audio(
    id: u64,
    cancelled: Arc<AtomicBool>,
    session: Option<&Session>,
    quality: Quality,
    cache: music::Cache,
    progress: Option<Arc<music::AudioProgress>>,
) -> std::result::Result<music::Prepared, music::AudioError> {
    if cancelled.load(Ordering::Acquire) {
        return Err("已取消播放。".into());
    }
    let user = session.map_or(0, Session::id);
    if let Some(file) = cache.open(user, id, quality) {
        return Ok(music::Prepared::File(file, 1.0));
    }
    let prepare = |url: Option<&str>| {
        if cancelled.load(Ordering::Relaxed) {
            return Err("已取消播放。".into());
        }
        let commit = music::CommitCache {
            cache: cache.clone(),
            user,
            song: id,
            quality,
        };
        music::open_online(
            id,
            cancelled.clone(),
            url,
            true,
            Some(commit),
            progress.clone(),
        )
    };
    let Some(session) = session else {
        return prepare(None);
    };
    let account = match netease::stream(session, id, quality, &cancelled) {
        Ok(Some(url)) => {
            if let Some(progress) = &progress {
                progress.mark();
            }
            prepare(Some(&url))
        }
        Ok(None) => Err(music::AudioError::Unavailable),
        Err(error) => Err(music::AudioError::Other(error)),
    };
    match account {
        Ok(prepared) => Ok(prepared),
        Err(account_error) => match prepare(None) {
            Ok(prepared) => Ok(prepared),
            Err(music::AudioError::Unavailable) => Err(account_error),
            Err(error) => Err(error),
        },
    }
}

fn valid_phone(phone: &str) -> bool {
    phone.len() == 11 && phone.bytes().all(|byte| byte.is_ascii_digit())
}

fn login_input(
    method: LoginMethod,
    name: String,
    password: String,
    code: String,
) -> std::result::Result<Login, &'static str> {
    let name = name.trim().to_owned();
    match method {
        LoginMethod::Email => {
            if !name.split_once('@').is_some_and(|(user, domain)| {
                !user.is_empty() && !domain.is_empty() && !domain.contains('@')
            }) || name.chars().any(char::is_whitespace)
            {
                return Err("请输入网易云账号邮箱。");
            }
            if password.is_empty() {
                return Err("请输入密码。");
            }
            Ok(Login::Email(name, password))
        }
        LoginMethod::Phone => {
            if !valid_phone(&name) {
                return Err("请输入 11 位中国大陆手机号。");
            }
            let code = code.trim();
            if !code.is_empty() {
                if !code.bytes().all(|b| b.is_ascii_digit()) {
                    return Err("验证码须为数字。");
                }
                Ok(Login::PhoneCode(name, code.to_owned()))
            } else if !password.is_empty() {
                Ok(Login::PhonePassword(name, password))
            } else {
                Err("请输入密码或短信验证码。")
            }
        }
    }
}

fn parse_shortcut(input: &str) -> Option<Shortcut> {
    let mut modifiers = 0;
    let mut key = None;
    for part in input.trim().to_uppercase().split('+').map(str::trim) {
        match part {
            "CTRL" => modifiers |= MOD_CONTROL,
            "ALT" => modifiers |= MOD_ALT,
            "SHIFT" => modifiers |= MOD_SHIFT,
            _ if key.is_some() => return None,
            "UP" => key = Some(VK_UP as u32),
            "DOWN" => key = Some(VK_DOWN as u32),
            "LEFT" => key = Some(VK_LEFT as u32),
            "RIGHT" => key = Some(VK_RIGHT as u32),
            text if text.len() == 1 && text.as_bytes()[0].is_ascii_alphanumeric() => {
                key = Some(text.as_bytes()[0] as u32)
            }
            _ => return None,
        }
    }
    (modifiers & (MOD_ALT | MOD_CONTROL) != 0)
        .then(|| Shortcut {
            modifiers,
            key: key.unwrap_or(0),
        })
        .filter(|key| key.key != 0)
}

fn shortcut_text(shortcut: Shortcut) -> String {
    let mut parts = Vec::new();
    for (flag, text) in [
        (MOD_CONTROL, "Ctrl"),
        (MOD_ALT, "Alt"),
        (MOD_SHIFT, "Shift"),
    ] {
        if shortcut.modifiers & flag != 0 {
            parts.push(text.to_owned());
        }
    }
    parts.push(match shortcut.key {
        0x25 => "Left".to_owned(),
        0x26 => "Up".to_owned(),
        0x27 => "Right".to_owned(),
        0x28 => "Down".to_owned(),
        key => char::from_u32(key).unwrap_or('?').to_string(),
    });
    parts.join("+")
}

fn complete(tx: mpsc::Sender<Work>, hwnd: usize, work: Work) {
    if tx.send(work).is_ok() {
        unsafe {
            PostMessageW(hwnd as HWND, WORK, 0, 0);
        }
    }
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match message {
        WM_NCDESTROY => {
            cover_transition::cancel(hwnd);
            cover_transition::discard_prepared(hwnd);
            page_transition::cancel(hwnd);
            lyrics_transition::cancel(hwnd);
            lyric_follow::settle(hwnd);
        }
        WM_TIMER if wp == cover_transition::TIMER => {
            cover_transition::tick(hwnd);
            return 0;
        }
        WM_TIMER if wp == page_transition::TIMER => {
            page_transition::tick(hwnd);
            return 0;
        }
        WM_TIMER if wp == lyric_follow::TIMER => {
            lyric_follow::tick(hwnd);
            return 0;
        }
        WM_WINDOWPOSCHANGING if lp != 0 => {
            let flags = (*(lp as *const WINDOWPOS)).flags;
            if flags & (SWP_NOMOVE | SWP_NOSIZE) != (SWP_NOMOVE | SWP_NOSIZE) {
                page_transition::cancel(hwnd);
                lyrics_transition::cancel(hwnd);
                cover_transition::cancel(hwnd);
            }
        }
        WM_ACTIVATE if wp as u16 as u32 == WA_INACTIVE => {
            page_transition::cancel(hwnd);
            lyrics_transition::cancel(hwnd);
            cover_transition::cancel(hwnd);
        }
        WM_SHOWWINDOW if wp == 0 => {
            page_transition::cancel(hwnd);
            lyrics_transition::cancel(hwnd);
            cover_transition::cancel(hwnd);
            lyric_follow::settle(hwnd);
        }
        WM_ENTERSIZEMOVE => {
            native::frost_window_resizing(true);
            page_transition::cancel(hwnd);
            lyrics_transition::cancel(hwnd);
            cover_transition::cancel(hwnd);
            lyric_follow::settle(hwnd);
        }
        WM_EXITSIZEMOVE => native::frost_window_resizing(false),
        WM_SIZE | WM_DPICHANGED | WM_CLOSE | WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
            page_transition::cancel(hwnd);
            lyrics_transition::cancel(hwnd);
            cover_transition::cancel(hwnd);
            lyric_follow::settle(hwnd);
        }
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            paint(hwnd);
            return 0;
        }
        WM_DRAWITEM if lp != 0 => {
            draw_button(&*(lp as *const DRAWITEMSTRUCT));
            return 1;
        }
        WM_CTLCOLORBTN => return GetStockObject(NULL_BRUSH) as LRESULT,
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
            return control_color(message, wp as HDC, lp as HWND);
        }
        WM_NOTIFY if lp != 0 => {
            let info = &*(lp as *const NMHDR);
            if info.idFrom == LIST as usize && info.code == LVN_GETDISPINFOW {
                list_display(&mut *(lp as *mut NMLVDISPINFOW));
                return 0;
            }
            if info.idFrom == LIST as usize && info.code == NM_CUSTOMDRAW {
                return list_paint(lp);
            }
        }
        WM_GETMINMAXINFO if lp != 0 => {
            let info = &mut *(lp as *mut MINMAXINFO);
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            info.ptMinTrackSize.x = 1080 * dpi / 96;
            info.ptMinTrackSize.y = 620 * dpi / 96;
            return 0;
        }
        _ => {}
    }
    let handled = APP.with(|cell| {
        let mut slot = cell.try_borrow_mut().ok()?;
        let app = slot.as_mut()?;
        match message {
            WM_COMMAND if lp != 0 && (wp >> 16) == BN_CLICKED as usize => {
                // A navigation command may snapshot the outgoing page. Don't
                // let an undisplayed tap animation alter that first frame.
                app.command(wp as u16 as i32);
                if IsWindowVisible(lp as HWND) != 0 {
                    native::animate_click(lp as HWND);
                }
            }
            WM_COMMAND
                if lp == 0
                    && matches!(
                        wp as i32, ACCOUNT | SETTINGS | AUTH_LOGOUT | TRAY_QUIT | NAV_BACK | NAV_FORWARD
                            | POPUP_ONLINE_FIRST..=POPUP_CREATE_PLAYLIST
                            | POPUP_DETAIL_FIRST..=POPUP_DETAIL_LAST
                            | POPUP_HEART_MODE | LISTEN_ACCEPT | LISTEN_DENY | LISTEN_DISMISS
                    ) =>
            {
                app.command(wp as i32)
            }
            WM_COMMAND => return None,
            WM_NOTIFY if lp != 0 => {
                let info = &*(lp as *const NMHDR);
                if info.idFrom == LIST as usize {
                    match info.code {
                        NM_DBLCLK => app.play_row(),
                        NM_RCLICK => {
                            app.row_menu();
                            app.drain();
                        }
                        LVN_ITEMCHANGED | LVN_ODSTATECHANGED => app.refresh_commands(),
                        _ => {}
                    }
                }
            }
            WM_HSCROLL if lp != 0 && lp as HWND == app.ui.seek => app.seek(wp as u16 as u32),
            WM_HSCROLL if lp != 0 && lp as HWND == app.ui.volume => {
                let volume = app.ui.volume_position();
                app.library.volume = volume;
                app.volume_dirty = true;
                if let Some(player) = &mut app.player {
                    player.set_volume(volume);
                }
                // The trackbar may invalidate only the thumb. The filled rail also changed.
                InvalidateRect(app.ui.volume, null(), 0);
                if wp as u16 as u32 == TB_ENDTRACK {
                    app.save();
                }
            }
            WM_MOVE | WM_ENTERSIZEMOVE => native::account_menu::dismiss(),
            WM_SIZE if wp as u32 == SIZE_MINIMIZED => {
                native::account_menu::dismiss();
                app.suspend_window();
            }
            WM_SIZE if app.suspended => {
                if IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 {
                    app.resume_window();
                }
            }
            WM_SIZE => {
                app.ui.layout();
                app.request_gallery_covers();
                app.request_detail_thumbnails();
                app.request_search_art();
            }
            WM_EXITSIZEMOVE => app.ui.repaint_layout(true),
            WM_DPICHANGED => {
                let rect = &*(lp as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
                );
                if app.ui.lyrics_fullscreen() {
                    app.ui.fit_fullscreen();
                }
                app.ui.scale();
                app.ui.layout();
                app.request_gallery_covers();
                app.request_detail_thumbnails();
            }
            WM_DISPLAYCHANGE if app.ui.lyrics_fullscreen() => {
                app.ui.fit_fullscreen();
                app.ui.layout();
            }
            WM_DROPFILES => {
                let paths = dropped(wp as HDROP);
                app.add(paths, false);
            }
            WM_MOUSEWHEEL if app.ui.over_volume(lp) => {
                app.scroll_volume((wp >> 16) as u16 as i16 as i32);
            }
            WM_MOUSEWHEEL if app.ui.lyrics_open() => {
                app.ui.scroll_lyrics((wp >> 16) as u16 as i16 as i32);
            }
            WM_MOUSEWHEEL if app.followed_artist_view() => {
                app.ui.artist_scroll((wp >> 16) as u16 as i16 as i32);
                app.request_gallery_covers();
            }
            WM_MOUSEWHEEL if app.screen == View::Search => {
                app.ui.search_scroll((wp >> 16) as u16 as i16 as i32);
                app.request_search_art();
            }
            WM_MOUSEWHEEL if app.ui.detail_open() => {
                app.saved_detail_scroll = None;
                app.ui.scroll_detail((wp >> 16) as u16 as i16 as i32);
                app.request_detail_thumbnails();
            }
            WM_MOUSEWHEEL if app.screen.gallery() => {
                app.ui.scroll((wp >> 16) as u16 as i16 as i32);
                app.request_gallery_covers();
            }
            WM_MOUSEMOVE if app.ui.detail_open() || app.ui.lyrics_open() => app.ui.hover_page(lp),
            WM_MOUSELEAVE if app.ui.detail_open() || app.ui.lyrics_open() => app.ui.leave_page(),
            WM_LBUTTONUP if app.ui.lyrics_open() => {
                if let Some(ms) = app.ui.lyric_hit(lp) {
                    app.seek_lyric(ms);
                }
            }
            WM_MOUSEMOVE if app.followed_artist_view() => app.ui.artist_hover(lp),
            WM_MOUSELEAVE if app.followed_artist_view() => app.ui.artist_unhover(),
            WM_LBUTTONUP if app.followed_artist_view() => {
                if let Some(id) = app.ui.artist_hit(lp) {
                    SetFocus(hwnd);
                    app.open_followed_artist(id);
                } else if app.ui.footer_cover_hit(lp) {
                    app.command(LYRICS);
                }
            }
            WM_RBUTTONUP if app.followed_artist_view() && !app.ui.lyrics_open() => {
                if let Some(id) = app.ui.artist_hit(lp)
                    && let Some(index) = app
                        .online
                        .iter()
                        .position(|track| track.origin == Origin::Artist(id))
                {
                    app.row_context(index, app.online[index].clone());
                    app.drain();
                }
            }
            WM_KEYDOWN
                if app.followed_artist_view()
                    && !app.ui.lyrics_open()
                    && matches!(wp as u16, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_RETURN) =>
            {
                if wp as u16 == VK_RETURN {
                    if let Some(id) = app.ui.focused_artist() {
                        app.open_followed_artist(id);
                    }
                } else {
                    let step = match wp as u16 {
                        VK_LEFT => -1,
                        VK_RIGHT => 1,
                        VK_UP => -5,
                        _ => 5,
                    };
                    app.ui.artist_move_focus(step);
                    app.request_gallery_covers();
                }
            }
            WM_MOUSEMOVE if app.screen == View::Search && !app.ui.lyrics_open() => {
                app.ui.search_hover(lp)
            }
            WM_MOUSELEAVE if app.screen == View::Search && !app.ui.lyrics_open() => {
                app.ui.search_unhover()
            }
            WM_LBUTTONUP if app.screen == View::Search => {
                if let Some((origin, name)) = app.ui.search_link(lp) {
                    app.open_track_link(origin, name);
                } else if let Some(hit) = app.ui.search_hit(lp) {
                    SetFocus(hwnd);
                    app.open_search_hit(hit);
                } else if app.ui.footer_cover_hit(lp) {
                    app.command(LYRICS);
                }
            }
            WM_RBUTTONUP if app.screen == View::Search && !app.ui.lyrics_open() => {
                if let Some(hit) = app.ui.search_hit(lp) {
                    app.search_context(hit);
                    app.drain();
                }
            }
            WM_KEYDOWN
                if app.screen == View::Search
                    && !app.ui.lyrics_open()
                    && matches!(wp as u16, VK_UP | VK_DOWN | VK_RETURN) =>
            {
                if wp as u16 == VK_RETURN {
                    if let Some(hit) = app.ui.focused_search_hit() {
                        app.open_search_hit(hit);
                    }
                } else {
                    app.ui
                        .move_search_focus(if wp as u16 == VK_UP { -1 } else { 1 });
                    app.request_search_art();
                }
            }
            WM_KEYDOWN
                if app.ui.detail_open() && matches!(wp as u16, VK_UP | VK_DOWN | VK_RETURN) =>
            {
                if wp as u16 == VK_RETURN {
                    app.play_row();
                } else {
                    app.ui
                        .move_detail_selection(if wp as u16 == VK_UP { -1 } else { 1 });
                    app.refresh_commands();
                    app.request_detail_thumbnails();
                }
            }
            WM_LBUTTONUP if app.ui.detail_open() => {
                if let Some((origin, name)) = app.ui.detail_link(lp) {
                    app.open_track_link(origin, name);
                } else if let Some(hit) = app.ui.detail_hit(lp) {
                    SetFocus(hwnd);
                    app.ui.select_index(hit.row);
                    app.refresh_commands();
                    if hit.favorite {
                        app.favorite_row();
                    } else if hit.cover {
                        app.play_row();
                    }
                } else if app.ui.footer_cover_hit(lp) {
                    app.command(LYRICS);
                }
            }
            WM_LBUTTONDBLCLK if app.ui.detail_open() => {
                if let Some(hit) = app
                    .ui
                    .detail_hit(lp)
                    .filter(|hit| !hit.favorite && !hit.cover)
                {
                    app.ui.select_index(hit.row);
                    app.play_row();
                }
            }
            WM_RBUTTONUP if app.ui.detail_open() => {
                if let Some(hit) = app.ui.detail_hit(lp) {
                    app.ui.select_index(hit.row);
                    app.row_menu();
                    app.drain();
                }
            }
            WM_LBUTTONUP if app.ui.footer_cover_hit(lp) => app.command(LYRICS),
            WM_RBUTTONUP if app.screen == View::Library && !app.ui.lyrics_open() => {
                if let Some((TileTarget::Playlist(id), title, _, anchor)) = app.ui.tile_hit(lp) {
                    app.library_playlist_context(id, title, anchor);
                    app.drain();
                }
            }
            WM_MOUSEMOVE if app.screen.gallery() => app.ui.hover_tile(lp),
            WM_MOUSELEAVE if app.screen.gallery() => app.ui.leave_tiles(),
            WM_LBUTTONUP if app.screen.gallery() => {
                if let Some((target, title, play, anchor)) = app.ui.tile_hit(lp) {
                    app.tile_action(target, title, play, anchor);
                }
            }
            WM_TIMER if wp == TIMER => app.tick(),
            WM_TIMER if wp == SAVE_TIMER => app.flush_save(),
            WM_TIMER if wp == lan_playback::TIMER_ID => app.lan_tick(),
            lan_playback::MESSAGE => app.lan_actions(),
            WM_TIMER if wp == LYRICS_FOLLOW_TIMER => app.ui.follow_lyrics(),
            WM_TIMER if wp == QR_TIMER => app.check_qr(),
            WM_TIMER if wp == GALLERY_RETRY_TIMER => app.request_gallery_covers(),
            WM_HOTKEY if (HOTKEY_BASE..HOTKEY_BASE + 7).contains(&(wp as i32)) => {
                app.keyboard_action(wp - HOTKEY_BASE as usize)
            }
            WM_SETTINGCHANGE => {
                if !native::client_motion_enabled() {
                    native::stop_button_motion();
                    native::account_menu::settle_motion();
                    settings::settle_motion();
                }
                app.ui.theme(&app.library.preferences);
                settings::theme();
                settings::sync_appearance(&app.library.preferences);
            }
            MEDIA => match wp as i32 {
                1 if !app.player.as_ref().is_some_and(Player::playing) => app.toggle(),
                2 if app.player.as_ref().is_some_and(Player::playing) => app.toggle(),
                3 => app.move_queue(false, false),
                4 => app.move_queue(true, false),
                _ => {}
            },
            WORK => app.drain(),
            WM_COPYDATA if lp != 0 => {
                let request = &*(lp as *const COPYDATASTRUCT);
                if request.dwData != OPEN_REQUEST {
                    return None;
                }
                let size = request.cbData as usize;
                let paths = if size == 0 {
                    Vec::new()
                } else {
                    if request.lpData.is_null() || size > MAX_OPEN_REQUEST_BYTES {
                        return Some(0);
                    }
                    let bytes = std::slice::from_raw_parts(request.lpData.cast::<u8>(), size);
                    let Some(paths) = decode_open_paths(bytes) else {
                        return Some(0);
                    };
                    paths
                };
                app.restore();
                app.add(paths, true);
                return Some(1);
            }
            TRAY => match lp as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => app.restore(),
                WM_RBUTTONUP => {
                    let id = app.ui.tray_menu();
                    app.command(id);
                }
                _ => {}
            },
            WM_APPCOMMAND => match ((lp >> 16) & 0x0fff) as u32 {
                APPCOMMAND_MEDIA_PLAY_PAUSE => {
                    app.toggle();
                    return Some(1);
                }
                APPCOMMAND_MEDIA_PREVIOUSTRACK => {
                    app.move_queue(false, false);
                    return Some(1);
                }
                APPCOMMAND_MEDIA_NEXTTRACK => {
                    app.move_queue(true, false);
                    return Some(1);
                }
                _ => return None,
            },
            WM_CLOSE => {
                if !app.library.preferences.close_to_tray {
                    app.quit();
                } else {
                    if !app.tray {
                        app.tray = app.ui.tray_add();
                    }
                    if app.tray {
                        app.save();
                        app.suspend_window();
                        ShowWindow(hwnd, SW_HIDE);
                    } else {
                        app.quit();
                    }
                }
            }
            WM_QUERYENDSESSION => return Some(1),
            WM_ENDSESSION if wp != 0 => app.quit(),
            msg if TASKBAR_CREATED.with(|slot| slot.get() != 0 && slot.get() == msg) => {
                app.tray = app.ui.tray_add();
                if !app.tray && app.suspended && IsWindowVisible(hwnd) == 0 {
                    app.restore();
                }
            }
            _ => return None,
        }
        Some(0)
    });
    handled.unwrap_or_else(|| DefWindowProcW(hwnd, message, wp, lp))
}

pub fn run_port_splitter() {
    port_split_window::run();
}

fn decode_open_paths(bytes: &[u8]) -> Option<Vec<PathBuf>> {
    if bytes.is_empty() {
        return Some(Vec::new());
    }
    let mut chunks = bytes.chunks_exact(2);
    let units: Vec<_> = chunks
        .by_ref()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    if !chunks.remainder().is_empty() {
        return None;
    }
    let (0, paths) = units.split_last()? else {
        return None;
    };
    paths
        .split(|unit| *unit == 0)
        .map(|path| (!path.is_empty()).then(|| PathBuf::from(OsString::from_wide(path))))
        .collect()
}

unsafe fn forward_open_request(class: windows_sys::core::PCWSTR, paths: &[PathBuf]) -> bool {
    let mut data = Vec::new();
    for path in paths {
        let Ok(absolute) = std::path::absolute(path) else {
            return false;
        };
        data.extend(absolute.as_os_str().encode_wide());
        data.push(0);
        if data.len() > MAX_OPEN_REQUEST_BYTES / size_of::<u16>() {
            return false;
        }
    }
    let request = COPYDATASTRUCT {
        dwData: OPEN_REQUEST,
        cbData: (data.len() * size_of::<u16>()) as u32,
        lpData: data.as_mut_ptr().cast(),
    };
    let deadline = Instant::now() + INSTANCE_START_TIMEOUT;
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        let window = FindWindowW(class, null());
        if !window.is_null() {
            let mut process = 0;
            GetWindowThreadProcessId(window, &mut process);
            if process != 0 {
                AllowSetForegroundWindow(process);
            }
            let mut accepted = 0;
            if SendMessageTimeoutW(
                window,
                WM_COPYDATA,
                0,
                &request as *const _ as LPARAM,
                SMTO_BLOCK | SMTO_ERRORONEXIT,
                remaining.as_millis().max(1) as u32,
                &mut accepted,
            ) == 0
            {
                return false;
            }
            if accepted != 0 {
                return true;
            }
        }
        thread::sleep(remaining.min(Duration::from_millis(25)));
    }
    false
}

pub fn run() {
    unsafe {
        let class = windows_sys::w!("Qingyin.MainWindow");
        let paths: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
        let guard = CreateMutexW(
            null(),
            0,
            windows_sys::w!("Local\\KumoriMusic.SingleInstance"),
        );
        if guard.is_null() {
            MessageBoxW(
                null_mut(),
                windows_sys::w!("无法检查应用是否已经运行。"),
                windows_sys::w!("Kumori Music"),
                MB_OK | MB_ICONERROR,
            );
            return;
        }
        let already_running = GetLastError() == ERROR_ALREADY_EXISTS;
        let _guard = OwnedHandle::from_raw_handle(guard);
        if already_running {
            if !forward_open_request(class, &paths) {
                MessageBoxW(
                    null_mut(),
                    windows_sys::w!("无法联系正在运行的 Kumori Music，请稍后重试。"),
                    windows_sys::w!("Kumori Music"),
                    MB_OK | MB_ICONERROR,
                );
            }
            return;
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let com = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) >= 0;
        let common = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES | ICC_BAR_CLASSES,
        };
        InitCommonControlsEx(&common);
        TASKBAR_CREATED
            .with(|slot| slot.set(RegisterWindowMessageW(windows_sys::w!("TaskbarCreated"))));
        let instance = GetModuleHandleW(null());
        let icon = LoadIconW(instance, 101usize as *const u16);
        let definition = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hIcon: icon,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class,
            ..zeroed()
        };
        if RegisterClassW(&definition) == 0 {
            return;
        }
        let dpi = GetDpiForSystem() as i32;
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW | WS_EX_CONTROLPARENT,
            class,
            windows_sys::w!("Kumori Music"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1120 * dpi / 96,
            740 * dpi / 96,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        DragAcceptFiles(hwnd, 1);
        let mut app = App::new(hwnd);
        app.add(paths, true);
        let query = app.ui.query;
        let list = app.ui.list;
        APP.with(|cell| *cell.borrow_mut() = Some(app));
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        native::keyboard_focus(hwnd, false);
        let mut message: MSG = zeroed();
        while lyrics_transition::next_message(hwnd, &mut message) {
            if lan_room::dialog_message(hwnd, &message) {
                continue;
            }
            if cover_transition::blocks_pointer(hwnd, &message) {
                continue;
            }
            page_transition::cancel_on_input(hwnd, message.message);
            if native::account_menu::dispatch(&message) {
                continue;
            }
            if settings::dispatch(&message) {
                continue;
            }
            if message.message == WM_SYSKEYDOWN
                && message.lParam & (1 << 29) != 0
                && matches!(message.wParam as u16, VK_LEFT | VK_RIGHT)
            {
                let id = if message.wParam as u16 == VK_LEFT {
                    NAV_BACK
                } else {
                    NAV_FORWARD
                };
                SendMessageW(hwnd, WM_COMMAND, id as WPARAM, 0);
                continue;
            }
            if matches!(message.message, WM_KEYDOWN | WM_SYSKEYDOWN) && local_shortcut(&message) {
                continue;
            }
            match message.message {
                WM_LBUTTONDOWN | WM_RBUTTONDOWN => native::keyboard_focus(hwnd, false),
                WM_KEYDOWN if message.wParam == VK_TAB as usize => {
                    native::keyboard_focus(hwnd, true)
                }
                _ => {}
            }
            if message.message == WM_KEYDOWN && matches!(message.wParam as u16, VK_ESCAPE | VK_F11)
            {
                let fullscreen = message.wParam as u16 == VK_F11;
                if APP.with(|cell| {
                    cell.borrow_mut().as_mut().is_some_and(|app| {
                        if !app.ui.lyrics_open() {
                            return false;
                        }
                        if fullscreen || app.ui.lyrics_fullscreen() {
                            app.command(LYRICS_EXPAND);
                        } else {
                            app.command(LYRICS);
                        }
                        true
                    })
                }) {
                    continue;
                }
            }
            if message.message == WM_KEYDOWN && message.wParam == VK_RETURN as usize {
                let command = if message.hwnd == query && !query_composing() {
                    FIND
                } else if message.hwnd == list {
                    PLAY_ROW
                } else if IsChild(hwnd, message.hwnd) != 0
                    && matches!(GetDlgCtrlID(message.hwnd), ACCOUNT_NAME | PASSWORD | CODE)
                {
                    AUTH_SUBMIT
                } else {
                    0
                };
                if command != 0 {
                    APP.with(|cell| {
                        if let Some(app) = cell.borrow_mut().as_mut() {
                            app.command(command);
                        }
                    });
                    continue;
                }
            }
            if IsDialogMessageW(hwnd, &message) == 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        APP.with(|cell| {
            cell.borrow_mut().take();
        });
        DestroyWindow(hwnd);
        if com {
            CoUninitialize();
        }
    }
}

unsafe fn local_shortcut(message: &MSG) -> bool {
    let mut name = [0u16; 12];
    let n = GetClassNameW(message.hwnd, name.as_mut_ptr(), name.len() as i32);
    if n > 0 && String::from_utf16_lossy(&name[..n as usize]).eq_ignore_ascii_case("edit") {
        return false;
    }
    let mut modifiers = 0;
    for (key, flag) in [
        (VK_CONTROL, MOD_CONTROL),
        (VK_MENU, MOD_ALT),
        (VK_SHIFT, MOD_SHIFT),
    ] {
        if GetKeyState(i32::from(key)) < 0 {
            modifiers |= flag;
        }
    }
    if modifiers == 0 {
        return false;
    }
    APP.with_borrow_mut(|slot| {
        let Some(app) = slot else {
            return false;
        };
        let shortcut = Shortcut {
            modifiers,
            key: message.wParam as u32,
        };
        let Some(index) = app
            .library
            .preferences
            .local_keys
            .iter()
            .position(|key| *key == shortcut)
        else {
            return false;
        };
        app.keyboard_action(index);
        true
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn open_request_preserves_windows_paths() {
        use super::{OsStrExt, OsString, OsStringExt, PathBuf, decode_open_paths};

        let paths = [
            PathBuf::from(r"C:\音乐\two words.wav"),
            PathBuf::from(OsString::from_wide(&[0x0058, 0xd800])),
        ];
        let bytes: Vec<_> = paths
            .iter()
            .flat_map(|path| path.as_os_str().encode_wide().chain(std::iter::once(0)))
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode_open_paths(&bytes), Some(paths.into()));
        assert_eq!(decode_open_paths(&[]), Some(Vec::new()));
        assert_eq!(decode_open_paths(&[b'a', 0]), None);
        assert_eq!(decode_open_paths(&[b'a', 0, 0]), None);
        assert_eq!(decode_open_paths(&[0, 0]), None);
    }

    #[test]
    fn netease_retries_a_timed_out_prefetch_but_keeps_definitive_results() {
        let cancelled = AtomicBool::new(false);
        let timeout = Duration::from_secs(1);
        let (attempt, fetch) = prefetch::Attempt::pair(1);
        fetch.finish(Err(music::AudioError::TimedOut));
        let result = wait_for_netease(Some(attempt), &cancelled, timeout, |_, _| Ok(42));
        assert_eq!(result.unwrap(), 42);

        let (attempt, fetch) = prefetch::Attempt::<()>::pair(2);
        fetch.finish(Err(music::AudioError::Unavailable));
        let result = wait_for_netease(Some(attempt), &cancelled, timeout, |_, _| {
            panic!("a definitive result should be reused");
        });
        assert!(matches!(result, Err(music::AudioError::Unavailable)));
    }

    #[test]
    fn netease_inactivity_cancels_the_primary_request() {
        let cancelled = AtomicBool::new(false);
        assert_eq!(
            wait_for_netease(None, &cancelled, Duration::from_secs(1), |_, _| Ok(42)).unwrap(),
            42
        );
        let (done, finished) = mpsc::sync_channel(1);
        let result = wait_for_netease(
            None,
            &cancelled,
            Duration::from_millis(50),
            move |request, _| {
                while !request.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(5));
                }
                let _ = done.send(());
                Ok(())
            },
        );
        assert!(matches!(result, Err(music::AudioError::TimedOut)));
        finished.recv_timeout(Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn netease_can_take_longer_than_the_idle_limit_with_continuous_progress() {
        let timeout = Duration::from_millis(180);
        let start = Instant::now();
        let result = wait_for_netease(None, &AtomicBool::new(false), timeout, |_, progress| {
            for _ in 0..8 {
                thread::sleep(Duration::from_millis(30));
                progress.mark();
            }
            Ok(42)
        });
        assert_eq!(result.unwrap(), 42);
        assert!(start.elapsed() > timeout);
    }

    use super::*;

    #[test]
    fn sole_toolbar_back_control_handles_both_page_and_collection_history() {
        assert!(can_navigate_back(false, true, false, false));
        assert!(can_navigate_back(true, false, true, false));
        assert!(can_navigate_back(true, false, false, true));
        assert!(!can_navigate_back(true, false, false, false));
        assert!(!can_navigate_back(false, false, true, true));
    }

    #[test]
    fn unified_form_selects_the_requested_sign_in_route() {
        assert!(matches!(
            login_input(LoginMethod::Email, " user@example.test ".into(), "  test  ".into(), "".into()),
            Ok(Login::Email(name, secret)) if name == "user@example.test" && secret == "  test  "
        ));
        assert!(matches!(
            login_input(
                LoginMethod::Phone,
                "13800000000".into(),
                "test".into(),
                "".into()
            ),
            Ok(Login::PhonePassword(_, _))
        ));
        assert!(matches!(
            login_input(LoginMethod::Phone, "13800000000".into(), "test".into(), "0123".into()),
            Ok(Login::PhoneCode(_, code)) if code == "0123"
        ));
        assert!(login_input(LoginMethod::Email, "@".into(), "test".into(), "".into()).is_err());
        assert!(
            login_input(
                LoginMethod::Phone,
                "13800000000".into(),
                "test".into(),
                "ab".into()
            )
            .is_err()
        );
    }

    #[test]
    fn end_of_queue_and_repeat_have_distinct_behaviors() {
        let track = Track {
            origin: Origin::NetEase(1),
            name: String::new(),
            artist: String::new(),
            album: String::new(),
            milliseconds: 0,
            art: None,
            artists: Vec::new(),
            album_id: None,
        };
        let queue = Queue {
            tracks: vec![track.clone(), track],
            index: Some(1),
            radio: false,
            source_id: 0,
            collection: None,
            collection_epoch: None,
        };
        assert_eq!(queue.step(true, true, Mode::Sequential), None);
        assert_eq!(queue.step(true, true, Mode::Loop), Some(0));
        assert_eq!(queue.step(true, true, Mode::Repeat), Some(1));
        assert_eq!(queue.step(true, true, Mode::Shuffle), Some(0));
    }

    #[test]
    fn save_timer_holds_writes_until_the_debounce_window_ends() {
        let mut timer = SaveTimer::default();
        let start = Instant::now();
        assert!(!timer.due(start));

        timer.touch(start);
        assert!(!timer.due(start + Duration::from_millis(399)));
        assert!(timer.due(start + SAVE_DELAY));
        assert!(timer.due(start + Duration::from_secs(5)));

        let later = start + Duration::from_millis(100);
        timer.touch(later);
        assert!(!timer.due(start + Duration::from_millis(450)));
        assert!(timer.due(later + SAVE_DELAY));

        timer.clear();
        assert!(!timer.due(later + SAVE_DELAY));
    }
}
