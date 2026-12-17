#[path = "account_card.rs"]
mod account_card;
#[path = "account_menu.rs"]
pub(super) mod account_menu;
#[path = "artist_cards.rs"]
mod artist_cards;
#[path = "cover_motion.rs"]
pub(super) mod cover_motion;
#[path = "cover_pixels.rs"]
mod cover_pixels;
#[path = "cover_transition.rs"]
pub(super) mod cover_transition;
#[path = "frost_canvas.rs"]
mod frost_canvas;
#[path = "frost_pixels.rs"]
mod frost_pixels;
#[path = "listen_notice.rs"]
mod listen_notice;
#[path = "lyric_follow.rs"]
pub(super) mod lyric_follow;
#[path = "lyrics_transition.rs"]
pub(super) mod lyrics_transition;
#[path = "wallpaper_pixels.rs"]
mod wallpaper_pixels;
pub(super) use listen_notice::{
    LISTEN_ACCEPT, LISTEN_DENY, LISTEN_DISMISS, LISTEN_ROOM, ListenRequestNotice,
};
#[path = "page_transition.rs"]
pub(super) mod page_transition;
#[path = "pages.rs"]
mod pages;
#[path = "rounded_art.rs"]
mod rounded_art;
#[path = "search_native.rs"]
mod search_native;
#[path = "seekbar.rs"]
mod seekbar;
#[path = "settings.rs"]
pub(super) mod settings;
#[path = "titlebar.rs"]
pub(super) mod titlebar;
#[path = "titlebar_pixels.rs"]
pub(super) mod titlebar_pixels;
#[path = "visual_metrics.rs"]
pub(super) mod visual_metrics;

use super::*;
use std::time::Instant;
use std::{collections::HashMap, os::windows::ffi::OsStringExt};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}
// Tagged theme roles are not literal COLORREFs. Artwork-derived shades can
// have any RGB value, including the old palette values, without remapping.
const BG: u32 = 0x0200_0000;
const SIDEBAR: u32 = 0x0200_0001;
const PANEL: u32 = 0x0200_0002;
const CONTROL: u32 = 0x0200_0003;
const HOVER: u32 = 0x0200_0004;
const BORDER: u32 = 0x0200_0005;
const TEXT: u32 = rgb(255, 255, 255);
const MUTED: u32 = rgb(176, 176, 176);
const DISABLED: u32 = rgb(116, 116, 116);
const ACCENT: u32 = rgb(51, 94, 234);
const PINK: u32 = rgb(255, 109, 159);
const INK: u32 = rgb(16, 30, 57);
const SELECTED: u32 = rgb(45, 55, 83);
const TBM_GETPOS: u32 = WM_USER;
const RELEASE_TIMER: usize = 3;

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

unsafe fn caption(hwnd: HWND, value: &str) {
    SetWindowTextW(hwnd, wide(value).as_ptr());
}

unsafe fn value(hwnd: HWND) -> String {
    let length = GetWindowTextLengthW(hwnd);
    if length <= 0 {
        return String::new();
    }
    let mut buffer = vec![0; length as usize + 1];
    let copied = GetWindowTextW(hwnd, buffer.as_mut_ptr(), length + 1);
    String::from_utf16_lossy(&buffer[..copied.max(0) as usize])
}

pub struct Row([Vec<u16>; 4]);

impl Row {
    pub fn new(track: &Track) -> Self {
        let artist = if track.artist.is_empty() {
            "—"
        } else {
            &track.artist
        };
        let album = if track.album.is_empty() {
            "—"
        } else {
            &track.album
        };
        let time = if track.milliseconds == 0 {
            "—".into()
        } else {
            music::time(track.milliseconds)
        };
        Self([wide(&track.name), wide(artist), wide(album), wide(&time)])
    }
}

#[derive(Default, Clone, Copy)]
struct Geometry {
    width: i32,
    height: i32,
    main: i32,
    right: i32,
    footer: i32,
    lyrics: bool,
}

struct Visual {
    dpi: i32,
    font: HFONT,
    large: HFONT,
    bold: HFONT,
    small: HFONT,
    digits: HFONT,
    cjk: [HFONT; 4],
    layout: Geometry,
    query_height: i32,
    footer_axis: i32,
    search: search_native::SearchVisual,
    artists: artist_cards::Artists,
    view: View,
    title: String,
    count: usize,
    empty: String,
    now: String,
    artist: String,
    provider: String,
    status: String,
    duration: String,
    position: String,
    host_rtt: Option<u64>,
    lyrics: Vec<LyricLine>,
    lyric_active: Option<usize>,
    lyric_hover: Option<usize>,
    lyric_scroll: Option<usize>,
    lyric_wheel: i32,
    lyric_translation: bool,
    lyric_reading: LyricReading,
    other_lyric_reading: bool,
    lyric_layout: RefCell<pages::LyricCache>,
    lyrics_surface: u32,
    album: String,
    liked_now: bool,
    detail: Option<pages::Detail>,
    song_list: Option<pages::Detail>,
    library_feed: Option<Feed>,
    audio_retry: bool,
    playing: bool,
    auth_method: LoginMethod,
    account: Option<String>,
    avatar: Option<Cover>,
    qr: Option<(i32, Vec<bool>)>,
    qr_status: String,
    account_status: String,
    home_sections: Vec<Section>,
    covers: HashMap<u64, (String, Cover)>,
    track_cover: Option<Cover>,
    gallery_glass_art: Option<Cover>,
    scroll: i32,
    tile_hover: Option<u64>,
    explore_feed: HomeFeed,
    shuffle: bool,
    cloud: bool,
}

impl Default for Visual {
    fn default() -> Self {
        Self {
            dpi: 96,
            font: null_mut(),
            large: null_mut(),
            bold: null_mut(),
            small: null_mut(),
            digits: null_mut(),
            cjk: [null_mut(); 4],
            layout: Geometry::default(),
            query_height: 19,
            footer_axis: 0,
            search: search_native::SearchVisual::default(),
            artists: artist_cards::Artists::default(),
            view: View::Local,
            title: String::new(),
            count: 0,
            empty: String::new(),
            now: "尚未播放".into(),
            artist: String::new(),
            provider: String::new(),
            status: String::new(),
            duration: "0:00".into(),
            position: "0:00".into(),
            host_rtt: None,
            lyrics: Vec::new(),
            lyric_active: None,
            lyric_hover: None,
            lyric_scroll: None,
            lyric_wheel: 0,
            lyric_translation: true,
            lyric_reading: LyricReading::default(),
            other_lyric_reading: true,
            lyric_layout: RefCell::default(),
            lyrics_surface: pages::lyrics_color(None),
            album: String::new(),
            liked_now: false,
            detail: None,
            song_list: None,
            library_feed: None,
            audio_retry: false,
            playing: false,
            auth_method: LoginMethod::Email,
            account: None,
            avatar: None,
            qr: None,
            qr_status: String::new(),
            account_status: String::new(),
            home_sections: Vec::new(),
            covers: HashMap::new(),
            track_cover: None,
            gallery_glass_art: None,
            scroll: 0,
            tile_hover: None,
            explore_feed: HomeFeed::Recommended,
            shuffle: false,
            cloud: false,
        }
    }
}

thread_local! {
    static VISUAL: RefCell<Visual> = RefCell::new(Visual::default());
    static ROWS: RefCell<Vec<Row>> = const { RefCell::new(Vec::new()) };
    static EDIT_BRUSH: Cell<HBRUSH> = Cell::new(unsafe { CreateSolidBrush(visual_metrics::player_surfaces(true).control) });
    static PALETTE: Cell<(bool, Accent)> = const { Cell::new((false, Accent::Mint)) };
    static QUERY_COMPOSING: Cell<bool> = const { Cell::new(false) };
    static POINTER: Cell<HWND> = const { Cell::new(null_mut()) };
    static KEYBOARD_FOCUS: Cell<bool> = const { Cell::new(false) };
    static APP_ANIMATIONS: Cell<AnimationMode> = const { Cell::new(AnimationMode::System) };
    static RELEASE: Cell<Option<(HWND, Instant)>> = const { Cell::new(None) };
}

pub struct Native {
    pub window: HWND,
    pub query: HWND,
    pub list: HWND,
    pub seek: HWND,
    pub volume: HWND,
    user: HWND,
    password: HWND,
    code: HWND,
    buttons: Vec<(i32, HWND)>,
    listen_card: HWND,
    show_lyrics: bool,
    pub(super) fullscreen: Option<(u32, WINDOWPLACEMENT)>,
}

impl Native {
    pub unsafe fn new(window: HWND, volume: i32) -> Self {
        for font in [
            include_bytes!("../../assets/fonts/Barlow-Regular.ttf").as_slice(),
            include_bytes!("../../assets/fonts/Barlow-SemiBold.ttf").as_slice(),
            include_bytes!("../../assets/fonts/Barlow-Bold.ttf").as_slice(),
        ] {
            let mut count = 0;
            AddFontMemResourceEx(
                font.as_ptr() as *mut _,
                font.len() as u32,
                null(),
                &mut count,
            );
        }
        let instance = GetModuleHandleW(null());
        let control = |class, id, style| {
            CreateWindowExW(
                0,
                class,
                windows_sys::w!(""),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | style,
                0,
                0,
                0,
                0,
                window,
                id as usize as HMENU,
                instance,
                null(),
            )
        };
        let query = control(windows_sys::w!("EDIT"), QUERY, ES_AUTOHSCROLL as u32);
        SendMessageW(query, EM_LIMITTEXT, 512, 0);
        SetWindowSubclass(query, Some(query_proc), 1, 0);
        let user = control(windows_sys::w!("EDIT"), ACCOUNT_NAME, ES_AUTOHSCROLL as u32);
        let password = control(
            windows_sys::w!("EDIT"),
            PASSWORD,
            (ES_AUTOHSCROLL | ES_PASSWORD) as u32,
        );
        let code = control(
            windows_sys::w!("EDIT"),
            CODE,
            (ES_AUTOHSCROLL | ES_NUMBER) as u32,
        );
        for (entry, max) in [(user, 160), (password, 128), (code, 8)] {
            SendMessageW(entry, EM_LIMITTEXT, max, 0);
            ShowWindow(entry, SW_HIDE);
        }
        let list = control(
            WC_LISTVIEWW,
            LIST,
            LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS | LVS_NOCOLUMNHEADER | LVS_OWNERDATA,
        );
        SendMessageW(
            list,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            0,
            (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize,
        );
        SendMessageW(list, LVM_SETBKCOLOR, 0, themed(BG) as isize);
        SendMessageW(list, LVM_SETTEXTBKCOLOR, 0, themed(BG) as isize);
        SendMessageW(list, LVM_SETTEXTCOLOR, 0, TEXT as isize);
        for column in 0..4 {
            let definition = LVCOLUMNW {
                mask: LVCF_WIDTH | LVCF_FMT,
                cx: 100,
                fmt: LVCFMT_LEFT,
                ..zeroed()
            };
            SendMessageW(
                list,
                LVM_INSERTCOLUMNW,
                column,
                &definition as *const _ as LPARAM,
            );
        }
        seekbar::register(instance);
        let seek = control(seekbar::CLASS, SEEK, 0);
        let volume_bar = control(TRACKBAR_CLASSW, VOLUME, TBS_NOTICKS);
        SendMessageW(volume_bar, TBM_SETRANGEMAX, 0, 100);
        SendMessageW(volume_bar, TBM_SETPOS, 1, volume as isize);
        SetWindowSubclass(volume_bar, Some(volume_proc), 1, 0);
        let labels = [
            (LOCAL, "音乐库"),
            (HOME, "首页"),
            (EXPLORE, "发现"),
            (NAV_BACK, "后退"),
            (NAV_FORWARD, "前进"),
            (PROFILE, "账号与设置"),
            (FAVORITE_NOW, "喜欢当前歌曲"),
            (SHUFFLE, "随机播放"),
            (LIB_PLAYLISTS, "我的歌单"),
            (LIB_CLOUD, "云盘"),
            (LIB_RECENT, "最近播放"),
            (LIB_LOCAL, "本地"),
            (LIB_SIGN_IN, "登录网易云"),
            (AUDIO_SIGN_IN, "登录后重试"),
            (DISCOVER_RECOMMENDED, "推荐歌单"),
            (DISCOVER_CHARTS, "排行榜"),
            (DISCOVER_ARTISTS, "艺人"),
            (DISCOVER_ALBUMS, "新专辑"),
            (CLOUD_UPLOAD, "上传歌曲"),
            (NETEASE, "网易云音乐"),
            (FAVORITES, "收藏"),
            (QUEUE, "播放队列"),
            (ACCOUNT, "网易云账号"),
            (SETTINGS, "设置"),
            (LYRICS, "打开歌词"),
            (LYRICS_EXPAND, "全屏 / 退出全屏"),
            (LISTEN_ROOM, "一起听"),
            (LOCATE_TRACK, "定位当前歌曲"),
            (LYRICS_ADD, "添加到歌单"),
            (DETAIL_PLAY, "播放歌单"),
            (DETAIL_MENU, "歌单选项"),
            (DETAIL_ALBUMS, "专辑 ↓"),
            (FIND, "搜索"),
            (SEARCH_CLEAR, "清空搜索"),
            (SEARCH_TABS[0], "综合"),
            (SEARCH_TABS[1], "单曲"),
            (SEARCH_TABS[2], "歌手"),
            (SEARCH_TABS[3], "专辑"),
            (SEARCH_TABS[4], "歌单"),
            (ADD_FILES, "添加文件"),
            (FOLDER, "添加文件夹"),
            (PLAY_ROW, "播放所选"),
            (SAVE_ROW, "收藏"),
            (ONLINE_MENU, "更多"),
            (PREVIOUS, "上一首"),
            (TOGGLE, "播放"),
            (NEXT, "下一首"),
            (MODE, "顺序"),
            (QR, "刷新二维码"),
            (PHONE, "手机号"),
            (EMAIL, "邮箱"),
            (AUTH_SUBMIT, "登录"),
            (SEND_CODE, "发验证码"),
            (AUTH_LOGOUT, "退出登录"),
        ];
        let buttons = labels
            .into_iter()
            .map(|(id, label)| {
                let button = control(windows_sys::w!("BUTTON"), id, BS_OWNERDRAW as u32);
                caption(button, label);
                SetWindowSubclass(button, Some(button_proc), 1, 0);
                (id, button)
            })
            .collect();
        let mut ui = Self {
            window,
            query,
            list,
            seek,
            volume: volume_bar,
            user,
            password,
            code,
            buttons,
            listen_card: listen_notice::create(window, instance),
            show_lyrics: false,
            fullscreen: None,
        };
        // Move auth controls together in visual reading order without moving
        // their rectangles: Tab scans the native sibling order.
        let mut after = ui.button(PROFILE);
        for child in [
            ui.button(QR),
            ui.button(PHONE),
            ui.button(EMAIL),
            user,
            password,
            code,
            ui.button(SEND_CODE),
            ui.button(AUTH_SUBMIT),
            ui.button(AUTH_LOGOUT),
        ] {
            SetWindowPos(
                child,
                after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOREDRAW,
            );
            after = child;
        }
        let tooltip = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            TOOLTIPS_CLASSW,
            null(),
            WS_POPUP | TTS_NOPREFIX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            window,
            null_mut(),
            instance,
            null(),
        );
        if !tooltip.is_null() {
            for (id, title) in [
                (LOCATE_TRACK, windows_sys::w!("定位当前歌曲")),
                (LISTEN_ROOM, windows_sys::w!("一起听")),
            ] {
                let tool = TTTOOLINFOW {
                    cbSize: size_of::<TTTOOLINFOW>() as u32,
                    uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                    hwnd: window,
                    uId: ui.button(id) as usize,
                    lpszText: title.cast_mut(),
                    ..zeroed()
                };
                SendMessageW(
                    tooltip,
                    TTM_ADDTOOLW,
                    0,
                    (&tool as *const TTTOOLINFOW) as LPARAM,
                );
            }
        }
        ui.audio_sign_in(false);
        ui.clear_query();
        ui.scale();
        ui.layout();
        ui
    }

    unsafe fn button(&self, id: i32) -> HWND {
        self.buttons
            .iter()
            .find(|(key, _)| *key == id)
            .map_or(null_mut(), |(_, hwnd)| *hwnd)
    }

