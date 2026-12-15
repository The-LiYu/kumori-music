//! The small avatar menu is an owned Win32 popup, not a blocking OS menu.
//! Its rows remain real buttons for tab focus and assistive technology.
use super::*;

const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("KumoriAccountMenu");
const FRAME: usize = 1;
const WIDTH: i32 = 206;
const ROW: i32 = 38;
const HEADER: i32 = 36;
const PAD: i32 = 8;
const ITEMS: [(i32, &str, &str); 3] = [
    (SETTINGS, "设置", "\u{e713}"),
    (ACCOUNT, "登录", "\u{e77b}"),
    (AUTH_LOGOUT, "退出登录", "\u{f3b1}"),
];

#[derive(Clone, Copy)]
struct Popup {
    hwnd: HWND,
    owner: HWND,
    anchor: HWND,
    dpi: i32,
    left: i32,
    top: i32,
    direction: i32,
    connected: bool,
    keyboard: bool,
    motion: bool,
    closing: bool,
    command: i32,
    restore: bool,
    started: Instant,
    from: f64,
}

impl Popup {
    fn px(self, n: i32) -> i32 {
        n * self.dpi / 96
    }

    fn len(self) -> usize {
        if self.connected { 3 } else { 2 }
    }

    fn opacity(self) -> (f64, bool) {
        let target = if self.closing { 0.0 } else { 1.0 };
        let duration = if self.closing { 0.12 } else { 0.18 } * (target - self.from).abs();
        let time = self.started.elapsed().as_secs_f64();
        if !self.motion || time >= duration {
            return (target, true);
        }
        let eased = 1.0 - (1.0 - time / duration).powi(3);
        (self.from + (target - self.from) * eased, false)
    }
}

thread_local! {
    static POPUP: Cell<Option<Popup>> = const { Cell::new(None) };
}

fn popup(hwnd: HWND) -> Option<Popup> {
    POPUP.get().filter(|menu| menu.hwnd == hwnd)
}

