//! Non-activating shared artwork layer. Other page controls stay live.
use super::cover_motion::{self, Frame};
use super::*;

pub(in crate::ui) const TIMER: usize = 9;

pub(in crate::ui) struct Anchor {
    pub view: View,
    pub(super) category: HomeFeed,
    pub(super) section: &'static str,
    pub(super) index: usize,
    pub(super) id: u64,
    pub(in crate::ui) origin: Origin,
    pub(super) url: Option<String>,
    pub(super) scroll: i32,
    pub(super) retained: Option<Cover>,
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
    bounds: RECT,
    origin: POINT,
    before: page_transition::Snapshot,
    after: Option<page_transition::Snapshot>,
    composite: page_transition::Snapshot,
    refresh: bool,
    from: Frame,
    to: Destination,
    shown: (Frame, u8, u8),
    contextual: bool,
    started: Option<Instant>,
    clock: page_transition::SceneClock,
}

thread_local! {
    static LAYER: RefCell<Option<Layer>> = const { RefCell::new(None) };
    static HIDDEN: Cell<Option<(HWND, Destination)>> = const { Cell::new(None) };
    static CAPTURE_HIDDEN: Cell<Option<Destination>> = const { Cell::new(None) };
}

pub(super) fn timer_handle() -> Option<HANDLE> {
    LAYER.with_borrow(|slot| slot.as_ref().and_then(|layer| layer.clock.handle()))
}

pub(super) fn running(owner: HWND) -> bool {
    HIDDEN.get().is_some_and(|(window, _)| window == owner)
}

pub(super) fn hiding(view: View, frame: Frame) -> bool {
    let matches = |target: Destination| target.view == view && target.frame == frame;
    CAPTURE_HIDDEN.get().is_some_and(matches)
        || HIDDEN.get().is_some_and(|(_, target)| matches(target))
}

pub(super) fn destination_matches(owner: HWND, frame: Option<Frame>) -> bool {
    HIDDEN
        .get()
        .is_none_or(|(window, target)| window != owner || Some(target.frame) == frame)
}

unsafe fn retire(layer: Layer) {
    HIDDEN.set(None);
    KillTimer(layer.owner, TIMER);
    page_transition::present_live(layer.owner, layer.bounds);
    DestroyWindow(layer.overlay);
}

pub(in crate::ui) unsafe fn cancel(owner: HWND) {
    if running(owner) {
        if let Some(layer) = LAYER.with_borrow_mut(Option::take) {
            retire(layer);
        }
    }
}

pub(in crate::ui) fn content_ready(owner: HWND) {
    LAYER.with_borrow_mut(|slot| {
        if let Some(layer) = slot.as_mut().filter(|l| l.owner == owner) {
            layer.refresh = layer.after.is_some();
        }
    });
}

unsafe fn show_frame(layer: &Layer, frame: Frame, opacity: u8, art_alpha: u8) -> bool {
    let after = layer.after.as_ref().unwrap_or(&layer.before);
    if !page_transition::compose(&layer.composite, &layer.before, after, opacity) {
        return false;
    }
    if art_alpha == 0 {
        return page_transition::upload(layer.overlay, &layer.composite, layer.origin);
    }
    let (w, h) = (frame.width(), frame.height());
    if stretch_cover(layer.surface.dc, &layer.image, 0, 0, w, h) <= 0 || GdiFlush() == 0 {
        return false;
    }
    let stride = layer.surface.width as usize * 4;
    let pixels =
        std::slice::from_raw_parts_mut(layer.surface.bits, stride * layer.surface.height as usize);
    rounded_art::Shape::new(w, h, frame.diameter).mask_bgra(pixels, stride);
    AlphaBlend(
        layer.composite.dc,
        frame.edges[0] - layer.bounds.left,
        frame.edges[1] - layer.bounds.top,
        w,
        h,
        layer.surface.dc,
        0,
        0,
        w,
        h,
        BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: art_alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        },
    ) != 0
        && page_transition::upload(layer.overlay, &layer.composite, layer.origin)
}