    pub unsafe fn scale(&mut self) {
        let dpi = GetDpiForWindow(self.window).max(96) as i32;
        let make_font = |size: i32, weight, family| {
            CreateFontW(
                -size * dpi / 96,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                0,
                family,
            )
        };
        let sizes = [(14, 400), (28, 700), (17, 700), (12, 600)];
        let fonts = sizes.map(|(size, weight)| make_font(size, weight, windows_sys::w!("Barlow")));
        let chinese = sizes
            .map(|(size, weight)| make_font(size, weight, windows_sys::w!("Microsoft YaHei UI")));
        let digits = CreateFontW(
            -12 * dpi / 96,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            0,
            windows_sys::w!("Consolas"),
        );
        for hwnd in [
            self.query,
            self.list,
            self.seek,
            self.volume,
            self.user,
            self.password,
            self.code,
        ]
        .into_iter()
        .chain(self.buttons.iter().map(|(_, hwnd)| *hwnd))
        {
            SendMessageW(hwnd, WM_SETFONT, chinese[0] as usize, 1);
        }
        let hdc = GetDC(self.query);
        let mut metrics: TEXTMETRICW = zeroed();
        if !hdc.is_null() {
            let old = SelectObject(hdc, chinese[0]);
            GetTextMetricsW(hdc, &mut metrics);
            SelectObject(hdc, old);
            ReleaseDC(self.query, hdc);
        }
        let h = 27 * dpi / 96;
        let images = ImageList_Create(1, h, ILC_COLOR32, 1, 0);
        let previous = SendMessageW(
            self.list,
            LVM_SETIMAGELIST,
            LVSIL_SMALL as usize,
            images as LPARAM,
        );
        if previous != 0 {
            ImageList_Destroy(previous as HIMAGELIST);
        }
        VISUAL.with_borrow_mut(|state| {
            for font in [
                state.font,
                state.large,
                state.bold,
                state.small,
                state.digits,
            ] {
                if !font.is_null() {
                    DeleteObject(font);
                }
            }
            [state.font, state.large, state.bold, state.small] = fonts;
            for font in state.cjk {
                if !font.is_null() {
                    DeleteObject(font);
                }
            }
            state.digits = digits;
            state.cjk = chinese;
            state.query_height = metrics.tmHeight.max(17 * dpi / 96);
            state.dpi = dpi;
        });
        for entry in [self.query, self.user, self.password, self.code] {
            SendMessageW(
                entry,
                EM_SETMARGINS,
                (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize,
                ((10 * dpi / 96) as isize) * 65537,
            );
        }
    }

    pub unsafe fn layout(&self) {
        let mut client: RECT = zeroed();
        GetClientRect(self.window, &mut client);
        let dpi = VISUAL.with_borrow(|state| state.dpi);
        let p = |px| px * dpi / 96;
        let width = client.right * 96 / dpi;
        let height = client.bottom * 96 / dpi;
        let margin = visual_metrics::player_margin(width);
        let geometry = Geometry {
            width,
            height,
            main: margin,
            right: width - margin,
            footer: height - 64,
            lyrics: self.show_lyrics,
        };
        let axis = visual_metrics::footer_icon_axis(
            dpi,
            geometry.footer,
            client.bottom,
            titlebar::bottom_gutter(self.window),
        );
        let (view, method, connected, count, cloud, query_height) =
            VISUAL.with_borrow_mut(|state| {
                state.layout = geometry;
                state.footer_axis = axis;
                artist_cards::fit(state);
                (
                    state.view,
                    state.auth_method,
                    state.account.is_some(),
                    state.count,
                    state.cloud,
                    state.query_height,
                )
            });
        let batch = RefCell::new(ChildBatch::new());
        let place = |hwnd, x, y, w: i32, h: i32| {
            batch
                .borrow_mut()
                .position(hwnd, [p(x), p(y), p(w.max(1)), p(h.max(1))]);
        };
        let button = |id, x, y, w, h| place(self.button(id), x, y, w, h);
        let show = |hwnd, visible| batch.borrow_mut().show(hwnd, visible);
        let show_button = |id, show_it| show(self.button(id), show_it);
        let middle = width / 2;
        let right = geometry.right;
        let footer = geometry.footer;
        let library = VISUAL.with_borrow(pages::library_navigation);
        let grid = view.gallery();
        let detail = self.detail_open();
        let compact = VISUAL.with_borrow(pages::compact_visible);
        let searching = view == View::Search && !self.show_lyrics;
        let artist_grid = VISUAL.with_borrow(artist_cards::active);
        let list = !grid
            && !detail
            && !artist_grid
            && !matches!(view, View::Account | View::Search)
            && !self.show_lyrics;
        let account = view == View::Account && !self.show_lyrics;
        for (id, x, wide) in [
            (HOME, middle - 121, 64),
            (EXPLORE, middle - 36, 68),
            (LOCAL, middle + 48, 84),
        ] {
            button(id, x, 10, wide, 40);
        }
        button(NAV_BACK, margin, 10, 38, 40);
        button(NAV_FORWARD, margin + 48, 10, 38, 40);
        let toolbar = titlebar_pixels::toolbar_right(width, right);
        button(PROFILE, toolbar - 32, 13, 32, 32);
        let (input_x, input_y, input_w, input_h) = if searching {
            button(
                FIND,
                margin + 10,
                search_native::FIELD_Y + 5,
                26,
                search_native::FIELD_H - 10,
            );
            button(
                SEARCH_CLEAR,
                right - 44,
                search_native::FIELD_Y + 5,
                33,
                search_native::FIELD_H - 10,
            );
            (
                margin + 37,
                search_native::FIELD_Y,
                right - margin - 84,
                search_native::FIELD_H,
            )
        } else {
            button(FIND, toolbar - 235, 17, 23, 24);
            (toolbar - 213, 13, 155, 32)
        };
        // A single-line EDIT lays its text out at its top edge. Center the actual
        // font line, which also centers the system caret and IME composition.
        batch.borrow_mut().position(
            self.query,
            [
                p(input_x),
                (p(input_y) + p(input_y + input_h) - query_height) / 2,
                p(input_w),
                query_height + 1,
            ],
        );
        show_button(SEARCH_CLEAR, searching);
        let pills_w = right - margin - 14;
        for (i, id) in SEARCH_TABS.into_iter().enumerate() {
            if searching {
                let left = margin + 7 + pills_w * i as i32 / SEARCH_TABS.len() as i32;
                let next = margin + 7 + pills_w * (i as i32 + 1) / SEARCH_TABS.len() as i32;
                button(id, left, search_native::TABS_Y + 3, next - left, 28);
            }
            show_button(id, searching);
        }
        for id in [
            HOME,
            EXPLORE,
            LOCAL,
            NAV_BACK,
            NAV_FORWARD,
            PROFILE,
            FIND,
            QUEUE,
        ] {
            show_button(id, !self.show_lyrics);
        }
        show(self.query, !self.show_lyrics);
        show_button(LYRICS_EXPAND, self.show_lyrics);
        show_button(LYRICS_ADD, self.show_lyrics);
        button(LYRICS_EXPAND, 28, 13, 34, 34);
        let lyric_right = if self.lyrics_fullscreen() {
            width
        } else {
            width - 108
        };
        button(SETTINGS, lyric_right - 108, 13, 34, 34);
        show_button(SETTINGS, self.show_lyrics);
        for id in [NETEASE, ACCOUNT] {
            show_button(id, false);
        }
        button(LIB_SIGN_IN, right - 115, 129, 115, 31);
        show_button(
            LIB_SIGN_IN,
            view == View::Library && !connected && !self.show_lyrics,
        );
        button(AUDIO_SIGN_IN, right - 113, footer - 31, 113, 29);
        show_button(
            AUDIO_SIGN_IN,
            VISUAL.with_borrow(|state| state.audio_retry) && !self.show_lyrics,
        );
        for (i, id) in [FAVORITES, LIB_PLAYLISTS, LIB_CLOUD, LIB_RECENT, LIB_LOCAL]
            .into_iter()
            .enumerate()
        {
            button(id, margin + i as i32 * 84, 129, 79, 31);
            show_button(id, library && !self.show_lyrics);
        }
        for (i, id) in [
            DISCOVER_RECOMMENDED,
            DISCOVER_CHARTS,
            DISCOVER_ARTISTS,
            DISCOVER_ALBUMS,
        ]
        .into_iter()
        .enumerate()
        {
            button(id, margin + i as i32 * 88, 73, 81, 32);
            show_button(id, view == View::Explore && !self.show_lyrics);
        }
        for id in [ADD_FILES, FOLDER] {
            show_button(id, view == View::Local && !self.show_lyrics);
        }
        button(ADD_FILES, right - 175, 129, 78, 31);
        button(FOLDER, right - 91, 129, 91, 31);
        show_button(ONLINE_MENU, view == View::Library && !self.show_lyrics);
        button(
            ONLINE_MENU,
            right - if connected { 73 } else { 198 },
            129,
            73,
            31,
        );
        show_button(
            CLOUD_UPLOAD,
            cloud && view == View::Online && !self.show_lyrics,
        );
        button(CLOUD_UPLOAD, right - 108, 129, 108, 31);
        show_button(PLAY_ROW, list || compact);
        show_button(SAVE_ROW, list || compact);
        button(
            PLAY_ROW,
            right - 178,
            if compact { 87 } else { 129 },
            84,
            31,
        );
        button(SAVE_ROW, right - 84, if compact { 87 } else { 129 }, 84, 31);
        let list_w = (right - margin).max(80);
        let list_top = if view == View::Local { 229 } else { 201 };
        show(self.list, list && count > 0);
        place(
            self.list,
            margin,
            list_top,
            list_w,
            (footer - list_top - 29).max(32),
        );
        let footer_icon = |id, x, w, h| {
            let h = p(h);
            let y = visual_metrics::ink_origin(axis * 2, h, 0);
            batch
                .borrow_mut()
                .position(self.button(id), [p(x), y, p(w), h]);
        };
        footer_icon(PREVIOUS, middle - 74, 40, 45);
        footer_icon(TOGGLE, middle - 22, 44, 45);
        footer_icon(NEXT, middle + 34, 40, 45);
        footer_icon(FAVORITE_NOW, (middle - 172).max(margin + 210), 36, 38);
        footer_icon(QUEUE, right - 288, 31, 38);
        footer_icon(MODE, right - 248, 31, 38);
        footer_icon(SHUFFLE, right - 208, 31, 38);
        let locate_size = 42;
        let locate_x = right + (width - right - locate_size) / 2;
        let locate_y = footer - 63;
        button(
            LISTEN_ROOM,
            locate_x,
            listen_notice::anchor_y(locate_y),
            locate_size,
            locate_size,
        );
        button(LOCATE_TRACK, locate_x, locate_y, locate_size, locate_size);
        show_button(
            LOCATE_TRACK,
            !self.show_lyrics && VISUAL.with_borrow(|state| !state.provider.is_empty()),
        );
        footer_icon(LYRICS, right - 32, 32, 38);
        place(self.seek, 0, footer - 9, width, 20);
        place(self.volume, right - 138, footer + 21, 92, 24);
        if self.show_lyrics {
            let page = pages::LyricsLayout::new(geometry);
            let x = page.artwork_x;
            let end = x + page.artwork;
            let middle = x + page.artwork / 2;
            let y = page.playback_y();
            for (id, offset) in [
                (MODE, -117),
                (PREVIOUS, -59),
                (TOGGLE, 0),
                (NEXT, 59),
                (SHUFFLE, 117),
            ] {
                button(id, middle + offset - 20, y, 40, 38);
            }
            button(LYRICS, lyric_right - 65, 13, 38, 34);
            button(FAVORITE_NOW, end - 68, page.metadata_y() - 2, 32, 31);
            button(LYRICS_ADD, end - 31, page.metadata_y() - 2, 31, 31);
            place(self.seek, x + 34, page.seek_y(), page.artwork - 72, 20);
            place(self.volume, end - 133, page.metadata_y() + 3, 58, 22);
        }
        self.layout_detail(Some(&batch));
        if account {
            let card = account_card::Card::login(geometry, connected);
            if connected {
                let (x, y, w, h) = card.rect(28, 159, 128, 35);
                button(AUTH_LOGOUT, x, y, w, h);
            } else {
                let (left, right) = (card.left(), card.right());
                for (id, (x, y, w, h)) in [
                    (QR, left.refresh()),
                    (PHONE, right.selector(false)),
                    (EMAIL, right.selector(true)),
                    (SEND_CODE, right.send_code()),
                    (AUTH_SUBMIT, right.submit()),
                ] {
                    button(id, x, y, w, h);
                }
                for (index, entry) in [self.user, self.password, self.code]
                    .into_iter()
                    .enumerate()
                {
                    let (x, y, w, h) = right.field(index);
                    let top = (p(y) + p(y + h) - query_height) / 2;
                    batch.borrow_mut().position(
                        entry,
                        [p(x + 12), top, p(x + w - 12) - p(x + 12), query_height + 1],
                    );
                }
            }
        }
        let form = account && !connected;
        for id in [QR, PHONE, EMAIL, AUTH_SUBMIT] {
            show_button(id, form);
        }
        for hwnd in [self.user, self.password] {
            show(hwnd, form);
        }
        for hwnd in [self.code, self.button(SEND_CODE)] {
            show(hwnd, form && method == LoginMethod::Phone);
        }
        show_button(AUTH_LOGOUT, account && connected);
        batch.into_inner().commit();
        if list {
            for (index, width) in columns(list_w).into_iter().enumerate() {
                let width = p(width);
                if SendMessageW(self.list, LVM_GETCOLUMNWIDTH, index, 0) != width as isize {
                    SendMessageW(self.list, LVM_SETCOLUMNWIDTH, index, width as LPARAM);
                }
            }
        }
        listen_notice::layout(self.listen_card, self.button(LISTEN_ROOM), client, dpi);
        self.repaint_layout(false);
    }

    pub unsafe fn repaint_layout(&self, immediate: bool) {
        let flags = RDW_INVALIDATE | RDW_NOERASE | RDW_ALLCHILDREN;
        RedrawWindow(
            self.window,
            null(),
            null_mut(),
            if immediate {
                flags | RDW_UPDATENOW
            } else {
                flags
            },
        );
    }

    pub unsafe fn clear_query(&self) {
        caption(self.query, "");
        InvalidateRect(self.query, null(), 0);
    }

    pub unsafe fn query(&self) -> String {
        value(self.query)
    }

    pub unsafe fn set_query(&self, input: &str) {
        if value(self.query) != input {
            caption(self.query, input);
            let end = input.encode_utf16().count();
            SendMessageW(self.query, EM_SETSEL, end, end as isize);
        }
    }

    pub unsafe fn cloud_tools(&self, show: bool) {
        let visible = VISUAL.with_borrow_mut(|state| {
            state.cloud = show;
            show && state.view == View::Online && !state.layout.lyrics
        });
        ShowWindow(
            self.button(CLOUD_UPLOAD),
            if visible { SW_SHOWNA } else { SW_HIDE },
        );
    }

    pub unsafe fn navigation(&self, back: bool, forward: bool) {
        EnableWindow(self.button(NAV_BACK), i32::from(back));
        EnableWindow(self.button(NAV_FORWARD), i32::from(forward));
    }

    pub unsafe fn sections(&self, sections: Vec<Section>, category: HomeFeed) {
        VISUAL.with_borrow_mut(|state| {
            if state.explore_feed != category {
                state.scroll = 0;
            }
            state.explore_feed = category;
            state.home_sections = sections;
            state.scroll = state.scroll.min(max_scroll(state));
        });
        for id in [
            DISCOVER_RECOMMENDED,
            DISCOVER_CHARTS,
            DISCOVER_ARTISTS,
            DISCOVER_ALBUMS,
        ] {
            InvalidateRect(self.button(id), null(), 0);
        }
        InvalidateRect(self.window, null(), 0);
    }

    pub fn has_cover(&self, id: u64, url: &str) -> bool {
        VISUAL.with_borrow(|state| {
            state
                .covers
                .get(&id)
                .is_some_and(|(cached, _)| cached == url)
        })
    }

    pub fn visible_gallery_tiles(&self) -> Vec<covers::Tile> {
        VISUAL.with_borrow(|state| {
            if artist_cards::active(state) {
                return artist_cards::visible(state);
            }
            grid(state)
                .0
                .into_iter()
                .flat_map(|band| band.placements)
                .filter(|item| {
                    item.y < state.layout.footer + 150 && item.y + item.height > gallery_top(state)
                })
                .map(|item| item.tile.clone())
                .collect()
        })
    }

    pub unsafe fn audio_sign_in(&self, show: bool) {
        VISUAL.with_borrow_mut(|state| state.audio_retry = show);
        ShowWindow(
            self.button(AUDIO_SIGN_IN),
            if show && !self.show_lyrics {
                SW_SHOWNA
            } else {
                SW_HIDE
            },
        );
    }

    pub unsafe fn cover(&self, id: u64, url: String, cover: Cover) {
        VISUAL.with_borrow_mut(|state| {
            if state.covers.len() >= 64 && !state.covers.contains_key(&id) {
                let visible: std::collections::HashSet<_> = if artist_cards::active(state) {
                    artist_cards::visible(state)
                        .into_iter()
                        .map(|tile| tile.id)
                        .collect()
                } else {
                    grid(state)
                        .0
                        .into_iter()
                        .flat_map(|band| band.placements)
                        .filter(|tile| {
                            tile.y < state.layout.footer
                                && tile.y + tile.height > gallery_top(state)
                        })
                        .map(|tile| tile.tile.id)
                        .collect()
                };
                if let Some(old) = state
                    .covers
                    .keys()
                    .copied()
                    .find(|key| !visible.contains(key))
                {
                    state.covers.remove(&old);
                }
            }
            state.covers.insert(id, (url, cover));
            if artist_cards::active(state) {
                artist_cards::invalidate(self.window, state);
            } else {
                invalidate_tile(self.window, state, id);
            }
        });
    }

    pub fn has_track_cover(&self) -> bool {
        VISUAL.with_borrow(|state| state.track_cover.is_some())
    }

    pub fn has_large_track_cover(&self) -> bool {
        VISUAL.with_borrow(|state| {
            state
                .track_cover
                .as_ref()
                .is_some_and(|cover| cover.width.max(cover.height) > 192)
        })
    }

    pub unsafe fn track_cover(&self, cover: Option<Cover>) {
        let lyrics = VISUAL.with_borrow_mut(|state| {
            if matches!((&state.track_cover, &cover), (Some(old), Some(new))
                if old.width.max(old.height) > new.width.max(new.height))
            {
                return None;
            }
            state.lyrics_surface = pages::lyrics_color(cover.as_ref());
            let field_changed = cover.as_ref().is_some_and(|new| {
                !state
                    .gallery_glass_art
                    .as_ref()
                    .is_some_and(|old| Arc::ptr_eq(&old.bgra, &new.bgra))
            });
            if field_changed {
                state.gallery_glass_art = cover.clone();
            }
            state.track_cover = cover;
            Some((state.layout.lyrics, field_changed))
        });
        if matches!(lyrics, Some((true, _))) {
            self.update_caption_theme();
            RedrawWindow(
                self.window,
                null(),
                null_mut(),
                RDW_INVALIDATE | RDW_ALLCHILDREN,
            );
        } else if let Some((false, field_changed)) = lyrics {
            if field_changed
                && VISUAL.with_borrow(|state| state.view.gallery() && !pages::detail_visible(state))
            {
                // Cover-only changes in the gallery update one cached matte.
                // Changing which song plays in a detail page keeps its own art.
                self.repaint_layout(false);
            } else {
                self.repaint_footer();
            }
        }
    }

    pub unsafe fn release_covers(&self) {
        frost_canvas::clear();
        VISUAL.with_borrow_mut(|state| {
            state.covers = HashMap::new();
            state.track_cover = None;
            state.gallery_glass_art = None;
            Self::release_detail(state);
            Self::release_search_art(state);
            artist_cards::release(state);
            state.tile_hover = None;
        });
    }

    pub unsafe fn scroll(&self, delta: i32) {
        VISUAL.with_borrow_mut(|state| {
            state.scroll = (state.scroll - delta.signum() * 93).clamp(0, max_scroll(state))
        });
        InvalidateRect(self.window, null(), 0);
    }

    pub unsafe fn reveal_playlists(&self) {
        VISUAL.with_borrow_mut(|state| {
            if let Some(band) = grid(state)
                .0
                .into_iter()
                .find(|band| band.title == "我的歌单")
            {
                state.scroll =
                    (state.scroll + band.y - gallery_top(state)).clamp(0, max_scroll(state));
            }
        });
        InvalidateRect(self.window, null(), 0);
    }

    pub unsafe fn hover_tile(&self, lp: LPARAM) {
        let changed = VISUAL.with_borrow_mut(|state| {
            let hit = find_tile(state, lp).map(|(tile, ..)| tile.id);
            if hit.is_some() {
                SetCursor(LoadCursorW(null_mut(), IDC_HAND));
            }
            let old = state.tile_hover;
            state.tile_hover = hit;
            if old != hit {
                for id in [old, hit].into_iter().flatten() {
                    invalidate_tile(self.window, state, id);
                }
            }
            old != hit
        });
        if changed {
            let mut event = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.window,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut event);
        }
    }

