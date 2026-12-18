//! Commit complete navigation frames, never translucent windows over an
//! incompletely repainted set of native child controls.
use super::*;

pub(in crate::ui) const TIMER: usize = 6;
const MAX_PIXELS: i64 = 9_000_000;
const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("Kumori.PageTransition");

pub(super) struct Snapshot {
    pub(super) dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    pub(super) size: SIZE,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

/// Reuse the lyric sheet's monitor-aware one-shot clock. Skip missed frames
/// instead of creating a timer-message backlog; give large GDI canvases a
/// conservative 120Hz budget without capping the separate lyric sheet.
pub(super) struct SceneClock {
    timer: Option<lyrics_transition::FrameTimer>,
    interval: Duration,
    epoch: Instant,
}

impl SceneClock {
    pub(super) unsafe fn new(owner: HWND, size: SIZE) -> Self {
        let interval = lyrics_transition::display_interval(owner);
        let budget = if i64::from(size.cx) * i64::from(size.cy) > 2_500_000 {
            interval.max(Duration::from_nanos(8_333_334))
        } else {
            interval
        };
        Self {
            timer: lyrics_transition::FrameTimer::new(),
            interval: budget,
            epoch: Instant::now(),
        }
    }

    pub(super) fn handle(&self) -> Option<HANDLE> {
        self.timer.as_ref().map(|timer| timer.0)
    }

