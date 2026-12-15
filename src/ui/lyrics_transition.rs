//! The actual lyrics layout slides over the ordinary player. Both native
//! layouts are rendered once off-screen, then composited without opacity or
//! repositioning live controls on every tick.
use super::*;
use page_transition::{Snapshot, snapshot};

pub(in crate::ui) const TIMER: usize = 8;
const OPEN: Duration = Duration::from_millis(290);
const CLOSE: Duration = Duration::from_millis(240);
const MAX_PIXELS: i64 = 9_000_000;
const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("Kumori.LyricsSheet");

struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Canvas {
    unsafe fn new(reference: HDC, size: SIZE) -> Option<Self> {
        let dc = CreateCompatibleDC(reference);
        if dc.is_null() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..zeroed()
            },
            ..zeroed()
        };
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() {
            DeleteDC(dc);
            return None;
        }
        let previous = SelectObject(dc, bitmap);
        if previous.is_null() {
            DeleteObject(bitmap);
            DeleteDC(dc);
            return None;
        }
        Some(Self {
            dc,
            bitmap,
            previous,
        })
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

struct Motion {
    canvas: Canvas,
    after: Snapshot,
    started: Instant,
    last_edge: i32,
}

struct Sheet {
    owner: HWND,
    window: HWND,
    origin: POINT,
    bounds: RECT,
    before: Snapshot,
    opening: bool,
    motion: Option<Motion>,
}

impl Drop for Sheet {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.owner, TIMER);
            DestroyWindow(self.window);
        }
    }
}

thread_local! {
    static SHEET: RefCell<Option<Sheet>> = const { RefCell::new(None) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

fn panel_edge(elapsed: Duration, extent: i32, opening: bool) -> i32 {
    let total = if opening { OPEN } else { CLOSE };
    let t = (elapsed.as_secs_f64() / total.as_secs_f64()).clamp(0.0, 1.0);
    let ease = t * t * (3.0 - 2.0 * t);
    (f64::from(extent) * if opening { 1.0 - ease } else { ease }).round() as i32
}

unsafe fn compose(canvas: &Canvas, size: SIZE, player: HDC, lyrics: HDC, edge: i32) -> bool {
    // Keep the player stationary. The top row of the lyrics panel translates
    // by `edge`; only its visible portion can enter the client rectangle.
    (edge == 0 || BitBlt(canvas.dc, 0, 0, size.cx, edge, player, 0, 0, SRCCOPY) != 0)
        && (edge == size.cy
            || BitBlt(
                canvas.dc,
                0,
                edge,
                size.cx,
                size.cy - edge,
                lyrics,
                0,
                0,
                SRCCOPY,
            ) != 0)
}

unsafe fn upload(window: HWND, origin: &POINT, size: &SIZE, dc: HDC) -> bool {
    UpdateLayeredWindow(
        window,
        null_mut(),
        origin,
        size,
        dc,
        &POINT::default(),
        0,
        null(),
        ULW_OPAQUE,
    ) != 0
}

unsafe extern "system" fn sheet_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        // The compositor already has the complete opaque frame. Never paint
        // a flash of the popup's background before the first frame appears.
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub(in crate::ui) unsafe fn cancel(owner: HWND) {
    let old = SHEET.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_some_and(|sheet| sheet.owner == owner) {
            slot.take()
        } else {
            None
        }
    });
    drop(old);
}