    pub unsafe fn leave_tiles(&self) {
        VISUAL.with_borrow_mut(|state| {
            if let Some(id) = state.tile_hover.take() {
                invalidate_tile(self.window, state, id);
            }
        });
    }

    pub fn tile_hit(
        &self,
        lp: LPARAM,
    ) -> Option<(TileTarget, String, bool, Option<cover_transition::Anchor>)> {
        VISUAL.with_borrow(|state| {
            let (tile, play, section, index) = find_tile(state, lp)?;
            let anchor = matches!(
                tile.target,
                TileTarget::Album(_) | TileTarget::Playlist(_) | TileTarget::Artist(_)
            )
            .then(|| {
                let mut anchor = cover_transition::Anchor {
                    view: state.view,
                    category: state.explore_feed,
                    section,
                    index,
                    id: tile.id,
                    origin: tile.target.origin()?,
                    url: tile.art.clone(),
                    scroll: state.scroll,
                    retained: tile.art.as_deref().and_then(|url| {
                        let (cached, cover) = state.covers.get(&tile.id)?;
                        (cached == url).then(|| cover.clone())
                    }),
                    clicked: None,
                };
                anchor.clicked =
                    gallery_cover_frames(state, &anchor, true).map(|(frames, _)| frames);
                Some(anchor)
            })
            .flatten();
            Some((tile.target, tile.title.clone(), play, anchor))
        })
    }

    pub unsafe fn begin_gallery_cover(&self, anchor: &cover_transition::Anchor) {
        if let Some(card) = anchor.clicked {
            let hero = VISUAL.with_borrow(|state| {
                pages::arriving_art_frame(state, matches!(anchor.origin, Origin::Artist(_)))
            });
            cover_transition::begin(
                self.window,
                card,
                hero,
                anchor.retained.clone(),
                cover_motion::Direction::Open,
            );
        }
    }

    pub unsafe fn begin_return_cover(&self, anchor: &cover_transition::Anchor) {
        let go = VISUAL.with_borrow(|state| {
            let (card, image) = gallery_cover_frames(state, anchor, false)?;
            let (hero, detail) = pages::departing_art(state)?;
            Some((
                card,
                hero,
                detail
                    .or_else(|| image.cloned())
                    .or_else(|| anchor.retained.clone()),
            ))
        });
        if let Some((card, hero, image)) = go {
            cover_transition::begin(
                self.window,
                card,
                hero,
                image,
                cover_motion::Direction::Close,
            );
        }
    }

    pub unsafe fn restore_gallery_cover_scroll(&self, anchor: &cover_transition::Anchor) {
        let actual = VISUAL.with_borrow_mut(|state| {
            state.scroll = anchor.scroll.clamp(0, max_scroll(state));
            let (frame, cached) = gallery_cover_frames(state, anchor, true)?;
            if cached.is_none() {
                if let Some((url, cover)) = anchor.url.as_ref().zip(anchor.retained.as_ref()) {
                    state.covers.insert(anchor.id, (url.clone(), cover.clone()));
                }
            }
            Some(frame)
        });
        cover_transition::confirm_destination(self.window, actual);
        InvalidateRect(self.window, null(), 0);
    }

    pub unsafe fn shuffle(&self, enabled: bool) {
        VISUAL.with_borrow_mut(|state| state.shuffle = enabled);
        InvalidateRect(self.button(SHUFFLE), null(), 0);
    }

    pub unsafe fn profile_menu(&self, connected: bool) {
        account_menu::open_profile(self.window, self.button(PROFILE), connected);
    }

    pub unsafe fn credentials(&self) -> (String, String, String) {
        (value(self.user), value(self.password), value(self.code))
    }
    pub unsafe fn account_name(&self) -> String {
        value(self.user)
    }
    pub unsafe fn clear_secret_fields(&self) {
        caption(self.password, "");
        caption(self.code, "");
    }
    pub unsafe fn clear_credentials(&self) {
        caption(self.user, "");
        self.clear_secret_fields();
    }

    pub unsafe fn account(&self, method: LoginMethod, account: Option<&str>) {
        let changed = VISUAL.with_borrow_mut(|state| {
            if state.auth_method == method && state.account.as_deref() == account {
                return false;
            }
            state.auth_method = method;
            state.account = account.map(str::to_owned);
            true
        });
        if !changed {
            return;
        }
        self.layout();
    }

    pub unsafe fn qr_status(&self, status: &str) {
        self.auth_status(status, true);
    }

    pub unsafe fn account_status(&self, status: &str) {
        self.auth_status(status, false);
    }

    unsafe fn auth_status(&self, status: &str, qr: bool) {
        let rect = VISUAL.with_borrow_mut(|state| {
            let target = if qr {
                &mut state.qr_status
            } else {
                &mut state.account_status
            };
            if *target == status {
                return None;
            }
            status.clone_into(target);
            (state.view == View::Account && state.account.is_none() && !state.layout.lyrics)
                .then(|| account_card::status_rect(state, qr))
        });
        if let Some(rect) = rect {
            InvalidateRect(self.window, &rect, 0);
        }
    }

    pub unsafe fn avatar(&self, avatar: Option<Cover>) {
        let login_visible = VISUAL.with_borrow_mut(|state| {
            state.avatar = avatar;
            state.view == View::Account && !state.layout.lyrics
        });
        InvalidateRect(self.button(PROFILE), null(), 0);
        if login_visible {
            InvalidateRect(self.window, null(), 0);
        }
    }

    pub unsafe fn qr(&self, matrix: Option<&qrcode::QrCode>) {
        VISUAL.with_borrow_mut(|state| {
            state.qr = matrix.map(|matrix| {
                (
                    matrix.width() as i32,
                    matrix
                        .to_colors()
                        .into_iter()
                        .map(|color| color == qrcode::Color::Dark)
                        .collect(),
                )
            });
        });
        InvalidateRect(self.window, null(), 0);
    }

    pub unsafe fn rows(
        &self,
        rows: Vec<Row>,
        selected: Option<usize>,
        title: &str,
        empty: &str,
        view: View,
    ) {
        let count = rows.len();
        let view_changed = VISUAL.with_borrow_mut(|state| {
            let view_changed = state.view != view;
            state.view = view;
            if view_changed {
                state.scroll = 0;
                state.tile_hover = None;
            }
            state.title = title.to_owned();
            state.empty = empty.to_owned();
            state.count = count;
            view_changed
        });
        ROWS.with_borrow_mut(|old| *old = rows);
        let state = LVITEMW {
            stateMask: LVIS_SELECTED | LVIS_FOCUSED,
            ..zeroed()
        };
        SendMessageW(
            self.list,
            LVM_SETITEMSTATE,
            usize::MAX,
            &state as *const _ as LPARAM,
        );
        SendMessageW(self.list, LVM_SETITEMCOUNT, count, 0);
        if let Some(row) = selected.filter(|&row| row < count) {
            let item = LVITEMW {
                state: LVIS_SELECTED | LVIS_FOCUSED,
                ..state
            };
            SendMessageW(
                self.list,
                LVM_SETITEMSTATE,
                row,
                &item as *const _ as LPARAM,
            );
            SendMessageW(self.list, LVM_ENSUREVISIBLE, row, 0);
        } else if count > 0 {
            SendMessageW(self.list, LVM_ENSUREVISIBLE, 0, 0);
        }
        ShowWindow(
            self.list,
            if count > 0
                && view != View::Search
                && !self.show_lyrics
                && !self.detail_open()
                && !VISUAL.with_borrow(artist_cards::active)
            {
                SW_SHOWNA
            } else {
                SW_HIDE
            },
        );
        if view_changed || view == View::Online || self.detail_open() {
            self.layout();
        }
        for id in [LOCAL, NETEASE, FAVORITES, QUEUE, ACCOUNT] {
            InvalidateRect(self.button(id), null(), 0);
        }
        for id in [HOME, EXPLORE] {
            InvalidateRect(self.button(id), null(), 0);
        }
        InvalidateRect(self.list, null(), 0);
        InvalidateRect(self.window, null(), 0);
    }

    pub fn selected(&self) -> Option<usize> {
        if self.detail_open() {
            return VISUAL.with_borrow(Self::detail_selected);
        }
        let row = unsafe {
            SendMessageW(
                self.list,
                LVM_GETNEXTITEM,
                usize::MAX,
                LVNI_SELECTED as isize,
            )
        };
        usize::try_from(row).ok()
    }

    pub unsafe fn selection_state(
        &self,
        active: bool,
        can_favorite: bool,
        collection: bool,
        favorite: bool,
    ) {
        EnableWindow(self.button(PLAY_ROW), i32::from(active));
        EnableWindow(self.button(SAVE_ROW), i32::from(can_favorite));
        caption(
            self.button(PLAY_ROW),
            if collection { "打开" } else { "播放所选" },
        );
        caption(
            self.button(SAVE_ROW),
            if favorite { "取消收藏" } else { "收藏" },
        );
    }

    pub unsafe fn player(
        &self,
        track: Option<&Track>,
        playing: bool,
        pending: bool,
        mode: Mode,
        liked: bool,
    ) {
        VISUAL.with_borrow_mut(|state| {
            state.playing = playing;
            state.liked_now = liked;
            state.album = track.map_or_else(String::new, |track| track.album.clone());
            state.now = track.map_or_else(|| "尚未播放".into(), |track| track.name.clone());
            state.artist = track.map_or_else(String::new, |track| track.artist.clone());
            state.provider = track.map_or_else(String::new, |track| match track.origin {
                Origin::Local(_) => "本地音频".into(),
                Origin::Authorized(_) => "授权曲库".into(),
                _ => "网易云音乐".into(),
            });
        });
        caption(
            self.button(TOGGLE),
            if pending {
                "取消"
            } else if playing {
                "暂停"
            } else {
                "播放"
            },
        );
        caption(self.button(MODE), mode.label());
        let title = track.map_or_else(
            || "Kumori Music".into(),
            |track| format!("{} - Kumori Music", track.name),
        );
        // Buffering -> playing does not change the song title. Do not re-enter
        // native caption handling for each change of the transport state.
        if value(self.window) != title {
            caption(self.window, &title);
        }
        EnableWindow(
            self.button(LYRICS_ADD),
            i32::from(track.is_some_and(|track| {
                matches!(track.origin, Origin::NetEase(_) | Origin::Authorized(_))
            })),
        );
        for id in [PREVIOUS, NEXT] {
            EnableWindow(self.button(id), i32::from(track.is_some()));
        }
        let locate = self.button(LOCATE_TRACK);
        let show = !self.show_lyrics && track.is_some();
        let visible = GetWindowLongW(locate, GWL_STYLE) as u32 & WS_VISIBLE != 0;
        if visible != show {
            ShowWindow(locate, if show { SW_SHOWNA } else { SW_HIDE });
        }
        InvalidateRect(self.window, null(), 0);
    }

    pub(super) unsafe fn set_listen_notice(
        &self,
        unread: bool,
        request: Option<&ListenRequestNotice>,
    ) {
        listen_notice::set(self.listen_card, self.button(LISTEN_ROOM), unread, request);
    }

    pub(super) fn take_listen_decision(
        &self,
    ) -> Option<(super::lan_badge_state::Review, Option<bool>)> {
        listen_notice::take(self.listen_card)
    }

    pub(super) unsafe fn host_rtt(&self, milliseconds: Option<u64>) {
        let milliseconds = milliseconds.filter(|ms| (1..=9999).contains(ms));
        let rect = VISUAL.with_borrow_mut(|state| {
            if state.host_rtt == milliseconds {
                return None;
            }
            state.host_rtt = milliseconds;
            Some(room_rtt_rect(state.layout, state.dpi))
        });
        if let Some(rect) = rect {
            InvalidateRect(self.window, &rect, 0);
        }
    }

    pub unsafe fn progress(&self, position: u64, duration: u64, scrubbing: bool) {
        if !scrubbing {
            let units = position
                .saturating_mul(10_000)
                .checked_div(duration)
                .unwrap_or(0)
                .min(10_000) as isize;
            if SendMessageW(self.seek, TBM_GETPOS, 0, 0) != units {
                SendMessageW(self.seek, TBM_SETPOS, 1, units);
            }
        }
        let displayed = if scrubbing {
            duration.saturating_mul(self.seek_position() as u64) / 10_000
        } else {
            position
        };
        let position = music::time(displayed);
        let duration_text = music::time(duration);
        let rect = VISUAL.with_borrow_mut(|state| {
            let changed = state.position != position || state.duration != duration_text;
            state.position = position;
            state.duration = duration_text;
            (state.layout.lyrics && changed).then(|| {
                let page = pages::LyricsLayout::new(state.layout);
                let px = |n| n * state.dpi / 96;
                RECT {
                    left: px(page.artwork_x),
                    right: px(page.artwork_x + page.artwork),
                    top: px(page.seek_y()),
                    bottom: px(page.seek_y() + 20),
                }
            })
        });
        if let Some(rect) = rect {
            InvalidateRect(self.window, &rect, 0);
        }
        if (IsWindowEnabled(self.seek) != 0) != (duration > 0) {
            EnableWindow(self.seek, i32::from(duration > 0));
        }
    }

    unsafe fn repaint_footer(&self) {
        let rect = VISUAL.with_borrow(|state| RECT {
            left: 0,
            top: state.layout.footer * state.dpi / 96,
            right: state.layout.width * state.dpi / 96,
            bottom: state.layout.height * state.dpi / 96,
        });
        InvalidateRect(self.window, &rect, 0);
    }

    pub unsafe fn status(&self, status: &str) {
        VISUAL.with_borrow_mut(|state| {
            if state.status == status {
                return;
            }
            state.status = status.to_owned();
            if artist_cards::active(state) {
                artist_cards::invalidate(self.window, state);
            }
            if state.layout.lyrics {
                let page = pages::LyricsLayout::new(state.layout);
                let p = |px| px * state.dpi / 96;
                let y = page.playback_y() + 38;
                InvalidateRect(
                    self.window,
                    &RECT {
                        left: p(page.artwork_x),
                        right: p(page.artwork_x + page.artwork),
                        top: p(y),
                        bottom: p(y + 23),
                    },
                    0,
                );
                return;
            }
            let p = |px| px * state.dpi / 96;
            let rect = RECT {
                left: p(state.layout.main),
                top: p(state.layout.footer - 27),
                right: p(state.layout.right),
                bottom: p(state.layout.footer),
            };
            InvalidateRect(self.window, &rect, 0);
        });
    }