    pub(super) unsafe fn arm(&mut self, owner: HWND, fallback_id: usize) -> bool {
        let now = self.epoch.elapsed().as_nanos();
        let cadence = self.interval.as_nanos().max(1);
        let next = (now / cadence + 1) * cadence - now;
        if self
            .timer
            .as_ref()
            .is_some_and(|timer| timer.arm(Duration::from_nanos(next as u64)))
        {
            return true;
        }
        self.timer = None;
        SetTimer(owner, fallback_id, 12, None) != 0
    }
}

pub(super) fn timer_handle() -> Option<HANDLE> {
    LAYER.with_borrow(|slot| slot.as_ref().and_then(|layer| layer.clock.handle()))
}

struct Layer {
    owner: HWND,
    window: HWND,
    origin: POINT,
    bounds: RECT,
    before: Snapshot,
    after: Option<Snapshot>,
    canvas: Snapshot,
    hold_until: Option<Instant>,
    started: Option<Instant>,
    frame: u8,
    refresh: bool,
    clock: SceneClock,
}

thread_local! {
    static LAYER: RefCell<Option<Layer>> = const { RefCell::new(None) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

pub(in crate::ui) fn running(owner: HWND) -> bool {
    LAYER.with_borrow(|slot| slot.as_ref().is_some_and(|l| l.owner == owner))
}

pub(in crate::ui) fn hold_for_content(owner: HWND) {
    LAYER.with_borrow_mut(|slot| {
        if let Some(layer) = slot
            .as_mut()
            .filter(|l| l.owner == owner && l.started.is_none())
        {
            layer.hold_until = Some(Instant::now() + Duration::from_millis(165));
        }
    });
}

pub(in crate::ui) fn content_ready(owner: HWND) {
    LAYER.with_borrow_mut(|slot| {
        if let Some(layer) = slot.as_mut().filter(|l| l.owner == owner) {
            layer.hold_until = None;
            layer.refresh = layer.after.is_some();
        }
    });
}

pub(super) unsafe fn eligible(owner: HWND) -> bool {
    let foreground = GetForegroundWindow();
    client_motion_enabled()
        && IsWindowVisible(owner) != 0
        && IsIconic(owner) == 0
        && (foreground == owner
            || GetActiveWindow() == owner
            || (!foreground.is_null() && GetAncestor(foreground, GA_ROOTOWNER) == owner))
}

pub(super) unsafe fn body_bounds(owner: HWND, whole_client: bool) -> Option<RECT> {
    let (dpi, geometry) = VISUAL.with_borrow(|state| (state.dpi, state.layout));
    let mut bounds = RECT::default();
    if GetClientRect(owner, &mut bounds) == 0 {
        return None;
    }
    if !whole_client {
        bounds.left = (geometry.main - 18).max(0) * dpi / 96;
        bounds.top = 56 * dpi / 96;
        bounds.bottom = bounds.bottom.min((geometry.footer - 9) * dpi / 96);
    }
    let width = bounds.right - bounds.left;
    let height = bounds.bottom - bounds.top;
    (width > 0 && height > 0 && i64::from(width) * i64::from(height) <= MAX_PIXELS)
        .then_some(bounds)
}

pub(super) fn bounds_size(bounds: RECT) -> SIZE {
    SIZE {
        cx: bounds.right - bounds.left,
        cy: bounds.bottom - bounds.top,
    }
}

pub(super) unsafe fn present_live(owner: HWND, bounds: RECT) {
    if IsWindowVisible(owner) != 0 && IsIconic(owner) == 0 {
        RedrawWindow(
            owner,
            &bounds,
            null_mut(),
            RDW_INVALIDATE | RDW_NOERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
        );
    }
}

unsafe fn retire(layer: Layer) {
    KillTimer(layer.owner, TIMER);
    present_live(layer.owner, layer.bounds);
    DestroyWindow(layer.window);
}

pub(in crate::ui) unsafe fn cancel(owner: HWND) {
    let layer = LAYER.with_borrow_mut(|slot| {
        if slot.as_ref().is_some_and(|l| l.owner == owner) {
            slot.take()
        } else {
            None
        }
    });
    if let Some(layer) = layer {
        retire(layer);
    }
}

pub(in crate::ui) unsafe fn cancel_on_input(owner: HWND, message: u32) {
    if matches!(
        message,
        WM_KEYDOWN
            | WM_SYSKEYDOWN
            | WM_LBUTTONDOWN
            | WM_LBUTTONDBLCLK
            | WM_RBUTTONDOWN
            | WM_RBUTTONDBLCLK
            | WM_MBUTTONDOWN
            | WM_XBUTTONDOWN
            | WM_POINTERDOWN
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
            | WM_NCLBUTTONDOWN
            | WM_NCRBUTTONDOWN
            | WM_APPCOMMAND
    ) {
        cancel(owner);
        lyrics_transition::cancel(owner);
    }
}

pub(super) unsafe fn buffer(owner: HWND, size: SIZE) -> Option<Snapshot> {
    let reference = GetDC(owner); // Only for bitmap compatibility; no screen pixels are read.
    if reference.is_null() {
        return None;
    }
    let dc = CreateCompatibleDC(reference);
    let bitmap = CreateCompatibleBitmap(reference, size.cx, size.cy);
    ReleaseDC(owner, reference);
    if dc.is_null() || bitmap.is_null() {
        if !dc.is_null() {
            DeleteDC(dc);
        }
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        return None;
    }
    let old = SelectObject(dc, bitmap);
    if old.is_null() {
        DeleteObject(bitmap);
        DeleteDC(dc);
        return None;
    }
    Some(Snapshot {
        dc,
        bitmap,
        old,
        size,
    })
}

pub(super) unsafe fn snapshot(owner: HWND, bounds: RECT) -> Option<Snapshot> {
    let frame = buffer(owner, bounds_size(bounds))?;
    let dc = frame.dc;
    SetViewportOrgEx(dc, -bounds.left, -bounds.top, null_mut());
    IntersectClipRect(dc, bounds.left, bounds.top, bounds.right, bounds.bottom);
    paint_to(dc, bounds, false);

    paint_children(owner, dc, bounds);
    SetViewportOrgEx(dc, 0, 0, null_mut());
    Some(frame)
}

pub(super) unsafe fn paint_children(owner: HWND, dc: HDC, bounds: RECT) {
    // Paint children bottom-to-top into the same surface. This also captures
    // standard list controls and masked edit fields without moving or hiding them.
    let mut child = GetWindow(owner, GW_CHILD);
    if !child.is_null() {
        child = GetWindow(child, GW_HWNDLAST);
    }
    while !child.is_null() {
        let previous = GetWindow(child, GW_HWNDPREV);
        let mut rect = RECT::default();
        if IsWindowVisible(child) != 0 && GetWindowRect(child, &mut rect) != 0 {
            MapWindowPoints(
                null_mut(),
                owner,
                (&mut rect as *mut RECT).cast::<POINT>(),
                2,
            );
            if rect.left < bounds.right
                && rect.right > bounds.left
                && rect.top < bounds.bottom
                && rect.bottom > bounds.top
            {
                let saved = SaveDC(dc);
                if saved != 0 {
                    SetViewportOrgEx(
                        dc,
                        rect.left - bounds.left,
                        rect.top - bounds.top,
                        null_mut(),
                    );
                    IntersectClipRect(dc, 0, 0, rect.right - rect.left, rect.bottom - rect.top);
                    SendMessageW(
                        child,
                        WM_PRINT,
                        dc as WPARAM,
                        (PRF_CLIENT | PRF_NONCLIENT | PRF_ERASEBKGND | PRF_CHECKVISIBLE) as LPARAM,
                    );
                    RestoreDC(dc, saved);
                }
            }
        }
        child = previous;
    }
}

// The complete RGB result is opaque; no part of an incomplete destination
// HWND can leak through the transition window.
pub(super) unsafe fn upload(hwnd: HWND, image: &Snapshot, origin: POINT) -> bool {
    UpdateLayeredWindow(
        hwnd,
        null_mut(),
        &origin,
        &image.size,
        image.dc,
        &POINT::default(),
        0,
        null(),
        ULW_OPAQUE,
    ) != 0
}

pub(super) unsafe fn compose(
    canvas: &Snapshot,
    before: &Snapshot,
    after: &Snapshot,
    opacity: u8,
) -> bool {
    let size = canvas.size;
    BitBlt(
        canvas.dc,
        0,
        0,
        size.cx,
        size.cy,
        if opacity == 255 { before.dc } else { after.dc },
        0,
        0,
        SRCCOPY,
    ) != 0
        && (opacity == 0
            || opacity == 255
            || AlphaBlend(
                canvas.dc,
                0,
                0,
                size.cx,
                size.cy,
                before.dc,
                0,
                0,
                size.cx,
                size.cy,
                BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: opacity,
                    AlphaFormat: 0,
                },
            ) != 0)
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub(super) unsafe fn new_window(owner: HWND, origin: POINT, size: SIZE) -> HWND {
    let instance = GetModuleHandleW(null());
    if !REGISTERED.get() {
        let class = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(procedure),
            lpszClassName: CLASS,
            ..zeroed()
        };
        if RegisterClassW(&class) == 0 {
            // A second test/UI thread may have registered the same class.
            let mut existing = WNDCLASSW::default();
            if GetClassInfoW(instance, CLASS, &mut existing) == 0 {
                return null_mut();
            }
        }
        REGISTERED.set(true);
    }

    CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
        CLASS,
        null(),
        WS_POPUP,
        origin.x,
        origin.y,
        size.cx,
        size.cy,
        owner,
        null_mut(),
        instance,
        null(),
    )
}

pub(super) unsafe fn begin(owner: HWND, whole_client: bool) {
    if cover_transition::running(owner)
        || !eligible(owner)
        || LAYER.with_borrow(|slot| {
            slot.as_ref()
                .is_some_and(|layer| layer.owner == owner && layer.started.is_none())
        })
    {
        return;
    }
    cancel(owner);
    let Some(bounds) = body_bounds(owner, whole_client) else {
        return;
    };
    let Some(before) = snapshot(owner, bounds) else {
        return;
    };
    let Some(canvas) = buffer(owner, before.size) else {
        return;
    };
    let mut origin = POINT {
        x: bounds.left,
        y: bounds.top,
    };
    if ClientToScreen(owner, &mut origin) == 0 {
        return;
    }
    let window = new_window(owner, origin, before.size);
    if window.is_null() {
        return;
    }
    let mut clock = SceneClock::new(owner, before.size);
    if !upload(window, &before, origin)
        || !clock.arm(owner, TIMER)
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
        KillTimer(owner, TIMER);
        DestroyWindow(window);
        return;
    }
    LAYER.replace(Some(Layer {
        owner,
        window,
        origin,
        bounds,
        before,
        after: None,
        canvas,
        hold_until: None,
        started: None,
        frame: 255,
        refresh: false,
        clock,
    }));
}

