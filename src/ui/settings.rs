//! Modeless, owner-drawn Win32 settings. The player keeps pumping messages,
//! so the queue, media keys, now-playing display and live EQ all keep working.
use super::*;
use music::equalizer::{BANDS, Equalizer, RANGE};
use std::rc::Rc;

const WIDTH: i32 = 760;
const HEIGHT: i32 = 484;
const STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
const BUTTON: i32 = 100;
const FADER: i32 = 200;
const SAVE_EQ: usize = 1;
const TABS: [&str; 6] = [
    "播放与输出",
    "均衡器",
    "外观与行为",
    "歌词",
    "快捷键",
    "缓存与服务",
];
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
}

struct Button {
    name: String,
    rect: [i32; 4],
    active: bool,
    action: Action,
}

#[derive(Default)]
struct Sheet {
    tab: usize,
    labels: Vec<(String, [i32; 4], u32)>,
    buttons: Vec<Button>,
    eq: Equalizer,
    note: String,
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

    fn build(p: &music::Preferences, tab: usize) -> Self {
        let mut s = Self {
            tab,
            eq: p.equalizer,
            ..Self::default()
        };
        for (i, title) in TABS.iter().enumerate() {
            s.button(
                title,
                [16, 86 + i as i32 * 49, 146, 40],
                i == tab,
                Action::Tab(i),
            );
        }
        s.note = match tab {
            0 => {
                s.label("音频输出设备", 86);
                s.choices(
                    118,
                    [(
                        p.output_device.as_deref().unwrap_or("系统默认输出"),
                        Setting::AudioDevice,
                        false,
                    )],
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
                "切换设备时将尝试保留当前进度；音质选择从下一次加载生效。"
            }
            1 => {
                let enabled = p.equalizer.enabled;
                s.button(
                    if enabled { "已开启" } else { "已旁路" },
                    [624, 26, 106, 36],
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
                s.label("强调色", 194);
                s.choices(
                    226,
                    [
                        (
                            "薄荷",
                            Setting::Accent(Accent::Mint),
                            p.accent == Accent::Mint,
                        ),
                        (
                            "日落",
                            Setting::Accent(Accent::Sunset),
                            p.accent == Accent::Sunset,
                        ),
                        (
                            "海洋",
                            Setting::Accent(Accent::Ocean),
                            p.accent == Accent::Ocean,
                        ),
                        (
                            "森林",
                            Setting::Accent(Accent::Forest),
                            p.accent == Accent::Forest,
                        ),
                    ],
                );
                s.label("点击主窗口关闭按钮时", 302);
                s.choices(
                    334,
                    [
                        (
                            "最小化到托盘",
                            Setting::CloseBehavior(true),
                            p.close_to_tray,
                        ),
                        ("直接退出", Setting::CloseBehavior(false), !p.close_to_tray),
                    ],
                );
                "设置即时生效，按 Esc 关闭此窗口。"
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
        if old.is_none_or(|old| old.rect != item.rect) {
            let [x, y, w, h] = item.rect.map(px);
            MoveWindow(ctrl, x, y, w, h, 0);
            ShowWindow(ctrl, SW_SHOWNA);
        }
        if old.is_none_or(|old| {
            old.active != item.active || old.name != item.name || old.rect != item.rect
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
            MoveWindow(ctrl, px(band_x(i) - 14), px(174), px(28), px(208), 0);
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
    InvalidateRect(hwnd, null(), 0);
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
    AdjustWindowRectExForDpi(&mut bounds, STYLE, 0, 0, dpi as u32);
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
    ShowWindow(hwnd, SW_SHOW);
    SetFocus(GetDlgItem(hwnd, BUTTON));
    true
}

pub(crate) unsafe fn theme() {
    let hwnd = WINDOW.get();
    if hwnd.is_null() {
        return;
    }
    for (attr, color) in [
        (DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(!PALETTE.get().0)),
        (DWMWA_CAPTION_COLOR, themed(BG)),
        (DWMWA_TEXT_COLOR, themed(MUTED)),
    ] {
        DwmSetWindowAttribute(
            hwnd,
            attr as u32,
            (&color as *const u32).cast(),
            size_of::<u32>() as u32,
        );
    }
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

pub(crate) unsafe fn choose_output(
    devices: &[String],
    selected: &Option<String>,
) -> Option<Option<String>> {
    let hwnd = WINDOW.get();
    let menu = CreatePopupMenu();
    for (i, name) in std::iter::once("系统默认输出")
        .chain(devices.iter().map(String::as_str))
        .enumerate()
    {
        let active = if i == 0 {
            selected.is_none()
        } else {
            selected.as_deref() == Some(name)
        };
        let flags = MF_STRING | if active { MF_CHECKED } else { 0 };
        AppendMenuW(menu, flags, i + 1, wide(&name.replace('&', "&&")).as_ptr());
    }
    let mut anchor = RECT::default();
    GetWindowRect(GetDlgItem(hwnd, BUTTON + TABS.len() as i32), &mut anchor);
    let command = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_NONOTIFY | TPM_LEFTALIGN | popup_motion(TPM_VERPOSANIMATION),
        anchor.left,
        anchor.bottom,
        0,
        hwnd,
        null(),
    );
    DestroyMenu(menu);
    match command {
        0 => None,
        1 => Some(None),
        n => devices.get((n - 2) as usize).cloned().map(Some),
    }
}

pub(crate) unsafe fn dispatch(message: &MSG) -> bool {
    let hwnd = WINDOW.get();
    if hwnd.is_null() || (message.hwnd != hwnd && IsChild(hwnd, message.hwnd) == 0) {
        return false;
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
        fill(dc, &ps.rcPaint, BG);
        fill(dc, &rect([0, 0, 178, HEIGHT]), SIDEBAR);
        fill(dc, &rect([177, 0, 1, HEIGHT]), BORDER);
        text(dc, "设置", rect([30, 21, 136, 44]), title, TEXT, 0);
        text(
            dc,
            "Kumori Music",
            rect([30, 438, 144, 30]),
            small,
            MUTED,
            0,
        );
        text(
            dc,
            TABS[current.tab],
            rect([210, 21, 366, 44]),
            title,
            TEXT,
            0,
        );
        for (name, r, color) in &current.labels {
            let center = r[2] < 500;
            text(
                dc,
                name,
                rect(*r),
                if current.tab == 1 { small } else { body },
                *color,
                if center { DT_CENTER } else { 0 },
            );
        }
        fill(dc, &rect([210, 433, 520, 1]), BORDER);
        text(
            dc,
            &current.note,
            rect([210, 438, 520, 30]),
            small,
            MUTED,
            0,
        );
    });
    EndPaint(hwnd, &ps);
}

unsafe fn paint_button(draw: &DRAWITEMSTRUCT) {
    let current = sheet();
    let Some(item) = current.buttons.get((draw.CtlID as i32 - BUTTON) as usize) else {
        return;
    };
    let nav = matches!(item.action, Action::Tab(_));
    let base = if nav { SIDEBAR } else { BG };
    let pressed = draw.itemState & ODS_SELECTED != 0;
    let focused = draw.itemState & ODS_FOCUS != 0 && draw.itemState & ODS_NOFOCUSRECT == 0;
    let bg = if item.active {
        SELECTED
    } else if pressed {
        HOVER
    } else if nav {
        SIDEBAR
    } else {
        CONTROL
    };
    let r = draw.rcItem;
    buffer_paint(draw.hDC, r, |dc| {
        fill(dc, &r, base);
        rounded(dc, r, px(14), bg);
        if item.active {
            rounded(dc, rect([5, (item.rect[3] - 16) / 2, 3, 16]), px(3), ACCENT);
        }
        if focused {
            let mut focus = r;
            InflateRect(&mut focus, -px(3), -px(3));
            DrawFocusRect(dc, &focus);
        }
        let mut area = r;
        InflateRect(&mut area, -px(10), 0);
        if nav {
            area.left += px(8);
        }
        text(
            dc,
            &item.name,
            area,
            FONTS.get()[0],
            if nav && !item.active { MUTED } else { TEXT },
            if nav { DT_LEFT } else { DT_CENTER },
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
    let color = if sheet().eq.enabled { ACCENT } else { MUTED };
    buffer_paint(draw.hdc, r, |dc| {
        fill(dc, &r, BG);
        let rail = RECT {
            left: cx - px(2),
            right: cx + px(2),
            top: px(9),
            bottom: r.bottom - px(9),
        };
        rounded(dc, rail, px(4), BORDER);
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
            circle(dc, cx - px(11), y - px(11), px(22), SELECTED);
        }
        circle(dc, cx - px(8), y - px(8), px(16), color);
        circle(dc, cx - px(3), y - px(3), px(6), BG);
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

unsafe fn clicked(app: &mut App, action: Action) {
    let mut tab = sheet().tab;
    let mut eq = app.library.preferences.equalizer;
    let before = app.status.clone();
    match action {
        Action::Tab(i) => tab = i,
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
    let mut contents = Sheet::build(&app.library.preferences, tab);
    if app.status != before && !app.status.is_empty() {
        contents.note = app.status.clone();
    }
    if !WINDOW.get().is_null() {
        update(WINDOW.get(), contents);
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
            if msg == WM_CLOSE {
                DestroyWindow(hwnd);
            }
        }
        WM_NCDESTROY => {
            WINDOW.set(null_mut());
            DIRTY.set(false);
            replace_fonts([null_mut(); 3]);
            SHEET.replace(Rc::default());
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_COMMAND if lp != 0 && (wp >> 16) == BN_CLICKED as usize => {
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
        WM_VSCROLL if lp != 0 => {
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

    #[test]
    fn controls_fit_at_every_page_without_overlap() {
        for tab in 0..TABS.len() {
            let sheet = Sheet::build(&music::Preferences::default(), tab);
            assert!(sheet.buttons.len() < (FADER - BUTTON) as usize);
            for (i, item) in sheet.buttons.iter().enumerate() {
                let [x, y, w, h] = item.rect;
                assert!(x >= 0 && y >= 0 && x + w <= WIDTH && y + h <= HEIGHT);
                for other in &sheet.buttons[..i] {
                    let [a, b, c, d] = other.rect;
                    assert!(x + w <= a || a + c <= x || y + h <= b || b + d <= y);
                }
            }
        }
    }
}