    pub unsafe fn lyrics(&self, source: &[LyricLine], current: Option<usize>) {
        self.reset_lyric_follow();
        self.update_lyrics(source, current, true, LyricReading::default(), true, true);
    }

    pub unsafe fn update_lyrics(
        &self,
        source: &[LyricLine],
        current: Option<usize>,
        translation: bool,
        reading: LyricReading,
        other_reading: bool,
        replace_source: bool,
    ) {
        let (previous, reflow) = VISUAL.with_borrow_mut(|state| {
            let previous = pages::lyric_anchor(state);
            if replace_source {
                state.lyrics = source.to_vec();
            }
            let reflow = replace_source
                || state.lyric_translation != translation
                || state.lyric_reading != reading
                || state.other_lyric_reading != other_reading;
            if reflow {
                state.lyric_layout.get_mut().clear();
            }
            state.lyric_active = current;
            state.lyric_translation = translation;
            state.lyric_reading = reading;
            state.other_lyric_reading = other_reading;
            if reflow || previous != pages::lyric_anchor(state) {
                state.lyric_hover = None;
            }
            (previous, reflow)
        });
        if reflow || !self.show_lyrics {
            lyric_follow::settle(self.window);
        } else {
            pages::animate_lyric_anchor(self.window, previous, Duration::from_millis(290));
        }
        if self.show_lyrics {
            self.invalidate_lyrics_column();
        }
    }

    pub unsafe fn begin_page_transition(&self) {
        if !self.show_lyrics {
            if cover_transition::running(self.window) {
                // A deliberate navigation away settles the collection without
                // piling an unrelated fade on top of an active zoom.
                cover_transition::cancel(self.window);
                return;
            }
            lyrics_transition::cancel(self.window);
            page_transition::begin(self.window, false);
        }
    }

    pub unsafe fn toggle_lyrics(&mut self) {
        self.show_lyrics = !self.show_lyrics;
        if !self.show_lyrics {
            if self.lyrics_fullscreen() {
                self.toggle_lyrics_fullscreen();
            }
            KillTimer(self.window, LYRICS_FOLLOW_TIMER);
        }
        caption(
            self.button(LYRICS),
            if self.show_lyrics {
                "收起歌词"
            } else {
                "打开歌词"
            },
        );
        self.reset_lyric_follow();
        self.update_caption_theme();
        self.layout();
        SetFocus(self.button(LYRICS));
    }

    pub unsafe fn set_volume(&self, volume: i32) {
        SendMessageW(self.volume, TBM_SETPOS, 1, volume as isize);
        InvalidateRect(self.volume, null(), 0);
    }

    pub fn room_uses_dark_theme(&self) -> bool {
        !PALETTE.with(|colors| colors.get().0)
    }

    pub(super) unsafe fn theme_image_file(&self, owner: HWND) -> Option<PathBuf> {
        use windows_sys::Win32::UI::Controls::Dialogs::*;
        let mut path = [0u16; 4096];
        let mut dialog = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: if owner.is_null() { self.window } else { owner },
            lpstrFilter: windows_sys::w!("背景图片\0*.png;*.jpg;*.jpeg;*.webp\0\0"),
            lpstrFile: path.as_mut_ptr(),
            nMaxFile: path.len() as u32,
            lpstrTitle: windows_sys::w!("选择本地背景图"),
            Flags: OFN_NOCHANGEDIR
                | OFN_PATHMUSTEXIST
                | OFN_FILEMUSTEXIST
                | OFN_DONTADDTORECENT
                | OFN_NODEREFERENCELINKS,
            ..zeroed()
        };
        if GetOpenFileNameW(&mut dialog) == 0 {
            return None;
        }
        let end = path.iter().position(|c| *c == 0)?;
        Some(PathBuf::from(OsString::from_wide(&path[..end])))
    }

    pub unsafe fn theme(&self, preferences: &music::Preferences) {
        let accent = preferences.accent;
        let slot = preferences.appearance.background_slot(system_uses_light());
        let light = !slot.dark();
        let old = PALETTE.with(|colors| colors.replace((light, accent)));
        let changed_skin = frost_canvas::use_profile(slot, preferences.themes.get(slot));
        frost_canvas::update_preference();
        lan_room::update_theme(self.window, !light);
        if old != (light, accent) || changed_skin {
            EDIT_BRUSH.with(|slot| {
                DeleteObject(slot.replace(CreateSolidBrush(themed(CONTROL))));
            });
        }
        SetWindowTheme(
            self.list,
            if light {
                windows_sys::w!("Explorer")
            } else {
                windows_sys::w!("DarkMode_Explorer")
            },
            null(),
        );
        self.update_caption_theme();
        SendMessageW(self.list, LVM_SETBKCOLOR, 0, themed(BG) as isize);
        SendMessageW(self.list, LVM_SETTEXTBKCOLOR, 0, themed(BG) as isize);
        SendMessageW(self.list, LVM_SETTEXTCOLOR, 0, themed(TEXT) as isize);
        RedrawWindow(
            self.window,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_NOERASE | RDW_ALLCHILDREN,
        );
    }

    unsafe fn update_caption_theme(&self) {
        let light = PALETTE.with(|palette| palette.get().0);
        let (background, foreground) = if self.show_lyrics {
            (VISUAL.with_borrow(lyrics_base), rgb(235, 230, 238))
        } else {
            (themed(BG), themed(MUTED))
        };
        let dark = u32::from(!light || self.show_lyrics);
        DwmSetWindowAttribute(
            self.window,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark as *const u32).cast(),
            4,
        );
        titlebar::player(
            self.window,
            background,
            foreground,
            if self.show_lyrics {
                background
            } else {
                themed(PANEL)
            },
        );
    }

    pub unsafe fn prompt(&self, title: &str, initial: &str) -> Option<String> {
        let mut data = Prompt {
            title,
            initial,
            result: None,
            secret: false,
        };
        DialogBoxParamW(
            GetModuleHandleW(null()),
            201usize as *const u16,
            settings::dialog_owner(self.window),
            Some(prompt_proc),
            (&mut data as *mut Prompt<'_>) as LPARAM,
        );
        data.result
    }

    pub unsafe fn secret_prompt(&self, title: &str) -> Option<String> {
        let mut prompt = Prompt {
            title,
            initial: "",
            result: None,
            secret: true,
        };
        DialogBoxParamW(
            GetModuleHandleW(null()),
            201usize as *const u16,
            settings::dialog_owner(self.window),
            Some(prompt_proc),
            (&mut prompt as *mut Prompt<'_>) as LPARAM,
        );
        prompt.result
    }

    pub unsafe fn open_url(&self, url: &str) {
        ShellExecuteW(
            self.window,
            windows_sys::w!("open"),
            wide(url).as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
    }

    pub unsafe fn seek_position(&self) -> i32 {
        SendMessageW(self.seek, TBM_GETPOS, 0, 0) as i32
    }
    pub unsafe fn volume_position(&self) -> i32 {
        SendMessageW(self.volume, TBM_GETPOS, 0, 0) as i32
    }
    pub unsafe fn over_volume(&self, lp: LPARAM) -> bool {
        let mut rect = RECT::default();
        if IsWindowVisible(self.volume) == 0 || GetWindowRect(self.volume, &mut rect) == 0 {
            return false;
        }
        let x = lp as i32 as i16 as i32;
        let y = (lp as i32 >> 16) as i16 as i32;
        x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
    }

    pub unsafe fn pick_files(&self) -> Vec<PathBuf> {
        use windows_sys::Win32::UI::Controls::Dialogs::*;
        let mut buffer = vec![0u16; 65_536];
        let filter = wide(
            "音频文件（MP3、FLAC、WAV 等）\0*.mp3;*.flac;*.wav;*.m4a;*.aac;*.mp4;*.ogg;*.aif;*.aiff\0所有文件\0*.*\0",
        );
        let mut dialog = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.window,
            lpstrFilter: filter.as_ptr(),
            nFilterIndex: 1,
            lpstrFile: buffer.as_mut_ptr(),
            nMaxFile: buffer.len() as u32,
            lpstrTitle: windows_sys::w!("添加音乐文件"),
            Flags: OFN_ALLOWMULTISELECT
                | OFN_EXPLORER
                | OFN_FILEMUSTEXIST
                | OFN_NOCHANGEDIR
                | OFN_PATHMUSTEXIST,
            ..zeroed()
        };
        if GetOpenFileNameW(&mut dialog) == 0 {
            return Vec::new();
        }
        let mut parts = buffer
            .split(|&w| w == 0)
            .take_while(|part| !part.is_empty())
            .map(std::ffi::OsString::from_wide);
        let Some(first) = parts.next() else {
            return Vec::new();
        };
        let folder = PathBuf::from(first);
        let children: Vec<_> = parts.map(|file| folder.join(file)).collect();
        if children.is_empty() {
            vec![folder]
        } else {
            children
        }
    }

    pub unsafe fn pick_lx_script(&self) -> Option<PathBuf> {
        use windows_sys::Win32::UI::Controls::Dialogs::*;
        let mut buffer = vec![0u16; 32_768];
        let filter = wide("LX 自定义源 JS\0*.js\0");
        let mut dialog = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: settings::dialog_owner(self.window),
            lpstrFilter: filter.as_ptr(),
            nFilterIndex: 1,
            lpstrFile: buffer.as_mut_ptr(),
            nMaxFile: buffer.len() as u32,
            lpstrTitle: windows_sys::w!("选择有授权的 LX 自定义源"),
            Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
            ..zeroed()
        };
        if GetOpenFileNameW(&mut dialog) == 0 {
            return None;
        }
        let len = buffer.iter().position(|&c| c == 0)?;
        Some(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len])))
    }
    pub unsafe fn pick_folder(&self) -> Option<PathBuf> {
        self.pick_directory(windows_sys::w!("选择要扫描的音乐文件夹"))
    }
    pub unsafe fn pick_directory(&self, title: *const u16) -> Option<PathBuf> {
        let mut name = [0u16; 260];
        let dialog = BROWSEINFOW {
            hwndOwner: settings::dialog_owner(self.window),
            pszDisplayName: name.as_mut_ptr(),
            lpszTitle: title,
            ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
            ..zeroed()
        };
        let folder = SHBrowseForFolderW(&dialog);
        if folder.is_null() {
            return None;
        }
        let mut buffer = [0u16; 260];
        let ok = SHGetPathFromIDListW(folder, buffer.as_mut_ptr());
        CoTaskMemFree(folder.cast());
        let length = buffer.iter().position(|&w| w == 0).unwrap_or(buffer.len());
        (ok != 0 && length > 0)
            .then(|| PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length])))
    }

    pub unsafe fn tray_add(&self) -> bool {
        let mut icon: NOTIFYICONDATAW = zeroed();
        icon.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        icon.hWnd = self.window;
        icon.uID = 1;
        icon.uFlags = NIF_MESSAGE | NIF_TIP | NIF_ICON;
        icon.uCallbackMessage = TRAY;
        icon.hIcon = GetClassLongPtrW(self.window, GCLP_HICON) as HICON;
        let tip = wide("Kumori Music · 点击打开播放器");
        icon.szTip[..tip.len()].copy_from_slice(&tip);
        Shell_NotifyIconW(NIM_ADD, &icon) != 0
    }

    pub unsafe fn tray_remove(&self) {
        let icon = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            ..zeroed()
        };
        Shell_NotifyIconW(NIM_DELETE, &icon);
    }

    pub unsafe fn tray_menu(&self) -> i32 {
        let menu = CreatePopupMenu();
        let playing = VISUAL.with_borrow(|state| state.playing);
        for (id, name) in [
            (TRAY_RESTORE, "打开 Kumori Music"),
            (TOGGLE, if playing { "暂停" } else { "播放 / 继续" }),
            (PREVIOUS, "上一首"),
            (NEXT, "下一首"),
        ] {
            AppendMenuW(menu, MF_STRING, id as usize, wide(name).as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, TRAY_QUIT as usize, windows_sys::w!("退出"));
        let mut point: POINT = zeroed();
        GetCursorPos(&mut point);
        SetForegroundWindow(self.window);
        let command = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | popup_motion(TPM_VERNEGANIMATION),
            point.x,
            point.y,
            0,
            self.window,
            null(),
        );
        DestroyMenu(menu);
        PostMessageW(self.window, WM_NULL, 0, 0);
        command
    }

    pub unsafe fn online_menu(&self) {
        use account_menu::Item;
        const ICONS: [&str; ONLINE_FEEDS.len()] = ["\u{e93c}", "\u{e77b}", "\u{e714}"];
        let mut items: Vec<_> = ONLINE_FEEDS
            .into_iter()
            .zip(ICONS)
            .enumerate()
            .map(|(index, (feed, icon))| {
                Item::new(POPUP_ONLINE_FIRST + index as i32, feed.title(), icon)
            })
            .collect();
        let mut heart_mode = Item::new(POPUP_HEART_MODE, "心动模式", "\u{eb51}");
        heart_mode.divider = true;
        items.push(heart_mode);
        items.push(Item::new(POPUP_CREATE_PLAYLIST, "新建歌单…", "\u{e710}"));
        account_menu::open(
            self.window,
            self.button(ONLINE_MENU),
            "更多音乐功能",
            226,
            items,
        );
    }

    pub unsafe fn library_card_menu(&self, labels: &[&str]) -> Option<usize> {
        self.cursor_menu(labels.iter().copied())
    }

    pub unsafe fn row_menu(&self, actions: &[(&str, RowAction)]) -> Option<RowAction> {
        let index = self.cursor_menu(actions.iter().map(|(label, _)| *label))?;
        actions.get(index).map(|(_, action)| *action)
    }

    pub unsafe fn pick_playlist(&self, playlists: &[(String, u64)]) -> Option<u64> {
        let index = self.cursor_menu(playlists.iter().map(|(label, _)| label.as_str()))?;
        playlists.get(index).map(|(_, id)| *id)
    }

    unsafe fn cursor_menu<'a>(&self, labels: impl Iterator<Item = &'a str>) -> Option<usize> {
        let menu = CreatePopupMenu();
        for (index, label) in labels.enumerate() {
            AppendMenuW(menu, MF_STRING, index + 1, wide(label).as_ptr());
        }
        let mut point: POINT = zeroed();
        GetCursorPos(&mut point);
        let result = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | popup_motion(TPM_VERPOSANIMATION),
            point.x,
            point.y,
            0,
            self.window,
            null(),
        );
        DestroyMenu(menu);
        (result > 0).then(|| result as usize - 1)
    }

    pub unsafe fn confirm(&self, question: &str) -> bool {
        MessageBoxW(
            settings::dialog_owner(self.window),
            wide(question).as_ptr(),
            windows_sys::w!("Kumori Music"),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
        ) == IDYES
    }
}

struct Prompt<'a> {
    title: &'a str,
    initial: &'a str,
    result: Option<String>,
    secret: bool,
}

unsafe extern "system" fn prompt_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    match msg {
        WM_INITDIALOG => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp);
            let prompt = &*(lp as *const Prompt<'_>);
            caption(hwnd, prompt.title);
            // Keep the original dialog-unit content size and keyboard routing.
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client);
            titlebar::adjust(&mut client, GetDpiForWindow(hwnd));
            titlebar::theme(hwnd, themed(BG), themed(MUTED), GetSysColor(COLOR_3DFACE));
            SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                client.right - client.left,
                client.bottom - client.top,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
            );
            let edit = GetDlgItem(hwnd, 1001);
            if prompt.secret {
                SendMessageW(edit, EM_SETPASSWORDCHAR, 0x2022, 0);
            }
            caption(edit, prompt.initial);
            caption(GetDlgItem(hwnd, IDOK), "确定");
            caption(GetDlgItem(hwnd, IDCANCEL), "取消");
            SendMessageW(edit, EM_LIMITTEXT, 160, 0);
            SendMessageW(edit, EM_SETSEL, 0, -1);
            1
        }
        WM_COMMAND if wp as u16 as i32 == IDOK => {
            let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Prompt<'_>;
            if let Some(data) = data.as_mut() {
                data.result = Some(value(GetDlgItem(hwnd, 1001)));
            }
            EndDialog(hwnd, 1);
            1
        }
        WM_CLOSE => {
            EndDialog(hwnd, 0);
            1
        }
        WM_COMMAND if wp as u16 as i32 == IDCANCEL => {
            EndDialog(hwnd, 0);
            1
        }
        _ => 0,
    }
}

unsafe fn system_uses_light() -> bool {
    use windows_sys::Win32::System::Registry::*;
    let mut value = 0u32;
    let mut length = 4u32;
    RegGetValueW(
        HKEY_CURRENT_USER,
        windows_sys::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
        windows_sys::w!("AppsUseLightTheme"),
        RRF_RT_REG_DWORD,
        null_mut(),
        (&mut value as *mut u32).cast(),
        &mut length,
    );
    value != 0
}

pub(super) unsafe fn keyboard_focus(window: HWND, visible: bool) {
    if KEYBOARD_FOCUS.replace(visible) != visible {
        let focused = GetFocus();
        if !focused.is_null() {
            InvalidateRect(focused, null(), 0);
        }
    }
    let action = if visible { UIS_CLEAR } else { UIS_SET };
    SendMessageW(
        window,
        WM_CHANGEUISTATE,
        (action | (UISF_HIDEFOCUS << 16)) as usize,
        0,
    );
}

