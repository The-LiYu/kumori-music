use super::*;

pub(super) const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("Qingyin.SeekBar");
const MAX: i32 = 10_000;

#[derive(Default)]
struct SeekBar {
    units: i32,
    dragging: bool,
    hover: bool,
}

thread_local! {
    static SEEK_BAR: RefCell<SeekBar> = RefCell::new(SeekBar::default());
}

pub(super) unsafe fn register(instance: HINSTANCE) {
    let class = WNDCLASSW {
        hInstance: instance,
        lpszClassName: CLASS,
        lpfnWndProc: Some(window_proc),
        hCursor: LoadCursorW(null_mut(), IDC_HAND),
        ..zeroed()
    };
    RegisterClassW(&class);
}

fn rail(client: RECT, dpi: i32) -> (i32, i32) {
    let padding = 6 * dpi / 96;
    let left = client.left + padding;
    (left, (client.right - padding - 1).max(left + 1))
}

fn units_at(x: i32, left: i32, right: i32) -> i32 {
    let length = i64::from(right - left);
    let offset = i64::from(x.clamp(left, right) - left);
    ((offset * i64::from(MAX) + length / 2) / length) as i32
}

fn thumb_at(units: i32, left: i32, right: i32) -> i32 {
    left + ((i64::from(right - left) * i64::from(units) + i64::from(MAX / 2)) / i64::from(MAX))
        as i32
}

unsafe fn set_units(hwnd: HWND, units: i32, redraw: bool) -> bool {
    let units = units.clamp(0, MAX);
    let changed = SEEK_BAR.with_borrow_mut(|bar| {
        if bar.units == units {
            return false;
        }
        bar.units = units;
        true
    });
    if changed && redraw {
        InvalidateRect(hwnd, null(), 0);
    }
    changed
}

unsafe fn set_pointer(hwnd: HWND, lp: LPARAM) -> bool {
    let dpi = VISUAL.with_borrow(|state| state.dpi);
    let mut client = RECT::default();
    GetClientRect(hwnd, &mut client);
    let (left, right) = rail(client, dpi);
    set_units(hwnd, units_at(lp as u16 as i16 as i32, left, right), true)
}

unsafe fn notify_parent(hwnd: HWND, code: u32) {
    SendMessageW(GetParent(hwnd), WM_HSCROLL, code as WPARAM, hwnd as LPARAM);
}

unsafe fn stop_drag(hwnd: HWND, code: u32) {
    if !SEEK_BAR.with_borrow_mut(|bar| std::mem::take(&mut bar.dragging)) {
        return;
    }
    if GetCapture() == hwnd {
        ReleaseCapture();
    }
    InvalidateRect(hwnd, null(), 0);
    notify_parent(hwnd, code);
}

