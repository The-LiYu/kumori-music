//! Modeless, owner-drawn Win32 settings. The player keeps pumping messages,
//! so the queue, media keys, now-playing display and live EQ all keep working.
use super::titlebar_pixels::CORNER;
use super::*;
use crate::appearance::{Mist as ThemeMist, Profile as ThemeProfile, Slot as ThemeSlot};
use music::equalizer::{BANDS, Equalizer, RANGE};
use std::rc::Rc;

const WIDTH: i32 = 760;
const HEIGHT: i32 = 484;
const STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
const BUTTON: i32 = 100;
const FADER: i32 = 200;
const SAVE_EQ: usize = 1;
const PAGE_TIMER: usize = 2;
const FADE_TIMER: usize = 3;
const PAGE_TIME: f32 = 0.190;
const FADE_TIME: f32 = 0.150;

const CARD: [i32; 4] = [184, 12, 560, 460];
const CATALOG_TAB: usize = 6;
const ABOUT_TAB: usize = 7;
const TABS: [&str; ABOUT_TAB + 1] = [
    "播放与输出",
    "均衡器",
    "外观与行为",
    "歌词",
    "快捷键",
    "缓存与服务",
    "授权曲库",
    "关于",
];
const PROJECT_URL: &str = "https://github.com/TheFlyFly/kumori-music";
const DOUYIN_URL: &str = "https://www.douyin.com/search/TheFlyFly?type=user";
const BILIBILI_URL: &str = "https://space.bilibili.com/359772770";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AboutLink {
    Douyin,
    Bilibili,
    Project,
}

impl AboutLink {
    const ALL: [Self; 3] = [Self::Douyin, Self::Bilibili, Self::Project];

    fn title(self) -> &'static str {
        match self {
            Self::Douyin => "抖音：搜索 TheFlyFly",
            Self::Bilibili => "B 站个人空间",
            Self::Project => "项目地址（GitHub）",
        }
    }

    fn url(self) -> Option<&'static str> {
        let url = match self {
            Self::Douyin => DOUYIN_URL,
            Self::Bilibili => BILIBILI_URL,
            Self::Project => PROJECT_URL,
        };
        self.allows(url).then_some(url)
    }

    // The viewer may need to log into Douyin. Keep search honest and never
    // substitute an unverified same-name profile or a private account URL.
    fn allows(self, url: &str) -> bool {
        url == match self {
            Self::Douyin => DOUYIN_URL,
            Self::Bilibili => BILIBILI_URL,
            Self::Project => PROJECT_URL,
        }
    }

    fn open_with(self, open: impl FnOnce(&str) -> bool) -> bool {
        self.url().is_some_and(open)
    }

    unsafe fn open(self, hwnd: HWND) -> bool {
        self.open_with(|url| {
            ShellExecuteW(
                hwnd,
                windows_sys::w!("open"),
                wide(url).as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            ) as isize
                > 32
        })
    }
}

const PRESETS: [(&str, [i8; 10]); 5] = [
    ("平直", [0; 10]),
    ("低音", [5, 4, 3, 1, 0, 0, 0, 0, 0, 0]),
    ("人声", [-3, -2, -1, 0, 1, 3, 3, 2, 0, -1]),
    ("摇滚", [4, 3, 1, -1, -2, 0, 2, 3, 3, 2]),
    ("夜间", [-4, -3, -1, 0, 1, 2, 1, 0, -2, -3]),
];

#[derive(Clone, Copy)]
enum Action {
    Tab(usize),
    Apply(Setting),
    Preset(usize),
    Bypass,
    BrowseDevices,
    DevicePage(usize),
    SelectDevice(usize),
    ReturnToPlayback,
    OpenAbout(AboutLink),
    ThemeOpen,
    ThemeMode(Appearance),
    ThemeBack,
    ThemeImportImage(ThemeSlot),
    ThemeRemoveImage(ThemeSlot),
    ThemeReset(ThemeSlot),
    ThemeVisibility(ThemeSlot, u8),
    ThemeBlur(ThemeSlot, ThemeMist),
}

struct Button {
    name: String,
    rect: [i32; 4],
    active: bool,
    action: Action,
}

impl Button {
    fn enabled(&self) -> bool {
        match self.action {
            Action::OpenAbout(link) => link.url().is_some(),
            _ => true,
        }
    }
}

#[derive(Default)]
struct Sheet {
    tab: usize,
    devices: Option<Rc<Vec<String>>>,
    device_page: usize,
    labels: Vec<(String, [i32; 4], u32)>,
    buttons: Vec<Button>,
    eq: Equalizer,
    note: String,
    motion_mode: Option<AnimationMode>,
    custom: Option<(ThemeSlot, ThemeProfile)>,
}

impl Sheet {
    fn button(&mut self, name: &str, rect: [i32; 4], active: bool, action: Action) {
        self.buttons.push(Button {
            name: name.into(),
            rect,
            active,
            action,
        });
    }

    fn label(&mut self, name: &str, y: i32) {
        self.labels.push((name.into(), [210, y, 520, 28], MUTED));
    }

    fn choices<const N: usize>(&mut self, y: i32, items: [(&str, Setting, bool); N]) {
        let step = 528 / N as i32;
        for (index, (name, setting, active)) in items.into_iter().enumerate() {
            self.button(
                name,
                [210 + index as i32 * step, y, step - 8, 39],
                active,
                Action::Apply(setting),
            );
        }
    }

    fn toggle(&mut self, y: i32, name: &str, on: bool, setting: Setting) {
        self.label(name, y + 4);
        self.button(
            if on { "已开启" } else { "已关闭" },
            [624, y, 106, 36],
            on,
            Action::Apply(setting),
        );
    }

    fn build_devices(
        p: &music::Preferences,
        devices: Rc<Vec<String>>,
        requested_page: usize,
    ) -> Self {
        let mut sheet = Self::build(p, 0);
        sheet.buttons.truncate(TABS.len());
        sheet.labels.clear();
        // Include the system default as row zero even with no attached endpoint.
        const ROWS: usize = 6;
        let last_page = devices.len() / ROWS;
        let page = requested_page.min(last_page);
        sheet.button(
            "‹  返回",
            [580, 26, 106, 36],
            false,
            Action::ReturnToPlayback,
        );
        sheet.label("选择输出设备", 75);
        let names = std::iter::once("系统默认输出").chain(devices.iter().map(String::as_str));
        for (row, name) in names.skip(page * ROWS).take(ROWS).enumerate() {
            let index = page * ROWS + row;
            let selected = if index == 0 {
                p.output_device.is_none()
            } else {
                p.output_device.as_deref() == Some(name)
            };
            sheet.button(
                name,
                [210, 109 + row as i32 * 42, 520, 35],
                selected,
                Action::SelectDevice(index),
            );
        }
        if page != 0 {
            sheet.button(
                "‹  上一页",
                [498, 378, 106, 34],
                false,
                Action::DevicePage(page - 1),
            );
        }
        if page < last_page {
            sheet.button(
                "下一页  ›",
                [624, 378, 106, 34],
                false,
                Action::DevicePage(page + 1),
            );
        }
        sheet.device_page = page;
        sheet.devices = Some(devices);
        sheet.note = if cfg!(all(windows, feature = "asio")) {
            "ASIO 输出需安装对应驱动。切换失败时保留原设备选择。".into()
        } else {
            "当前构建使用 WASAPI。选择「系统默认输出」跟随 Windows。".into()
        };
        sheet
    }

    fn page_changed(&self, old: &Self) -> bool {
        self.tab != old.tab
            || self.devices.is_some() != old.devices.is_some()
            || self.device_page != old.device_page
            || self.custom.is_some() != old.custom.is_some()
    }