/// Leave track artwork independent. The native controls, the caption and
/// the wallpaper all use the same stable base while a local image is shown.
fn lyrics_base(state: &Visual) -> u32 {
    if frost_canvas::has_wallpaper() {
        if PALETTE.get().0 {
            rgb(37, 42, 46)
        } else {
            rgb(25, 29, 35)
        }
    } else {
        state.lyrics_surface
    }
}

fn preset_index(preset: Accent) -> usize {
    match preset {
        Accent::Mint => 0,
        Accent::Sunset => 1,
        Accent::Ocean => 2,
        Accent::Forest => 3,
    }
}

pub(super) fn theme_brand_for(dark: bool) -> visual_metrics::ThemePreset {
    visual_metrics::theme_preset(dark, preset_index(PALETTE.get().1))
}

fn themed(color: u32) -> u32 {
    PALETTE.with(|slot| {
        let light = slot.get().0;
        let preset = theme_brand_for(!light);
        let surface = preset.player;
        if color == ACCENT {
            return preset.dot;
        }
        match color {
            BG => surface.canvas,
            SIDEBAR => surface.list_slot,
            PANEL => surface.footer,
            CONTROL => surface.control,
            HOVER => surface.hover,
            BORDER => surface.divider,
            TEXT if light => rgb(31, 34, 37),
            MUTED if light && frost_canvas::has_wallpaper() => rgb(39, 41, 44),
            MUTED if light => rgb(80, 86, 93),
            MUTED if frost_canvas::has_wallpaper() => rgb(235, 237, 241),
            PINK => preset.ink,
            DISABLED if light => rgb(121, 127, 136),
            SELECTED => preset.selected,
            _ => color,
        }
    })
}

fn columns(width: i32) -> [i32; 4] {
    let time = 52;
    let album = if width >= 430 { width / 4 } else { 0 };
    let artist = width / 4;
    // Allow for the vertical scrollbar even when the current list is short.
    [width - time - album - artist - 20, artist, album, time]
}

pub unsafe fn dropped(drop: HDROP) -> Vec<PathBuf> {
    let mut result = Vec::new();
    for index in 0..DragQueryFileW(drop, u32::MAX, null_mut(), 0) {
        let length = DragQueryFileW(drop, index, null_mut(), 0);
        let mut path = vec![0; length as usize + 1];
        let copied = DragQueryFileW(drop, index, path.as_mut_ptr(), length + 1);
        if copied > 0 {
            result.push(PathBuf::from(std::ffi::OsString::from_wide(
                &path[..copied as usize],
            )));
        }
    }
    DragFinish(drop);
    result
}

pub unsafe fn list_display(info: &mut NMLVDISPINFOW) {
    let item = &mut info.item;
    if item.mask & LVIF_TEXT == 0 || item.pszText.is_null() || item.cchTextMax <= 0 {
        return;
    }
    ROWS.with_borrow(|rows| {
        let text = rows
            .get(item.iItem as usize)
            .and_then(|r| r.0.get(item.iSubItem as usize))
            .map(Vec::as_slice)
            .unwrap_or(&[0]);
        let count = (text.len() - 1).min(item.cchTextMax as usize - 1);
        std::ptr::copy_nonoverlapping(text.as_ptr(), item.pszText, count);
        *item.pszText.add(count) = 0;
    });
}

pub unsafe fn list_paint(lp: LPARAM) -> LRESULT {
    let draw = &mut *(lp as *mut NMLVCUSTOMDRAW);
    match draw.nmcd.dwDrawStage {
        CDDS_PREPAINT => CDRF_NOTIFYITEMDRAW as LRESULT,
        CDDS_ITEMPREPAINT => (CDRF_NOTIFYSUBITEMDRAW | CDRF_NEWFONT) as LRESULT,
        stage if stage == CDDS_ITEMPREPAINT | CDDS_SUBITEM => {
            draw.clrText = themed(if draw.iSubItem == 0 { TEXT } else { MUTED });
            draw.clrTextBk = themed(if draw.nmcd.dwItemSpec % 2 == 0 {
                BG
            } else {
                SIDEBAR
            });
            CDRF_NEWFONT as LRESULT
        }
        _ => CDRF_DODEFAULT as LRESULT,
    }
}

// Keep the native trackbar for hit testing, keyboard input and accessibility,
// but don't mix comctl32's partial thumb paints with our full-width progress fill.
unsafe fn paint_volume(slider: HWND, hdc: HDC) {
    let mut client = RECT::default();
    let mut channel = RECT::default();
    GetClientRect(slider, &mut client);
    SendMessageW(
        slider,
        TBM_GETCHANNELRECT,
        0,
        &mut channel as *mut _ as LPARAM,
    );
    let volume = SendMessageW(slider, TBM_GETPOS, 0, 0) as i32;
    let (dpi, lyrics, surface) =
        VISUAL.with_borrow(|state| (state.dpi, state.layout.lyrics, lyrics_base(state)));
    let center = (client.bottom + client.top) / 2;
    let radius = (2 * dpi / 96).max(1);
    let rail = RECT {
        left: channel.left,
        right: channel.right,
        top: center - radius,
        bottom: center + radius,
    };
    let base = if lyrics {
        surface + rgb(27, 27, 27)
    } else {
        BORDER
    };
    let primary = if lyrics { rgb(218, 214, 222) } else { MUTED };
    buffer_paint(hdc, client, |hdc| {
        fill(hdc, &client, if lyrics { surface } else { PANEL });
        if lyrics {
            VISUAL.with_borrow(|state| frost_canvas::paint_control(hdc, state, slider, &client));
        }
        let enabled = IsWindowEnabled(slider) != 0;
        draw_volume_rail(hdc, rail, if enabled { volume } else { 0 }, base, primary);
        if enabled && GetFocus() == slider && KEYBOARD_FOCUS.get() {
            let mut thumb = RECT::default();
            SendMessageW(slider, TBM_GETTHUMBRECT, 0, &mut thumb as *mut _ as LPARAM);
            // The progress fill covers the whole rail, but the native thumb
            // travels a slightly shorter distance. Match its interactive position.
            let position = (thumb.left + thumb.right) / 2;
            let r = 5 * dpi / 96;
            circle(hdc, position - r, center - r, 2 * r + 1, ACCENT);
        }
    });
}

unsafe fn draw_volume_rail(hdc: HDC, rail: RECT, volume: i32, base: u32, primary: u32) {
    let edge = visual_metrics::volume_edge(rail.left, rail.right, volume);
    let height = rail.bottom - rail.top;
    if edge >= rail.right {
        rounded(hdc, rail, height, primary);
    } else {
        rounded(hdc, rail, height, base);
        if edge > rail.left {
            // Clip the same capsule at a straight pixel boundary. A second,
            // shorter rounded rect would leave a curved seam inside the rail.
            let saved = SaveDC(hdc);
            if saved != 0 {
                // rounded() includes the bottom pixel row, while the clip's
                // lower bound is exclusive.
                IntersectClipRect(hdc, rail.left, rail.top, edge, rail.bottom + 1);
                rounded(hdc, rail, height, primary);
                RestoreDC(hdc, saved);
            }
        }
    }
}

#[test]
fn volume_paint_has_no_interior_seam_when_reversing_direction() {
    // Keep the same bitmap between updates to expose stale pixels, including on
    // the compact lyrics slider. GetPixel checks the actual GDI rasterization.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        assert!(!dc.is_null());
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 320,
                biHeight: 32,
                biPlanes: 1,
                biBitCount: 32,
                ..zeroed()
            },
            ..zeroed()
        };
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        assert!(!bitmap.is_null());
        let previous = SelectObject(dc, bitmap);
        for dpi in [96, 120, 144, 168, 192, 240, 288] {
            for width in [58, 92] {
                let radius = 2 * dpi / 96;
                let rail = RECT {
                    left: 6 * dpi / 96,
                    right: (width - 6) * dpi / 96,
                    top: 16 - radius,
                    bottom: 16 + radius,
                };
                let center_x = (rail.left + rail.right) / 2;
                draw_volume_rail(dc, rail, 100, BORDER, MUTED);
                let full_lower_row = GetPixel(dc, center_x, rail.bottom);
                draw_volume_rail(dc, rail, 0, BORDER, MUTED);
                let empty_lower_row = GetPixel(dc, center_x, rail.bottom);
                for volume in (0..=100).chain((0..100).rev()) {
                    draw_volume_rail(dc, rail, volume, BORDER, MUTED);
                    let edge = visual_metrics::volume_edge(rail.left, rail.right, volume);
                    assert_eq!(
                        GetPixel(dc, center_x, rail.bottom),
                        if center_x < edge {
                            full_lower_row
                        } else {
                            empty_lower_row
                        },
                        "lower edge at {dpi} DPI, {width} width, {volume} percent"
                    );
                    for x in rail.left + radius..rail.right - radius {
                        let expected = themed(if x < edge { MUTED } else { BORDER });
                        assert_eq!(
                            GetPixel(dc, x, 16),
                            themed(expected),
                            "dpi={dpi}, width={width}, volume={volume}, x={x}"
                        );
                    }
                }
            }
        }
        SelectObject(dc, previous);
        DeleteObject(bitmap);
        DeleteDC(dc);
    }
}

pub fn query_composing() -> bool {
    QUERY_COMPOSING.with(Cell::get)
}

unsafe extern "system" fn query_proc(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    match message {
        WM_IME_STARTCOMPOSITION => QUERY_COMPOSING.with(|flag| flag.set(true)),
        WM_IME_ENDCOMPOSITION | WM_KILLFOCUS => QUERY_COMPOSING.with(|flag| flag.set(false)),
        WM_NCDESTROY => {
            RemoveWindowSubclass(hwnd, Some(query_proc), id);
        }
        _ => {}
    }
    if matches!(message, WM_PAINT | WM_PRINTCLIENT)
        && GetFocus() != hwnd
        && GetWindowTextLengthW(hwnd) == 0
    {
        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client);
        let draw = |hdc| {
            fill(hdc, &client, CONTROL);
            VISUAL.with_borrow(|state| {
                let hint = RECT {
                    left: client.left + 10 * state.dpi / 96,
                    ..client
                };
                text(hdc, "搜索", hint, state.cjk[0], MUTED, 0);
            });
        };
        if message == WM_PRINTCLIENT {
            draw(wp as HDC);
        } else {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            buffer_paint(hdc, ps.rcPaint, draw);
            EndPaint(hwnd, &ps);
        }
        return 0;
    }
    let result = DefSubclassProc(hwnd, message, wp, lp);
    if matches!(message, WM_SETFOCUS | WM_KILLFOCUS) {
        InvalidateRect(hwnd, null(), 1);
    }
    result
}

unsafe extern "system" fn volume_proc(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    match message {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            paint_volume(hwnd, hdc);
            EndPaint(hwnd, &ps);
            return 0;
        }
        WM_PRINTCLIENT => {
            paint_volume(hwnd, wp as HDC);
            return 0;
        }
        WM_SETFOCUS | WM_KILLFOCUS | WM_ENABLE | WM_UPDATEUISTATE => {
            InvalidateRect(hwnd, null(), 0);
        }
        WM_MOUSEWHEEL => {
            // Let Windows propagate the wheel message without the trackbar's default step.
            return DefWindowProcW(hwnd, message, wp, lp);
        }
        WM_NCDESTROY => {
            RemoveWindowSubclass(hwnd, Some(volume_proc), id);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, message, wp, lp)
}

pub unsafe fn control_color(message: u32, hdc: HDC, _child: HWND) -> LRESULT {
    SetTextColor(hdc, themed(TEXT));
    SetBkColor(hdc, themed(CONTROL));
    if message == WM_CTLCOLORSTATIC {
        SetBkMode(hdc, TRANSPARENT as i32);
    }
    EDIT_BRUSH.with(|brush| brush.get() as LRESULT)
}

unsafe fn fill(hdc: HDC, rect: &RECT, color: u32) {
    SetDCBrushColor(hdc, themed(color));
    FillRect(hdc, rect, GetStockObject(DC_BRUSH) as HBRUSH);
}

unsafe fn rounded(hdc: HDC, rect: RECT, radius: i32, color: u32) {
    let brush = SelectObject(hdc, GetStockObject(DC_BRUSH));
    let pen = SelectObject(hdc, GetStockObject(NULL_PEN));
    SetDCBrushColor(hdc, themed(color));
    RoundRect(
        hdc,
        rect.left,
        rect.top,
        rect.right + 1,
        rect.bottom + 1,
        radius,
        radius,
    );
    SelectObject(hdc, pen);
    SelectObject(hdc, brush);
}

fn centered_disc(rect: RECT, diameter: i32) -> (i32, i32, i32) {
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let extent = width.min(height);
    let size = diameter.min(extent);
    // Matching the control's pixel parity gives every concentric disc the same center.
    let size = size + (extent - size) % 2;
    (
        rect.left + (width - size) / 2,
        rect.top + (height - size) / 2,
        size,
    )
}

#[cfg(test)]
#[test]
fn locate_discs_share_the_control_center_at_scaled_dpi() {
    for dpi in [96, 120, 144, 168, 192] {
        let extent = 42 * dpi / 96;
        let rect = RECT {
            left: 21,
            top: 39,
            right: 21 + extent,
            bottom: 39 + extent,
        };
        for diameter in [32, 15, 13, 5] {
            let (x, y, size) = centered_disc(rect, diameter * dpi / 96);
            assert_eq!(2 * x + size, rect.left + rect.right);
            assert_eq!(2 * y + size, rect.top + rect.bottom);
        }
    }
}

unsafe fn circle(hdc: HDC, x: i32, y: i32, diameter: i32, color: u32) {
    let brush = SelectObject(hdc, GetStockObject(DC_BRUSH));
    let pen = SelectObject(hdc, GetStockObject(NULL_PEN));
    SetDCBrushColor(hdc, themed(color));
    Ellipse(hdc, x, y, x + diameter, y + diameter);
    SelectObject(hdc, pen);
    SelectObject(hdc, brush);
}

fn text_font(value: &str, font: HFONT) -> HFONT {
    if value
        .chars()
        .any(|c| matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'))
    {
        VISUAL.with_borrow(|state| {
            [state.font, state.large, state.bold, state.small]
                .iter()
                .position(|handle| *handle == font)
                .map_or(font, |index| state.cjk[index])
        })
    } else {
        font
    }
}

unsafe fn measure(hdc: HDC, value: &str, font: HFONT) -> i32 {
    let wide = wide(value);
    let mut size = SIZE::default();
    let old = SelectObject(hdc, text_font(value, font));
    GetTextExtentPoint32W(hdc, wide.as_ptr(), (wide.len() - 1) as i32, &mut size);
    SelectObject(hdc, old);
    size.cx
}

unsafe fn artist_cells(
    hdc: HDC,
    track: &Track,
    rect: RECT,
    font: HFONT,
    mut add: impl FnMut(&str, Option<u64>, RECT),
) {
    let mut left = rect.left;
    let separator = measure(hdc, " / ", font);
    for (index, artist) in track.artists.iter().enumerate() {
        let width = measure(hdc, &artist.name, font);
        let right = (left + width).min(rect.right);
        if right <= left {
            break;
        }
        add(
            &artist.name,
            artist.id,
            RECT {
                left,
                right,
                ..rect
            },
        );
        left = right;
        if index + 1 < track.artists.len() && left + separator < rect.right {
            add(
                " / ",
                None,
                RECT {
                    left,
                    right: left + separator,
                    ..rect
                },
            );
            left += separator;
        }
    }
}

unsafe fn draw_artist_credits(hdc: HDC, track: &Track, rect: RECT, font: HFONT, hovered: bool) {
    if track.artists.is_empty() {
        text(hdc, &track.artist, rect, font, MUTED, 0);
    } else {
        artist_cells(hdc, track, rect, font, |name, id, rect| {
            text(
                hdc,
                name,
                rect,
                font,
                if hovered && id.is_some() { PINK } else { MUTED },
                0,
            );
        });
    }
}

unsafe fn track_metadata_link(
    hwnd: HWND,
    point: (i32, i32),
    track: &Track,
    artists: RECT,
    album: RECT,
    state: &Visual,
) -> Option<(Origin, String)> {
    let p = |value| value * state.dpi / 96;
    let (x, y) = (p(point.0), p(point.1));
    let contains =
        |rect: RECT| (rect.left..rect.right).contains(&x) && (rect.top..rect.bottom).contains(&y);
    if !contains(artists) && !contains(album) {
        return None;
    }
    let hdc = GetDC(hwnd);
    if hdc.is_null() {
        return None;
    }
    let mut hit = None;
    if contains(artists) {
        artist_cells(hdc, track, artists, state.small, |name, id, rect| {
            if contains(rect)
                && let Some(id) = id
            {
                hit = Some((Origin::Artist(id), name.to_owned()));
            }
        });
    } else if let Some(id) = track.album_id
        && x < album.left + measure(hdc, &track.album, state.font)
    {
        hit = Some((Origin::Album(id), track.album.clone()));
    }
    ReleaseDC(hwnd, hdc);
    hit
}

unsafe fn text(hdc: HDC, value: &str, mut r: RECT, font: HFONT, color: u32, extra: u32) {
    if value.is_empty() || r.right <= r.left || r.bottom <= r.top {
        return;
    }
    let font = text_font(value, font);
    let old = SelectObject(hdc, font);
    SetBkMode(hdc, TRANSPARENT as i32);
    let foreground = if color == INK {
        INK
    } else if color == ACCENT && PALETTE.with(|p| p.get().0) {
        rgb(27, 99, 66)
    } else {
        themed(color)
    };
    SetTextColor(hdc, foreground);
    let contents = wide(value);
    DrawTextW(
        hdc,
        contents.as_ptr(),
        (contents.len() - 1) as i32,
        &mut r,
        DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX | extra,
    );
    SelectObject(hdc, old);
}

unsafe fn button_focus(hdc: HDC, draw: &DRAWITEMSTRUCT, dpi: i32) {
    if draw.itemState & (ODS_FOCUS | ODS_DISABLED) != ODS_FOCUS || !KEYBOARD_FOCUS.get() {
        return;
    }
    let mut rect = draw.rcItem;
    InflateRect(&mut rect, -(3 * dpi / 96), -(3 * dpi / 96));
    let brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
    let pen = CreatePen(PS_SOLID, (2 * dpi / 96).max(1), themed(ACCENT));
    let previous = SelectObject(hdc, pen);
    let radius = if matches!(
        GetDlgCtrlID(draw.hwndItem),
        PROFILE | LOCATE_TRACK | LISTEN_ROOM
    ) {
        rect.right - rect.left
    } else {
        9 * dpi / 96
    };
    RoundRect(
        hdc,
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        radius,
        radius,
    );
    SelectObject(hdc, previous);
    SelectObject(hdc, brush);
    DeleteObject(pen);
}

pub(super) fn set_animation_preference(mode: AnimationMode) {
    APP_ANIMATIONS.set(mode);
}

unsafe fn system_client_animations_enabled() -> bool {
    let mut enabled = 0i32;
    (SystemParametersInfoW(
        SPI_GETCLIENTAREAANIMATION,
        0,
        (&mut enabled as *mut i32).cast(),
        0,
    ) != 0)
        && enabled != 0
}

unsafe fn high_contrast_enabled() -> bool {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..zeroed()
    };
    let known = SystemParametersInfoW(
        SPI_GETHIGHCONTRAST,
        contrast.cbSize,
        (&mut contrast as *mut HIGHCONTRASTW).cast(),
        0,
    ) != 0;
    known && contrast.dwFlags & HCF_HIGHCONTRASTON != 0
}

