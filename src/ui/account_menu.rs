//! Themed non-blocking Win32 dropdowns for the avatar, library and detail pages.
//! Its rows remain real buttons for tab focus and assistive technology.
use super::*;

const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("KumoriThemedMenu");
const FRAME: usize = 1;
const ROW: i32 = 38;
const HEADER: i32 = 36;
const PAD: i32 = 8;
const SEPARATOR: i32 = 8;

#[derive(Clone, Copy)]
pub(super) struct Item {
    pub id: i32,
    pub label: &'static str,
    pub glyph: &'static str,
    pub divider: bool,
    pub checked: bool,
    pub enabled: bool,
}

impl Item {
    pub fn new(id: i32, label: &'static str, glyph: &'static str) -> Self {
        Self {
            id,
            label,
            glyph,
            divider: false,
            checked: false,
            enabled: true,
        }
    }
}

#[derive(Default)]
struct Contents {
    title: &'static str,
    items: Vec<Item>,
}

#[derive(Clone, Copy)]
struct Popup {
    hwnd: HWND,
    owner: HWND,
    anchor: HWND,
    dpi: i32,
    left: i32,
    top: i32,
    direction: i32,
    row_height: i32,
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

    fn opacity(self) -> (f64, bool) {
        let target = if self.closing { 0.0 } else { 1.0 };
        let duration = Duration::from_secs_f64(
            if self.closing { 0.15 } else { 0.23 } * (target - self.from).abs(),
        );
        let time = self.started.elapsed();
        if !self.motion || time >= duration {
            return (target, true);
        }
        (
            self.from + (target - self.from) * visual_metrics::spring(time, duration),
            false,
        )
    }
}

thread_local! {
    static POPUP: Cell<Option<Popup>> = const { Cell::new(None) };
    static CONTENTS: RefCell<Contents> = RefCell::new(Contents::default());
}

fn popup(hwnd: HWND) -> Option<Popup> {
    POPUP.get().filter(|menu| menu.hwnd == hwnd)
}

pub(super) unsafe fn open_profile(owner: HWND, anchor: HWND, connected: bool) {
    let mut items = vec![
        Item::new(SETTINGS, "设置", "\u{e713}"),
        Item::new(
            ACCOUNT,
            if connected {
                "网易云账号"
            } else {
                "登录"
            },
            "\u{e77b}",
        ),
    ];
    if connected {
        items.push(Item::new(AUTH_LOGOUT, "退出登录", "\u{f3b1}"));
    }
    open(owner, anchor, "账号与设置", 206, items);
}