pub(in crate::ui) unsafe fn tick(owner: HWND) {
    if !running(owner) {
        return;
    }
    let Some(mut layer) = LAYER.with_borrow_mut(Option::take) else {
        return;
    };
    if IsWindowVisible(owner) == 0 || IsIconic(owner) != 0 || !client_motion_enabled() {
        retire(layer);
        return;
    }
    if layer.hold_until.is_some_and(|until| Instant::now() < until) {
        if layer.clock.arm(owner, TIMER) {
            LAYER.replace(Some(layer));
        } else {
            retire(layer);
        }
        return;
    }
    let mut updated = false;
    if layer.after.is_none() || layer.refresh {
        let after = snapshot(owner, layer.bounds);
        if let Some(after) = after {
            layer.after = Some(after);
            layer.refresh = false;
            updated = true;
        } else if layer.after.is_none() {
            retire(layer);
            return;
        }
    }
    let started = *layer.started.get_or_insert_with(Instant::now);
    let opacity = visual_metrics::page_opacity(started.elapsed());
    if (opacity != layer.frame || (updated && layer.frame != 255))
        && !layer.after.as_ref().is_some_and(|after| {
            compose(&layer.canvas, &layer.before, after, opacity)
                && upload(layer.window, &layer.canvas, layer.origin)
        })
    {
        retire(layer);
        return;
    }
    if opacity == 0 || !layer.clock.arm(owner, TIMER) {
        retire(layer);
    } else {
        layer.frame = opacity;
        LAYER.replace(Some(layer));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_composition_never_exposes_an_unpainted_background() {
        unsafe {
            let size = SIZE { cx: 12, cy: 8 };
            let before = buffer(null_mut(), size).expect("old page bitmap");
            let after = buffer(null_mut(), size).expect("new page bitmap");
            let canvas = buffer(null_mut(), size).expect("reusable frame");
            let full = RECT {
                left: 0,
                top: 0,
                right: size.cx,
                bottom: size.cy,
            };
            fill(before.dc, &full, rgb(128, 24, 48));
            fill(after.dc, &full, rgb(48, 88, 96));
            for (alpha, expected) in [(255, [128, 24, 48]), (128, [88, 56, 72]), (0, [48, 88, 96])]
            {
                assert!(compose(&canvas, &before, &after, alpha));
                let color = GetPixel(canvas.dc, 8, 6);
                for (i, goal) in expected.into_iter().enumerate() {
                    assert!(((color >> (8 * i) & 255) as i32 - goal).abs() <= 1);
                }
            }
        }
    }

    #[test]
    fn first_layer_pixels_upload_while_hidden_at_the_capture_origin() {
        unsafe {
            let origin = POINT {
                x: -28720,
                y: -28900,
            };
            let owner = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                windows_sys::w!("STATIC"),
                null(),
                WS_POPUP,
                origin.x - 11,
                origin.y - 24,
                120,
                120,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!owner.is_null());
            let image = snapshot(
                owner,
                RECT {
                    left: 11,
                    top: 24,
                    right: 90,
                    bottom: 90,
                },
            )
            .expect("create the outgoing client bitmap");
            let layer = new_window(owner, origin, image.size);
            assert!(!layer.is_null());
            let alpha = visual_metrics::page_opacity(Duration::ZERO);
            assert_eq!(alpha, 255);
            let initial = upload(layer, &image, origin);
            let hidden = IsWindowVisible(layer) == 0;
            let hit_test = SendMessageW(layer, WM_NCHITTEST, 0, 0);
            let activate = SendMessageW(layer, WM_MOUSEACTIVATE, owner as WPARAM, 0);
            let mut first = RECT::default();
            assert_ne!(GetWindowRect(layer, &mut first), 0);
            let faded = upload(layer, &image, origin);
            let mut next = RECT::default();
            assert_ne!(GetWindowRect(layer, &mut next), 0);
            DestroyWindow(layer);
            DestroyWindow(owner);
            assert!(initial && hidden && faded);
            assert_eq!(hit_test, HTTRANSPARENT as LRESULT);
            assert_eq!(activate, MA_NOACTIVATE as LRESULT);
            assert_eq!((first.left, first.top), (origin.x, origin.y));
            assert_eq!((next.left, next.top), (origin.x, origin.y));
            assert_eq!((next.right - next.left, next.bottom - next.top), (79, 66));
        }
    }

    #[test]
    fn snapshot_keeps_child_inside_cropped_content_coordinates() {
        // Hidden from the screen, but with real Win32 child painting, DC clipping
        // and device-pixel readback. No desktop screenshot or player launch.
        unsafe extern "system" fn red_square(
            hwnd: HWND,
            msg: u32,
            wp: WPARAM,
            lp: LPARAM,
        ) -> LRESULT {
            if msg == WM_PRINT {
                let mut client = RECT::default();
                GetClientRect(hwnd, &mut client);
                fill(wp as HDC, &client, rgb(123, 12, 48));
                return 0;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }

        unsafe {
            let name = windows_sys::w!("Kumori.TransitionSnapshotTest");
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                hInstance: instance,
                lpfnWndProc: Some(red_square),
                lpszClassName: name,
                ..zeroed()
            };
            assert_ne!(RegisterClassW(&class), 0);
            let owner = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                windows_sys::w!("STATIC"),
                null(),
                WS_POPUP | WS_CLIPCHILDREN,
                -29000,
                -29000,
                120,
                120,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            assert!(!owner.is_null());
            let child = CreateWindowExW(
                0,
                name,
                null(),
                WS_CHILD | WS_VISIBLE,
                21,
                31,
                28,
                19,
                owner,
                null_mut(),
                instance,
                null(),
            );
            assert!(!child.is_null());
            ShowWindow(owner, SW_SHOWNA);
            let bounds = RECT {
                left: 11,
                top: 24,
                right: 90,
                bottom: 90,
            };
            let frame = snapshot(owner, bounds).expect("create offscreen transition surface");
            let actual = [
                GetPixel(frame.dc, 9, 7),
                GetPixel(frame.dc, 10, 7),
                GetPixel(frame.dc, 37, 25),
                GetPixel(frame.dc, 38, 25),
                GetPixel(frame.dc, 20, 26),
            ];
            DestroyWindow(owner);
            UnregisterClassW(name, instance);
            // GDI stores resolved COLORREFs, not a palette-role tag.
            // Keep the pixel checks on both sides and one row below the crop.
            let canvas = themed(BG);
            let child = rgb(123, 12, 48);
            assert_ne!(canvas, child);
            assert_eq!(actual, [canvas, child, child, canvas, canvas]);
        }
    }
}