pub(super) unsafe fn client_motion_enabled() -> bool {
    let mode = APP_ANIMATIONS.get();
    mode != AnimationMode::Off
        && mode.allows(
            mode == AnimationMode::System && system_client_animations_enabled(),
            high_contrast_enabled(),
        )
}

fn animation_status(mode: AnimationMode) -> &'static str {
    if mode == AnimationMode::Off {
        return "动画已关闭。";
    }
    unsafe {
        if high_contrast_enabled() {
            "Windows 高对比度已开启，动画已暂停。"
        } else if mode == AnimationMode::Always {
            "只在 Kumori 内开启动画，不修改 Windows 设置。"
        } else if system_client_animations_enabled() {
            "Windows 动画已开启。"
        } else {
            "Windows 动画已关闭。想只给 Kumori 开启动画，请选「始终开启」。"
        }
    }
}

pub(super) unsafe fn stop_button_motion() {
    if let Some((hwnd, _)) = RELEASE.take() {
        KillTimer(hwnd, RELEASE_TIMER);
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe fn popup_motion(direction: u32) -> u32 {
    // TrackPopupMenu also honours the user's native menu fade/slide setting.
    if client_motion_enabled() {
        direction
    } else {
        TPM_NOANIMATION
    }
}

// Start on BN_CLICKED rather than mouse-up, so keyboard activation works
// too and dragging off a button never triggers a transition.
pub(super) unsafe fn animate_click(hwnd: HWND) {
    let id = GetDlgCtrlID(hwnd);
    if id != TOGGLE {
        return;
    }
    stop_button_motion();
    if client_motion_enabled() && SetTimer(hwnd, RELEASE_TIMER, 16, None) != 0 {
        RELEASE.set(Some((hwnd, Instant::now())));
        InvalidateRect(hwnd, null(), 0);
    }
}

fn press_amount(draw: &DRAWITEMSTRUCT) -> f32 {
    if draw.itemState & ODS_SELECTED != 0 {
        return if unsafe { client_motion_enabled() } {
            1.0
        } else {
            0.0
        };
    }
    RELEASE
        .get()
        .filter(|(hwnd, _)| *hwnd == draw.hwndItem)
        .map_or(0.0, |(_, start)| visual_metrics::release(start.elapsed()))
}

fn button_hovered(hwnd: HWND) -> bool {
    // A null pointer means "no hovered control", not a match for an
    // offscreen owner-draw pass that has no associated window.
    !hwnd.is_null() && POINTER.get() == hwnd
}

#[cfg(test)]
#[test]
fn hover_requires_a_live_target_and_resets_on_leave() {
    let mut controls = [0u8; 2];
    let first = std::ptr::from_mut(&mut controls[0]).cast();
    let second = std::ptr::from_mut(&mut controls[1]).cast();
    let previous = POINTER.replace(null_mut());
    assert!(!button_hovered(null_mut()));
    assert!(!button_hovered(first));
    POINTER.set(first);
    assert!(button_hovered(first));
    assert!(!button_hovered(second));
    POINTER.set(null_mut());
    assert!(!button_hovered(first));
    POINTER.set(previous);
}

pub unsafe fn draw_button(draw: &DRAWITEMSTRUCT) {
    let id = draw.CtlID as i32;
    if draw.CtlType != ODT_BUTTON {
        return;
    }
    buffer_paint(draw.hDC, draw.rcItem, |hdc| {
        draw_button_contents(draw, id, hdc)
    });
}

unsafe fn draw_button_contents(draw: &DRAWITEMSTRUCT, id: i32, hdc: HDC) {
    VISUAL.with_borrow(|state| {
        if account_card::draw_button(hdc, draw, state) || draw_main_button(hdc, draw, state, id) {
            return;
        }
        let mut rect = draw.rcItem;
        let nav = (LOCAL..=SETTINGS).contains(&id) || id == LYRICS;
        let selected = state.view.id() == id
            || (id == LIB_LOCAL && state.view == View::Local)
            || (state.view == View::Online
                && matches!(
                    (state.library_feed, id),
                    (Some(Feed::Cloud), LIB_CLOUD) | (Some(Feed::Recent), LIB_RECENT)
                ))
            || (id == LYRICS && state.layout.lyrics)
            || matches!(
                (state.explore_feed, id),
                (HomeFeed::Recommended, DISCOVER_RECOMMENDED)
                    | (HomeFeed::Artists, DISCOVER_ARTISTS)
                    | (HomeFeed::Albums, DISCOVER_ALBUMS)
                    | (HomeFeed::Charts, DISCOVER_CHARTS)
            );
        let accent =
            matches!(id, TOGGLE | AUTH_SUBMIT) || (id == FIND && state.view == View::Online);
        let disabled = draw.itemState & ODS_DISABLED != 0;
        let pressed = draw.itemState & ODS_SELECTED != 0;
        let hovering = button_hovered(draw.hwndItem);
        let surface = if nav {
            SIDEBAR
        } else if id >= PREVIOUS && id <= MODE {
            PANEL
        } else {
            BG
        };
        paint_button_surface(hdc, draw, state, surface);
        if pressed && id == TOGGLE && client_motion_enabled() {
            let inset_x = ((rect.right - rect.left) as f32 * 0.015).round() as i32;
            let inset_y = ((rect.bottom - rect.top) as f32 * 0.015).round() as i32;
            InflateRect(&mut rect, -inset_x, -inset_y);
        }
        let background = if disabled {
            surface
        } else if pressed && !accent {
            SELECTED
        } else if accent {
            ACCENT
        } else if selected {
            SELECTED
        } else if hovering {
            HOVER
        } else if nav {
            surface
        } else {
            CONTROL
        };
        rounded(hdc, rect, 10 * state.dpi / 96, background);
        let foreground = if disabled {
            DISABLED
        } else if accent {
            INK
        } else if selected {
            ACCENT
        } else {
            TEXT
        };
        let label = value(draw.hwndItem);
        let mut inset = rect;
        if nav {
            inset.left += 15 * state.dpi / 96;
            inset.right -= 6;
        }
        text(
            hdc,
            &label,
            inset,
            state.font,
            foreground,
            if nav { 0 } else { DT_CENTER },
        );
        button_focus(hdc, draw, state.dpi);
    });
}

unsafe fn mark_font(px: i32) -> HFONT {
    CreateFontW(
        -px,
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        ANTIALIASED_QUALITY as u32,
        0,
        windows_sys::w!("Segoe MDL2 Assets"),
    )
}

unsafe fn draw_mark(hdc: HDC, x: i32, y: i32, size: i32, dpi: i32, mark: &str, color: u32) {
    let px = size * dpi / 96;
    let font = mark_font(px);
    let r = RECT {
        left: x * dpi / 96 - px,
        top: y * dpi / 96 - px,
        right: x * dpi / 96 + px,
        bottom: y * dpi / 96 + px,
    };
    text(hdc, mark, r, font, color, DT_CENTER);
    DeleteObject(font);
}

/// Segoe MDL2 icons do not fill the font's line box symmetrically. Use the
/// actual ink rectangle and a baseline origin, rather than DT_VCENTER.
unsafe fn draw_centered_footer_mark(
    hdc: HDC,
    area: RECT,
    size: i32,
    dpi: i32,
    mark: &str,
    color: u32,
) {
    let px = (size * dpi / 96).max(1);
    let Some(symbol) = mark.encode_utf16().next() else {
        return;
    };
    let font = mark_font(px);
    if font.is_null() {
        return;
    }
    let old = SelectObject(hdc, font);
    let mut ink = GLYPHMETRICS::default();
    let mut matrix = MAT2::default();
    matrix.eM11.value = 1;
    matrix.eM22.value = 1;
    let result = GetGlyphOutlineW(
        hdc,
        u32::from(symbol),
        GGO_METRICS,
        &mut ink,
        0,
        null_mut(),
        &matrix,
    );
    if result == GDI_ERROR as u32 || ink.gmBlackBoxX == 0 || ink.gmBlackBoxY == 0 {
        SelectObject(hdc, old);
        text(hdc, mark, area, font, color, DT_CENTER);
    } else {
        // Only correct the vertical optical alignment; keep the original
        // horizontal advance so toggling play and pause does not shift it.
        let x = visual_metrics::ink_origin(area.left + area.right, i32::from(ink.gmCellIncX), 0);
        let y = visual_metrics::ink_origin(
            area.top + area.bottom,
            ink.gmBlackBoxY as i32,
            -ink.gmptGlyphOrigin.y,
        );
        let alignment = SetTextAlign(hdc, TA_LEFT | TA_BASELINE);
        let mode = SetBkMode(hdc, TRANSPARENT as i32);
        let previous = SetTextColor(hdc, themed(color));
        ExtTextOutW(hdc, x, y, ETO_CLIPPED, &area, &symbol, 1, null());
        SetTextColor(hdc, previous);
        SetBkMode(hdc, mode);
        SetTextAlign(hdc, alignment);
        SelectObject(hdc, old);
    }
    DeleteObject(font);
}

unsafe fn paint_button_surface(hdc: HDC, draw: &DRAWITEMSTRUCT, state: &Visual, color: u32) {
    let rect = draw.rcItem;
    fill(hdc, &rect, color);
    if state.layout.lyrics {
        frost_canvas::paint_control(hdc, state, draw.hwndItem, &rect);
    } else if color == BG {
        let mut origin = POINT::default();
        MapWindowPoints(draw.hwndItem, GetParent(draw.hwndItem), &mut origin, 1);
        frost_canvas::paint(hdc, state, &rect, origin);
    }
}

unsafe fn draw_main_button(hdc: HDC, draw: &DRAWITEMSTRUCT, state: &Visual, id: i32) -> bool {
    if id == LISTEN_ROOM {
        listen_notice::draw_anchor(hdc, draw, state);
        return true;
    }
    if id == LOCATE_TRACK {
        let rect = draw.rcItem;
        let p = |n: i32| (n * state.dpi / 96).max(1);
        let hovered = button_hovered(draw.hwndItem);
        let pressed = draw.itemState & ODS_SELECTED != 0;
        fill(hdc, &rect, BG);
        let surface = if pressed {
            SELECTED
        } else if hovered {
            HOVER
        } else {
            CONTROL
        };
        let mark = if pressed {
            PINK
        } else if hovered {
            TEXT
        } else {
            MUTED
        };
        for (diameter, color) in [(32, surface), (15, mark), (13, surface), (5, mark)] {
            let (x, y, size) = centered_disc(rect, p(diameter));
            circle(hdc, x, y, size, color);
        }
        button_focus(hdc, draw, state.dpi);
        return true;
    }
    if let Some(index) = SEARCH_TABS.iter().position(|&tab| tab == id) {
        let rect = draw.rcItem;
        let hovered = button_hovered(draw.hwndItem);
        let kind = index.checked_sub(1).map(|i| crate::ui::search::KINDS[i]);
        let current = search_native::active_tab(state) == kind;
        fill(hdc, &rect, CONTROL);
        if current || hovered {
            let color = if current {
                if PALETTE.with(|palette| palette.get().0) {
                    rgb(209, 212, 219)
                } else {
                    rgb(84, 84, 89)
                }
            } else {
                HOVER
            };
            rounded(hdc, rect, 23 * state.dpi / 96, color);
        }
        let label = value(draw.hwndItem);
        text(
            hdc,
            &label,
            rect,
            if current { state.bold } else { state.font },
            if current { TEXT } else { MUTED },
            DT_CENTER,
        );
        button_focus(hdc, draw, state.dpi);
        return true;
    }
    let nav = matches!(id, HOME | EXPLORE | LOCAL);
    let icons = matches!(
        id,
        NAV_BACK
            | NAV_FORWARD
            | FIND
            | SEARCH_CLEAR
            | PROFILE
            | PREVIOUS
            | TOGGLE
            | NEXT
            | FAVORITE_NOW
            | QUEUE
            | MODE
            | SHUFFLE
            | LYRICS
            | LYRICS_ADD
            | LYRICS_EXPAND
            | SETTINGS
            | DETAIL_PLAY
            | DETAIL_MENU
    );
    if !nav && !icons {
        return false;
    }
    let rect = draw.rcItem;
    let footer = matches!(
        id,
        PREVIOUS | TOGGLE | NEXT | FAVORITE_NOW | QUEUE | MODE | SHUFFLE | LYRICS
    );
    let surface = if state.layout.lyrics {
        lyrics_base(state)
    } else if footer {
        PANEL
    } else if matches!(id, FIND | SEARCH_CLEAR) {
        CONTROL
    } else {
        BG
    };
    paint_button_surface(hdc, draw, state, surface);
    let hovered = button_hovered(draw.hwndItem);
    if id == DETAIL_PLAY {
        let color = if PALETTE.with(|p| p.get().0) {
            rgb(255, 231, 242)
        } else {
            rgb(60, 25, 42)
        };
        rounded(
            hdc,
            rect,
            12 * state.dpi / 96,
            if hovered { HOVER } else { color },
        );
        triangle(
            hdc,
            16 * state.dpi / 96,
            13 * state.dpi / 96,
            14 * state.dpi / 96,
            PINK,
        );
        let mut label = rect;
        label.left += 16 * state.dpi / 96;
        text(hdc, "播放", label, state.bold, PINK, DT_CENTER);
        button_focus(hdc, draw, state.dpi);
        return true;
    }
    if id == DETAIL_MENU {
        rounded(
            hdc,
            rect,
            12 * state.dpi / 96,
            if hovered { HOVER } else { CONTROL },
        );
    }
    if hovered && id != PROFILE && id != FIND && draw.itemState & ODS_DISABLED == 0 {
        rounded(
            hdc,
            rect,
            10 * state.dpi / 96,
            if state.layout.lyrics {
                lyrics_base(state) + rgb(23, 23, 23)
            } else {
                HOVER
            },
        );
    }
    if nav {
        let selected = match id {
            HOME => state.view == View::Home,
            EXPLORE => state.view == View::Explore,
            LOCAL => pages::library_navigation(state),
            _ => false,
        };
        text(
            hdc,
            &value(draw.hwndItem),
            rect,
            state.bold,
            if selected { PINK } else { TEXT },
            DT_CENTER,
        );
        if selected {
            let center = (rect.left + rect.right) / 2;
            let half = 12 * state.dpi / 96;
            let bottom = rect.bottom - 4 * state.dpi / 96;
            let height = 2 * state.dpi / 96;
            rounded(
                hdc,
                RECT {
                    left: center - half,
                    right: center + half,
                    top: bottom - height,
                    bottom,
                },
                height,
                PINK,
            );
        }
    } else {
        let x = (rect.left + rect.right) * 48 / state.dpi;
        let y = (rect.top + rect.bottom) * 48 / state.dpi;
        let label = value(draw.hwndItem);
        let (mark, size) = match id {
            NAV_BACK => ("\u{e76b}", 18),
            NAV_FORWARD => ("\u{e76c}", 18),
            FIND => ("\u{e721}", 14),
            SEARCH_CLEAR => ("\u{e711}", 13),
            PREVIOUS => ("\u{e892}", 19),
            TOGGLE if state.playing => ("\u{e769}", 24),
            TOGGLE if label == "取消" => ("\u{e71a}", 20),
            TOGGLE => ("\u{e768}", 24),
            NEXT => ("\u{e893}", 19),
            FAVORITE_NOW if state.liked_now => ("\u{eb52}", 15),
            FAVORITE_NOW => ("\u{eb51}", 15),
            LYRICS_ADD => ("\u{e710}", 15),
            LYRICS_EXPAND => ("\u{e740}", 16),
            SETTINGS => ("\u{e713}", 16),
            DETAIL_MENU => ("\u{e712}", 16),
            QUEUE => ("\u{e90b}", 17),
            MODE if label == "单曲循环" => ("\u{e8ed}", 17),
            MODE => ("\u{e8ee}", 17),
            SHUFFLE => ("\u{e8b1}", 17),
            LYRICS if state.layout.lyrics => ("\u{e70d}", 14),
            LYRICS => ("\u{e70e}", 14),
            PROFILE => ("\u{e77b}", 17),
            _ => ("", 14),
        };
        let avatar = state.avatar.as_ref().filter(|_| id == PROFILE);
        if id == PROFILE {
            let size = 28 * state.dpi / 96;
            let left = (rect.left + rect.right - size) / 2;
            let top = (rect.top + rect.bottom - size) / 2;
            if let Some(cover) = avatar {
                cover_image(
                    hdc,
                    cover,
                    RECT {
                        left,
                        top,
                        right: left + size,
                        bottom: top + size,
                    },
                    size,
                );
            } else {
                circle(hdc, left, top, size, if hovered { HOVER } else { CONTROL });
            }
        }
        let color = if draw.itemState & ODS_DISABLED != 0 {
            DISABLED
        } else if (id == SHUFFLE && state.shuffle)
            || (id == MODE && label != "顺序")
            || (id == FAVORITE_NOW && state.liked_now)
        {
            PINK
        } else if matches!(id, FIND | SEARCH_CLEAR) {
            MUTED
        } else if state.layout.lyrics {
            rgb(255, 254, 253)
        } else {
            TEXT
        };
        if avatar.is_none() {
            let size = if id == TOGGLE {
                size - (2.0 * press_amount(draw)).round() as i32
            } else {
                size
            };
            if footer && !state.layout.lyrics {
                draw_centered_footer_mark(hdc, rect, size, state.dpi, mark, color);
            } else {
                draw_mark(hdc, x, y, size, state.dpi, mark, color);
            }
        }
    }
    button_focus(hdc, draw, state.dpi);
    true
}

unsafe extern "system" fn button_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    match msg {
        // Each owner-drawn button paints its own complete buffered base.
        // Letting BUTTON erase first exposes the theme's white system brush.
        WM_ERASEBKGND => return 1,
        WM_MOUSEMOVE => {
            let previous = POINTER.with(|slot| slot.replace(hwnd));
            if previous != hwnd {
                if !previous.is_null() {
                    InvalidateRect(previous, null(), 0);
                }
                let track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let mut track = track;
                TrackMouseEvent(&mut track);
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_MOUSELEAVE => {
            POINTER.with(|slot| {
                if slot.get() == hwnd {
                    slot.set(null_mut());
                }
            });
            InvalidateRect(hwnd, null(), 0);
        }
        WM_UPDATEUISTATE => {
            InvalidateRect(hwnd, null(), 0);
        }
        WM_LBUTTONDOWN => keyboard_focus(GetParent(hwnd), false),
        WM_TIMER if wp == RELEASE_TIMER => {
            let active = RELEASE.with(|slot| {
                slot.get().is_some_and(|(target, start)| {
                    target == hwnd && visual_metrics::release(start.elapsed()) > 0.0
                })
            });
            if !active || IsWindowVisible(hwnd) == 0 {
                KillTimer(hwnd, RELEASE_TIMER);
                RELEASE.with(|slot| {
                    if slot.get().is_some_and(|(target, _)| target == hwnd) {
                        slot.set(None);
                    }
                });
            }
            InvalidateRect(hwnd, null(), 0);
            return 0;
        }
        WM_NCDESTROY => {
            if RELEASE.get().is_some_and(|(target, _)| target == hwnd) {
                KillTimer(hwnd, RELEASE_TIMER);
                RELEASE.set(None);
            }
            RemoveWindowSubclass(hwnd, Some(button_proc), id);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

struct Placement<'a> {
    tile: &'a covers::Tile,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

struct Band<'a> {
    title: &'static str,
    y: i32,
    columns: usize,
    placements: Vec<Placement<'a>>,
}

fn grid(state: &Visual) -> (Vec<Band<'_>>, i32) {
    grid_for(state, state.view, state.scroll)
}

fn grid_for(state: &Visual, view: View, scroll: i32) -> (Vec<Band<'_>>, i32) {
    let g = state.layout;
    let mut y = gallery_top_for(view) + if view == View::Home { 14 } else { 6 };
    let mut bands = Vec::new();
    for section in &state.home_sections {
        if section.tiles.is_empty() {
            continue;
        }
        let count = section.columns as i32;
        let gap = 24;
        let width = ((g.right - g.main - gap * (count - 1)) / count).max(26);
        let height = if section.columns == 2 { 145 } else { width };
        let cards = section
            .tiles
            .iter()
            .enumerate()
            .map(|(index, tile)| {
                let index = index as i32;
                Placement {
                    tile,
                    x: g.main + index % count * (width + gap),
                    y: y + 50 + index / count * (height + 84) - scroll,
                    width,
                    height,
                }
            })
            .collect();
        bands.push(Band {
            title: section.title,
            y: y - scroll,
            columns: section.columns,
            placements: cards,
        });
        y += 50 + (section.tiles.len().div_ceil(section.columns) as i32) * (height + 84) + 26;
    }
    (bands, y)
}

fn gallery_top(state: &Visual) -> i32 {
    gallery_top_for(state.view)
}

fn gallery_top_for(view: View) -> i32 {
    match view {
        View::Home => 61,
        View::Library => 166,
        _ => 108,
    }
}

fn max_scroll(state: &Visual) -> i32 {
    (grid(state).1 - state.layout.footer).max(0)
}

unsafe fn invalidate_tile(window: HWND, state: &Visual, id: u64) {
    if !state.view.gallery() || state.layout.lyrics {
        return;
    }
    let p = |px| px * state.dpi / 96;
    for item in grid(state).0.into_iter().flat_map(|band| band.placements) {
        if item.tile.id != id {
            continue;
        }
        let top = item.y.max(gallery_top(state));
        let bottom = (item.y + item.height).min(state.layout.footer);
        if top < bottom {
            let region = RECT {
                left: p(item.x),
                top: p(top),
                right: p(item.x + item.width) + 1,
                bottom: p(bottom) + 1,
            };
            InvalidateRect(window, &region, 0);
        }
    }
}

pub(super) fn theme_background(slot: crate::appearance::Slot, cover: Option<Cover>) {
    frost_canvas::set_image(slot, cover);
}

pub(super) fn theme_sheet_colors(dark: bool) -> visual_metrics::SheetSurfaces {
    frost_canvas::sheet_skin(dark)
}

pub(super) fn frost_window_resizing(active: bool) {
    frost_canvas::set_resizing(active);
}

#[derive(Clone, Copy)]
struct ChildChange {
    hwnd: HWND,
    position: Option<[i32; 4]>,
    visible: Option<bool>,
}

struct ChildBatch(Vec<ChildChange>);

impl ChildBatch {
    fn new() -> Self {
        Self(Vec::with_capacity(64))
    }
    fn item(&mut self, hwnd: HWND) -> &mut ChildChange {
        if let Some(index) = self.0.iter().position(|item| item.hwnd == hwnd) {
            return &mut self.0[index];
        }
        self.0.push(ChildChange {
            hwnd,
            position: None,
            visible: None,
        });
        self.0.last_mut().unwrap()
    }
    fn position(&mut self, hwnd: HWND, position: [i32; 4]) {
        self.item(hwnd).position = Some(position);
    }
    fn show(&mut self, hwnd: HWND, shown: bool) {
        self.item(hwnd).visible = Some(shown);
    }
    unsafe fn commit(self) {
        let mut changes = Vec::with_capacity(self.0.len());
        for change in self.0.into_iter().filter(|c| !c.hwnd.is_null()) {
            let flags =
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW | SWP_NOCOPYBITS | SWP_NOSENDCHANGING;
            let visibility = change.visible.and_then(|shown| {
                let current = GetWindowLongW(change.hwnd, GWL_STYLE) as u32 & WS_VISIBLE != 0;
                (current != shown).then_some(if shown {
                    SWP_SHOWWINDOW
                } else {
                    SWP_HIDEWINDOW
                })
            });
            if let Some([x, y, w, h]) = change.position {
                changes.push((change.hwnd, [x, y, w, h], flags | visibility.unwrap_or(0)));
            } else if let Some(visibility) = visibility {
                changes.push((
                    change.hwnd,
                    [0; 4],
                    flags | visibility | SWP_NOSIZE | SWP_NOMOVE,
                ));
            }
        }
        if changes.is_empty() {
            return;
        }
        let mut batch = BeginDeferWindowPos(changes.len() as i32);
        for &(hwnd, [x, y, w, h], flags) in &changes {
            if batch.is_null() {
                break;
            }
            batch = DeferWindowPos(batch, hwnd, null_mut(), x, y, w, h, flags);
        }
        if !batch.is_null() && EndDeferWindowPos(batch) != 0 {
            return;
        }
        for (hwnd, [x, y, w, h], flags) in changes {
            SetWindowPos(hwnd, null_mut(), x, y, w, h, flags);
        }
    }
}

unsafe fn buffer_paint(hdc: HDC, dirty: RECT, draw: impl FnOnce(HDC)) {
    let width = dirty.right - dirty.left;
    let height = dirty.bottom - dirty.top;
    if width <= 0 || height <= 0 {
        return;
    }
    let memory = CreateCompatibleDC(hdc);
    if memory.is_null() {
        draw(hdc);
        return;
    }
    let bitmap = CreateCompatibleBitmap(hdc, width, height);
    if bitmap.is_null() {
        DeleteDC(memory);
        draw(hdc);
        return;
    }
    let old = SelectObject(memory, bitmap);
    SetViewportOrgEx(memory, -dirty.left, -dirty.top, null_mut());
    IntersectClipRect(memory, dirty.left, dirty.top, dirty.right, dirty.bottom);
    draw(memory);
    BitBlt(
        hdc, dirty.left, dirty.top, width, height, memory, dirty.left, dirty.top, SRCCOPY,
    );
    SelectObject(memory, old);
    DeleteObject(bitmap);
    DeleteDC(memory);
}

fn find_tile(state: &Visual, lp: LPARAM) -> Option<(&covers::Tile, bool, &'static str, usize)> {
    if state.layout.lyrics {
        return None;
    }
    let x = lp as u16 as i16 as i32 * 96 / state.dpi;
    let y = (lp >> 16) as u16 as i16 as i32 * 96 / state.dpi;
    let top = gallery_top(state);
    if !(top..state.layout.footer).contains(&y) {
        return None;
    }
    for band in grid(state).0 {
        for (index, place) in band.placements.into_iter().enumerate() {
            if (place.x..place.x + place.width).contains(&x)
                && (place.y..place.y + place.height + 41).contains(&y)
            {
                let play = matches!(
                    place.tile.target,
                    TileTarget::Playlist(_) | TileTarget::Album(_)
                ) && (x - place.x - place.width / 2).abs() < 27
                    && (y - place.y - place.height / 2).abs() < 27;
                return Some((place.tile, play, band.title, index));
            }
        }
    }
    None
}

#[cfg(test)]
fn gallery_cover<'a>(
    state: &'a Visual,
    anchor: &cover_transition::Anchor,
    already_visible: bool,
) -> Option<(cover_motion::Frame, Option<&'a Cover>)> {
    gallery_cover_frames(state, anchor, already_visible).map(|(f, art)| (f.visible, art))
}

fn gallery_cover_frames<'a>(
    state: &'a Visual,
    anchor: &cover_transition::Anchor,
    already_visible: bool,
) -> Option<(cover_motion::CoverFrames, Option<&'a Cover>)> {
    if state.layout.lyrics
        || state.explore_feed != anchor.category
        || (already_visible && state.view != anchor.view)
    {
        return None;
    }
    let url = anchor.url.as_deref();
    let image = state
        .covers
        .get(&anchor.id)
        .and_then(|(cached, cover)| (Some(cached.as_str()) == url).then_some(cover));
    let (bands, total) = grid_for(state, anchor.view, 0);
    let scroll = if already_visible {
        // Match the actual grid pixels, even after a resize has changed the
        // mathematical scroll limit but not yet clamped the drawn position.
        state.scroll
    } else {
        anchor.scroll.clamp(0, (total - state.layout.footer).max(0))
    };
    let band = bands.iter().find(|band| band.title == anchor.section)?;
    let matches = |p: &&Placement<'_>| {
        p.tile.id == anchor.id && p.tile.target.origin().as_ref() == Some(&anchor.origin)
    };
    let place = band
        .placements
        .get(anchor.index)
        .filter(matches)
        .or_else(|| {
            let mut still_in_band = band.placements.iter().filter(matches);
            let only = still_in_band.next()?;
            still_in_band.next().is_none().then_some(only)
        })?;
    let p = |n| n * state.dpi / 96;
    let frame = cover_motion::Frame {
        edges: [
            p(place.x),
            p(place.y - scroll),
            p(place.x + place.width),
            p(place.y - scroll + place.height),
        ],
        diameter: if band.columns == 6 {
            p(place.width)
        } else {
            p(22)
        },
    };
    frame
        .clipped_to([
            0,
            p(gallery_top_for(anchor.view)),
            p(state.layout.width),
            p(state.layout.footer),
        ])
        .map(|visible| {
            (
                cover_motion::CoverFrames {
                    visible,
                    full: frame,
                },
                image,
            )
        })
}

#[test]
fn library_back_anchor_matches_the_selected_playlist_not_another_copy_of_its_art() {
    let image_url = "https://example.invalid/shared-cover";
    let tile = |id| covers::Tile {
        id,
        title: "测试歌单".into(),
        caption: String::new(),
        art: Some(image_url.into()),
        target: TileTarget::Playlist(id),
    };
    let mut state = Visual {
        dpi: 144,
        layout: Geometry {
            width: 1104,
            height: 702,
            main: 62,
            right: 1042,
            footer: 638,
            lyrics: false,
        },
        view: View::Online,
        home_sections: vec![Section {
            title: "我的歌单",
            columns: 5,
            tiles: (0..14).map(tile).collect(),
        }],
        ..Visual::default()
    };
    state.covers.insert(
        7,
        (
            image_url.into(),
            Cover {
                width: 1,
                height: 1,
                bgra: vec![0, 0, 0, 255].into(),
            },
        ),
    );
    let mut anchor = cover_transition::Anchor {
        view: View::Library,
        category: state.explore_feed,
        section: "我的歌单",
        index: 7,
        id: 7,
        origin: Origin::Playlist(7),
        url: Some(image_url.into()),
        scroll: 120,
        retained: None,
        clicked: None,
    };
    let (positions, _) = grid_for(&state, View::Library, anchor.scroll);
    let exact = &positions[0].placements[anchor.index];
    let matched = gallery_cover(&state, &anchor, false)
        .expect("the clicked tile still exists")
        .0;
    assert_eq!(matched.edges[0], exact.x * state.dpi / 96);
    assert_eq!(matched.edges[1], exact.y * state.dpi / 96);
    // The URL can be identical; collection identity must match as well.
    // The tile may be evicted while the detail sheet is open. Its identity
    // and return rectangle do not depend on the mutable image cache.
    anchor.retained = state.covers.get(&7).map(|(_, art)| art.clone());
    state.covers.clear();
    let (return_frame, live_image) = gallery_cover(&state, &anchor, false).unwrap();
    assert_eq!(return_frame, matched);
    assert!(live_image.is_none() && anchor.retained.is_some());
    anchor.origin = Origin::Album(7);
    assert!(gallery_cover(&state, &anchor, false).is_none());
}

#[test]
fn clicked_relax_playlist_uses_its_own_on_screen_artwork_not_the_play_badge() {
    let url = "https://example.invalid/relax";
    let mut state = Visual {
        layout: Geometry {
            width: 1104,
            height: 702,
            main: 62,
            right: 1042,
            footer: 638,
            lyrics: false,
        },
        view: View::Library,
        home_sections: vec![Section {
            title: "我的歌单",
            columns: 5,
            tiles: (1..=5)
                .map(|id| covers::Tile {
                    id,
                    title: if id == 4 { "休闲" } else { "歌单" }.into(),
                    caption: String::new(),
                    art: Some(url.into()),
                    target: TileTarget::Playlist(id),
                })
                .collect(),
        }],
        ..Visual::default()
    };
    state.covers.insert(
        4,
        (
            url.into(),
            Cover {
                width: 1,
                height: 1,
                bgra: vec![0, 0, 0, 255].into(),
            },
        ),
    );
    // Screenshot arrow about (701, 265), minus the (1,31) native frame.
    let click = (700 | (234 << 16)) as LPARAM;
    let (tile, play, section, index) = find_tile(&state, click).expect("cover hit");
    assert_eq!(tile.title, "休闲");
    assert!(!play);
    let anchor = cover_transition::Anchor {
        view: state.view,
        category: state.explore_feed,
        section,
        index,
        id: tile.id,
        origin: Origin::Playlist(4),
        url: tile.art.clone(),
        scroll: state.scroll,
        retained: None,
        clicked: None,
    };
    let frame = gallery_cover(&state, &anchor, true).unwrap().0;
    assert_eq!(frame.edges, [662, 222, 838, 398]);

    // Simulate the still-drawn scroll after a geometry change reduced max_scroll.
    state.scroll = 20;
    let still_visible = gallery_cover(&state, &anchor, true).unwrap().0;
    assert_eq!(still_visible.edges, [662, 202, 838, 378]);

    // Simulate an immediately clicked card after layout, no decoded art,
    // with its top scrolled behind the library header.
    state.scroll = 96;
    state.covers.clear();
    let (visible, cached) = gallery_cover(&state, &anchor, true).unwrap();
    assert_eq!(visible.edges, [662, 166, 838, 302]);
    assert!(cached.is_none());
}

struct ArtSurface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    width: i32,
    height: i32,
}

impl ArtSurface {
    unsafe fn new(hdc: HDC, width: i32, height: i32) -> Option<Self> {
        let dc = CreateCompatibleDC(hdc);
        if dc.is_null() {
            return None;
        }
        let mut bits = null_mut();
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..zeroed()
            },
            ..zeroed()
        };
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            DeleteDC(dc);
            return None;
        }
        let previous = SelectObject(dc, bitmap);
        if previous.is_null() {
            DeleteObject(bitmap);
            DeleteDC(dc);
            return None;
        }
        SetStretchBltMode(dc, HALFTONE);
        SetBrushOrgEx(dc, 0, 0, null_mut());
        Some(Self {
            dc,
            bitmap,
            previous,
            bits: bits.cast(),
            width,
            height,
        })
    }
}

