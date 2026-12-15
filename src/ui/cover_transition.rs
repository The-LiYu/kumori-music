//! Exclusive opaque launcher-style collection zoom.
use super::cover_motion::{self, Direction, Frame, Motion, Shot};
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
    pub(super) clicked: Option<Frame>,
}

struct Layer {
    owner: HWND,
    overlay: HWND,
    surface: ArtSurface,
    bounds: RECT,
    origin: POINT,
    gallery: Option<page_transition::Snapshot>,
    detail: Option<page_transition::Snapshot>,
    composite: page_transition::Snapshot,
    motion: Motion,
    dpi: i32,
    body: Frame,
    anchor: Frame,
    shown: Shot,
    progress: f64,
    hold_until: Option<Instant>,
    started: Option<Instant>,
    refresh_at_landing: bool,
    clock: page_transition::SceneClock,
}

thread_local! {
    static LAYER: RefCell<Option<Layer>> = const { RefCell::new(None) };
}

pub(super) fn timer_handle() -> Option<HANDLE> {
    LAYER.with_borrow(|slot| slot.as_ref().and_then(|layer| layer.clock.handle()))
}

pub(in crate::ui) fn running(owner: HWND) -> bool {
    LAYER.with_borrow(|slot| slot.as_ref().is_some_and(|layer| layer.owner == owner))
}

pub(in crate::ui) unsafe fn blocks_pointer(owner: HWND, message: &MSG) -> bool {
    if !matches!(
        message.message,
        WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_LBUTTONDBLCLK
            | WM_RBUTTONDOWN
            | WM_RBUTTONUP
            | WM_MOUSEMOVE
            | WM_MBUTTONDOWN
            | WM_MBUTTONUP
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
    ) || (message.hwnd != owner && IsChild(owner, message.hwnd) == 0)
    {
        return false;
    }
    LAYER.with_borrow(|slot| {
        let Some(layer) = slot.as_ref().filter(|layer| layer.owner == owner) else {
            return false;
        };
        let mut point = message.pt;
        if ScreenToClient(owner, &mut point) == 0 {
            return false;
        }
        point.x >= layer.bounds.left
            && point.x < layer.bounds.right
            && point.y >= layer.bounds.top
            && point.y < layer.bounds.bottom
    })
}

pub(super) unsafe fn confirm_destination(owner: HWND, frame: Option<Frame>) {
    let mismatch = LAYER.with_borrow_mut(|slot| {
        let Some(layer) = slot
            .as_mut()
            .filter(|layer| layer.owner == owner && layer.motion.direction == Direction::Close)
        else {
            return false;
        };
        let Some(anchor) = frame.and_then(|f| f.clipped_to(layer.body.edges)) else {
            return true;
        };
        if layer.progress < 1.0 && layer.anchor.edges != anchor.edges {
            // A live reverse has a committed position. Never jump across a
            // changed grid; a subsequent navigation can use its new layout.
            return true;
        }
        layer.anchor = anchor;
        layer.refresh_at_landing = true;
        false
    });
    if mismatch {
        cancel(owner);
    }
}

unsafe fn retire(layer: Layer) {
    KillTimer(layer.owner, TIMER);
    // Paint actual children while the final opaque pixels still cover them.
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
        if let Some(layer) = slot
            .as_mut()
            .filter(|l| l.owner == owner && l.motion.direction == Direction::Open)
        {
            layer.hold_until = None;
            layer.refresh_at_landing = layer.detail.is_some();
        }
    });
}

pub(in crate::ui) fn destination_changed(owner: HWND) {
    LAYER.with_borrow_mut(|slot| {
        if let Some(layer) = slot.as_mut().filter(|l| l.owner == owner) {
            layer.refresh_at_landing = true;
        }
    });
}

