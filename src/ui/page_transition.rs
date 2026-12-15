//! A single outgoing surface cross-fades over the new, already interactive
//! page. Native controls retain their real window handles and input routing.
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
        lyrics_transition::cancel(owner);
    }
}

pub(super) unsafe fn snapshot(owner: HWND, bounds: RECT) -> Option<Snapshot> {
    let reference = GetDC(owner); // Only for bitmap compatibility; no screen pixels are read.
    if reference.is_null() {
        return None;
    }
    let dc = CreateCompatibleDC(reference);
    let size = SIZE {
        cx: bounds.right - bounds.left,
        cy: bounds.bottom - bounds.top,
    };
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
    let frame = Snapshot {
        dc,
        bitmap,
        old,
        size,
    };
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

// The compositor sees the bitmap, screen position and opacity as one
// update. In particular, the first upload is made while the window is hidden;
// there is never a visible window waiting on WM_PAINT for its first pixels.
unsafe fn upload(hwnd: HWND, image: &Snapshot, origin: POINT, opacity: u8) -> bool {
    let source = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: opacity,
        // GDI is drawing opaque RGB into this compatible bitmap. Its per-pixel
        // alpha channel is not defined and must not be interpreted by DWM.
        AlphaFormat: 0,
    };
    UpdateLayeredWindow(
        hwnd,
        null_mut(),
        &origin,
        &image.size,
        image.dc,
        &source,
        0,
        &blend,
        ULW_ALPHA,
    ) != 0
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return 1,
        WM_NCHITTEST => return HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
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

unsafe fn new_window(owner: HWND, origin: POINT, size: SIZE) -> HWND {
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
    let mut origin = POINT {
        x: bounds.left,
        y: bounds.top,
    };
    if ClientToScreen(owner, &mut origin) == 0 {
        return;
    }
    let hwnd = new_window(owner, origin, image.size);
    if hwnd.is_null() {
        return;
    }
    // Old pixels must be fully opaque and at their exact old screen position
    // before they are allowed to cover the live page.
    let first = visual_metrics::page_motion(Duration::ZERO, dpi);
    if !upload(hwnd, &image, origin, first.0) || SetTimer(owner, TIMER, 16, None) == 0 {
        DestroyWindow(hwnd);
        return;
    }
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(image)) as isize);
    LAYER.set(Some(Layer {
        owner,
        window: hwnd,
        origin,
        dpi,
        started: None,
        frame: first,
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
    }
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
    if (opacity, shift) != layer.frame {
        let image = (GetWindowLongPtrW(layer.window, GWLP_USERDATA) as *const Snapshot).as_ref();
        let destination = POINT {
            x: layer.origin.x,
            y: layer.origin.y - shift,
        };
        if !image.is_some_and(|image| upload(layer.window, image, destination, opacity)) {
            // Fall through to the already-live destination on compositor errors.
            cancel(owner);
            return;
        }
    }
    layer.frame = (opacity, shift);
    LAYER.set(Some(layer));
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let (alpha, shift) = visual_metrics::page_motion(Duration::ZERO, 96);
            assert_eq!((alpha, shift), (255, 0));
            let initial = upload(layer, &image, origin, alpha);
            let hidden = IsWindowVisible(layer) == 0;
            let hit_test = SendMessageW(layer, WM_NCHITTEST, 0, 0);
            let activate = SendMessageW(layer, WM_MOUSEACTIVATE, owner as WPARAM, 0);
            let mut first = RECT::default();
            assert_ne!(GetWindowRect(layer, &mut first), 0);
            let moved = upload(
                layer,
                &image,
                POINT {
                    x: origin.x,
                    y: origin.y - 6,
                },
                128,
            );
            let mut next = RECT::default();
            assert_ne!(GetWindowRect(layer, &mut next), 0);
            DestroyWindow(layer);
            DestroyWindow(owner);
            assert!(initial && hidden && moved);
            assert_eq!(hit_test, HTTRANSPARENT as LRESULT);
            assert_eq!(activate, MA_NOACTIVATE as LRESULT);
            assert_eq!((first.left, first.top), (origin.x, origin.y));
            assert_eq!((next.left, next.top), (origin.x, origin.y - 6));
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
            assert_eq!(actual, [BG, rgb(123, 12, 48), rgb(123, 12, 48), BG, BG]);
        }
    }
}