    fn title(&self) -> &'static str {
        if self.custom.is_some() {
            "自定义主题"
        } else if self.devices.is_some() {
            "输出设备"
        } else {
            TABS[self.tab]
        }
    }

    fn build_appearance(p: &music::Preferences, system_light: bool) -> Self {
        let slot = p.appearance.background_slot(system_light);
        let mut page = Self::build(p, 2);
        page.buttons.truncate(TABS.len());
        page.labels.clear();
        page.motion_mode = None;
        let look = p.themes.get(slot);
        page.custom = Some((slot, look));
        page.button("返回外观", [587, 25, 100, 32], false, Action::ThemeBack);
        for (i, (title, mode)) in [
            ("跟随系统", Appearance::Auto),
            ("浅色", Appearance::Light),
            ("深色", Appearance::Dark),
        ]
        .into_iter()
        .enumerate()
        {
            page.button(
                title,
                [210 + i as i32 * 124, 77, 114, 34],
                p.appearance == mode,
                Action::ThemeMode(mode),
            );
        }
        page.labels.push((
            if look.image {
                "个人背景已启用".into()
            } else {
                "背景图 · 默认封面磨砂".into()
            },
            [210, 225, 224, 29],
            TEXT,
        ));
        page.button(
            "导入本地图片",
            [434, 222, 143, 31],
            look.image,
            Action::ThemeImportImage(slot),
        );
        page.button(
            "移除图片",
            [585, 222, 145, 31],
            false,
            Action::ThemeRemoveImage(slot),
        );
        page.labels
            .push(("图片可见度".into(), [210, 273, 154, 31], TEXT));
        for (i, (label, value)) in [("柔和", 45), ("清晰", 75), ("原图更清楚", 90)]
            .into_iter()
            .enumerate()
        {
            page.button(
                label,
                [366 + i as i32 * 122, 272, 113, 33],
                look.visibility == value,
                Action::ThemeVisibility(slot, value),
            );
        }
        page.labels
            .push(("磨砂强度".into(), [210, 321, 154, 31], TEXT));
        for (i, (label, style)) in [
            ("极轻", ThemeMist::Light),
            ("轻雾", ThemeMist::Medium),
            ("柔雾", ThemeMist::Heavy),
        ]
        .into_iter()
        .enumerate()
        {
            page.button(
                label,
                [366 + i as i32 * 122, 320, 113, 33],
                look.mist == style,
                Action::ThemeBlur(slot, style),
            );
        }
        page.button(
            "恢复这套默认",
            [210, 377, 139, 30],
            false,
            Action::ThemeReset(slot),
        );
        page.note = "主题在两处同步，浅色与深色图片分别保存；歌词页也使用当前背景。".into();
        page
    }

    fn build(p: &music::Preferences, tab: usize) -> Self {
        let mut s = Self {
            tab,
            eq: p.equalizer,
            ..Self::default()
        };
        for (i, title) in TABS.iter().enumerate() {
            s.button(
                title,
                [16, 76 + i as i32 * 47, 146, 39],
                i == tab,
                Action::Tab(i),
            );
        }
        s.note = match tab {
            0 => {
                s.label("音频输出设备", 86);
                s.button(
                    &format!(
                        "{}  ›",
                        p.output_device.as_deref().unwrap_or("系统默认输出")
                    ),
                    [210, 118, 520, 39],
                    false,
                    Action::BrowseDevices,
                );
                s.label(
                    if cfg!(all(windows, feature = "asio")) {
                        "已启用 ASIO 支持。设备列表中可选择已安装的 ASIO 驱动。"
                    } else {
                        "本版本使用 Windows 系统音频输出（WASAPI）。"
                    },
                    165,
                );
                s.label("在线播放音质", 229);
                s.choices(
                    262,
                    [
                        (
                            "标准",
                            Setting::Quality(Quality::Standard),
                            p.quality == Quality::Standard,
                        ),
                        (
                            "高音质",
                            Setting::Quality(Quality::High),
                            p.quality == Quality::High,
                        ),
                        (
                            "无损",
                            Setting::Quality(Quality::Lossless),
                            p.quality == Quality::Lossless,
                        ),
                    ],
                );
                s.label("实际音质取决于歌曲音源和账号权限。", 311);
                s.toggle(356, "自动响度均衡", p.replay_gain, Setting::ReplayGain);
                s.label("仅使用本地歌曲已有的 ReplayGain 标签，不修改文件。", 408);
                "切换设备时将尝试保留当前进度；音质选择从下一次加载生效。"
            }
            1 => {
                let enabled = p.equalizer.enabled;
                s.button(
                    if enabled { "已开启" } else { "已旁路" },
                    [580, 26, 106, 36],
                    enabled,
                    Action::Bypass,
                );
                for (i, (label, gains)) in PRESETS.iter().enumerate() {
                    s.button(
                        label,
                        [210 + i as i32 * 106, 87, 96, 34],
                        p.equalizer.gains == *gains,
                        Action::Preset(i),
                    );
                }
                for (i, hz) in BANDS.iter().enumerate() {
                    let x = band_x(i) - 23;
                    let db = p.equalizer.gains[i].clamp(-RANGE, RANGE);
                    let label = if *hz >= 1000 {
                        format!("{}k", hz / 1000)
                    } else {
                        hz.to_string()
                    };
                    s.labels.push((label, [x, 145, 46, 24], TEXT));
                    s.labels.push((
                        format!("{db:+}"),
                        [x, 387, 46, 28],
                        if db == 0 { MUTED } else { TEXT },
                    ));
                }
                s.labels.push(("Hz".into(), [200, 145, 32, 24], MUTED));
                s.labels.push(("dB".into(), [200, 387, 32, 28], MUTED));
                for (name, y) in [("+12", 174), ("0", 266), ("−12", 358)] {
                    s.labels.push((name.into(), [200, y, 32, 24], MUTED));
                }
                "拖动即开启，提升频段时自动预留余量。选择「平直」归零，旁路保留曲线。"
            }
            2 => {
                s.button(
                    "自定义主题  ›",
                    [563, 25, 124, 32],
                    false,
                    Action::ThemeOpen,
                );
                s.label("窗口主题", 86);
                s.choices(
                    118,
                    [
                        (
                            "跟随系统",
                            Setting::Appearance(Appearance::Auto),
                            p.appearance == Appearance::Auto,
                        ),
                        (
                            "浅色",
                            Setting::Appearance(Appearance::Light),
                            p.appearance == Appearance::Light,
                        ),
                        (
                            "深色",
                            Setting::Appearance(Appearance::Dark),
                            p.appearance == Appearance::Dark,
                        ),
                    ],
                );
                s.label("系统主题预设", 169);
                s.choices(
                    199,
                    [
                        (
                            "青瓷",
                            Setting::Accent(Accent::Mint),
                            p.accent == Accent::Mint,
                        ),
                        (
                            "暮橙",
                            Setting::Accent(Accent::Sunset),
                            p.accent == Accent::Sunset,
                        ),
                        (
                            "雾蓝",
                            Setting::Accent(Accent::Ocean),
                            p.accent == Accent::Ocean,
                        ),
                        (
                            "松绿",
                            Setting::Accent(Accent::Forest),
                            p.accent == Accent::Forest,
                        ),
                    ],
                );
                s.label("界面动画", 251);
                let motion = p.animation_mode();
                s.motion_mode = Some(motion);
                s.choices(
                    281,
                    [
                        (
                            "跟随系统",
                            Setting::Animation(AnimationMode::System),
                            motion == AnimationMode::System,
                        ),
                        (
                            "始终开启",
                            Setting::Animation(AnimationMode::Always),
                            motion == AnimationMode::Always,
                        ),
                        (
                            "关闭",
                            Setting::Animation(AnimationMode::Off),
                            motion == AnimationMode::Off,
                        ),
                    ],
                );
                s.label("点击主窗口关闭按钮时", 333);
                s.choices(
                    363,
                    [
                        (
                            "最小化到托盘",
                            Setting::CloseBehavior(true),
                            p.close_to_tray,
                        ),
                        ("直接退出", Setting::CloseBehavior(false), !p.close_to_tray),
                    ],
                );
                ""
            }
            3 => {
                s.label("日语歌词读音", 86);
                s.choices(
                    118,
                    [
                        (
                            "假名",
                            Setting::Reading(LyricReading::Kana),
                            p.lyric_reading == LyricReading::Kana,
                        ),
                        (
                            "罗马字",
                            Setting::Reading(LyricReading::Romaji),
                            p.lyric_reading == LyricReading::Romaji,
                        ),
                        (
                            "关闭",
                            Setting::Reading(LyricReading::Off),
                            p.lyric_reading == LyricReading::Off,
                        ),
                    ],
                );
                s.toggle(
                    206,
                    "显示其他语言的歌词读音",
                    p.show_other_lyric_reading(),
                    Setting::OtherReading,
                );
                s.toggle(272, "显示歌词翻译", p.translation, Setting::Translation);
                "仅在歌曲提供对应歌词数据时显示。"
            }
            4 => {
                s.toggle(74, "全局快捷键", p.global_shortcuts, Setting::Global);
                s.labels.push(("窗口".into(), [362, 114, 178, 24], MUTED));
                s.labels.push(("全局".into(), [552, 114, 178, 24], MUTED));
                for (i, title) in KEY_NAMES.iter().enumerate() {
                    let y = 140 + i as i32 * 36;
                    s.label(title, y);
                    for (global, key, x) in
                        [(false, p.local_keys[i], 362), (true, p.global_keys[i], 552)]
                    {
                        s.button(
                            &shortcut_text(key),
                            [x, y, 178, 29],
                            false,
                            Action::Apply(Setting::Shortcut(i, global)),
                        );
                    }
                }
                s.button(
                    "恢复默认快捷键",
                    [552, 395, 178, 32],
                    false,
                    Action::Apply(Setting::ResetShortcuts),
                );
                "点击组合键即可更改。全局快捷键在播放器失去焦点后仍然有效。"
            }
            CATALOG_TAB => {
                let active = p.active_lx();
                s.label(
                    if active.is_some() {
                        "新建房间默认使用房主的 LX 音源。"
                    } else {
                        "导入并启用 LX 音源后，房主即可为房间取音。"
                    },
                    81,
                );
                if let Some(source) = active.map(|s| &s.details).or_else(|| p.lx_metadata.first()) {
                    let status = match source.evidence {
                        crate::lx_source::recognize::Evidence::StandardMarkers => {
                            "识别出 LX 标准调用"
                        }
                        crate::lx_source::recognize::Evidence::HeaderOnly => {
                            "识别出 LX 声明，运行接口未核实"
                        }
                        crate::lx_source::recognize::Evidence::ScanLimit => {
                            "识别出 LX 声明，跳过深度扫描"
                        }
                    };
                    let version = if source.version.is_empty() {
                        "版本未注明"
                    } else {
                        source.version.as_str()
                    };
                    let author = if source.author.is_empty() {
                        ""
                    } else {
                        source.author.as_str()
                    };
                    let state = match active {
                        Some(selection) if selection.path.is_none() => "内置 · 已启用",
                        Some(_) => "已启用",
                        None => "未启用",
                    };
                    s.label(
                        &format!("{}  {version}  {author}  ·  {state}", source.name),
                        166,
                    );
                    if active.is_none() {
                        if source.description.is_empty() {
                            s.label(status, 390);
                        } else {
                            s.label(&format!("{status} · {}", source.description), 390);
                        }
                    }
                } else {
                    s.label("已识别的 LX 音源将在这里显示名称、版本与状态。", 166);
                }
                s.button(
                    "导入并启用 LX 音源…",
                    [210, 116, 178, 36],
                    false,
                    Action::Apply(Setting::CatalogLxImport),
                );
                s.button(
                    if p.lx_disabled {
                        "启用 LX 音源"
                    } else {
                        "停用 LX 音源"
                    },
                    [396, 116, 150, 36],
                    false,
                    Action::Apply(Setting::CatalogLxToggle),
                );
                s.labels
                    .push(("LX 请求音质".into(), [210, 210, 132, 28], MUTED));
                for (index, (label, quality)) in [
                    ("标准", Quality::Standard),
                    ("高音质", Quality::High),
                    ("无损", Quality::Lossless),
                ]
                .into_iter()
                .enumerate()
                {
                    s.button(
                        label,
                        [350 + index as i32 * 128, 205, 120, 36],
                        p.lx_quality == quality,
                        Action::Apply(Setting::LxQuality(quality)),
                    );
                }
                s.toggle(
                    250,
                    "单人播放优先使用 LX",
                    p.solo_lx_first,
                    Setting::SoloLxFirst,
                );
                let playback_order = if p.solo_lx_first && active.is_none() {
                    "启用 LX 音源后，在线歌曲将优先使用 LX。".to_owned()
                } else if p.solo_lx_first {
                    "在线歌曲优先使用 LX，LX 不可用时回退到网易云。".to_owned()
                } else {
                    format!(
                        "单人播放优先网易云，无音源或连续 {} 秒无进展时尝试 LX。",
                        super::NETEASE_IDLE_TIMEOUT.as_secs()
                    )
                };
                s.label(&playback_order, 302);
                "LX 房间由房主取音，LX 不可用时回退到网易云。"
            }
            ABOUT_TAB => {
                s.labels.push((
                    format!("Kumori Music v{}", env!("CARGO_PKG_VERSION")),
                    [210, 79, 520, 30],
                    TEXT,
                ));
                s.label("用 Rust 和 Win32 编写的原生音乐播放器。", 110);
                for (i, link) in AboutLink::ALL.into_iter().enumerate() {
                    s.button(
                        link.title(),
                        [210, 165 + i as i32 * 57, 520, 44],
                        false,
                        Action::OpenAbout(link),
                    );
                }
                "链接将在默认浏览器中打开。抖音网页搜索可能需要登录。"
            }
            _ => {
                s.label("本地音频缓存", 86);
                s.choices(
                    118,
                    [
                        (
                            &format!("上限：{} MiB", p.cache_mib),
                            Setting::CacheLimit,
                            false,
                        ),
                        ("清除缓存", Setting::ClearCache, false),
                    ],
                );
                s.label("设置为 0 可关闭音频缓存。", 165);
                s.label("Last.fm  播放记录同步", 229);
                s.choices(
                    262,
                    [
                        ("连接 Last.fm", Setting::LastFmAuthorize, false),
                        ("完成授权", Setting::LastFmFinish, false),
                        ("断开连接", Setting::LastFmDisconnect, false),
                    ],
                );
                "在浏览器中授权后，回到这里点击「完成授权」。"
            }
        }
        .into();
        s
    }
}