unsafe fn show_frame(layer: &Layer, shot: Shot) -> bool {
    let (Some(gallery), Some(detail)) = (&layer.gallery, &layer.detail) else {
        return false;
    };
    let Shot::Panel { frame, artwork } = shot else {
        return page_transition::upload(
            layer.overlay,
            if shot == Shot::Gallery {
                gallery
            } else {
                detail
            },
            layer.origin,
        );
    };
    if BitBlt(
        layer.composite.dc,
        0,
        0,
        gallery.size.cx,
        gallery.size.cy,
        gallery.dc,
        0,
        0,
        SRCCOPY,
    ) == 0
    {
        return false;
    }

    let (w, h) = (frame.width(), frame.height());
    let panel = layer.surface.dc;
    let [sx, sy, sw, sh] = cover_motion::aspect_fill([detail.size.cx, detail.size.cy], [w, h]);
    if StretchBlt(panel, 0, 0, w, h, detail.dc, sx, sy, sw, sh, SRCCOPY) == 0 {
        return false;
    }

    if artwork.width() > 0 {
        let [sx, sy, sw, sh] =
            cover_motion::aspect_fill([layer.anchor.width(), layer.anchor.height()], [w, h]);
        let saved = SaveDC(panel);
        if saved == 0 {
            return false;
        }
        IntersectClipRect(
            panel,
            artwork.edges[0],
            artwork.edges[1],
            artwork.edges[2],
            artwork.edges[3],
        );
        let result = StretchBlt(
            panel,
            0,
            0,
            w,
            h,
            gallery.dc,
            layer.anchor.edges[0] - layer.bounds.left + sx,
            layer.anchor.edges[1] - layer.bounds.top + sy,
            sw,
            sh,
            SRCCOPY,
        );
        RestoreDC(panel, saved);
        if result == 0 {
            return false;
        }
    }

    if GdiFlush() == 0 {
        return false;
    }
    let stride = layer.surface.width as usize * 4;
    let pixels =
        std::slice::from_raw_parts_mut(layer.surface.bits, stride * layer.surface.height as usize);
    rounded_art::Shape::new(w, h, frame.diameter).mask_panel_bgra(pixels, stride);
    // Alpha represents only geometric coverage at the rounded rim.
    AlphaBlend(
        layer.composite.dc,
        frame.edges[0] - layer.bounds.left,
        frame.edges[1] - layer.bounds.top,
        w,
        h,
        panel,
        0,
        0,
        w,
        h,
        BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        },
    ) != 0
        && page_transition::upload(layer.overlay, &layer.composite, layer.origin)
}

/// Swap direction on an already committed collection frame without showing
/// the full destination first, e.g. immediate toolbar or Alt+Left Back.
unsafe fn reverse(owner: HWND, anchor: Frame) -> bool {
    let reverse = LAYER.with_borrow_mut(|slot| {
        if slot.as_ref().is_some_and(|layer| {
            layer.owner == owner
                && layer.motion.direction == Direction::Open
                && layer.anchor == anchor
        }) {
            slot.take()
        } else {
            None
        }
    });
    let Some(mut layer) = reverse else {
        return false;
    };
    if layer.progress == 0.0 || layer.detail.is_none() {
        // The only committed frame is the already-correct gallery. Keep it
        // until set_view restores the real native gallery, then retire.
        layer.detail = layer
            .detail
            .take()
            .or_else(|| page_transition::snapshot(owner, layer.bounds));
    }
    layer.motion = Motion::from(Direction::Close, layer.progress);
    layer.started = None;
    layer.hold_until = None;
    layer.refresh_at_landing = true;
    if !layer.clock.arm(owner, TIMER) {
        retire(layer);
    } else {
        LAYER.replace(Some(layer));
    }
    true
}

