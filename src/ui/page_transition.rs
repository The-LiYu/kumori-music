//! A single outgoing surface cross-fades over the new, already interactive
//! page. Native controls retain their real window handles and input routing.
use super::*;

pub(in crate::ui) const TIMER: usize = 6;
const MAX_PIXELS: i64 = 9_000_000;
const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("Kumori.PageTransition");

struct Snapshot {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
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

#[derive(Clone, Copy)]
struct Layer {
    owner: HWND,
    window: HWND,
    origin: POINT,
    dpi: i32,
    started: Option<Instant>,
    frame: (u8, i32),
}

thread_local! {
    static LAYER: Cell<Option<Layer>> = const { Cell::new(None) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

pub(in crate::ui) unsafe fn cancel(owner: HWND) {
    if let Some(layer) = LAYER.get().filter(|layer| layer.owner == owner) {
        LAYER.set(None);
        KillTimer(owner, TIMER);
        DestroyWindow(layer.window);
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
    }
}

unsafe fn snapshot(owner: HWND, bounds: RECT) -> Option<Snapshot> {
    let reference = GetDC(owner); // Only for bitmap compatibility; no screen pixels are read.
    if reference.is_null() {
        return None;
    }
    let dc = CreateCompatibleDC(reference);
    let bitmap = CreateCompatibleBitmap(
        reference,
        bounds.right - bounds.left,
        bounds.bottom - bounds.top,
    );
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
    let frame = Snapshot { dc, bitmap, old };
    SetViewportOrgEx(dc, -bounds.left, -bounds.top, null_mut());
    IntersectClipRect(dc, bounds.left, bounds.top, bounds.right, bounds.bottom);
    paint_to(dc, bounds, false);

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
    SetViewportOrgEx(dc, 0, 0, null_mut());
    Some(frame)
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return 1,
        WM_NCHITTEST => return HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dest = BeginPaint(hwnd, &mut ps);
            if let Some(image) =
                (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Snapshot).as_ref()
            {
                let r = ps.rcPaint;
                BitBlt(
                    dest,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    image.dc,
                    r.left,
                    r.top,
                    SRCCOPY,
                );
            }
            EndPaint(hwnd, &ps);
            return 0;
        }
        WM_NCDESTROY => {
            let image = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut Snapshot;
            if !image.is_null() {
                drop(Box::from_raw(image));
            }
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

pub(super) unsafe fn begin(owner: HWND, whole_client: bool) {
    if !client_motion_enabled()
        || GetForegroundWindow() != owner
        || IsWindowVisible(owner) == 0
        || IsIconic(owner) != 0
    {
        return;
    }
    // Nested navigation operations in one message share the original outgoing
    // page (e.g. clearing a detail and immediately opening another view).
    if LAYER
        .get()
        .is_some_and(|layer| layer.owner == owner && layer.started.is_none())
    {
        return;
    }
    cancel(owner);

    let (dpi, geometry) = VISUAL.with_borrow(|state| (state.dpi, state.layout));
    let mut bounds = RECT::default();
    if GetClientRect(owner, &mut bounds) == 0 {
        return;
    }
    let excursion = visual_metrics::page_excursion(dpi);
    // Keep the persistent toolbar and transport out of regular transitions.
    // The extra excursion at the top is blank padding that lets the snapshot
    // glide upward without painting over the toolbar or outside the client.
    bounds.top = if whole_client {
        excursion
    } else {
        56 * dpi / 96 + excursion
    };
    if !whole_client {
        bounds.bottom = bounds.bottom.min((geometry.footer - 9) * dpi / 96);
    }
    let width = bounds.right - bounds.left;
    let height = bounds.bottom - bounds.top;
    if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > MAX_PIXELS {
        return;
    }
    let Some(image) = snapshot(owner, bounds) else {
        return;
    };
    let instance = GetModuleHandleW(null());
    if !REGISTERED.get() {
        let class = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(procedure),
            lpszClassName: CLASS,
            ..zeroed()
        };
        if RegisterClassW(&class) == 0 {
            return;
        }
        REGISTERED.set(true);
    }

    let mut origin = POINT {
        x: bounds.left,
        y: bounds.top,
    };
    ClientToScreen(owner, &mut origin);
    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
        CLASS,
        null(),
        WS_POPUP,
        origin.x,
        origin.y,
        width,
        height,
        owner,
        null_mut(),
        instance,
        null(),
    );
    if hwnd.is_null() {
        return;
    }
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(image)) as isize);
    if SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) == 0
        || SetTimer(owner, TIMER, 16, None) == 0
    {
        DestroyWindow(hwnd);
        return;
    }
    LAYER.set(Some(Layer {
        owner,
        window: hwnd,
        origin,
        dpi,
        started: None,
        frame: (255, 0),
    }));
    if SetWindowPos(
        hwnd,
        HWND_TOP,
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
    ) == 0
    {
        cancel(owner);
        return;
    }
    RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE | RDW_UPDATENOW);
}

pub(in crate::ui) unsafe fn tick(owner: HWND) {
    let Some(mut layer) = LAYER.get().filter(|layer| layer.owner == owner) else {
        return;
    };
    if IsWindowVisible(owner) == 0 || IsIconic(owner) != 0 {
        cancel(owner);
        return;
    }
    let started = *layer.started.get_or_insert_with(Instant::now);
    let (opacity, shift) = visual_metrics::page_motion(started.elapsed(), layer.dpi);
    if opacity == 0 {
        cancel(owner);
        return;
    }
    if shift != layer.frame.1
        && SetWindowPos(
            layer.window,
            null_mut(),
            layer.origin.x,
            layer.origin.y - shift,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE | SWP_NOOWNERZORDER,
        ) == 0
    {
        cancel(owner);
        return;
    }
    if opacity != layer.frame.0
        && SetLayeredWindowAttributes(layer.window, 0, opacity, LWA_ALPHA) == 0
    {
        cancel(owner);
        return;
    }
    layer.frame = (opacity, shift);
    LAYER.set(Some(layer));
}

#[cfg(test)]
mod tests {
    use super::*;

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
            assert_eq!(actual, [BG, rgb(123, 12, 48), rgb(123, 12, 48), BG, BG]);
        }
    }
}