fn band_x(index: usize) -> i32 {
    260 + index as i32 * 49
}

thread_local! {
    static WINDOW: Cell<HWND> = const { Cell::new(null_mut()) };
    static DPI: Cell<i32> = const { Cell::new(96) };
    static FONTS: Cell<[HFONT; 3]> = const { Cell::new([null_mut(); 3]) };
    static SHEET: RefCell<Rc<Sheet>> = RefCell::new(Rc::default());
    static DIRTY: Cell<bool> = const { Cell::new(false) };
    static PAGE_START: Cell<Option<Instant>> = const { Cell::new(None) };
    static PAGE_OFFSET: Cell<i32> = const { Cell::new(0) };
    static FADE: Cell<Option<Fade>> = const { Cell::new(None) };
    static OPACITY: Cell<u8> = const { Cell::new(255) };
}

#[derive(Clone, Copy)]
struct Fade {
    start: Instant,
    from: u8,
    to: u8,
}

fn eased(progress: f32) -> f32 {
    1.0 - (1.0 - progress.clamp(0.0, 1.0)).powi(3)
}

fn tint(dark: u32, light: u32) -> u32 {
    if PALETTE.get().0 { light } else { dark }
}

fn surfaces() -> visual_metrics::SheetSurfaces {
    theme_sheet_colors(!PALETTE.get().0)
}