unsafe fn paint(hwnd: HWND, hdc: HDC, dirty: RECT) {
    let mut client = RECT::default();
    GetClientRect(hwnd, &mut client);
    let (units, dragging, hover) = SEEK_BAR.with_borrow(|bar| (bar.units, bar.dragging, bar.hover));
    let (dpi, lyrics, surface) =
        VISUAL.with_borrow(|state| (state.dpi, state.layout.lyrics, lyrics_base(state)));
    let p = |n| n * dpi / 96;
    let (left, right) = rail(client, dpi);
    let center = (client.top + client.bottom) / 2;
    let track = RECT {
        left,
        right: right + 1,
        top: center - p(2),
        bottom: center + p(3),
    };
    let enabled = IsWindowEnabled(hwnd) != 0;
    let primary = if lyrics { rgb(218, 214, 222) } else { ACCENT };
    buffer_paint(hdc, dirty, |hdc| {
        if lyrics {
            fill(hdc, &client, surface);
            VISUAL.with_borrow(|state| frost_canvas::paint_control(hdc, state, hwnd, &dirty));
        } else {
            fill(
                hdc,
                &RECT {
                    bottom: center,
                    ..client
                },
                BG,
            );
            fill(
                hdc,
                &RECT {
                    top: center,
                    ..client
                },
                PANEL,
            );
        }
        rounded(
            hdc,
            track,
            p(6),
            if lyrics {
                surface + rgb(33, 33, 33)
            } else {
                BORDER
            },
        );
        if !enabled {
            return;
        }
        let thumb = thumb_at(units, left, right);
        if units > 0 {
            let saved = SaveDC(hdc);
            IntersectClipRect(hdc, track.left, track.top, thumb + 1, track.bottom);
            rounded(hdc, track, p(6), primary);
            RestoreDC(hdc, saved);
        }
        if hover || dragging || GetFocus() == hwnd {
            let radius = p(4).max(3);
            circle(
                hdc,
                thumb - radius,
                center - radius,
                radius * 2 + 1,
                primary,
            );
        }
    });
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match message {
        TBM_GETPOS => return SEEK_BAR.with_borrow(|bar| bar.units as LRESULT),
        TBM_SETPOS => {
            set_units(hwnd, lp.clamp(0, MAX as LPARAM) as i32, wp != 0);
            return 0;
        }
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            paint(hwnd, hdc, ps.rcPaint);
            EndPaint(hwnd, &ps);
            return 0;
        }
        WM_PRINTCLIENT => {
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client);
            paint(hwnd, wp as HDC, client);
            return 0;
        }
        WM_GETDLGCODE => return DLGC_WANTARROWS as LRESULT,
        WM_SETFOCUS | WM_KILLFOCUS | WM_ENABLE => {
            InvalidateRect(hwnd, null(), 0);
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK if IsWindowEnabled(hwnd) != 0 => {
            SetFocus(hwnd);
            SetCapture(hwnd);
            SEEK_BAR.with_borrow_mut(|bar| bar.dragging = true);
            set_pointer(hwnd, lp);
            InvalidateRect(hwnd, null(), 0);
            notify_parent(hwnd, TB_THUMBTRACK);
            return 0;
        }
        WM_MOUSEMOVE if IsWindowEnabled(hwnd) != 0 => {
            if SEEK_BAR.with_borrow_mut(|bar| !std::mem::replace(&mut bar.hover, true)) {
                let mut event = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    ..zeroed()
                };
                TrackMouseEvent(&mut event);
                InvalidateRect(hwnd, null(), 0);
            }
            if SEEK_BAR.with_borrow(|bar| bar.dragging) && set_pointer(hwnd, lp) {
                notify_parent(hwnd, TB_THUMBTRACK);
            }
            return 0;
        }
        WM_MOUSELEAVE => {
            SEEK_BAR.with_borrow_mut(|bar| bar.hover = false);
            InvalidateRect(hwnd, null(), 0);
            return 0;
        }
        WM_LBUTTONUP if SEEK_BAR.with_borrow(|bar| bar.dragging) => {
            set_pointer(hwnd, lp);
            stop_drag(hwnd, TB_ENDTRACK);
            return 0;
        }
        WM_CAPTURECHANGED | WM_CANCELMODE => stop_drag(hwnd, SEEK_CANCEL),
        WM_KEYDOWN if IsWindowEnabled(hwnd) != 0 => {
            let current = SEEK_BAR.with_borrow(|bar| bar.units);
            let destination = match wp as u16 {
                VK_LEFT | VK_DOWN => current - 100,
                VK_RIGHT | VK_UP => current + 100,
                VK_PRIOR => current + 1000,
                VK_NEXT => current - 1000,
                VK_HOME => 0,
                VK_END => MAX,
                _ => return DefWindowProcW(hwnd, message, wp, lp),
            };
            set_units(hwnd, destination, true);
            notify_parent(hwnd, TB_ENDTRACK);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, message, wp, lp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendered_thumb_and_mouse_use_the_same_range() {
        for (left, right) in [(6, 530), (9, 1750), (12, 2409)] {
            assert_eq!(units_at(left - 20, left, right), 0);
            assert_eq!(units_at(right + 20, left, right), MAX);
            for x in left..=right {
                let rendered = thumb_at(units_at(x, left, right), left, right);
                assert_eq!(rendered, x);
            }
        }
    }
}