impl Drop for ArtSurface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

thread_local! {
    static ART_SURFACE: RefCell<Option<ArtSurface>> = const { RefCell::new(None) };
}

unsafe fn antialiased_cover(
    hdc: HDC,
    cover: &Cover,
    rect: RECT,
    shape: &rounded_art::Shape,
) -> bool {
    ART_SURFACE.with_borrow_mut(|cache| {
        let (w, h) = (shape.width, shape.height);
        let (old_w, old_h) = cache
            .as_ref()
            .map(|c| (c.width, c.height))
            .unwrap_or_default();
        if w > old_w || h > old_h {
            *cache = ArtSurface::new(hdc, w.max(old_w), h.max(old_h));
        }
        let Some(surface) = cache.as_mut() else {
            return false;
        };
        if stretch_cover(surface.dc, cover, 0, 0, w, h) <= 0 || GdiFlush() == 0 {
            return false;
        }
        // GDI writes BGRX. Supply premultiplied alpha derived from the geometric mask.
        let stride = surface.width as usize * 4;
        let surface_bytes =
            std::slice::from_raw_parts_mut(surface.bits, stride * surface.height as usize);
        shape.mask_bgra(surface_bytes, stride);
        AlphaBlend(
            hdc,
            rect.left,
            rect.top,
            w,
            h,
            surface.dc,
            0,
            0,
            w,
            h,
            BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            },
        ) != 0
    })
}