fn divider() -> u32 {
    tint(
        rgb(65, 65, 65),
        visual_metrics::player_surfaces(false).divider,
    )
}

fn rose() -> u32 {
    theme_brand_for(!PALETTE.get().0).ink
}

fn page_rect([x, y, width, height]: [i32; 4]) -> RECT {
    rect([x, y + PAGE_OFFSET.get(), width, height])
}

fn item_rect(item: &Button) -> RECT {
    if matches!(item.action, Action::Tab(_)) {
        rect(item.rect)
    } else {
        page_rect(item.rect)
    }
}

fn fader_rect(index: usize) -> RECT {
    page_rect([band_x(index) - 14, 174, 28, 208])
}

unsafe fn place(ctrl: HWND, r: RECT) {
    SetWindowPos(
        ctrl,
        null_mut(),
        r.left,
        r.top,
        r.right - r.left,
        r.bottom - r.top,
        SWP_NOREDRAW | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
    );
}

unsafe fn place_page(hwnd: HWND) {
    let current = sheet();
    for (i, item) in current.buttons.iter().enumerate().skip(TABS.len()) {
        place(GetDlgItem(hwnd, BUTTON + i as i32), item_rect(item));
    }
    if current.tab == 1 {
        for i in 0..BANDS.len() {
            place(GetDlgItem(hwnd, FADER + i as i32), fader_rect(i));
        }
    }
    let dirty = rect([183, 10, 563, HEIGHT - 10]);
    RedrawWindow(hwnd, &dirty, null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN);
}

unsafe fn start_page(hwnd: HWND) {
    if client_motion_enabled() && SetTimer(hwnd, PAGE_TIMER, 16, None) != 0 {
        PAGE_START.set(Some(Instant::now()));
        PAGE_OFFSET.set(9);
    } else {
        PAGE_START.set(None);
        PAGE_OFFSET.set(0);
        KillTimer(hwnd, PAGE_TIMER);
    }
}

unsafe fn tick_page(hwnd: HWND) {
    let Some(start) = PAGE_START.get() else {
        return;
    };
    let progress = start.elapsed().as_secs_f32() / PAGE_TIME;
    let offset = (9.0 * (1.0 - eased(progress))).round() as i32;
    if PAGE_OFFSET.replace(offset) != offset {
        place_page(hwnd);
    }
    if progress >= 1.0 {
        PAGE_START.set(None);
        KillTimer(hwnd, PAGE_TIMER);
    }
}

unsafe fn opaque(hwnd: HWND) {
    let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    if style & WS_EX_LAYERED as isize != 0 {
        SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style & !(WS_EX_LAYERED as isize));
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        RedrawWindow(
            hwnd,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_FRAME,
        );
    }
    OPACITY.set(255);
}

unsafe fn fade(hwnd: HWND, from: u8, to: u8) -> bool {
    if !client_motion_enabled() || from == to {
        return false;
    }
    let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    if style & WS_EX_LAYERED as isize == 0 {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED as isize);
    }
    if SetLayeredWindowAttributes(hwnd, 0, from, LWA_ALPHA) == 0
        || SetTimer(hwnd, FADE_TIMER, 16, None) == 0
    {
        opaque(hwnd);
        return false;
    }
    OPACITY.set(from);
    FADE.set(Some(Fade {
        start: Instant::now(),
        from,
        to,
    }));
    true
}

// Closing an active modeless sheet should leave the player in front of the
// other apps. Don't unhide or restore a player the user put away meanwhile.
unsafe fn finish_close(hwnd: HWND) {
    let owner = GetWindow(hwnd, GW_OWNER);
    if GetActiveWindow() == hwnd
        && GetForegroundWindow() == hwnd
        && !owner.is_null()
        && IsWindowVisible(owner) != 0
        && IsIconic(owner) == 0
        && IsWindowEnabled(owner) != 0
    {
        SetActiveWindow(owner);
    }
    // Activation can synchronously dispatch messages to either window.
    if WINDOW.get() == hwnd {
        DestroyWindow(hwnd);
    }
}

unsafe fn tick_fade(hwnd: HWND) {
    let Some(fade) = FADE.get() else { return };
    let progress = fade.start.elapsed().as_secs_f32() / FADE_TIME;
    let alpha = (f32::from(fade.from)
        + f32::from(i16::from(fade.to) - i16::from(fade.from)) * eased(progress))
    .round() as u8;
    // With layered windows, even HTCLIENT is bypassed at zero opacity.
    // Keep hit testing until the final frame actually destroys this HWND.
    let alpha = alpha.max(1);
    OPACITY.set(alpha);
    if SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA) == 0 || progress >= 1.0 {
        KillTimer(hwnd, FADE_TIMER);
        FADE.set(None);
        if fade.to == 0 {
            finish_close(hwnd);
        } else {
            opaque(hwnd);
        }
    }
}

pub(super) fn is_closing_window(hwnd: HWND) -> bool {
    hwnd == WINDOW.get() && closing()
}

fn closing() -> bool {
    FADE.get().is_some_and(|fade| fade.to == 0)
}

fn sheet() -> Rc<Sheet> {
    SHEET.with_borrow(Rc::clone)
}

fn px(x: i32) -> i32 {
    x * DPI.get() / 96
}

fn rect([x, y, w, h]: [i32; 4]) -> RECT {
    RECT {
        left: px(x),
        top: px(y),
        right: px(x + w),
        bottom: px(y + h),
    }
}

unsafe fn replace_fonts(fonts: [HFONT; 3]) {
    for font in FONTS.replace(fonts) {
        if !font.is_null() {
            DeleteObject(font);
        }
    }
}

// Keep the standard Win32 button and trackbar keyboard/capture behavior.
// Only update labels that changed; moving a fader must not recreate its HWND.
unsafe fn layout(hwnd: HWND, previous: Option<&Sheet>) {
    let current = sheet();
    if let Some(old) = previous {
        for i in current.buttons.len()..old.buttons.len() {
            ShowWindow(GetDlgItem(hwnd, BUTTON + i as i32), SW_HIDE);
        }
    }
    for (i, item) in current.buttons.iter().enumerate() {
        let id = BUTTON + i as i32;
        let mut ctrl = GetDlgItem(hwnd, id);
        if ctrl.is_null() {
            ctrl = CreateWindowExW(
                0,
                windows_sys::w!("BUTTON"),
                null(),
                WS_CHILD | WS_TABSTOP | BS_OWNERDRAW as u32,
                0,
                0,
                0,
                0,
                hwnd,
                id as HMENU,
                GetModuleHandleW(null()),
                null(),
            );
        }
        let old = previous.and_then(|prev| prev.buttons.get(i));
        if old.is_none_or(|old| old.name != item.name) {
            caption(ctrl, &item.name);
        }
        if old.is_none_or(|old| old.enabled() != item.enabled()) {
            EnableWindow(ctrl, i32::from(item.enabled()));
        }
        if old.is_none_or(|old| old.rect != item.rect)
            || previous.is_some_and(|p| current.page_changed(p) && i >= TABS.len())
        {
            place(ctrl, item_rect(item));
            ShowWindow(ctrl, SW_SHOWNA);
        }
        if old.is_none_or(|old| {
            old.active != item.active
                || old.name != item.name
                || old.rect != item.rect
                || old.enabled() != item.enabled()
                || matches!(old.action, Action::OpenAbout(_))
                    != matches!(item.action, Action::OpenAbout(_))
        }) {
            InvalidateRect(ctrl, null(), 0);
        }
    }
    for (i, hz) in BANDS.iter().enumerate() {
        let id = FADER + i as i32;
        let mut ctrl = GetDlgItem(hwnd, id);
        if current.tab != 1 {
            if !ctrl.is_null() {
                ShowWindow(ctrl, SW_HIDE);
            }
            continue;
        }
        if ctrl.is_null() {
            ctrl = CreateWindowExW(
                0,
                TRACKBAR_CLASSW,
                wide(&format!("{hz} Hz")).as_ptr(),
                WS_CHILD | WS_TABSTOP | TBS_VERT | TBS_NOTICKS | TBS_BOTH,
                0,
                0,
                0,
                0,
                hwnd,
                id as HMENU,
                GetModuleHandleW(null()),
                null(),
            );
            SendMessageW(ctrl, TBM_SETRANGEMAX, 0, isize::from(RANGE) * 2);
            SendMessageW(ctrl, TBM_SETPAGESIZE, 0, 3);
        }
        if previous.is_none_or(|p| p.tab != 1) {
            place(ctrl, fader_rect(i));
            ShowWindow(ctrl, SW_SHOWNA);
        }
        let pos = isize::from(RANGE - current.eq.gains[i].clamp(-RANGE, RANGE));
        if SendMessageW(ctrl, TBM_GETPOS, 0, 0) != pos {
            SendMessageW(ctrl, TBM_SETPOS, 1, pos);
        }
        if previous.is_none_or(|old| old.tab != 1 || old.eq.enabled != current.eq.enabled) {
            InvalidateRect(ctrl, null(), 0);
        }
    }
    RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN);
}