pub(in crate::ui) unsafe fn begin(owner: HWND, opening: bool) -> bool {
    page_transition::cancel(owner);
    cancel(owner);
    if !client_motion_enabled()
        || GetForegroundWindow() != owner
        || IsWindowVisible(owner) == 0
        || IsIconic(owner) != 0
    {
        return false;
    }
    let mut bounds = RECT::default();
    if GetClientRect(owner, &mut bounds) == 0
        || bounds.right <= 0
        || bounds.bottom <= 0
        || i64::from(bounds.right) * i64::from(bounds.bottom) > MAX_PIXELS
    {
        return false;
    }
    let Some(before) = snapshot(owner, bounds) else {
        return false;
    };
    let instance = GetModuleHandleW(null());
    if !REGISTERED.get() {
        let class = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(sheet_proc),
            lpszClassName: CLASS,
            ..zeroed()
        };
        if RegisterClassW(&class) == 0 {
            return false;
        }
        REGISTERED.set(true);
    }
    let mut origin = POINT::default();
    if ClientToScreen(owner, &mut origin) == 0 {
        return false;
    }
    let window = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
        CLASS,
        null(),
        WS_POPUP,
        origin.x,
        origin.y,
        before.size.cx,
        before.size.cy,
        owner,
        null_mut(),
        instance,
        null(),
    );
    if window.is_null() {
        return false;
    }
    let sheet = Sheet {
        owner,
        window,
        origin,
        bounds,
        before,
        opening,
        motion: None,
    };
    // Freeze the current page before changing any controls. The new page can
    // now take layout/focus beneath this already submitted compositor frame.
    if !upload(window, &origin, &sheet.before.size, sheet.before.dc)
        || SetWindowPos(
            window,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
        ) == 0
    {
        return false;
    }
    SHEET.with(|slot| *slot.borrow_mut() = Some(sheet));
    true
}

pub(in crate::ui) unsafe fn finish(owner: HWND) {
    let Some(mut sheet) = SHEET.with(RefCell::take) else {
        return;
    };
    // Snapshot only after the final layout *and* lyrics text have updated.
    // The standalone owned overlay is not one of the painted child controls.
    if sheet.owner != owner || GetForegroundWindow() != owner {
        return;
    }
    let Some(after) = snapshot(owner, sheet.bounds) else {
        return;
    };
    let Some(canvas) = Canvas::new(after.dc, after.size) else {
        return;
    };
    if SetTimer(owner, TIMER, 16, None) == 0 {
        return;
    }
    sheet.motion = Some(Motion {
        canvas,
        after,
        started: Instant::now(),
        last_edge: if sheet.opening {
            sheet.before.size.cy
        } else {
            0
        },
    });
    SHEET.with(|slot| *slot.borrow_mut() = Some(sheet));
}

pub(in crate::ui) unsafe fn tick(owner: HWND) {
    let Some(mut sheet) = SHEET.with(RefCell::take) else {
        return;
    };
    if sheet.owner != owner
        || GetForegroundWindow() != owner
        || IsWindowVisible(owner) == 0
        || IsIconic(owner) != 0
    {
        return;
    }
    let Some(motion) = &mut sheet.motion else {
        return;
    };
    let size = sheet.before.size;
    let edge = panel_edge(motion.started.elapsed(), size.cy, sheet.opening);
    if edge == if sheet.opening { 0 } else { size.cy } {
        // The live destination is already underneath the overlay, exact-sized
        // and focusable; there is nothing to reposition or repaint on handoff.
        return;
    }
    if edge != motion.last_edge {
        let (player, lyrics) = if sheet.opening {
            (sheet.before.dc, motion.after.dc)
        } else {
            (motion.after.dc, sheet.before.dc)
        };
        if !compose(&motion.canvas, size, player, lyrics, edge)
            || !upload(sheet.window, &sheet.origin, &size, motion.canvas.dc)
        {
            return;
        }
        motion.last_edge = edge;
    }
    SHEET.with(|slot| *slot.borrow_mut() = Some(sheet));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_lyrics_sheet_moves_up_then_down_at_each_scale() {
        for extent in [480, 719, 1042, 1440, 2065] {
            for (opening, duration) in [(true, OPEN), (false, CLOSE)] {
                let mut previous = panel_edge(Duration::ZERO, extent, opening);
                assert_eq!(previous, if opening { extent } else { 0 });
                for step in [1, 16, 34, 89, 156, 197, 239, 269, 700] {
                    let edge = panel_edge(Duration::from_millis(step), extent, opening);
                    assert!((0..=extent).contains(&edge));
                    assert!(if opening {
                        edge <= previous
                    } else {
                        edge >= previous
                    });
                    previous = edge;
                }
                assert_eq!(
                    panel_edge(duration, extent, opening),
                    if opening { 0 } else { extent }
                );
                assert!((panel_edge(duration / 2, extent, opening) - extent / 2).abs() <= 1);
            }
        }
    }
}
