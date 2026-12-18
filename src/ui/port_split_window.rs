//! Independent, opt-in localhost port splitting window. This process owns its
//! own service and never edits Sakura, firewall rules or player settings.
use super::native::titlebar;
use crate::port_split::{Config, Service};
use std::{
    cell::RefCell,
    io,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    System::{LibraryLoader::GetModuleHandleW, Registry::*},
    UI::{
        Controls::{
            DRAWITEMSTRUCT, EM_SETLIMITTEXT, EM_SETMARGINS, EM_SETSEL, ODS_DISABLED, ODS_FOCUS,
            ODS_SELECTED,
        },
        HiDpi::*,
        Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled, SetFocus, VK_RETURN},
        Shell::*,
        WindowsAndMessaging::*,
    },
};

const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("Kumori.PortSplit.Window");
const TITLE: windows_sys::core::PCWSTR = windows_sys::w!("Kumori Music · 端口分流");
const STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
const WIDTH: i32 = 642;
const HEIGHT: i32 = 398;
const EXPANSION: i32 = 142;
const DEFAULT_INGRESS: &str = "47389";
const DEFAULT_KUMORI: &str = "48370";
const DEFAULT_JAVA: &str = "25565";
const INGRESS: i32 = 20;
const KUMORI: i32 = 21;
const JAVA: i32 = 22;
const START: i32 = 40;
const STOP: i32 = 41;
const EXIT: i32 = 42;
const ADVANCED: i32 = 43;
const COPY_TARGET: i32 = 44;
const TARGET: i32 = 45;
const STATUS: i32 = 60;
const COUNTS: i32 = 61;
const TRAY_MSG: u32 = WM_APP + 73;
const RAISE: u32 = WM_APP + 74;
const TIMER: usize = 77;
const APP_ICON: usize = 101;

#[derive(Clone, Copy)]
enum Kind {
    Label,
    Title,
    Note,
    Edit,
    Address,
    Button,
}
struct Item {
    id: i32,
    name: &'static str,
    rect: [i32; 4],
    kind: Kind,
}
const fn item(id: i32, name: &'static str, rect: [i32; 4], kind: Kind) -> Item {
    Item {
        id,
        name,
        rect,
        kind,
    }
}
use Kind::*;
const ITEMS: &[Item] = &[
    item(100, "端口分流", [26, 15, 586, 40], Title),
    item(
        101,
        "仅当同一台电脑上的「一起听」和 Minecraft Java 共用一个 Sakura 入口时使用。",
        [26, 58, 590, 25],
        Note,
    ),
    item(
        111,
        "Sakura 原 TCP 隧道：把本地 IP / 端口改成下方值",
        [26, 102, 588, 27],
        Label,
    ),
    item(TARGET, "", [26, 139, 284, 31], Address),
    item(COPY_TARGET, "复制", [323, 134, 82, 40], Button),
    item(
        112,
        "保留 Sakura 公网地址。游戏照常用公网地址；一起听粘贴完整房间邀请。",
        [26, 181, 591, 25],
        Note,
    ),
    item(ADVANCED, "高级端口设置", [26, 214, 182, 32], Button),
    item(113, "", [223, 214, 393, 32], Note),
    item(102, "分流入口", [28, 255, 170, 34], Label),
    item(103, "127.0.0.1:", [207, 255, 93, 34], Note),
    item(INGRESS, DEFAULT_INGRESS, [304, 257, 99, 31], Edit),
    item(104, "Sakura 的本地目标", [423, 255, 180, 34], Note),
    item(105, "一起听目标", [28, 299, 170, 34], Label),
    item(106, "127.0.0.1:", [207, 299, 93, 34], Note),
    item(KUMORI, DEFAULT_KUMORI, [304, 301, 99, 31], Edit),
    item(107, "需与 Kumori 开房一致", [423, 299, 180, 34], Note),
    item(108, "Minecraft Java 目标", [28, 343, 170, 34], Label),
    item(109, "127.0.0.1:", [207, 343, 93, 34], Note),
    item(JAVA, DEFAULT_JAVA, [304, 345, 99, 31], Edit),
    item(110, "填 Java 实际端口", [423, 343, 180, 34], Note),
    item(
        STATUS,
        "未启动 · 只监听本机，需手动启动",
        [26, 257, 590, 26],
        Label,
    ),
    item(COUNTS, "", [26, 286, 590, 23], Note),
    item(
        114,
        "停止分流会断开转发连接。本工具不会更改 Sakura 设置。",
        [26, 312, 590, 23],
        Note,
    ),
    item(START, "启动分流", [271, 344, 111, 36], Button),
    item(STOP, "停止分流", [391, 344, 105, 36], Button),
    item(EXIT, "退出", [505, 344, 111, 36], Button),
];