unsafe fn update(hwnd: HWND, contents: Sheet) {
    let previous = SHEET.replace(Rc::new(contents));
    layout(hwnd, Some(&previous));
}

unsafe fn resize(hwnd: HWND, target: RECT, dpi: i32) {
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..zeroed()
    };
    GetMonitorInfoW(
        MonitorFromRect(&target, MONITOR_DEFAULTTONEAREST),
        &mut monitor,
    );
    let area = monitor.rcWork;
    let mut bounds = RECT::default();
    titlebar::adjust_sheet(&mut bounds, dpi as u32);
    let frame_w = bounds.right - bounds.left;
    let frame_h = bounds.bottom - bounds.top;
    let max_w = area.right - area.left - frame_w;
    let max_h = area.bottom - area.top - frame_h;
    DPI.set(dpi.min(max_w * 96 / WIDTH).min(max_h * 96 / HEIGHT).max(48));
    let w = px(WIDTH) + frame_w;
    let h = px(HEIGHT) + frame_h;
    let x = ((target.left + target.right - w) / 2)
        .max(area.left)
        .min(area.right - w);
    let y = ((target.top + target.bottom - h) / 2)
        .max(area.top)
        .min(area.bottom - h);
    replace_fonts([(14, 400), (22, 700), (12, 400)].map(|(size, weight)| {
        CreateFontW(
            -px(size),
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
            windows_sys::w!("Microsoft YaHei UI"),
        )
    }));
    SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    layout(hwnd, None);
}

pub(crate) unsafe fn open(owner: HWND, prefs: &music::Preferences) -> bool {
    let hwnd = WINDOW.get();
    if !hwnd.is_null() {
        if closing() && !fade(hwnd, OPACITY.get(), 255) {
            KillTimer(hwnd, FADE_TIMER);
            FADE.set(None);
            opaque(hwnd);
        }
        SetForegroundWindow(hwnd);
        return true;
    }
    let instance = GetModuleHandleW(null());
    let class = windows_sys::w!("Kumori.Settings");
    let mut existing = WNDCLASSW::default();
    if GetClassInfoW(instance, class, &mut existing) == 0 {
        let definition = WNDCLASSW {
            hInstance: instance,
            lpszClassName: class,
            lpfnWndProc: Some(procedure),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: LoadIconW(instance, 101usize as *const u16),
            ..zeroed()
        };
        if RegisterClassW(&definition) == 0 {
            return false;
        }
    }
    let mut target = RECT::default();
    GetWindowRect(owner, &mut target);
    let hwnd = CreateWindowExW(
        WS_EX_CONTROLPARENT,
        class,
        windows_sys::w!("设置 · Kumori Music"),
        STYLE,
        target.left,
        target.top,
        px(WIDTH),
        px(HEIGHT),
        owner,
        null_mut(),
        instance,
        null(),
    );
    if hwnd.is_null() {
        return false;
    }
    WINDOW.set(hwnd);
    SHEET.replace(Rc::new(Sheet::build(prefs, 0)));
    resize(hwnd, target, GetDpiForWindow(owner).max(96) as i32);
    theme();
    fade(hwnd, 36, 255);
    ShowWindow(hwnd, SW_SHOW);
    UpdateWindow(hwnd);
    SetFocus(GetDlgItem(hwnd, BUTTON));
    true
}

pub(crate) unsafe fn catalog_changed(p: &music::Preferences, note: &str) {
    let hwnd = WINDOW.get();
    if !hwnd.is_null() && sheet().tab == CATALOG_TAB {
        let mut next = Sheet::build(p, CATALOG_TAB);
        next.note = note.to_owned();
        update(hwnd, next);
    }
}
pub(crate) unsafe fn theme() {
    let hwnd = WINDOW.get();
    if hwnd.is_null() {
        return;
    }
    let surfaces = surfaces();
    titlebar::sheet(hwnd, surfaces.canvas, themed(MUTED), surfaces.card, WIDTH);
    RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN);
}

pub(crate) unsafe fn close(app: &mut App) {
    if DIRTY.replace(false) {
        app.save();
    }
    if !WINDOW.get().is_null() {
        DestroyWindow(WINDOW.get());
    }
}

pub(super) unsafe fn dialog_owner(main: HWND) -> HWND {
    let hwnd = WINDOW.get();
    if !hwnd.is_null() && GetActiveWindow() == hwnd {
        hwnd
    } else {
        main
    }
}

pub(crate) unsafe fn dispatch(message: &MSG) -> bool {
    let hwnd = WINDOW.get();
    if hwnd.is_null() || (message.hwnd != hwnd && IsChild(hwnd, message.hwnd) == 0) {
        return false;
    }
    if closing()
        && matches!(
            message.message,
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP
        )
    {
        return true;
    }
    if message.message == WM_KEYDOWN {
        if message.wParam == VK_ESCAPE as usize {
            SendMessageW(hwnd, WM_CLOSE, 0, 0);
            return true;
        }
        if message.wParam == VK_RETURN as usize
            && (BUTTON..FADER).contains(&GetDlgCtrlID(message.hwnd))
        {
            SendMessageW(message.hwnd, BM_CLICK, 0, 0);
            return true;
        }
    }
    if IsDialogMessageW(hwnd, message) == 0 {
        TranslateMessage(message);
        DispatchMessageW(message);
    }
    true
}

