//! Non-activating shared artwork layer. Other page controls stay live.
use super::cover_motion::{self, Frame};
use super::*;

pub(in crate::ui) const TIMER: usize = 9;
const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("Kumori.CoverTransition");

pub(in crate::ui) struct Anchor {
    pub view: View,
    pub(super) category: HomeFeed,
    pub(super) section: &'static str,
    pub(super) index: usize,
    pub(super) id: u64,
    pub(super) origin: Origin,
    pub(super) url: Option<String>,
    pub(super) scroll: i32,
}

#[derive(Clone, Copy)]
struct Destination {
    view: View,
    frame: Frame,
}

struct Layer {
    owner: HWND,
    overlay: HWND,
    image: Cover,
    surface: ArtSurface,
    origin: POINT,
    from: Frame,
    to: Destination,
    shown: Frame,
    started: Option<Instant>,
}

thread_local! {
    static LAYER: RefCell<Option<Layer>> = const { RefCell::new(None) };
    static HIDDEN: Cell<Option<(HWND, Destination)>> = const { Cell::new(None) };
}

pub(super) fn running(owner: HWND) -> bool {
    HIDDEN.get().is_some_and(|(window, _)| window == owner)
}

pub(super) fn hiding(view: View, frame: Frame) -> bool {
    HIDDEN
        .get()
        .is_some_and(|(_, target)| target.view == view && target.frame == frame)
}

pub(super) fn destination_matches(owner: HWND, frame: Option<Frame>) -> bool {
    HIDDEN
        .get()
        .is_none_or(|(window, target)| window != owner || Some(target.frame) == frame)
}

fn rectangle(frame: Frame) -> RECT {
    let [left, top, right, bottom] = frame.edges;
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

unsafe fn retire(layer: Layer, repaint: bool) {
    HIDDEN.set(None);
    KillTimer(layer.owner, TIMER);
    if repaint && IsWindowVisible(layer.owner) != 0 && IsIconic(layer.owner) == 0 {
        // Commit the real destination behind the artwork before retiring it.
        RedrawWindow(
            layer.owner,
            &rectangle(layer.to.frame),
            null_mut(),
            RDW_INVALIDATE | RDW_NOCHILDREN | RDW_UPDATENOW,
        );
    }
    DestroyWindow(layer.overlay);
}

pub(in crate::ui) unsafe fn cancel(owner: HWND) {
    if !running(owner) {
        return;
    }
    if let Some(layer) = LAYER.with_borrow_mut(Option::take) {
        retire(layer, true);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => 1,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn show_frame(layer: &Layer, frame: Frame) -> bool {
    let size = SIZE {
        cx: frame.width(),
        cy: frame.height(),
    };
    if stretch_cover(layer.surface.dc, &layer.image, 0, 0, size.cx, size.cy) <= 0 || GdiFlush() == 0
    {
        return false;
    }
    let stride = layer.surface.width as usize * 4;
    let pixels =
        std::slice::from_raw_parts_mut(layer.surface.bits, stride * layer.surface.height as usize);
    rounded_art::Shape::new(size.cx, size.cy, frame.diameter).mask_bgra(pixels, stride);
    let dest = POINT {
        x: layer.origin.x + frame.edges[0],
        y: layer.origin.y + frame.edges[1],
    };
    let source = POINT::default();
    UpdateLayeredWindow(
        layer.overlay,
        null_mut(),
        &dest,
        &size,
        layer.surface.dc,
        &source,
        0,
        &BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        },
        ULW_ALPHA,
    ) != 0
}

pub(super) unsafe fn begin(owner: HWND, image: Cover, from: Frame, to: Frame, view: View) -> bool {
    if !client_motion_enabled()
        || GetForegroundWindow() != owner
        || IsWindowVisible(owner) == 0
        || IsIconic(owner) != 0
        || from == to
    {
        return false;
    }
    cancel(owner);
    let width = from.width().max(to.width());
    let height = from.height().max(to.height());
    if width <= 0 || height <= 0 || width > 1536 || height > 1536 {
        return false;
    }
    let mut origin = POINT::default();
    if ClientToScreen(owner, &mut origin) == 0 {
        return false;
    }
    let instance = GetModuleHandleW(null());
    let mut existing = WNDCLASSW::default();
    if GetClassInfoW(instance, CLASS, &mut existing) == 0 {
        let class = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(window_proc),
            lpszClassName: CLASS,
            ..zeroed()
        };
        if RegisterClassW(&class) == 0 {
            return false;
        }
    }
    let reference = GetDC(owner);
    if reference.is_null() {
        return false;
    }
    let surface = ArtSurface::new(reference, width, height);
    ReleaseDC(owner, reference);
    let Some(surface) = surface else {
        return false;
    };
    let overlay = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
        CLASS,
        null(),
        WS_POPUP,
        origin.x + from.edges[0],
        origin.y + from.edges[1],
        from.width(),
        from.height(),
        owner,
        null_mut(),
        instance,
        null(),
    );
    if overlay.is_null() {
        return false;
    }
    let to = Destination { view, frame: to };
    let layer = Layer {
        owner,
        overlay,
        image,
        surface,
        origin,
        from,
        to,
        shown: from,
        started: None,
    };
    // Upload exactly the original location and rounding before becoming visible.
    if !show_frame(&layer, from)
        || SetTimer(owner, TIMER, 12, None) == 0
        || SetWindowPos(
            overlay,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
        ) == 0
    {
        KillTimer(owner, TIMER);
        DestroyWindow(overlay);
        return false;
    }
    HIDDEN.set(Some((owner, to)));
    LAYER.replace(Some(layer));
    InvalidateRect(owner, &rectangle(to.frame), 0);
    true
}

pub(in crate::ui) unsafe fn tick(owner: HWND) {
    if !running(owner) {
        return;
    }
    let Some(mut layer) = LAYER.with_borrow_mut(Option::take) else {
        return;
    };
    let start = *layer.started.get_or_insert_with(Instant::now);
    let elapsed = start.elapsed();
    let next = cover_motion::interpolate(layer.from, layer.to.frame, elapsed);
    if !client_motion_enabled()
        || IsWindowVisible(owner) == 0
        || IsIconic(owner) != 0
        || (next != layer.shown && !show_frame(&layer, next))
    {
        retire(layer, true);
        return;
    }
    if elapsed >= cover_motion::DURATION {
        retire(layer, true);
    } else {
        layer.shown = next;
        LAYER.replace(Some(layer));
    }
}