fn advanced_only(id: i32) -> bool {
    matches!(id, INGRESS | KUMORI | JAVA | 102..=110)
}

fn item_rect(item: &Item, advanced: bool) -> Option<[i32; 4]> {
    if advanced_only(item.id) && !advanced {
        return None;
    }
    let mut rect = item.rect;
    if advanced && matches!(item.id, STATUS | COUNTS | 114 | START | STOP | EXIT) {
        rect[1] += EXPANSION;
    }
    Some(rect)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    running: bool,
    active: usize,
    kumori: u64,
    java: u64,
    rejected: u64,
}
fn stats(service: &Service) -> Counts {
    let s = service.snapshot();
    Counts {
        running: s.running,
        active: s.active,
        kumori: s.kumori,
        java: s.java,
        rejected: s.rejected,
    }
}
enum Req {
    Start(Config),
    Stop,
    Quit,
}
enum Event {
    Started(Result<(), String>),
    Snapshot(Counts),
    Stopped,
}

fn worker(rx: Receiver<Req>, tx: Sender<Event>) {
    let mut service: Option<Service> = None;
    let mut previous = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(280)) {
            Ok(Req::Start(config)) => {
                if service.is_none() {
                    match Service::start(config) {
                        Ok(s) => {
                            service = Some(s);
                            let _ = tx.send(Event::Started(Ok(())));
                        }
                        Err(e) => {
                            let message = if e.kind() == io::ErrorKind::AddrInUse {
                                "分流入口已被占用，请换一个本机端口。".to_owned()
                            } else {
                                format!("启动失败：{e}")
                            };
                            let _ = tx.send(Event::Started(Err(message)));
                        }
                    }
                    previous = None;
                }
            }
            Ok(Req::Stop) => {
                if let Some(mut s) = service.take() {
                    s.stop();
                }
                previous = None;
                let _ = tx.send(Event::Stopped);
            }
            Ok(Req::Quit) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(mut s) = service.take() {
                    s.stop();
                }
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if let Some(s) = service.as_ref() {
            let current = stats(s);
            if previous != Some(current) {
                if tx.send(Event::Snapshot(current)).is_err() {
                    return;
                }
                previous = Some(current);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Starting,
    Running,
    Stopping,
}
struct Form {
    tx: Sender<Req>,
    rx: Receiver<Event>,
    phase: Phase,
    closing: bool,
    advanced: bool,
    confirming: bool,
    ingress: u16,
    counts: Counts,
    detail: String,
    layout_dpi: u32,
    font: HFONT,
    small: HFONT,
    heading: HFONT,
    background: HBRUSH,
    edit_background: HBRUSH,
    color: Skin,
    tray: bool,
    tray_phase: Option<Phase>,
}
impl Drop for Form {
    fn drop(&mut self) {
        unsafe {
            for h in [
                self.font,
                self.small,
                self.heading,
                self.background,
                self.edit_background,
            ] {
                if !h.is_null() {
                    DeleteObject(h);
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Skin {
    bg: u32,
    input: u32,
    ink: u32,
    minor: u32,
    border: u32,
    primary: u32,
    accent: u32,
    dark: bool,
}
const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | g << 8 | b << 16
}
impl Skin {
    unsafe fn system() -> Self {
        let mut light = 0u32;
        let mut bytes = size_of::<u32>() as u32;
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows_sys::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            windows_sys::w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut light as *mut u32).cast(),
            &mut bytes,
        );
        if light != 0 {
            Self {
                bg: rgb(250, 250, 251),
                input: rgb(231, 233, 236),
                ink: rgb(31, 34, 37),
                minor: rgb(80, 86, 93),
                border: rgb(207, 210, 215),
                primary: rgb(248, 225, 236),
                accent: rgb(155, 37, 88),
                dark: false,
            }
        } else {
            Self {
                bg: rgb(34, 34, 34),
                input: rgb(50, 50, 50),
                ink: rgb(250, 249, 251),
                minor: rgb(176, 176, 176),
                border: rgb(65, 65, 65),
                primary: rgb(54, 45, 52),
                accent: rgb(255, 109, 159),
                dark: true,
            }
        }
    }
}
thread_local! {
    static FORM:RefCell<Option<Form>>= const { RefCell::new(None) };
}

pub(super) fn launch() -> io::Result<()> {
    unsafe {
        let found = FindWindowW(CLASS, null());
        if !found.is_null() && PostMessageW(found, RAISE, 0, 0) != 0 {
            return Ok(());
        }
    }
    std::process::Command::new(std::env::current_exe()?)
        .arg("--port-splitter")
        .spawn()?;
    Ok(())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
fn px(v: i32, dpi: u32) -> i32 {
    ((v as i64 * dpi as i64 + 48) / 96) as i32
}
unsafe fn child(hwnd: HWND, id: i32) -> HWND {
    GetDlgItem(hwnd, id)
}
unsafe fn get(hwnd: HWND, id: i32) -> String {
    let mut text = [0u16; 260];
    let count =
        GetWindowTextW(child(hwnd, id), text.as_mut_ptr(), text.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&text[..count])
}
unsafe fn set(hwnd: HWND, id: i32, text: &str) {
    if get(hwnd, id) != text {
        SetWindowTextW(child(hwnd, id), wide(text).as_ptr());
    }
}
fn port(s: &str) -> Option<u16> {
    let s = s.trim();
    (!s.is_empty() && s.len() <= 5 && s.bytes().all(|c| c.is_ascii_digit()))
        .then(|| s.parse::<u16>().ok())
        .flatten()
        .filter(|&port| port != 0)
}

fn target_address(phase: Phase, active_port: u16, draft: &str) -> Option<String> {
    let ingress = if phase == Phase::Idle {
        port(draft)?
    } else {
        active_port
    };
    (ingress != 0).then(|| format!("127.0.0.1:{ingress}"))
}

fn validate(value: [&str; 3]) -> Result<Config, &'static str> {
    let a = port(value[0]).ok_or("分流入口须为 1 到 65535 的端口号。")?;
    let b = port(value[1]).ok_or("一起听目标须为 1 到 65535 的端口号。")?;
    let c = port(value[2]).ok_or("Minecraft Java 目标须为 1 到 65535 的端口号。")?;
    if a == b || a == c || b == c {
        return Err("三个端口不能相同，避免转发到自己或错误服务。");
    }
    Ok(Config {
        ingress_port: a,
        kumori_port: b,
        java_port: c,
    })
}

fn font(size: i32, weight: i32, dpi: u32) -> HFONT {
    unsafe {
        CreateFontW(
            -px(size, dpi),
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
            DEFAULT_PITCH as u32,
            windows_sys::w!("Microsoft YaHei UI"),
        )
    }
}

fn scaled_rect(rect: [i32; 4], dpi: u32) -> [i32; 4] {
    let [x, y, w, h] = rect;
    [
        px(x, dpi),
        px(y, dpi),
        px(x + w, dpi) - px(x, dpi),
        px(y + h, dpi) - px(y, dpi),
    ]
}

unsafe fn layout(hwnd: HWND, dpi: u32) {
    let Some((fonts, old, advanced)) = FORM.with_borrow_mut(|slot| {
        let f = slot.as_mut()?;
        let old = (f.font, f.small, f.heading);
        if f.layout_dpi != dpi {
            f.font = font(14, 400, dpi);
            f.small = font(12, 400, dpi);
            f.heading = font(24, 700, dpi);
            f.layout_dpi = dpi;
            Some(((f.font, f.small, f.heading), Some(old), f.advanced))
        } else {
            Some((old, None, f.advanced))
        }
    }) else {
        return;
    };
    for i in ITEMS {
        let h = child(hwnd, i.id);
        let Some(rect) = item_rect(i, advanced) else {
            ShowWindow(h, SW_HIDE);
            continue;
        };
        let [x, y, w, hg] = scaled_rect(rect, dpi);
        let face = match i.kind {
            Title | Address => fonts.2,
            Note => fonts.1,
            _ => fonts.0,
        };
        SendMessageW(h, WM_SETFONT, face as usize, 0);
        SetWindowPos(
            h,
            null_mut(),
            x,
            y,
            w,
            hg,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW | SWP_SHOWWINDOW,
        );
    }
    if let Some((a, b, c)) = old {
        for h in [a, b, c] {
            if !h.is_null() {
                DeleteObject(h);
            }
        }
    }
    RedrawWindow(
        hwnd,
        null(),
        null_mut(),
        RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_ERASE,
    );
}

unsafe fn fit_window(hwnd: HWND, suggested: RECT, native_dpi: u32) {
    let height = HEIGHT
        + FORM.with_borrow(|s| {
            if s.as_ref().is_some_and(|f| f.advanced) {
                EXPANSION
            } else {
                0
            }
        });
    let mut edges = RECT::default();
    titlebar::adjust(&mut edges, native_dpi);
    let (fw, fh) = (edges.right - edges.left, edges.bottom - edges.top);
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..zeroed()
    };
    let known = GetMonitorInfoW(
        MonitorFromRect(&suggested, MONITOR_DEFAULTTONEAREST),
        &mut monitor,
    ) != 0;
    let (mut x, mut y) = (suggested.left, suggested.top);
    let (mut w, mut h) = (px(WIDTH, native_dpi) + fw, px(height, native_dpi) + fh);
    let dpi = if known {
        let a = monitor.rcWork;
        let scale = (native_dpi as i32)
            .min((a.right - a.left - fw) * 96 / WIDTH)
            .min((a.bottom - a.top - fh) * 96 / height)
            .max(48) as u32;
        (w, h) = (px(WIDTH, scale) + fw, px(height, scale) + fh);
        x = x.clamp(a.left, (a.right - w).max(a.left));
        y = y.clamp(a.top, (a.bottom - h).max(a.top));
        scale
    } else {
        native_dpi
    };
    SetWindowPos(
        hwnd,
        null_mut(),
        x,
        y,
        w,
        h,
        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW,
    );
    layout(hwnd, dpi);
}

fn tray_title(phase: Phase) -> &'static str {
    match phase {
        Phase::Idle => "端口分流 · 未启动",
        Phase::Starting => "端口分流 · 启动中",
        Phase::Running => "端口分流 · 运行中",
        Phase::Stopping => "端口分流 · 停止中",
    }
}
unsafe fn tray_data(hwnd: HWND, phase: Phase) -> NOTIFYICONDATAW {
    let mut icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: TRAY_MSG,
        hIcon: LoadIconW(GetModuleHandleW(null()), APP_ICON as *const u16),
        ..zeroed()
    };
    if icon.hIcon.is_null() {
        icon.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
    }
    for (cell, ch) in icon.szTip.iter_mut().zip(wide(tray_title(phase))) {
        *cell = ch;
    }
    icon
}

unsafe fn sync(hwnd: HWND) {
    let Some((phase, detail, count, ingress, closing, advanced)) = FORM.with_borrow(|slot| {
        let f = slot.as_ref()?;
        Some((
            f.phase,
            f.detail.clone(),
            f.counts,
            f.ingress,
            f.closing,
            f.advanced,
        ))
    }) else {
        return;
    };
    let ready = phase == Phase::Idle && !closing;
    for id in [INGRESS, KUMORI, JAVA, START] {
        EnableWindow(child(hwnd, id), i32::from(ready));
    }
    EnableWindow(
        child(hwnd, STOP),
        i32::from(phase == Phase::Running && !closing),
    );
    EnableWindow(child(hwnd, EXIT), i32::from(!closing));
    let target = target_address(phase, ingress, &get(hwnd, INGRESS));
    set(
        hwnd,
        TARGET,
        target.as_deref().unwrap_or("请填写有效入口端口"),
    );
    EnableWindow(
        child(hwnd, COPY_TARGET),
        i32::from(target.is_some() && !closing),
    );
    set(
        hwnd,
        ADVANCED,
        if advanced {
            "收起高级端口设置"
        } else {
            "高级端口设置"
        },
    );
    let kumori = get(hwnd, KUMORI);
    let java = get(hwnd, JAVA);
    set(
        hwnd,
        113,
        &format!(
            "本机目标：一起听 {} / Java {}",
            port(&kumori).map_or_else(|| "未填写".into(), |p| p.to_string()),
            port(&java).map_or_else(|| "未填写".into(), |p| p.to_string())
        ),
    );

    let status = match phase {
        Phase::Idle if !detail.is_empty() => detail,
        Phase::Idle => "未启动 · 只监听本机，需手动启动".to_owned(),
        Phase::Starting => "正在启动本机分流…".to_owned(),
        Phase::Stopping => "正在停止并断开转发连接…".to_owned(),
        Phase::Running if count.running => "已启动 · 正在监听本机".to_owned(),
        Phase::Running => "分流已启动 · 正在检查监听状态".to_owned(),
    };
    set(hwnd, STATUS, &status);
    let counters = if phase == Phase::Running {
        format!(
            "活跃 {}    已分流：一起听 {} / Java {}    拒绝 {}",
            count.active, count.kumori, count.java, count.rejected
        )
    } else {
        String::new()
    };
    set(hwnd, COUNTS, &counters);
    let update_tip = FORM.with_borrow_mut(|s| {
        s.as_mut().is_some_and(|f| {
            if !f.tray || f.tray_phase == Some(phase) {
                return false;
            }
            f.tray_phase = Some(phase);
            true
        })
    });
    if update_tip {
        let mut icon = tray_data(hwnd, phase);
        icon.uFlags = NIF_TIP;
        Shell_NotifyIconW(NIM_MODIFY, &icon);
    }
}

unsafe fn dispatch_event(hwnd: HWND, event: Event) -> bool {
    let destroy = FORM.with_borrow_mut(|slot| {
        let Some(f) = slot.as_mut() else {
            return false;
        };
        match event {
            Event::Started(Ok(())) if !f.closing && f.phase == Phase::Starting => {
                f.phase = Phase::Running
            }
            Event::Started(Err(e)) if !f.closing && f.phase == Phase::Starting => {
                f.phase = Phase::Idle;
                f.detail = e;
            }
            Event::Started(_) => {}
            Event::Snapshot(count) if matches!(f.phase, Phase::Starting | Phase::Running) => {
                f.counts = count
            }
            Event::Snapshot(_) => {}
            Event::Stopped => {
                if f.closing {
                    return true;
                }
                f.phase = Phase::Idle;
                f.detail = "已停止 · 转发连接已断开".into();
                f.counts = Counts::default();
            }
        }
        false
    });
    if destroy {
        DestroyWindow(hwnd);
    }
    destroy
}

unsafe fn poll(hwnd: HWND) {
    let mut changed = false;
    while let Some(event) = FORM.with_borrow(|s| s.as_ref()?.rx.try_recv().ok()) {
        changed = true;
        if dispatch_event(hwnd, event) {
            return;
        }
    }
    if changed {
        sync(hwnd);
    }
}

unsafe fn confirm_stop(hwnd: HWND, id: i32) -> bool {
    let Some(ask) = FORM.with_borrow_mut(|s| {
        let f = s.as_mut()?;
        if f.confirming || f.closing {
            return None;
        }
        let ask = f.phase == Phase::Running || (id == EXIT && f.phase == Phase::Starting);
        f.confirming = ask;
        Some(ask)
    }) else {
        return false;
    };
    if !ask {
        return true;
    }
    let confirmed = MessageBoxW(
        hwnd,
        windows_sys::w!("这会断开经这个入口的一起听和游戏连接。确定要继续吗？"),
        windows_sys::w!("端口分流"),
        MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
    ) == IDYES;
    FORM.with_borrow_mut(|s| {
        if let Some(f) = s.as_mut() {
            f.confirming = false;
        }
    });
    confirmed
}

unsafe fn command(hwnd: HWND, id: i32) {
    if matches!(id, STOP | EXIT) && !confirm_stop(hwnd, id) {
        return;
    }
    match id {
        ADVANCED => {
            if !FORM.with_borrow_mut(|slot| {
                let Some(f) = slot.as_mut().filter(|f| !f.closing) else {
                    return false;
                };
                f.advanced = !f.advanced;
                true
            }) {
                return;
            }
            let mut bounds = RECT::default();
            GetWindowRect(hwnd, &mut bounds);
            fit_window(hwnd, bounds, GetDpiForWindow(hwnd).max(96));
            SetFocus(child(hwnd, ADVANCED));
        }
        COPY_TARGET => {
            let entry = child(hwnd, TARGET);
            if IsWindowEnabled(child(hwnd, COPY_TARGET)) != 0 {
                SetFocus(entry);
                SendMessageW(entry, EM_SETSEL, 0, -1);
                SendMessageW(entry, WM_COPY, 0, 0);
            }
            return;
        }
        START => {
            let [a, b, c] = [get(hwnd, INGRESS), get(hwnd, KUMORI), get(hwnd, JAVA)];
            let result = validate([&a, &b, &c]);
            FORM.with_borrow_mut(|slot| {
                let Some(f) = slot
                    .as_mut()
                    .filter(|f| f.phase == Phase::Idle && !f.closing)
                else {
                    return;
                };
                match result {
                    Ok(c) => {
                        f.ingress = c.ingress_port;
                        if f.tx.send(Req::Start(c)).is_ok() {
                            f.phase = Phase::Starting;
                        } else {
                            f.detail = "分流服务不可用，请关闭后再打开。".into();
                        }
                    }
                    Err(e) => f.detail = e.into(),
                }
            });
        }
        STOP | EXIT => {
            let destroy = FORM.with_borrow_mut(|slot| {
                let Some(f) = slot.as_mut() else {
                    return id == EXIT;
                };
                if f.closing {
                    return false;
                }
                if id == EXIT && f.phase == Phase::Idle {
                    return true;
                }
                if (f.phase == Phase::Running && id == STOP)
                    || (id == EXIT && f.phase != Phase::Idle)
                {
                    f.closing = id == EXIT;
                    if f.phase != Phase::Stopping {
                        if f.tx.send(Req::Stop).is_err() {
                            f.phase = Phase::Idle;
                            f.detail = "分流服务已关闭。".into();
                            return f.closing;
                        }
                        f.phase = Phase::Stopping;
                    }
                }
                false
            });
            if destroy {
                DestroyWindow(hwnd);
                return;
            }
        }
        _ => return,
    }
    sync(hwnd);
}

unsafe fn raise(hwnd: HWND) {
    if IsIconic(hwnd) != 0 {
        ShowWindow(hwnd, SW_RESTORE);
    } else {
        ShowWindow(hwnd, SW_SHOW);
    }
    SetForegroundWindow(hwnd);
}

unsafe fn tray_menu(hwnd: HWND) {
    let Some(phase) = FORM.with_borrow(|s| {
        s.as_ref()
            .filter(|f| !f.confirming && !f.closing)
            .map(|f| f.phase)
    }) else {
        return;
    };
    let running = phase == Phase::Running;
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    let label = format!("打开{}", tray_title(phase));
    AppendMenuW(menu, MF_STRING, 1, wide(&label).as_ptr());
    AppendMenuW(
        menu,
        MF_STRING | if running { 0 } else { MF_GRAYED },
        STOP as usize,
        windows_sys::w!("停止分流"),
    );
    AppendMenuW(menu, MF_STRING, EXIT as usize, windows_sys::w!("退出"));
    let mut point = POINT::default();
    GetCursorPos(&mut point);
    SetForegroundWindow(hwnd);
    let id = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
        point.x,
        point.y,
        0,
        hwnd,
        null(),
    ) as i32;
    DestroyMenu(menu);
    if id == 1 {
        raise(hwnd);
    } else if id == STOP || id == EXIT {
        command(hwnd, id);
    }
    if IsWindow(hwnd) != 0 {
        PostMessageW(hwnd, WM_NULL, 0, 0);
    }
}