// Painting uses an immutable snapshot, not the App borrow held by a modal
// command such as Last.fm authorization or the keyboard shortcut prompt.
unsafe fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let dc = BeginPaint(hwnd, &mut ps);
    let current = sheet();
    let [body, title, small] = FONTS.get();
    buffer_paint(dc, ps.rcPaint, |dc| {
        let surfaces = surfaces();
        fill(dc, &ps.rcPaint, surfaces.canvas);
        rounded(dc, page_rect(CARD), px(CORNER * 2), surfaces.card);
        text(dc, "设置", rect([32, 21, 134, 44]), title, TEXT, 0);
        text(
            dc,
            "Kumori Music",
            rect([32, 438, 137, 30]),
            small,
            MUTED,
            0,
        );
        text(
            dc,
            current.title(),
            page_rect([210, 21, 356, 44]),
            title,
            TEXT,
            0,
        );
        if let Some((slot, look)) = current.custom {
            let r = page_rect([210, 123, 520, 77]);
            let skin = theme_brand_for(slot.dark()).player;
            let foreground = if slot.dark() {
                rgb(240, 243, 245)
            } else {
                rgb(33, 43, 47)
            };
            let detail = if slot.dark() {
                rgb(242, 243, 245)
            } else {
                rgb(31, 34, 37)
            };
            frost_canvas::preview(dc, r, slot, look);
            text(
                dc,
                "效果预览",
                page_rect([224, 128, 165, 36]),
                body,
                foreground,
                0,
            );
            text(
                dc,
                if look.image {
                    "已导入本地背景"
                } else {
                    "未导入背景图"
                },
                page_rect([224, 163, 184, 30]),
                small,
                detail,
                0,
            );
            rounded(dc, page_rect([562, 146, 151, 32]), px(20), skin.control);
            text(
                dc,
                "主题控件示例",
                page_rect([562, 146, 151, 32]),
                small,
                foreground,
                DT_CENTER,
            );
        }
        for (name, r, color) in &current.labels {
            let center = r[2] < 500;
            text(
                dc,
                name,
                page_rect(*r),
                if current.tab == 1 { small } else { body },
                *color,
                if center { DT_CENTER } else { 0 },
            );
        }
        fill(dc, &page_rect([210, 433, 520, 1]), divider());
        let note = current
            .motion_mode
            .map(animation_status)
            .unwrap_or(&current.note);
        text(dc, note, page_rect([210, 438, 520, 30]), small, MUTED, 0);
        titlebar::paint_inline(Some(hwnd), dc, ps.rcPaint);
    });
    EndPaint(hwnd, &ps);
}

unsafe fn paint_button(draw: &DRAWITEMSTRUCT) {
    let current = sheet();
    let Some(item) = current.buttons.get((draw.CtlID as i32 - BUTTON) as usize) else {
        return;
    };
    let nav = matches!(item.action, Action::Tab(_));
    let link = matches!(item.action, Action::OpenAbout(_));
    let surfaces = surfaces();
    let base = if nav { surfaces.canvas } else { surfaces.card };
    let pressed = draw.itemState & ODS_SELECTED != 0;
    let focused = draw.itemState & ODS_FOCUS != 0 && draw.itemState & ODS_NOFOCUSRECT == 0;
    let styling = theme_brand_for(!PALETTE.get().0);
    let bg = if pressed {
        styling.pressed
    } else if item.active {
        styling.selected
    } else if nav {
        surfaces.canvas
    } else {
        surfaces.control
    };
    let r = draw.rcItem;
    buffer_paint(draw.hDC, r, |dc| {
        fill(dc, &r, base);
        if focused {
            rounded(dc, r, px(CORNER * 2), rose());
            let mut inner = r;
            InflateRect(&mut inner, -px(2), -px(2));
            rounded(dc, inner, px((CORNER - 2) * 2), bg);
        } else {
            rounded(dc, r, px(CORNER * 2), bg);
        }
        let mut area = r;
        InflateRect(&mut area, -px(10), 0);
        if nav || link {
            area.left += px(6);
        }
        if let Action::Apply(Setting::Accent(accent)) = item.action {
            let swatch = visual_metrics::theme_preset(!PALETTE.get().0, preset_index(accent)).dot;
            let diameter = px(11);
            let x = (r.left + r.right) / 2 - px(34);
            let y = (r.top + r.bottom - diameter) / 2;
            circle(dc, x, y, diameter, swatch);
            area.left += px(17);
        }
        if link && item.enabled() {
            let arrow = RECT {
                left: area.right - px(24),
                ..area
            };
            text(dc, "↗", arrow, FONTS.get()[0], rose(), DT_CENTER);
            area.right = arrow.left;
        }
        text(
            dc,
            &item.name,
            area,
            FONTS.get()[0],
            if item.active {
                rose()
            } else if nav || !item.enabled() {
                MUTED
            } else {
                TEXT
            },
            if nav || link { DT_LEFT } else { DT_CENTER },
        );
    });
}

unsafe fn paint_fader(draw: &NMCUSTOMDRAW) -> LRESULT {
    if draw.dwDrawStage != CDDS_PREPAINT {
        return CDRF_DODEFAULT as LRESULT;
    }
    let ctrl = draw.hdr.hwndFrom;
    let mut r = RECT::default();
    let mut thumb = RECT::default();
    GetClientRect(ctrl, &mut r);
    SendMessageW(ctrl, TBM_GETTHUMBRECT, 0, &mut thumb as *mut _ as LPARAM);
    let cx = r.right / 2;
    let y = (thumb.top + thumb.bottom) / 2;
    let half = r.bottom / 2;
    let color = if sheet().eq.enabled { rose() } else { MUTED };
    buffer_paint(draw.hdc, r, |dc| {
        fill(dc, &r, surfaces().card);
        let rail = RECT {
            left: cx - px(2),
            right: cx + px(2),
            top: px(9),
            bottom: r.bottom - px(9),
        };
        rounded(dc, rail, px(4), divider());
        fill(
            dc,
            &RECT {
                left: cx - px(7),
                right: cx + px(7),
                top: half,
                bottom: half + px(1).max(1),
            },
            MUTED,
        );
        fill(
            dc,
            &RECT {
                top: half.min(y),
                bottom: half.max(y),
                ..rail
            },
            color,
        );
        if GetFocus() == ctrl {
            circle(
                dc,
                cx - px(11),
                y - px(11),
                px(22),
                tint(rgb(80, 52, 65), rgb(247, 214, 231)),
            );
        }
        circle(dc, cx - px(8), y - px(8), px(16), color);
        circle(dc, cx - px(3), y - px(3), px(6), surfaces().card);
    });
    CDRF_SKIPDEFAULT as LRESULT
}

unsafe fn change_eq(app: &mut App, eq: Equalizer, dragging: bool) {
    app.library.preferences.equalizer = eq;
    if let Some(player) = &app.player {
        player.set_equalizer(eq);
    }
    if dragging {
        // The library includes the queue; do not serialize it on every pixel.
        DIRTY.set(true);
        SetTimer(WINDOW.get(), SAVE_EQ, 400, None);
    } else {
        DIRTY.set(false);
        KillTimer(WINDOW.get(), SAVE_EQ);
        app.save();
    }
}

/// Keep an already open editor on the actual app appearance after a system
/// theme update (Auto); there is no independent editor theme to get stuck on.
pub(crate) unsafe fn sync_appearance(p: &music::Preferences) {
    let hwnd = WINDOW.get();
    if !hwnd.is_null() && sheet().custom.is_some() {
        update(hwnd, Sheet::build_appearance(p, system_uses_light()));
    }
}

pub(crate) unsafe fn appearance_image_result(app: &App, slot: ThemeSlot, note: &str) {
    let hwnd = WINDOW.get();
    if hwnd.is_null() || sheet().custom.is_none_or(|(s, _)| s != slot) {
        return;
    }
    let mut page = Sheet::build_appearance(&app.library.preferences, system_uses_light());
    if !note.is_empty() {
        page.note = note.into();
    }
    update(hwnd, page);
}

