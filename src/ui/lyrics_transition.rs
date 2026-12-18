//! The actual lyrics layout slides over the ordinary player. Both native
//! layouts are rendered once off-screen, then composited without opacity or
//! repositioning live controls on every tick.
use super::*;
#[path = "lyrics_edge.rs"]
mod lyrics_edge;
use lyrics_edge::Insets;
use page_transition::{Snapshot, snapshot};

use windows_sys::Win32::{
    Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo},
    System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, INFINITE, SetWaitableTimer,
        TIMER_ALL_ACCESS, WaitForMultipleObjects,
    },
};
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
    timer: FrameTimer,
    started: Instant,
    interval: Duration,
    last_edge: i32,
}

struct Sheet {
    owner: HWND,
    window: HWND,
    origin: POINT,
    bounds: RECT,
    inset: Insets,
    before: Snapshot,
    opening: bool,
    motion: Option<Motion>,
}

impl Drop for Sheet {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.window);
        }
    }
}

thread_local! {
    static SHEET: RefCell<Option<Sheet>> = const { RefCell::new(None) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

pub(super) struct FrameTimer(pub(super) HANDLE);

impl FrameTimer {
    pub(super) unsafe fn new() -> Option<Self> {
        let mut timer = CreateWaitableTimerExW(
            null(),
            null(),
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS,
        );
        if timer.is_null() {
            // Older Windows builds may not support the high-resolution flag.
            timer = CreateWaitableTimerExW(null(), null(), 0, TIMER_ALL_ACCESS);
        }
        (!timer.is_null()).then_some(Self(timer))
    }

    pub(super) unsafe fn arm(&self, delay: Duration) -> bool {
        // Positive Win32 values mean wall time. A negative 100ns interval
        // keeps the clock relative and unaffected by wall-clock changes.
        let due = -(delay.as_nanos().div_ceil(100).max(1) as i64);
        SetWaitableTimer(self.0, &due, 0, None, null(), 0) != 0
    }
}

impl Drop for FrameTimer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn frame_interval(monitor_hz: f64, compositor_hz: f64) -> Duration {
    let valid = |hz: f64| (24.0..=480.0).contains(&hz);
    let hz = if valid(compositor_hz)
        && (!valid(monitor_hz) || (monitor_hz - compositor_hz).abs() <= 1.0)
    {
        // Prefer the DWM fractional refresh only when it agrees with this
        // monitor. A secondary 165Hz screen can share a 60Hz desktop clock.
        compositor_hz
    } else if valid(monitor_hz) {
        monitor_hz
    } else {
        60.0
    };
    Duration::from_secs_f64(1.0 / hz)
}

pub(super) unsafe fn display_interval(owner: HWND) -> Duration {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let monitor = MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST);
    let monitor_hz = if GetMonitorInfoW(monitor, &mut info.monitorInfo) != 0 {
        let mut mode = DEVMODEW::default();
        mode.dmSize = size_of::<DEVMODEW>() as u16;
        if EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) != 0 {
            f64::from(mode.dmDisplayFrequency)
        } else {
            0.0
        }
    } else {
        0.0
    };
    let mut timing = DWM_TIMING_INFO {
        cbSize: size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    let compositor_hz = if DwmGetCompositionTimingInfo(null_mut(), &mut timing) >= 0 {
        let rate = timing.rateRefresh;
        f64::from(rate.uiNumerator) / f64::from(rate.uiDenominator)
    } else {
        0.0
    };
    frame_interval(monitor_hz, compositor_hz)
}

fn next_delay(elapsed: Duration, interval: Duration, total: Duration) -> Duration {
    let now = elapsed.as_nanos();
    let period = interval.as_nanos().max(1);
    // One pending wake, not a chain of repeated timer messages. Schedule on
    // an absolute elapsed-time grid so slow draws skip frames instead of
    // creating a backlog or accumulating drift.
    let deadline = ((now / period + 1) * period).min(total.as_nanos());
    Duration::from_nanos(deadline.saturating_sub(now) as u64)
}

pub(super) fn running(owner: HWND) -> bool {
    SHEET.with_borrow(|slot| slot.as_ref().is_some_and(|sheet| sheet.owner == owner))
}

fn active_timer() -> Option<HANDLE> {
    SHEET.with_borrow(|slot| {
        slot.as_ref()
            .and_then(|sheet| sheet.motion.as_ref().map(|motion| motion.timer.0))
    })
}

pub(in crate::ui) unsafe fn next_message(owner: HWND, message: &mut MSG) -> bool {
    let timer_set = || {
        [
            active_timer(),
            page_transition::timer_handle(),
            cover_transition::timer_handle(),
            lyric_follow::timer_handle(),
        ]
    };
    let handlers: [unsafe fn(HWND); 4] = [
        tick,
        page_transition::tick,
        cover_transition::tick,
        lyric_follow::tick,
    ];
    loop {
        let current = timer_set();
        let mut handles = [null_mut(); 4];
        let mut jobs = [0usize; 4];
        let mut count = 0;
        for (i, active) in current.into_iter().enumerate() {
            if let Some(handle) = active {
                handles[count] = handle;
                jobs[count] = i;
                count += 1;
            }
        }
        if count == 0 {
            return GetMessageW(message, null_mut(), 0, 0) > 0;
        }
        // Coalesce overdue graphics work with one ready input/network message.
        // A stream of cover image completions must not starve a signaled
        // display timer; input still gets its turn after each frame.
        let due = WaitForMultipleObjects(count as u32, handles.as_ptr(), 0, 0);
        if due < WAIT_OBJECT_0 + count as u32 {
            handlers[jobs[(due - WAIT_OBJECT_0) as usize]](owner);
            if PeekMessageW(message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                return message.message != WM_QUIT;
            }
            continue;
        }
        if PeekMessageW(message, null_mut(), 0, 0, PM_REMOVE) != 0 {
            return message.message != WM_QUIT;
        }
        // The peek also dispatches sent messages, which may retire a scene
        // or change monitor. Never enter a wait with an obsolete handle.
        if timer_set() != current {
            continue;
        }
        match MsgWaitForMultipleObjectsEx(
            count as u32,
            handles.as_ptr(),
            INFINITE,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        ) {
            WAIT_FAILED => {
                cancel(owner);
                page_transition::cancel(owner);
                cover_transition::cancel(owner);
                lyric_follow::settle(owner);
            }
            result if result < WAIT_OBJECT_0 + count as u32 => {
                handlers[jobs[(result - WAIT_OBJECT_0) as usize]](owner);
            }
            _ => {}
        }
    }
}

fn panel_edge(elapsed: Duration, extent: i32, opening: bool) -> i32 {
    let total = if opening { OPEN } else { CLOSE };
    let t = (elapsed.as_secs_f64() / total.as_secs_f64()).clamp(0.0, 1.0);
    let ease = t * t * (3.0 - 2.0 * t);
    (f64::from(extent) * if opening { 1.0 - ease } else { ease }).round() as i32
}

unsafe fn compose(
    canvas: &Canvas,
    size: SIZE,
    player: HDC,
    lyrics: HDC,
    edge: i32,
    previous: i32,
) -> bool {
    // The canvas starts with the previous complete endpoint. On open, the
    // stationary player region above the sliding sheet is unchanged. On
    // close only restore the newly exposed strip, not the whole background.
    (edge <= previous
        || BitBlt(
            canvas.dc,
            0,
            previous,
            size.cx,
            edge - previous,
            player,
            0,
            previous,
            SRCCOPY,
        ) != 0)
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

/// Copy the exact page as before, then extend its own edge pixels into
/// the measured non-client bands. Never cover a bright/dark seam with a
/// fixed color. Both directions use the same exact visible footprint
/// without changing their original timing or content positions.
unsafe fn padded_snapshot(owner: HWND, bounds: RECT, inset: Insets) -> Option<Snapshot> {
    let live = snapshot(owner, bounds)?;
    if inset == Insets::default() {
        return Some(live);
    }
    let (w, h) = (live.size.cx, live.size.cy);
    let (width, height) = inset.size(w, h);
    if i64::from(width) * i64::from(height) > MAX_PIXELS {
        return None;
    }
    let padded = page_transition::buffer(
        owner,
        SIZE {
            cx: width,
            cy: height,
        },
    )?;
    let dest = padded.dc;
    let (x, y) = (inset.left, inset.top);
    if BitBlt(dest, x, y, w, h, live.dc, 0, 0, SRCCOPY) == 0 {
        return None;
    }
    for (dx, band, sx) in [(0, inset.left, 0), (x + w, inset.right, w - 1)] {
        if band > 0 && StretchBlt(dest, dx, y, band, h, live.dc, sx, 0, 1, h, SRCCOPY) == 0 {
            return None;
        }
    }
    for (dy, band, sy) in [(0, inset.top, y), (y + h, inset.bottom, y + h - 1)] {
        if band > 0 && StretchBlt(dest, 0, dy, width, band, dest, 0, sy, width, 1, SRCCOPY) == 0 {
            return None;
        }
    }
    Some(padded)
}

unsafe fn match_normal_window_clip(owner: HWND, sheet: HWND) {
    if IsZoomed(owner) != 0 {
        return;
    }
    let region = CreateRectRgn(0, 0, 0, 0);
    if !region.is_null() {
        if GetWindowRgn(owner, region) == 0 || SetWindowRgn(sheet, region, 0) == 0 {
            DeleteObject(region);
        }
    }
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
    let mut origin = POINT::default();
    if ClientToScreen(owner, &mut origin) == 0 {
        return false;
    }
    let inset = titlebar::close_motion_outer_rect(owner).map_or(Insets::default(), |window| {
        Insets::for_visible_frame(
            [
                origin.x,
                origin.y,
                origin.x + bounds.right,
                origin.y + bounds.bottom,
            ],
            [window.left, window.top, window.right, window.bottom],
        )
    });
    let Some(before) = padded_snapshot(owner, bounds, inset) else {
        return false;
    };
    origin.x -= inset.left;
    origin.y -= inset.top;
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
    if inset != Insets::default() {
        match_normal_window_clip(owner, window);
    }
    let sheet = Sheet {
        owner,
        window,
        origin,
        bounds,
        inset,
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
    let mut live = RECT::default();
    if GetClientRect(owner, &mut live) == 0
        || live.right != sheet.bounds.right
        || live.bottom != sheet.bounds.bottom
    {
        return;
    }
    let Some(after) = padded_snapshot(owner, sheet.bounds, sheet.inset) else {
        return;
    };
    let Some(canvas) = Canvas::new(after.dc, after.size) else {
        return;
    };
    let size = sheet.before.size;
    if BitBlt(
        canvas.dc,
        0,
        0,
        size.cx,
        size.cy,
        sheet.before.dc,
        0,
        0,
        SRCCOPY,
    ) == 0
    {
        return;
    }
    let Some(timer) = FrameTimer::new() else {
        return;
    };
    let interval = display_interval(owner);
    if !timer.arm(interval) {
        return;
    }
    sheet.motion = Some(Motion {
        canvas,
        after,
        timer,
        started: Instant::now(),
        interval,
        last_edge: if sheet.opening {
            sheet.before.size.cy
        } else {
            0
        },
    });
    SHEET.with(|slot| *slot.borrow_mut() = Some(sheet));
}

unsafe fn tick(owner: HWND) {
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
    let total = if sheet.opening { OPEN } else { CLOSE };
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
        if !compose(&motion.canvas, size, player, lyrics, edge, motion.last_edge)
            || !upload(sheet.window, &sheet.origin, &size, motion.canvas.dc)
        {
            return;
        }
        motion.last_edge = edge;
    }
    if !motion
        .timer
        .arm(next_delay(motion.started.elapsed(), motion.interval, total))
    {
        return;
    }
    SHEET.with(|slot| *slot.borrow_mut() = Some(sheet));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_monitor_keeps_its_refresh_even_when_dwm_reports_the_primary_screen() {
        for hz in [60.0, 90.0, 120.0, 144.0, 165.0, 240.0, 360.0] {
            assert_eq!(frame_interval(hz, 60.0), Duration::from_secs_f64(1.0 / hz));
        }
        assert_eq!(
            frame_interval(60.0, 59.94),
            Duration::from_secs_f64(1.0 / 59.94)
        );
        assert_eq!(
            frame_interval(0.0, 120.0),
            Duration::from_secs_f64(1.0 / 120.0)
        );
        assert_eq!(
            frame_interval(0.0, f64::NAN),
            Duration::from_secs_f64(1.0 / 60.0)
        );
    }

    #[test]
    fn next_frame_skips_missed_slots_and_cannot_wait_past_the_end() {
        for hz in [60.0, 120.0, 144.0, 165.0] {
            let interval = frame_interval(hz, 0.0);
            let now = interval * 10 + interval / 2;
            let delay = next_delay(now, interval, OPEN);
            assert_eq!(now + delay, interval * 11);
            assert_eq!(
                next_delay(OPEN - Duration::from_nanos(10), interval, OPEN),
                Duration::from_nanos(10)
            );
            assert_eq!(next_delay(OPEN + interval, interval, OPEN), Duration::ZERO);
        }
    }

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