unsafe fn paint_button(draw: &DRAWITEMSTRUCT, skin: Skin, dpi: u32, font: HFONT) {
    let dc = draw.hDC;
    let mut r = draw.rcItem;
    SetDCBrushColor(dc, skin.bg);
    FillRect(dc, &r, GetStockObject(DC_BRUSH) as HBRUSH);
    let focus = draw.itemState & (ODS_FOCUS | ODS_DISABLED) == ODS_FOCUS;
    let disabled = draw.itemState & ODS_DISABLED != 0;
    let down = draw.itemState & ODS_SELECTED != 0;
    let fill = if down {
        skin.border
    } else if draw.CtlID as i32 == START && !disabled {
        skin.primary
    } else {
        skin.input
    };
    let old_brush = SelectObject(dc, GetStockObject(DC_BRUSH));
    let old_pen = SelectObject(dc, GetStockObject(if focus { DC_PEN } else { NULL_PEN }));
    SetDCBrushColor(dc, fill);
    if focus {
        SetDCPenColor(dc, skin.accent);
    }
    RoundRect(
        dc,
        r.left + 1,
        r.top + 1,
        r.right - 1,
        r.bottom - 1,
        px(11, dpi),
        px(11, dpi),
    );
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    let old_font = SelectObject(dc, font);
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(
        dc,
        if disabled {
            skin.minor
        } else if draw.CtlID as i32 == START {
            skin.accent
        } else {
            skin.ink
        },
    );
    let name = get(GetParent(draw.hwndItem), draw.CtlID as i32);
    DrawTextW(
        dc,
        wide(&name).as_ptr(),
        -1,
        &mut r,
        DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
    );
    SelectObject(dc, old_font);
}