pub(super) unsafe fn open(
    owner: HWND,
    anchor: HWND,
    title: &'static str,
    width: i32,
    items: Vec<Item>,
) {
    if items.is_empty() {
        return;
    }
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
    let mut w = p(width);
    let non_rows =
        p(HEADER + PAD) + items.iter().filter(|item| item.divider).count() as i32 * p(SEPARATOR);
    let rows = items.len() as i32;
    let mut row_height = p(ROW);
    let monitor = MonitorFromWindow(anchor, MONITOR_DEFAULTTONEAREST);
    let mut monitor_info: MONITORINFO = zeroed();
    monitor_info.cbSize = size_of::<MONITORINFO>() as u32;
    let mut top = bounds.bottom + p(7);
    let mut direction = 1;
    if GetMonitorInfoW(monitor, &mut monitor_info) != 0 {
        let area = monitor_info.rcWork;
        w = w.min(area.right - area.left);
        row_height = row_height.min(((area.bottom - area.top - non_rows - p(8)) / rows).max(12));
    }
    let h = row_height * rows + non_rows;
    let mut left = bounds.right - w;
    let area = monitor_info.rcWork;
    if area.right > area.left {
        left = left.clamp(area.left, (area.right - w).max(area.left));
        if top + h > area.bottom && bounds.top - p(7) - h >= area.top {
            top = bounds.top - p(7) - h;
            direction = -1;
        }
        top = top.clamp(
            area.top + p(4),
            (area.bottom - h - p(4)).max(area.top + p(4)),
        );
    }
    let motion = client_motion_enabled();
    let start_y = if motion { top - direction * p(8) } else { top };
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_LAYERED,
        CLASS,
        wide(title).as_ptr(),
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
        row_height,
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

    let first = items.iter().find(|item| item.enabled).map(|item| item.id);
    CONTENTS.with_borrow_mut(|contents| {
        contents.title = title;
        contents.items.clone_from(&items);
    });
    let mut y = p(HEADER);
    for item in &items {
        if item.divider {
            y += p(SEPARATOR);
        }
        let button = CreateWindowExW(
            0,
            windows_sys::w!("BUTTON"),
            wide(item.label).as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32,
            p(PAD),
            y,
            w - 2 * p(PAD),
            row_height,
            hwnd,
            item.id as HMENU,
            instance,
            null(),
        );
        if button.is_null() {
            DestroyWindow(hwnd);
            return;
        }
        EnableWindow(button, item.enabled as i32);
        SetWindowSubclass(button, Some(button_proc), 1, 0);
        y += row_height;
    }

    // Keep even the reduced-motion path transparent until every real child
    // button has painted into the redirection surface.
    if SetLayeredWindowAttributes(hwnd, 0, 0, LWA_ALPHA) == 0 {
        DestroyWindow(hwnd);
        return;
    }
    ShowWindow(hwnd, SW_SHOW);
    if let Some(id) = first {
        SetFocus(GetDlgItem(hwnd, id));
    }
    RedrawWindow(
        hwnd,
        null(),
        null_mut(),
        RDW_INVALIDATE | RDW_NOERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
    );
    let menu = Popup {
        started: Instant::now(),
        ..menu
    };
    POPUP.set(Some(menu));
    if !menu.motion || SetTimer(hwnd, FRAME, 12, None) == 0 {
        paint_frame(menu, 1.0);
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
    if !menu.motion || from < 0.05 || SetTimer(menu.hwnd, FRAME, 12, None) == 0 {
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

fn item(id: i32) -> Option<Item> {
    CONTENTS.with_borrow(|contents| contents.items.iter().find(|item| item.id == id).copied())
}

fn enabled(id: i32) -> bool {
    item(id).is_some_and(|item| item.enabled)
}

fn next_item(selected: i32, key: u16, shift: bool) -> Option<i32> {
    CONTENTS.with_borrow(|contents| {
        let items: Vec<_> = contents
            .items
            .iter()
            .filter(|item| item.enabled)
            .map(|item| item.id)
            .collect();
        if items.is_empty() {
            return None;
        }
        let current = items.iter().position(|id| *id == selected);
        let first = match key {
            VK_END | VK_UP => false,
            VK_TAB => !shift,
            _ => true,
        };
        let next = match (key, current) {
            (VK_HOME, _) => 0,
            (VK_END, _) => items.len() - 1,
            (_, None) => {
                if first {
                    0
                } else {
                    items.len() - 1
                }
            }
            (_, Some(index)) if first => (index + 1) % items.len(),
            (_, Some(index)) => (index + items.len() - 1) % items.len(),
        };
        Some(items[next])
    })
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
            if enabled(id) {
                close(menu, id, true);
            }
        }
        VK_UP | VK_DOWN | VK_TAB | VK_HOME | VK_END => {
            menu.keyboard = true;
            POPUP.set(Some(menu));
            let id = GetDlgCtrlID(GetFocus());
            if let Some(id) = next_item(id, message.wParam as u16, GetKeyState(VK_SHIFT as i32) < 0)
            {
                SetFocus(GetDlgItem(menu.hwnd, id));
                InvalidateRect(GetFocus(), null(), 0);
            }
        }
        _ => return false,
    }
    true
}

pub(in crate::ui) unsafe fn settle_motion() {
    let Some(mut menu) = POPUP.get() else {
        return;
    };
    KillTimer(menu.hwnd, FRAME);
    if menu.closing {
        finish(menu);
    } else {
        menu.motion = false;
        POPUP.set(Some(menu));
        paint_frame(menu, 1.0);
    }
}

unsafe fn paint_frame(menu: Popup, opacity: f64) {
    SetLayeredWindowAttributes(menu.hwnd, 0, (opacity * 255.0).round() as u8, LWA_ALPHA);
    let displacement = (f64::from(menu.px(8)) * (1.0 - opacity)).round() as i32;
    SetWindowPos(
        menu.hwnd,
        null_mut(),
        menu.left,
        menu.top - displacement * menu.direction,
        0,
        0,
        SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE,
    );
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
            CONTENTS.with_borrow_mut(|contents| *contents = Contents::default());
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
                rounded(dc, inner, p(19), MENU_SURFACE);
                VISUAL.with_borrow(|state| {
                    text(
                        dc,
                        CONTENTS.with_borrow(|contents| contents.title),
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
                CONTENTS.with_borrow(|contents| {
                    let mut y = p(HEADER);
                    for item in &contents.items {
                        if item.divider {
                            let top = y + p(SEPARATOR) / 2;
                            fill(
                                dc,
                                &RECT {
                                    left: p(16),
                                    right: client.right - p(16),
                                    top,
                                    bottom: top + 1,
                                },
                                BORDER,
                            );
                            y += p(SEPARATOR);
                        }
                        y += menu.row_height;
                    }
                });
            });
            EndPaint(hwnd, &ps);
            0
        }
        WM_DRAWITEM if lp != 0 => {
            let draw = &*(lp as *const DRAWITEMSTRUCT);
            let Some(item) = item(draw.CtlID as i32) else {
                return 0;
            };
            let r = draw.rcItem;
            let p = |v| menu.px(v);
            let focus = item.enabled && draw.itemState & ODS_FOCUS != 0 && menu.keyboard;
            let pressed = item.enabled && draw.itemState & ODS_SELECTED != 0;
            let hover = item.enabled && POINTER.get() == draw.hwndItem;
            let mid = (r.bottom - r.top) / 2;
            VISUAL.with_borrow(|state| {
                fill(draw.hDC, &r, MENU_SURFACE);
                if focus || hover || pressed {
                    rounded(draw.hDC, r, p(12), if pressed { SELECTED } else { CONTROL });
                }
                if focus {
                    rounded(
                        draw.hDC,
                        RECT {
                            left: p(4),
                            top: mid - p(6),
                            right: p(6),
                            bottom: mid + p(6),
                        },
                        p(2),
                        PINK,
                    );
                }
                draw_mark(
                    draw.hDC,
                    21,
                    mid * 96 / menu.dpi,
                    15.min((r.bottom - r.top) * 96 / menu.dpi),
                    menu.dpi,
                    if item.checked { "\u{e73e}" } else { item.glyph },
                    if !item.enabled {
                        DISABLED
                    } else if focus || hover || item.checked {
                        PINK
                    } else {
                        MUTED
                    },
                );
                text(
                    draw.hDC,
                    item.label,
                    RECT {
                        left: p(42),
                        right: r.right - p(12),
                        ..r
                    },
                    state.font,
                    if item.enabled { TEXT } else { DISABLED },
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
            paint_frame(menu, opacity);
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
            if enabled(id) {
                close(menu, id, true);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_navigation_skips_disabled_actions_and_keeps_checked_actions() {
        let first = Item::new(410, "第一项", "");
        let mut skipped = Item::new(411, "不可用", "");
        skipped.enabled = false;
        skipped.divider = true;
        let mut last = Item::new(412, "当前项", "");
        last.checked = true;
        CONTENTS.with_borrow_mut(|contents| contents.items = vec![first, skipped, last]);

        assert_eq!(next_item(410, VK_DOWN, false), Some(412));
        assert_eq!(next_item(412, VK_DOWN, false), Some(410));
        assert_eq!(next_item(410, VK_TAB, true), Some(412));
        assert_eq!(next_item(0, VK_UP, false), Some(412));
        assert_eq!(next_item(412, VK_HOME, false), Some(410));
        assert_eq!(next_item(410, VK_END, false), Some(412));
        assert!(!enabled(411));
        assert!(enabled(412));
    }
}