pub(super) unsafe fn begin(owner: HWND, anchor: Option<Frame>, direction: Direction) -> bool {
    if !page_transition::eligible(owner) {
        cancel(owner);
        return false;
    }
    let Some(bounds) = page_transition::body_bounds(owner, false) else {
        cancel(owner);
        return false;
    };
    let viewport = [bounds.left, bounds.top, bounds.right, bounds.bottom];
    let Some(anchor) = anchor.and_then(|f| f.clipped_to(viewport)) else {
        cancel(owner);
        return false;
    };
    if direction == Direction::Close && reverse(owner, anchor) {
        return true;
    }
    cancel(owner);
    page_transition::cancel(owner);
    lyrics_transition::cancel(owner);
    let body = Frame {
        edges: viewport,
        diameter: 0,
    };
    let mut origin = POINT {
        x: bounds.left,
        y: bounds.top,
    };
    if ClientToScreen(owner, &mut origin) == 0 {
        return false;
    }
    let Some(before) = page_transition::snapshot(owner, bounds) else {
        return false;
    };
    let Some(composite) = page_transition::buffer(owner, before.size) else {
        return false;
    };
    let reference = GetDC(owner);
    if reference.is_null() {
        return false;
    }
    let surface = ArtSurface::new(reference, body.width(), body.height());
    ReleaseDC(owner, reference);
    let Some(surface) = surface else {
        return false;
    };
    let overlay = page_transition::new_window(owner, origin, before.size);
    if overlay.is_null() {
        return false;
    }
    let mut clock = page_transition::SceneClock::new(owner, before.size);
    let show = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW;
    if !page_transition::upload(overlay, &before, origin)
        || !clock.arm(owner, TIMER)
        || SetWindowPos(overlay, HWND_TOP, 0, 0, 0, 0, show) == 0
    {
        KillTimer(owner, TIMER);
        DestroyWindow(overlay);
        return false;
    }
    let (gallery, detail, shown, progress) = if direction == Direction::Open {
        (Some(before), None, Shot::Gallery, 0.0)
    } else {
        (None, Some(before), Shot::Detail, 1.0)
    };
    LAYER.replace(Some(Layer {
        clock,
        owner,
        overlay,
        surface,
        bounds,
        origin,
        gallery,
        detail,
        composite,
        motion: Motion::new(direction),
        dpi: GetDpiForWindow(owner).max(96) as i32,
        body,
        anchor,
        shown,
        progress,
        // Let a hot reply populate the destination before we take its one
        // zoom snapshot. Slow replies never prevent animation.
        hold_until: (direction == Direction::Open)
            .then(|| Instant::now() + Duration::from_millis(88)),
        started: None,
        refresh_at_landing: false,
    }));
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
    if layer.hold_until.is_some_and(|until| Instant::now() < until) {
        if layer.clock.arm(owner, TIMER) {
            LAYER.replace(Some(layer));
        } else {
            retire(layer);
        }
        return;
    }
    let direction = layer.motion.direction;
    let maybe_fill = if direction == Direction::Open {
        &mut layer.detail
    } else {
        &mut layer.gallery
    };
    if maybe_fill.is_none() {
        *maybe_fill = page_transition::snapshot(owner, layer.bounds);
        if maybe_fill.is_none() {
            retire(layer);
            return;
        }
        layer.refresh_at_landing = false;
    }

    let start = *layer.started.get_or_insert_with(Instant::now);
    let elapsed = start.elapsed();
    let last = elapsed >= layer.motion.duration();
    let progress = layer.motion.at(elapsed);
    let next = cover_motion::shot(layer.anchor, layer.body, progress, layer.dpi);
    let mut refreshed = false;
    if last
        && layer.refresh_at_landing
        && let Some(endpoint) = page_transition::snapshot(owner, layer.bounds)
    {
        if direction == Direction::Open {
            layer.detail = Some(endpoint);
        } else {
            layer.gallery = Some(endpoint);
        }
        refreshed = true;
    }
    if (next != layer.shown || refreshed) && !show_frame(&layer, next) {
        retire(layer);
        return;
    }
    if last || !layer.clock.arm(owner, TIMER) {
        retire(layer);
    } else {
        layer.progress = progress;
        layer.shown = next;
        LAYER.replace(Some(layer));
    }
}