unsafe extern "system" fn winproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        RAISE => {
            raise(hwnd);
            0
        }
        TRAY_MSG => {
            if matches!(lp as u32, WM_RBUTTONUP | WM_CONTEXTMENU) {
                tray_menu(hwnd);
            } else if lp as u32 == WM_LBUTTONDBLCLK {
                raise(hwnd);
            }
            0
        }
        WM_TIMER if wp == TIMER => {
            poll(hwnd);
            0
        }
        WM_COMMAND
            if lp != 0
                && wp >> 16 == EN_CHANGE as usize
                && matches!(wp as u16 as i32, INGRESS | KUMORI | JAVA) =>
        {
            sync(hwnd);
            0
        }
        WM_COMMAND if lp != 0 && wp >> 16 == BN_CLICKED as usize => {
            command(hwnd, wp as u16 as i32);
            0
        }
        WM_CLOSE => {
            command(hwnd, EXIT);
            0
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            if let Some(brush) = FORM.with_borrow(|s| s.as_ref().map(|f| f.background)) {
                FillRect(dc, &ps.rcPaint, brush);
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
            if let Some((skin, bg, entry)) = FORM.with_borrow(|s| {
                s.as_ref()
                    .map(|f| (f.color, f.background, f.edit_background))
            }) {
                let dc = wp as HDC;
                let id = GetDlgCtrlID(lp as HWND);
                let is_edit = matches!(id, INGRESS | KUMORI | JAVA);
                let minor = ITEMS
                    .iter()
                    .find(|i| i.id == id)
                    .is_some_and(|i| matches!(i.kind, Note));
                SetTextColor(dc, if minor { skin.minor } else { skin.ink });
                SetBkColor(dc, if is_edit { skin.input } else { skin.bg });
                return if is_edit {
                    entry as LRESULT
                } else {
                    bg as LRESULT
                };
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_DRAWITEM if lp != 0 => {
            if let Some((color, dpi, font)) =
                FORM.with_borrow(|s| s.as_ref().map(|f| (f.color, f.layout_dpi, f.font)))
            {
                paint_button(&*(lp as *const DRAWITEMSTRUCT), color, dpi, font);
            }
            1
        }
        WM_DPICHANGED if lp != 0 => {
            fit_window(hwnd, *(lp as *const RECT), (wp as u16 as u32).max(48));
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, TIMER);
            if let Some(f) = FORM.with_borrow_mut(|slot| slot.take()) {
                if f.tray {
                    Shell_NotifyIconW(NIM_DELETE, &tray_data(hwnd, Phase::Idle));
                }
                let _ = f.tx.send(Req::Quit);
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub(super) fn run() {
    unsafe {
        let found = FindWindowW(CLASS, null());
        if !found.is_null() && PostMessageW(found, RAISE, 0, 0) != 0 {
            return;
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(null());
        let icon = LoadIconW(instance, APP_ICON as *const u16);
        if RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(winproc),
            hInstance: instance,
            hIcon: icon,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: CLASS,
            ..zeroed()
        }) == 0
        {
            return;
        }
        let dpi = GetDpiForSystem().max(96);
        let mut bounds = RECT {
            left: 0,
            top: 0,
            right: px(WIDTH, dpi),
            bottom: px(HEIGHT, dpi),
        };
        titlebar::adjust(&mut bounds, dpi);
        let (w, h) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        let mut work: RECT = zeroed();
        let known =
            SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0) != 0;
        let (x, y) = if known {
            (
                work.left + ((work.right - work.left - w) / 2).max(0),
                work.top + ((work.bottom - work.top - h) / 2).max(0),
            )
        } else {
            (CW_USEDEFAULT, CW_USEDEFAULT)
        };
        let hwnd = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            CLASS,
            TITLE,
            STYLE,
            x,
            y,
            w,
            h,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        let (commands, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let Ok(worker_thread) = thread::Builder::new()
            .name("kumori-port-split-ui".into())
            .spawn(move || worker(rx, tx))
        else {
            DestroyWindow(hwnd);
            return;
        };
        let skin = Skin::system();
        FORM.with_borrow_mut(|s| {
            *s = Some(Form {
                tx: commands,
                rx: events,
                phase: Phase::Idle,
                closing: false,
                advanced: false,
                confirming: false,
                ingress: 0,
                counts: Counts::default(),
                detail: String::new(),
                layout_dpi: 0,
                font: null_mut(),
                small: null_mut(),
                heading: null_mut(),
                background: CreateSolidBrush(skin.bg),
                edit_background: CreateSolidBrush(skin.input),
                color: skin,
                tray: false,
                tray_phase: None,
            })
        });
        titlebar::theme(hwnd, skin.bg, skin.minor, skin.bg);
        let mode = i32::from(skin.dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&mode as *const i32).cast(),
            size_of::<i32>() as u32,
        );
        let mut created = true;
        for i in ITEMS {
            let (class, style) = match i.kind {
                Edit => (
                    windows_sys::w!("EDIT"),
                    WS_TABSTOP | ES_NUMBER as u32 | ES_AUTOHSCROLL as u32 | WS_BORDER,
                ),
                Address => (
                    windows_sys::w!("EDIT"),
                    WS_TABSTOP | ES_READONLY as u32 | ES_AUTOHSCROLL as u32,
                ),
                Button => (windows_sys::w!("BUTTON"), WS_TABSTOP | BS_OWNERDRAW as u32),
                _ => (windows_sys::w!("STATIC"), 0x200 | 0x4000 | 0x80),
            };
            let h = CreateWindowExW(
                0,
                class,
                wide(i.name).as_ptr(),
                WS_CHILD | style,
                0,
                0,
                0,
                0,
                hwnd,
                i.id as usize as HMENU,
                instance,
                null(),
            );
            if h.is_null() {
                created = false;
                break;
            }
            if matches!(i.kind, Edit) {
                SendMessageW(h, EM_SETLIMITTEXT, 5, 0);
                SendMessageW(h, EM_SETMARGINS, 3, 4 | (4 << 16));
            }
        }
        if !created || SetTimer(hwnd, TIMER, 120, None) == 0 {
            DestroyWindow(hwnd);
            let _ = worker_thread.join();
            return;
        }
        let mut initial = RECT::default();
        GetWindowRect(hwnd, &mut initial);
        fit_window(hwnd, initial, GetDpiForWindow(hwnd).max(96));
        let tray = Shell_NotifyIconW(NIM_ADD, &tray_data(hwnd, Phase::Idle)) != 0;
        FORM.with_borrow_mut(|s| {
            if let Some(f) = s.as_mut() {
                f.tray = tray;
            }
        });
        sync(hwnd);
        ShowWindow(hwnd, SW_SHOW);
        SetFocus(child(hwnd, START));
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            let id = GetDlgCtrlID(msg.hwnd);
            if msg.message == WM_KEYDOWN
                && msg.wParam as u16 == VK_RETURN
                && matches!(id, ADVANCED | COPY_TARGET | START | STOP | EXIT)
            {
                if IsWindowEnabled(msg.hwnd) != 0 {
                    SendMessageW(msg.hwnd, BM_CLICK, 0, 0);
                }
            } else if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
        let _ = worker_thread.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ports_are_nonzero_distinct_explicit_local_choices() {
        let c = validate(["47389", "48370", "25565"]).unwrap();
        assert_eq!(
            (c.ingress_port, c.kumori_port, c.java_port),
            (47389, 48370, 25565)
        );
        for bad in [
            ["0", "81", "82"],
            ["1", "81", "81"],
            ["1", "1", "82"],
            ["81", "1", "81"],
            ["1", "65536", "82"],
            ["1", "", "82"],
            ["+11", "22", "33"],
            ["[::]:1", "20", "80"],
        ] {
            assert!(validate(bad).is_err());
        }
    }
    #[test]
    fn target_address_uses_defaults_or_the_active_or_edited_ingress_only() {
        assert_eq!(
            target_address(Phase::Idle, 0, DEFAULT_INGRESS).as_deref(),
            Some("127.0.0.1:47389")
        );
        assert_eq!(
            target_address(Phase::Idle, 0, "15420").as_deref(),
            Some("127.0.0.1:15420")
        );
        assert_eq!(target_address(Phase::Idle, 0, "0"), None);
        assert_eq!(
            target_address(Phase::Idle, 0, "frp.example.org:47389"),
            None
        );
        assert_eq!(
            target_address(Phase::Running, 47389, "51515").as_deref(),
            Some("127.0.0.1:47389")
        );
        assert_eq!(
            validate([DEFAULT_INGRESS, DEFAULT_KUMORI, DEFAULT_JAVA])
                .unwrap()
                .kumori_port,
            48370
        );
    }

    #[test]
    fn layout_controls_remain_disjoint_at_multiple_dpis() {
        for advanced in [false, true] {
            for dpi in [48, 72, 96, 120, 144, 168, 192, 240] {
                let visible: Vec<_> = ITEMS
                    .iter()
                    .filter_map(|i| item_rect(i, advanced).map(|r| (i, scaled_rect(r, dpi))))
                    .collect();
                let height = HEIGHT + if advanced { EXPANSION } else { 0 };
                assert_eq!(
                    visible
                        .iter()
                        .filter(|(i, _)| matches!(i.kind, Edit))
                        .count(),
                    if advanced { 3 } else { 0 }
                );
                assert!(visible.iter().any(|(i, _)| i.id == TARGET));
                assert!(visible.iter().any(|(i, _)| i.id == START));
                for (i, (a, [x, y, w, h])) in visible.iter().enumerate() {
                    assert!(
                        *w > 0
                            && *h > 0
                            && *x >= 0
                            && *y >= 0
                            && x + w <= px(WIDTH, dpi)
                            && y + h <= px(height, dpi)
                    );
                    for (b, [u, v, m, n]) in &visible[i + 1..] {
                        assert!(
                            x + w <= *u || u + m <= *x || y + h <= *v || v + n <= *y,
                            "colliding {} and {}",
                            a.id,
                            b.id
                        );
                    }
                }
            }
        }
    }
}