unsafe fn clicked(app: &mut App, action: Action) {
    let current = sheet();
    let mut tab = current.tab;
    let hwnd = WINDOW.get();
    let mut devices = current.devices.as_ref().map(Rc::clone);
    let mut device_page = current.device_page;
    let mut eq = app.library.preferences.equalizer;
    let before = app.status.clone();
    let mut custom = current.custom.is_some();
    let mut appearance_note = String::new();
    match action {
        Action::Tab(i) => {
            custom = false;
            tab = i;
            devices = None;
            device_page = 0;
        }
        Action::ThemeOpen => custom = true,
        Action::ThemeMode(mode) => app.setting(Setting::Appearance(mode)),
        Action::ThemeBack => custom = false,
        Action::ThemeImportImage(slot) => appearance_note = app.import_theme_image(slot, hwnd),
        Action::ThemeRemoveImage(slot) => appearance_note = app.remove_theme_image(slot, false),
        Action::ThemeReset(slot) => appearance_note = app.remove_theme_image(slot, true),
        Action::ThemeVisibility(slot, visible) => {
            app.library.preferences.themes.edit(slot).visibility = visible;
            app.refresh_appearance();
        }
        Action::ThemeBlur(slot, mist) => {
            app.library.preferences.themes.edit(slot).mist = mist;
            app.refresh_appearance();
        }
        Action::OpenAbout(link) => {
            if !link.open(hwnd) && !hwnd.is_null() && hwnd == WINDOW.get() {
                let mut contents = Sheet::build(&app.library.preferences, ABOUT_TAB);
                contents.note = "无法打开链接，请检查 Windows 的默认浏览器。".into();
                update(hwnd, contents);
            }
            return;
        }
        Action::BrowseDevices => {
            device_page = 0;
            devices = Some(Rc::new(music::output_devices()));
        }
        Action::DevicePage(page) => device_page = page,
        Action::ReturnToPlayback => {
            devices = None;
            device_page = 0;
        }
        Action::SelectDevice(index) => {
            let choice = if index == 0 {
                None
            } else {
                let Some(name) = devices.as_ref().and_then(|list| list.get(index - 1)) else {
                    return;
                };
                Some(name.clone())
            };
            if app.settings_output(choice) {
                devices = None;
                device_page = 0;
            }
        }
        Action::Apply(setting) => {
            app.setting(setting);
            app.drain();
            if matches!(setting, Setting::Appearance(_) | Setting::Accent(_)) {
                theme();
            }
        }
        Action::Preset(i) => {
            eq.gains = PRESETS[i].1;
            eq.enabled = true;
            change_eq(app, eq, false);
        }
        Action::Bypass => {
            eq.enabled = !eq.enabled;
            change_eq(app, eq, false);
        }
    }
    let mut contents = if custom {
        Sheet::build_appearance(&app.library.preferences, system_uses_light())
    } else if let Some(devices) = devices {
        Sheet::build_devices(&app.library.preferences, devices, device_page)
    } else {
        Sheet::build(&app.library.preferences, tab)
    };
    if !appearance_note.is_empty() {
        contents.note = appearance_note;
    }
    if app.status != before && !app.status.is_empty() {
        contents.note = app.status.clone();
    }
    if !hwnd.is_null() && hwnd == WINDOW.get() {
        if contents.page_changed(&current) {
            start_page(hwnd);
        }
        update(hwnd, contents);
    }
}