pub(super) unsafe fn open(owner: HWND, anchor: HWND, connected: bool) {
    if let Some(menu) = POPUP.get() {
        if !menu.closing {
            close(menu, 0, true);
            return;
        }
        // A click-away can reactivate the avatar while the old menu fades.
        // Do not spawn a second popup or lose a command already selected.
        return;
    }
    let instance = GetModuleHandleW(null());
    let mut existing = WNDCLASSW::default();
    if GetClassInfoW(instance, CLASS, &mut existing) == 0 {
        let class = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(window_proc),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: CLASS,
            ..zeroed()
        };
        if RegisterClassW(&class) == 0 {
            return;
        }
    }

    let mut bounds = RECT::default();
    if GetWindowRect(anchor, &mut bounds) == 0 {
        return;
    }
    let dpi = GetDpiForWindow(owner).max(96) as i32;
    let p = |n: i32| n * dpi / 96;
    let w = p(WIDTH);
    let h = p(HEADER + ROW * if connected { 3 } else { 2 } + PAD);
    let monitor = MonitorFromWindow(anchor, MONITOR_DEFAULTTONEAREST);
    let mut monitor_info: MONITORINFO = zeroed();
    monitor_info.cbSize = size_of::<MONITORINFO>() as u32;
    let mut left = bounds.right - w;
    let mut top = bounds.bottom + p(7);
    let mut direction = 1;
    if GetMonitorInfoW(monitor, &mut monitor_info) != 0 {
        let area = monitor_info.rcWork;
        left = left.clamp(area.left, (area.right - w).max(area.left));
        if top + h > area.bottom && bounds.top - p(7) - h >= area.top {
            top = bounds.top - p(7) - h;
            direction = -1;
        }
        top = top.clamp(area.top, (area.bottom - h).max(area.top));
    }
    let motion = client_motion_enabled();
    let start_y = if motion { top - direction * p(5) } else { top };
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_LAYERED,
        CLASS,
        windows_sys::w!("账号与设置"),
        WS_POPUP | WS_CLIPCHILDREN,
        left,
        start_y,
        w,
        h,
        owner,
        null_mut(),
        instance,
        null(),
    );
    if hwnd.is_null() {
        return;
    }
    let menu = Popup {
        hwnd,
        owner,
        anchor,
        dpi,
        left,
        top,
        direction,
        connected,
        keyboard: KEYBOARD_FOCUS.get(),
        motion,
        closing: false,
        command: 0,
        restore: true,
        started: Instant::now(),
        from: 0.0,
    };
    POPUP.set(Some(menu));
    let shape = CreateRoundRectRgn(0, 0, w + 1, h + 1, p(20), p(20));
    if !shape.is_null() && SetWindowRgn(hwnd, shape, 0) == 0 {
        DeleteObject(shape);
    }

    for (index, &(id, label, _)) in ITEMS[..menu.len()].iter().enumerate() {
        let label = if connected && id == ACCOUNT {
            "网易云账号"
        } else {
            label
        };
        let button = CreateWindowExW(
            0,
            windows_sys::w!("BUTTON"),
            wide(label).as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32,
            p(PAD),
            p(HEADER + index as i32 * ROW),
            w - 2 * p(PAD),
            p(ROW),
            hwnd,
            id as HMENU,
            instance,
            null(),
        );
        if button.is_null() {
            DestroyWindow(hwnd);
            return;
        }
        SetWindowSubclass(button, Some(button_proc), 1, 0);
    }

    // Seed alpha before showing: no rectangle flashes when the popup opens.
    SetLayeredWindowAttributes(hwnd, 0, if menu.motion { 12 } else { 255 }, LWA_ALPHA);
    ShowWindow(hwnd, SW_SHOW);
    SetFocus(GetDlgItem(hwnd, SETTINGS));
    if menu.motion && SetTimer(hwnd, FRAME, 15, None) == 0 {
        SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
        SetWindowPos(
            hwnd,
            null_mut(),
            left,
            top,
            0,
            0,
            SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

unsafe fn close(mut menu: Popup, command: i32, restore: bool) {
    if menu.closing {
        return;
    }
    let (from, _) = menu.opacity();
    menu.from = from;
    menu.closing = true;
    menu.command = command;
    menu.restore = restore;
    menu.started = Instant::now();
    // Respect a setting change while the menu is still open.
    menu.motion &= client_motion_enabled();
    POPUP.set(Some(menu));
    if !menu.motion || from < 0.05 || SetTimer(menu.hwnd, FRAME, 15, None) == 0 {
        finish(menu);
    }
}

unsafe fn finish(menu: Popup) {
    let active = GetActiveWindow() == menu.hwnd;
    DestroyWindow(menu.hwnd);
    if menu.restore && active && IsWindowVisible(menu.owner) != 0 {
        SetActiveWindow(menu.owner);
        SetFocus(menu.anchor);
    }
    if menu.command != 0 {
        // Reuse the existing application actions; never invoke them from
        // inside a popup/owner paint or focus callback.
        PostMessageW(menu.owner, WM_COMMAND, menu.command as WPARAM, 0);
    }
}

pub(in crate::ui) unsafe fn dispatch(message: &MSG) -> bool {
    let Some(mut menu) = POPUP.get() else {
        return false;
    };
    if message.hwnd != menu.hwnd && IsChild(menu.hwnd, message.hwnd) == 0 {
        return false;
    }
    if message.message != WM_KEYDOWN && message.message != WM_SYSKEYDOWN {
        return false;
    }
    if menu.closing {
        return true;
    }
    match message.wParam as u16 {
        VK_ESCAPE | VK_MENU => close(menu, 0, true),
        VK_RETURN | VK_SPACE => {
            let id = GetDlgCtrlID(GetFocus());
            if ITEMS[..menu.len()].iter().any(|item| item.0 == id) {
                close(menu, id, true);
            }
        }
        VK_UP | VK_DOWN | VK_TAB | VK_HOME | VK_END => {
            menu.keyboard = true;
            POPUP.set(Some(menu));
            let id = GetDlgCtrlID(GetFocus());
            let slot = ITEMS[..menu.len()]
                .iter()
                .position(|item| item.0 == id)
                .unwrap_or(0);
            let index = match message.wParam as u16 {
                VK_HOME => 0,
                VK_END => menu.len() - 1,
                VK_UP => (slot + menu.len() - 1) % menu.len(),
                VK_TAB if GetKeyState(VK_SHIFT as i32) < 0 => (slot + menu.len() - 1) % menu.len(),
                _ => (slot + 1) % menu.len(),
            };
            SetFocus(GetDlgItem(menu.hwnd, ITEMS[index].0));
            InvalidateRect(GetFocus(), null(), 0);
        }
        _ => return false,
    }
    true
}

pub(in crate::ui) unsafe fn dismiss() {
    if let Some(menu) = POPUP.get() {
        DestroyWindow(menu.hwnd);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCDESTROY {
        if popup(hwnd).is_some() {
            POPUP.set(None);
        }
        KillTimer(hwnd, FRAME);
    }
    let Some(menu) = popup(hwnd) else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_ERASEBKGND => 1,
        WM_NCHITTEST if menu.closing => HTTRANSPARENT as LRESULT,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client);
            let p = |v| menu.px(v);
            buffer_paint(dc, ps.rcPaint, |dc| {
                fill(dc, &client, BORDER);
                let inner = RECT {
                    left: 1,
                    top: 1,
                    right: client.right - 1,
                    bottom: client.bottom - 1,
                };
                rounded(dc, inner, p(19), PANEL);
                VISUAL.with_borrow(|state| {
                    text(
                        dc,
                        "账号与设置",
                        RECT {
                            left: p(15),
                            top: p(4),
                            right: client.right - p(12),
                            bottom: p(31),
                        },
                        state.small,
                        MUTED,
                        0,
                    );
                });
            });
            EndPaint(hwnd, &ps);
            0
        }
        WM_DRAWITEM if lp != 0 => {
            let draw = &*(lp as *const DRAWITEMSTRUCT);
            let Some((_, _, glyph)) = ITEMS.iter().find(|item| item.0 == draw.CtlID as i32) else {
                return 0;
            };
            let r = draw.rcItem;
            let p = |v| menu.px(v);
            let focus = draw.itemState & ODS_FOCUS != 0 && menu.keyboard;
            let pressed = draw.itemState & ODS_SELECTED != 0;
            let hover = POINTER.get() == draw.hwndItem;
            VISUAL.with_borrow(|state| {
                fill(draw.hDC, &r, PANEL);
                if focus || hover || pressed {
                    rounded(draw.hDC, r, p(12), if pressed { SELECTED } else { CONTROL });
                }
                if focus {
                    rounded(
                        draw.hDC,
                        RECT {
                            left: p(4),
                            top: p(12),
                            right: p(6),
                            bottom: p(26),
                        },
                        p(2),
                        PINK,
                    );
                }
                draw_mark(
                    draw.hDC,
                    21,
                    ROW / 2,
                    15,
                    menu.dpi,
                    glyph,
                    if focus || hover { PINK } else { MUTED },
                );
                text(
                    draw.hDC,
                    &value(draw.hwndItem),
                    RECT {
                        left: p(42),
                        right: r.right - p(12),
                        ..r
                    },
                    state.font,
                    TEXT,
                    0,
                );
            });
            1
        }
        WM_TIMER if wp == FRAME => {
            let (opacity, complete) = menu.opacity();
            if complete {
                KillTimer(hwnd, FRAME);
                if menu.closing {
                    finish(menu);
                    return 0;
                }
            }
            SetLayeredWindowAttributes(hwnd, 0, (opacity * 255.0).round() as u8, LWA_ALPHA);
            let displacement = (f64::from(menu.px(5)) * (1.0 - opacity)).round() as i32;
            SetWindowPos(
                hwnd,
                null_mut(),
                menu.left,
                menu.top - displacement * menu.direction,
                0,
                0,
                SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            0
        }
        WM_ACTIVATE if wp as u16 as u32 == WA_INACTIVE => {
            close(menu, 0, false);
            0
        }
        WM_CANCELMODE | WM_CLOSE => {
            close(menu, 0, true);
            0
        }
        WM_COMMAND if lp != 0 && (wp >> 16) == BN_CLICKED as usize => {
            let id = wp as u16 as i32;
            if ITEMS[..menu.len()].iter().any(|item| item.0 == id) {
                close(menu, id, true);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