pub(super) unsafe fn begin(
    owner: HWND,
    image: Cover,
    from: Frame,
    to: Frame,
    view: View,
    contextual: bool,
) -> bool {
    if !page_transition::eligible(owner) || from == to {
        return false;
    }
    cancel(owner);
    page_transition::cancel(owner);
    let Some(bounds) = page_transition::body_bounds(owner, false) else {
        return false;
    };
    let viewport = [bounds.left, bounds.top, bounds.right, bounds.bottom];
    if !from.contained_in(viewport) || !to.contained_in(viewport) {
        return false;
    }
    let (width, height) = (from.width().max(to.width()), from.height().max(to.height()));
    if width > 1536 || height > 1536 {
        return false;
    }
    let mut origin = POINT {
        x: bounds.left,
        y: bounds.top,
    };
    if ClientToScreen(owner, &mut origin) == 0 {
        return false;
    }

    // Omit the source artwork from the frozen background, then compose that
    // same cover at its exact old rectangle into the complete first frame.
    let before_view = VISUAL.with_borrow(|state| state.view);
    CAPTURE_HIDDEN.set((!contextual).then_some(Destination {
        view: before_view,
        frame: from,
    }));
    let before = page_transition::snapshot(owner, bounds);
    CAPTURE_HIDDEN.set(None);
    let Some(before) = before else {
        return false;
    };
    let Some(composite) = page_transition::buffer(owner, before.size) else {
        return false;
    };
    let reference = GetDC(owner);
    if reference.is_null() {
        return false;
    }
    let surface = ArtSurface::new(reference, width, height);
    ReleaseDC(owner, reference);
    let Some(surface) = surface else {
        return false;
    };
    let overlay = page_transition::new_window(owner, origin, before.size);
    if overlay.is_null() {
        return false;
    }
    let to = Destination { view, frame: to };
    let first_art = if contextual { 0 } else { 255 };
    let mut layer = Layer {
        clock: page_transition::SceneClock::new(owner, before.size),
        owner,
        overlay,
        image,
        surface,
        bounds,
        origin,
        before,
        after: None,
        composite,
        refresh: false,
        from,
        to,
        shown: (from, 255, first_art),
        contextual,
        started: None,
    };
    let show = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW;
    if !show_frame(&layer, from, 255, first_art)
        || !layer.clock.arm(owner, TIMER)
        || SetWindowPos(overlay, HWND_TOP, 0, 0, 0, 0, show) == 0
    {
        KillTimer(owner, TIMER);
        DestroyWindow(overlay);
        return false;
    }
    HIDDEN.set(Some((owner, to)));
    LAYER.replace(Some(layer));
    true
}

pub(in crate::ui) unsafe fn tick(owner: HWND) {
    if !running(owner) {
        return;
    }
    let Some(mut layer) = LAYER.with_borrow_mut(Option::take) else {
        return;
    };
    if !client_motion_enabled() || IsWindowVisible(owner) == 0 || IsIconic(owner) != 0 {
        retire(layer);
        return;
    }
    let mut updated = false;
    if layer.after.is_none() || layer.refresh {
        if let Some(after) = page_transition::snapshot(owner, layer.bounds) {
            layer.after = Some(after);
            layer.refresh = false;
            updated = true;
        } else if layer.after.is_none() {
            retire(layer);
            return;
        }
    }
    let start = *layer.started.get_or_insert_with(Instant::now);
    let elapsed = start.elapsed();
    let frame = cover_motion::interpolate(layer.from, layer.to.frame, elapsed);
    let opacity = cover_motion::backdrop_alpha(elapsed);
    let art_alpha = if layer.contextual {
        (255.0 * visual_metrics::spring(elapsed, Duration::from_millis(70))).round() as u8
    } else {
        255
    };
    if ((frame, opacity, art_alpha) != layer.shown || (updated && opacity != 255))
        && !show_frame(&layer, frame, opacity, art_alpha)
    {
        retire(layer);
        return;
    }
    if elapsed >= cover_motion::DURATION || !layer.clock.arm(owner, TIMER) {
        retire(layer);
    } else {
        layer.shown = (frame, opacity, art_alpha);
        LAYER.replace(Some(layer));
    }
}