pub(in crate::ui) unsafe fn settle_motion() {
    let hwnd = WINDOW.get();
    if hwnd.is_null() {
        return;
    }
    PAGE_START.set(None);
    KillTimer(hwnd, PAGE_TIMER);
    if PAGE_OFFSET.replace(0) != 0 {
        place_page(hwnd);
    }
    if let Some(fade) = FADE.take() {
        KillTimer(hwnd, FADE_TIMER);
        if fade.to == 0 {
            finish_close(hwnd);
        } else {
            opaque(hwnd);
        }
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return 1,
        WM_DRAWITEM if lp != 0 => {
            paint_button(&*(lp as *const DRAWITEMSTRUCT));
            return 1;
        }
        WM_NOTIFY if lp != 0 && (*(lp as *const NMHDR)).code == NM_CUSTOMDRAW => {
            return paint_fader(&*(lp as *const NMCUSTOMDRAW));
        }
        WM_DPICHANGED if lp != 0 && hwnd == WINDOW.get() => {
            resize(hwnd, *(lp as *const RECT), wp as u16 as i32);
        }
        WM_TIMER if wp == PAGE_TIMER => tick_page(hwnd),
        WM_TIMER if wp == FADE_TIMER => tick_fade(hwnd),
        WM_NCHITTEST if closing() => return HTCLIENT as LRESULT,
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK if closing() => return 0,
        WM_SYSCOMMAND if (wp as u32 & 0xfff0) == SC_MINIMIZE => return 0,
        WM_SETTINGCHANGE => {
            if !client_motion_enabled() {
                settle_motion();
            }
            InvalidateRect(hwnd, null(), 0);
        }
        WM_CLOSE | WM_TIMER if msg == WM_CLOSE || wp == SAVE_EQ => {
            if DIRTY.get() {
                APP.with(|cell| {
                    if let Ok(mut state) = cell.try_borrow_mut()
                        && let Some(app) = state.as_mut()
                    {
                        app.save();
                        DIRTY.set(false);
                    }
                });
            }
            if !DIRTY.get() {
                KillTimer(hwnd, SAVE_EQ);
            }
            if msg == WM_CLOSE && !closing() && !fade(hwnd, OPACITY.get(), 0) {
                finish_close(hwnd);
            }
            return 0;
        }
        WM_NCDESTROY => {
            WINDOW.set(null_mut());
            DIRTY.set(false);
            PAGE_START.set(None);
            PAGE_OFFSET.set(0);
            FADE.set(None);
            OPACITY.set(255);
            replace_fonts([null_mut(); 3]);
            SHEET.replace(Rc::default());
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_COMMAND if !closing() && lp != 0 && (wp >> 16) == BN_CLICKED as usize => {
            let id = wp as u16 as i32;
            let Some(action) = sheet()
                .buttons
                .get((id - BUTTON) as usize)
                .map(|item| item.action)
            else {
                return 0;
            };
            APP.with(|cell| {
                if let Ok(mut state) = cell.try_borrow_mut()
                    && let Some(app) = state.as_mut()
                {
                    clicked(app, action);
                }
            });
        }
        WM_VSCROLL if !closing() && lp != 0 => {
            let index = (GetDlgCtrlID(lp as HWND) - FADER) as usize;
            if index >= BANDS.len() {
                return 0;
            }
            let gain = RANGE - SendMessageW(lp as HWND, TBM_GETPOS, 0, 0) as i8;
            APP.with(|cell| {
                if let Ok(mut state) = cell.try_borrow_mut()
                    && let Some(app) = state.as_mut()
                {
                    let mut eq = app.library.preferences.equalizer;
                    if eq.gains[index] != gain {
                        eq.enabled = true;
                        eq.gains[index] = gain;
                        change_eq(app, eq, true);
                        update(hwnd, Sheet::build(&app.library.preferences, 1));
                    }
                }
            });
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controls_fit(sheet: &Sheet) {
        assert!(sheet.buttons.len() < (FADER - BUTTON) as usize);
        for (i, item) in sheet.buttons.iter().enumerate() {
            let [x, y, w, h] = item.rect;
            let offset = if matches!(item.action, Action::Tab(_)) {
                0
            } else {
                9
            };
            assert!(x >= 0 && y >= 0 && x + w <= WIDTH && y + h + offset <= HEIGHT);
            for other in &sheet.buttons[..i] {
                let [a, b, c, d] = other.rect;
                assert!(x + w <= a || a + c <= x || y + h <= b || b + d <= y);
            }
        }
    }

    // Exercise the non-client press/capture/client release path on the real
    // settings HWND without initializing audio or loading a personal library.
    #[test]
    fn custom_theme_close_stays_on_the_sheet() {
        fn packed(x: i32, y: i32) -> LPARAM {
            ((u32::from(y as u16) << 16) | u32::from(x as u16)) as LPARAM
        }
        unsafe {
            let instance = GetModuleHandleW(null());
            let owner = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                windows_sys::w!("STATIC"),
                null(),
                WS_OVERLAPPEDWINDOW,
                48,
                48,
                1100,
                720,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            assert!(!owner.is_null());
            ShowWindow(owner, SW_SHOWNOACTIVATE);
            let before = APP_ANIMATIONS.get();
            for mode in [AnimationMode::Off, AnimationMode::Always] {
                let mut prefs = music::Preferences::default();
                prefs.appearance = Appearance::Dark;
                set_animation_preference(mode);
                assert!(open(owner, &prefs));
                settle_motion();
                let hwnd = WINDOW.get();
                update(hwnd, Sheet::build_appearance(&prefs, false));
                assert_eq!(GetWindow(hwnd, GW_OWNER), owner);
                let mut info = TITLEBARINFOEX {
                    cbSize: size_of::<TITLEBARINFOEX>() as u32,
                    ..zeroed()
                };
                SendMessageW(
                    hwnd,
                    WM_GETTITLEBARINFOEX,
                    0,
                    (&mut info as *mut _) as LPARAM,
                );
                let r = info.rgrect[5];
                let mut pt = POINT {
                    x: (r.left + r.right) / 2,
                    y: (r.top + r.bottom) / 2,
                };
                let screen = packed(pt.x, pt.y);
                let hit = SendMessageW(hwnd, WM_NCHITTEST, 0, screen);
                assert_eq!(hit, HTCLOSE as LRESULT);
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, hit as WPARAM, screen);
                assert_eq!(GetCapture(), hwnd);
                ScreenToClient(hwnd, &mut pt);
                SendMessageW(hwnd, WM_LBUTTONUP, 0, packed(pt.x, pt.y));
                let mut msg = MSG::default();
                assert_ne!(
                    PeekMessageW(&mut msg, hwnd, WM_CLOSE, WM_CLOSE, PM_REMOVE),
                    0
                );
                assert_eq!(msg.hwnd, hwnd);
                assert!(dispatch(&msg));
                if closing() {
                    assert_eq!(
                        SendMessageW(hwnd, WM_NCHITTEST, 0, screen),
                        HTCLIENT as LRESULT
                    );
                    settle_motion();
                }
                assert!(WINDOW.get().is_null());
                assert_ne!(IsWindowVisible(owner), 0);
                assert_eq!(IsIconic(owner), 0);
                assert_eq!(
                    PeekMessageW(&mut msg, owner, WM_CLOSE, WM_CLOSE, PM_REMOVE),
                    0
                );
                assert_eq!(
                    PeekMessageW(&mut msg, owner, WM_SYSCOMMAND, WM_SYSCOMMAND, PM_REMOVE),
                    0
                );
            }
            set_animation_preference(before);
            DestroyWindow(owner);
        }
    }

    #[test]
    fn controls_fit_at_every_page_without_overlap() {
        let prefs = music::Preferences::default();
        for tab in 0..TABS.len() {
            controls_fit(&Sheet::build(&prefs, tab));
        }
        for slot in [ThemeSlot::Light, ThemeSlot::Dark] {
            for (mode, system_light) in [
                (Appearance::Auto, !slot.dark()),
                (
                    if slot.dark() {
                        Appearance::Dark
                    } else {
                        Appearance::Light
                    },
                    slot.dark(),
                ),
            ] {
                let mut prefs = music::Preferences::default();
                prefs.appearance = mode;
                let page = Sheet::build_appearance(&prefs, system_light);
                controls_fit(&page);
                assert_eq!(page.custom.map(|v| v.0), Some(slot));
                let active: Vec<_> = page
                    .buttons
                    .iter()
                    .filter_map(|button| match button.action {
                        Action::ThemeMode(mode) if button.active => Some(mode),
                        _ => None,
                    })
                    .collect();
                assert_eq!(active, [mode]);
            }
        }
        for count in [0, 5, 6, 13, 100] {
            let labels = Rc::new((0..count).map(|i| format!("Device {i}")).collect());
            for page in 0..=count / 6 {
                controls_fit(&Sheet::build_devices(&prefs, Rc::clone(&labels), page));
            }
        }
    }

    #[test]
    fn device_pages_are_exhaustive_and_preserve_the_check() {
        let mut prefs = music::Preferences::default();
        prefs.output_device = Some("Device 6".into());
        let labels = Rc::new((0..13).map(|i| format!("Device {i}")).collect());
        let mut rows = Vec::new();
        for page in 0..3 {
            let sheet = Sheet::build_devices(&prefs, Rc::clone(&labels), page);
            for item in &sheet.buttons {
                if let Action::SelectDevice(index) = item.action {
                    assert_eq!(item.active, index == 7);
                    rows.push(index);
                }
            }
        }
        assert!(rows.into_iter().eq(0..14));
    }

    #[test]
    fn appearance_shows_only_the_persisted_animation_choice_as_active() {
        for mode in [
            AnimationMode::System,
            AnimationMode::Always,
            AnimationMode::Off,
        ] {
            let mut prefs = music::Preferences::default();
            prefs.set_animation_mode(mode);
            let sheet = Sheet::build(&prefs, 2);
            assert_eq!(sheet.motion_mode, Some(mode));
            let choices: Vec<_> = sheet
                .buttons
                .iter()
                .filter_map(|button| match button.action {
                    Action::Apply(Setting::Animation(mode)) => Some((mode, button.active)),
                    _ => None,
                })
                .collect();
            assert_eq!(
                choices,
                [
                    AnimationMode::System,
                    AnimationMode::Always,
                    AnimationMode::Off
                ]
                .map(|option| (option, option == mode)),
            );
        }
    }

    #[test]
    fn about_page_has_version_and_three_separate_actions() {
        let prefs = music::Preferences::default();
        let page = Sheet::build(&prefs, ABOUT_TAB);
        assert_eq!(page.title(), "关于");
        assert!(
            page.labels
                .iter()
                .any(|(t, _, _)| { t == &format!("Kumori Music v{}", env!("CARGO_PKG_VERSION")) })
        );
        let actions = page
            .buttons
            .iter()
            .filter_map(|button| match button.action {
                Action::OpenAbout(link) => {
                    assert_eq!(button.name, link.title());
                    assert_eq!(button.enabled(), link.url().is_some());
                    Some(link)
                }
                _ => None,
            });
        assert!(actions.eq(AboutLink::ALL));
        controls_fit(&page);
    }

    #[test]
    fn about_action_passes_the_selected_https_link_to_the_shell_once() {
        for link in AboutLink::ALL {
            let mut opened = None;
            let result = link.open_with(|url| {
                opened = Some(url.to_owned());
                true
            });
            assert_eq!(opened.as_deref(), link.url());
            assert_eq!(result, link.url().is_some());
        }
        assert!(!AboutLink::Project.open_with(|_| false));
    }

    #[test]
    fn open_about_actions_accept_only_canonical_public_endpoints() {
        assert_eq!(
            AboutLink::Douyin.url(),
            Some("https://www.douyin.com/search/TheFlyFly?type=user"),
        );
        assert_eq!(
            AboutLink::Bilibili.url(),
            Some("https://space.bilibili.com/359772770")
        );
        assert_eq!(AboutLink::Project.url(), Some(PROJECT_URL));
        for url in [
            "http://www.douyin.com/search/TheFlyFly?type=user",
            "https://www.douyin.com/user/self",
            "https://www.douyin.com/search/TheFlyFly?type=user&private=1",
            "https://www.douyin.com/search/TheFlyFly?type=video",
            "https://www.douyin.com/search/SomeoneElse?type=user",
            "https://www.douyin.com.evil.test/search/TheFlyFly?type=user",
            "https://www.douyin.com@evil.test/search/TheFlyFly?type=user",
            "https://space.bilibili.com/359772771",
            "https://space.bilibili.com/359772770?from=private",
            "https://space.bilibili.com/359772770/anything",
            "https://space.bilibili.com@evil.test/359772770",
            "https://github.com/TheFlyFly/kumori-music?x=1",
            "https://github.com/TheFlyFly/kumori-music#not-canonical",
            "file:///C:/Windows/System32/calc.exe",
            "javascript:alert(1)",
        ] {
            assert!(
                AboutLink::ALL.into_iter().all(|link| !link.allows(url)),
                "{url}"
            );
        }
    }

    #[test]
    fn motion_is_monotonic_and_stops_at_the_actual_destination() {
        assert_eq!(eased(-0.5), 0.0);
        assert_eq!(eased(1.25), 1.0);
        for i in 0..100 {
            assert!(eased(i as f32 / 100.0) <= eased((i + 1) as f32 / 100.0));
        }
    }
}