pub(super) unsafe fn cover_image(hdc: HDC, cover: &Cover, rect: RECT, radius: i32) {
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    if w <= 0 || h <= 0 {
        return;
    }
    if radius <= 0 {
        SetStretchBltMode(hdc, HALFTONE);
        stretch_cover(hdc, cover, rect.left, rect.top, w, h);
        return;
    }
    // Bound the reusable scratch DIB; the existing clipped path is a fallback.
    if w <= 1536
        && h <= 1536
        && antialiased_cover(hdc, cover, rect, &rounded_art::Shape::new(w, h, radius))
    {
        return;
    }

    let saved = SaveDC(hdc);
    let region = if radius >= (rect.right - rect.left).max(rect.bottom - rect.top) {
        CreateEllipticRgn(rect.left, rect.top, rect.right, rect.bottom)
    } else {
        CreateRoundRectRgn(
            rect.left,
            rect.top,
            rect.right + 1,
            rect.bottom + 1,
            radius,
            radius,
        )
    };
    if !region.is_null() {
        // GDI regions use device coordinates, including on a partial back buffer.
        let mut origin = POINT::default();
        GetViewportOrgEx(hdc, &mut origin);
        OffsetRgn(region, origin.x, origin.y);
        ExtSelectClipRgn(hdc, region, RGN_AND);
    }
    DeleteObject(region);
    SetStretchBltMode(hdc, HALFTONE);
    stretch_cover(hdc, cover, rect.left, rect.top, w, h);
    RestoreDC(hdc, saved);
}

unsafe fn stretch_cover(hdc: HDC, cover: &Cover, x: i32, y: i32, w: i32, h: i32) -> i32 {
    let bitmap = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: cover.width,
            biHeight: -cover.height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        },
        ..zeroed()
    };
    StretchDIBits(
        hdc,
        x,
        y,
        w,
        h,
        0,
        0,
        cover.width,
        cover.height,
        cover.bgra.as_ptr().cast(),
        &bitmap,
        DIB_RGB_COLORS,
        SRCCOPY,
    )
}

unsafe fn triangle(hdc: HDC, x: i32, y: i32, size: i32, color: u32) {
    let vertices = [
        POINT { x, y },
        POINT {
            x: x + size,
            y: y + size / 2,
        },
        POINT { x, y: y + size },
    ];
    let brush = SelectObject(hdc, GetStockObject(DC_BRUSH));
    let pen = SelectObject(hdc, GetStockObject(NULL_PEN));
    SetDCBrushColor(hdc, color);
    Polygon(hdc, vertices.as_ptr(), 3);
    SelectObject(hdc, pen);
    SelectObject(hdc, brush);
}

pub unsafe fn paint(hwnd: HWND) {
    titlebar::repair_exposed_header(hwnd);
    let mut ps: PAINTSTRUCT = zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    paint_view(hdc, ps.rcPaint, true, Some(hwnd), true);
    EndPaint(hwnd, &ps);
}

unsafe fn paint_to(hdc: HDC, dirty: RECT, buffered: bool) {
    paint_view(hdc, dirty, buffered, None, true);
}

// Keep latency in the pre-existing status band, clear of the slider and native
// buttons. In lyrics mode there is a reserved 23-DIP gap between artist and seek.
fn room_rtt_box(g: Geometry) -> (i32, i32, i32, i32) {
    if g.lyrics {
        let page = pages::LyricsLayout::new(g);
        (
            page.artwork_x + page.artwork / 2 - 35,
            page.seek_y() - 21,
            70,
            18,
        )
    } else {
        (g.width / 2 - 35, g.footer - 28, 70, 18)
    }
}

fn room_rtt_rect(g: Geometry, dpi: i32) -> RECT {
    let (x, y, w, h) = room_rtt_box(g);
    let p = |v| v * dpi / 96;
    RECT {
        left: p(x),
        top: p(y),
        right: p(x + w),
        bottom: p(y + h),
    }
}

unsafe fn paint_room_rtt(hdc: HDC, state: &Visual, dirty: RECT) {
    let Some(ms) = state.host_rtt else { return };
    let g = state.layout;
    let bounds = room_rtt_rect(g, state.dpi);
    if bounds.left >= dirty.right
        || bounds.right <= dirty.left
        || bounds.top >= dirty.bottom
        || bounds.bottom <= dirty.top
    {
        return;
    }
    let foreground = if g.lyrics || !PALETTE.with(|slot| slot.get().0) {
        rgb(143, 226, 165)
    } else {
        rgb(20, 112, 59)
    };
    if !g.lyrics {
        // A low-contrast backing separates the number from any scrollable
        // content behind the rail; keep it as small as the single datum.
        rounded(hdc, bounds, 7 * state.dpi / 96, PANEL);
    }
    text(
        hdc,
        &format!("{ms} ms"),
        bounds,
        state.small,
        foreground,
        DT_CENTER,
    );
}

unsafe fn paint_view(hdc: HDC, dirty: RECT, buffered: bool, owner: Option<HWND>, detail_art: bool) {
    let draw = |hdc| {
        VISUAL.with_borrow(|state| {
            let g = state.layout;
            let p = |px| px * state.dpi / 96;
            let rect = |x, y, w, h| RECT {
                left: p(x),
                top: p(y),
                right: p(x + w),
                bottom: p(y + h),
            };
            let write = |value: &str, x, y, w, h, font, color, flags| {
                text(hdc, value, rect(x, y, w, h), font, color, flags)
            };
            let content_w = g.right - g.main;
            if g.lyrics {
                pages::paint_lyrics(hdc, state, dirty);
                paint_room_rtt(hdc, state, dirty);
                return;
            }
            fill(hdc, &dirty, BG);
            frost_canvas::paint(hdc, state, &dirty, POINT::default());
            if state.view != View::Search {
                rounded(
                    hdc,
                    rect(
                        titlebar_pixels::toolbar_right(g.width, g.right) - 240,
                        13,
                        201,
                        32,
                    ),
                    p(12),
                    CONTROL,
                );
            }
            if state.view == View::Search {
                search_native::paint_search(hdc, state);
            } else if artist_cards::active(state) {
                artist_cards::paint(hdc, state);
            } else if pages::detail_visible(state) {
                pages::paint_detail(hdc, state, detail_art);
            } else if state.view.gallery() {
                if state.view == View::Library {
                    let title = state
                        .account
                        .as_ref()
                        .map_or_else(|| "音乐库".to_owned(), |name| format!("{name} 的音乐库"));
                    write(&title, g.main, 78, content_w, 48, state.large, TEXT, 0);
                }
                let clipped = SaveDC(hdc);
                let limit = gallery_top(state);
                IntersectClipRect(hdc, 0, p(limit), p(g.width), p(g.footer));
                for band in grid(state).0 {
                    if band.y + 34 >= limit {
                        write(
                            band.title,
                            g.main,
                            band.y,
                            content_w,
                            36,
                            state.large,
                            TEXT,
                            0,
                        );
                    }
                    if band.y > g.footer {
                        break;
                    }
                    for tile in band.placements {
                        if tile.y + tile.height + 55 < limit || tile.y >= g.footer {
                            continue;
                        }
                        let r = rect(tile.x, tile.y, tile.width, tile.height);
                        let corner = if band.columns == 6 {
                            p(tile.width)
                        } else {
                            p(22)
                        };
                        let cover = state.covers.get(&tile.tile.id).and_then(|(url, image)| {
                            (tile.tile.art.as_deref() == Some(url.as_str())).then_some(image)
                        });
                        if let Some(cover) = cover {
                            cover_image(hdc, cover, r, corner);
                        } else {
                            rounded(
                                hdc,
                                r,
                                corner,
                                if band.columns == 2 { SELECTED } else { CONTROL },
                            );
                        }
                        if band.columns == 2 {
                            write(
                                &tile.tile.title,
                                tile.x + 22,
                                tile.y + 38,
                                tile.width - 44,
                                55,
                                state.large,
                                TEXT,
                                0,
                            );
                            if !tile.tile.caption.is_empty() {
                                write(
                                    &tile.tile.caption,
                                    tile.x + 22,
                                    tile.y + 91,
                                    tile.width - 44,
                                    24,
                                    state.font,
                                    MUTED,
                                    0,
                                );
                            }
                        } else {
                            write(
                                &tile.tile.title,
                                tile.x,
                                tile.y + tile.height + 8,
                                tile.width,
                                25,
                                state.bold,
                                TEXT,
                                0,
                            );
                            write(
                                &tile.tile.caption,
                                tile.x,
                                tile.y + tile.height + 33,
                                tile.width,
                                20,
                                state.small,
                                MUTED,
                                0,
                            );
                            if state.tile_hover == Some(tile.tile.id) && band.columns != 6 {
                                let x = tile.x + tile.width / 2;
                                let y = tile.y + tile.height / 2;
                                circle(hdc, p(x - 25), p(y - 25), p(50), rgb(81, 64, 116));
                                triangle(hdc, p(x - 7), p(y - 9), p(18), rgb(255, 255, 255));
                            }
                        }
                    }
                }
                if state.view == View::Explore && state.home_sections.is_empty() {
                    write(
                        "正在加载…",
                        g.main,
                        132,
                        content_w,
                        40,
                        state.font,
                        MUTED,
                        0,
                    );
                }
                RestoreDC(hdc, clipped);
            } else {
                if state.view != View::Account {
                    write(
                        &state.title,
                        g.main,
                        78,
                        content_w - if state.view == View::Online { 144 } else { 0 },
                        48,
                        state.large,
                        TEXT,
                        0,
                    );
                }
                if state.view == View::Account {
                    account_card::paint(hdc, state);
                } else {
                    let local = state.view == View::Local;
                    let headings_y = if local { 203 } else { 174 };
                    if state.view != View::Favorites {
                        write(
                            &format!("{} 项", state.count),
                            g.main,
                            if local { 174 } else { 132 },
                            135,
                            24,
                            state.small,
                            MUTED,
                            0,
                        );
                    }
                    let mut x = g.main + 6;
                    for (&width, heading) in columns(content_w)
                        .iter()
                        .zip(["名称", "歌手", "专辑", "时长"])
                    {
                        if width > 0 {
                            write(heading, x, headings_y, width - 6, 22, state.small, MUTED, 0);
                        }
                        x += width;
                    }
                    fill(hdc, &rect(g.main, headings_y + 25, content_w, 1), BORDER);
                    if state.count == 0 {
                        write(
                            &state.empty,
                            g.main,
                            headings_y + 65,
                            content_w,
                            40,
                            state.font,
                            MUTED,
                            DT_CENTER,
                        );
                    }
                }
            }
            if !state.status.is_empty() {
                let status_w = if state.host_rtt.is_some() {
                    (room_rtt_box(g).0 - g.main - 12).max(0)
                } else {
                    content_w
                };
                write(
                    &state.status,
                    g.main,
                    g.footer - 27,
                    status_w,
                    22,
                    state.small,
                    MUTED,
                    0,
                );
            }
            paint_room_rtt(hdc, state, dirty);
            fill(hdc, &rect(0, g.footer, g.width, 64), PANEL);
            let cover_rect = rect(g.main, g.footer + 10, 44, 44);
            if let Some(cover) = &state.track_cover {
                cover_image(hdc, cover, cover_rect, p(9));
            } else if !state.provider.is_empty() {
                rounded(hdc, cover_rect, p(9), CONTROL);
            }
            let has_track = !state.provider.is_empty();
            if has_track {
                let w = (g.width / 2 - g.main - 224).max(155);
                write(
                    &state.now,
                    g.main + 56,
                    g.footer + 11,
                    w,
                    24,
                    state.bold,
                    TEXT,
                    0,
                );
                let artist = if state.artist.is_empty() {
                    &state.provider
                } else {
                    &state.artist
                };
                write(
                    artist,
                    g.main + 56,
                    g.footer + 36,
                    w,
                    17,
                    state.small,
                    MUTED,
                    0,
                );
            }
            let x = p(g.right - 155);
            let radius = p(15);
            draw_centered_footer_mark(
                hdc,
                RECT {
                    left: x - radius,
                    right: x + radius,
                    top: state.footer_axis - radius,
                    bottom: state.footer_axis + radius,
                },
                15,
                state.dpi,
                "\u{e767}",
                TEXT,
            );
        })
    };
    if buffered {
        buffer_paint(hdc, dirty, |memory| {
            draw(memory);
            titlebar::paint_inline(owner, memory, dirty);
            if let Some(hwnd) = owner {
                cover_transition::remember_gallery(hwnd, memory, dirty);
            }
        });
    } else {
        draw(hdc);
        titlebar::paint_inline(owner, hdc, dirty);
    }
}

#[cfg(test)]
mod room_latency_layout_tests {
    use super::*;

    #[test]
    fn rtt_stays_over_the_rail_without_hitting_controls_across_dpi() {
        for (w, h) in [(1080, 620), (1280, 720), (1920, 1080), (2560, 1600)] {
            let regular = Geometry {
                width: w,
                height: h,
                main: 62,
                right: w - 62,
                footer: h - 64,
                lyrics: false,
            };
            for dpi in [96, 120, 144, 192] {
                let p = |v| v * dpi / 96;
                let r = room_rtt_rect(regular, dpi);
                assert!(r.bottom <= p(regular.footer - 9));
                assert!(r.left > p(regular.main + 140));
                assert!(r.right < p(regular.right - 113));
                let lyrics = Geometry {
                    lyrics: true,
                    ..regular
                };
                let page = pages::LyricsLayout::new(lyrics);
                let r = room_rtt_rect(lyrics, dpi);
                assert!(r.left >= p(page.artwork_x));
                assert!(r.right <= p(page.artwork_x + page.artwork));
                assert!(r.top >= p(page.metadata_y() + 47));
                assert!(r.bottom <= p(page.seek_y()));
            }
        }
    }
}
