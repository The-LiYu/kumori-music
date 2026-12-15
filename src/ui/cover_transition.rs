//! Launcher-like rounded page transform. Real controls stay on their own HWNDs.
use super::cover_motion::{self, Direction, Frame, Sample};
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

struct Layer {
    owner: HWND,
    overlay: HWND,
    image: Cover,
    surface: ArtSurface,
    bounds: RECT,
    origin: POINT,
    before: page_transition::Snapshot,
    after: Option<page_transition::Snapshot>,
    blurred_gallery: Option<page_transition::Snapshot>,
    composite: page_transition::Snapshot,
    refresh: bool,
    direction: Direction,
    dpi: i32,
    body: Frame,
    anchor: Frame,
    shown: Sample,
    started: Option<Instant>,
    clock: page_transition::SceneClock,
}

thread_local! {
    static LAYER: RefCell<Option<Layer>> = const { RefCell::new(None) };
}

pub(super) fn timer_handle() -> Option<HANDLE> {
    LAYER.with_borrow(|slot| slot.as_ref().and_then(|layer| layer.clock.handle()))
}

pub(super) fn running(owner: HWND) -> bool {
    LAYER.with_borrow(|slot| slot.as_ref().is_some_and(|layer| layer.owner == owner))
}

pub(super) fn destination_matches(owner: HWND, frame: Option<Frame>) -> bool {
    LAYER.with_borrow(|slot| {
        slot.as_ref().is_none_or(|layer| {
            layer.owner != owner
                || layer.direction != Direction::Close
                || Some(layer.anchor) == frame
        })
    })
}

unsafe fn retire(layer: Layer) {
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
        if let Some(layer) = slot
            .as_mut()
            .filter(|l| l.owner == owner && l.direction == Direction::Open)
        {
            layer.refresh = layer.after.is_some();
        }
    });
}

unsafe fn cache_blur(
    owner: HWND,
    gallery: &page_transition::Snapshot,
    dpi: i32,
) -> Option<page_transition::Snapshot> {
    // Cache an optical softening pass once, not a live shader or a readback
    // of the desktop. Downsample box averages, then stretch back smoothly.
    let size = gallery.size;
    let divisor = (9 * dpi / 96).max(4);
    let tiny = page_transition::buffer(
        owner,
        SIZE {
            cx: (size.cx / divisor).max(1),
            cy: (size.cy / divisor).max(1),
        },
    )?;
    let blurred = page_transition::buffer(owner, size)?;
    for bitmap in [&tiny, &blurred] {
        SetStretchBltMode(bitmap.dc, HALFTONE);
        SetBrushOrgEx(bitmap.dc, 0, 0, null_mut());
    }
    if StretchBlt(
        tiny.dc,
        0,
        0,
        tiny.size.cx,
        tiny.size.cy,
        gallery.dc,
        0,
        0,
        size.cx,
        size.cy,
        SRCCOPY,
    ) == 0
        || StretchBlt(
            blurred.dc,
            0,
            0,
            size.cx,
            size.cy,
            tiny.dc,
            0,
            0,
            tiny.size.cx,
            tiny.size.cy,
            SRCCOPY,
        ) == 0
    {
        return None;
    }
    Some(blurred)
}

fn blend(alpha: u8, masked: bool) -> BLENDFUNCTION {
    BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: alpha,
        AlphaFormat: if masked { AC_SRC_ALPHA as u8 } else { 0 },
    }
}

unsafe fn show_frame(layer: &Layer, step: Sample) -> bool {
    let Some(after) = &layer.after else {
        return false;
    };
    let (gallery, detail) = if layer.direction == Direction::Open {
        (&layer.before, after)
    } else {
        (after, &layer.before)
    };
    // Use identical endpoint pixels, not the rounded/resampled intermediate.
    if step.frame == layer.body {
        return page_transition::upload(layer.overlay, detail, layer.origin);
    }
    if step.frame == layer.anchor && step.detail_alpha == 0 && step.blur_alpha == 0 {
        return page_transition::upload(layer.overlay, gallery, layer.origin);
    }
    let blurred = layer.blurred_gallery.as_ref().unwrap_or(gallery);
    if !page_transition::compose(&layer.composite, gallery, blurred, 255 - step.blur_alpha) {
        return false;
    }

    let (w, h) = (step.frame.width(), step.frame.height());
    let panel = layer.surface.dc;
    let source = [detail.size.cx, detail.size.cy];
    let [sx, sy, sw, sh] = cover_motion::aspect_fill(source, [w, h]);
    if step.detail_alpha < 255 {
        // The physical source icon is shown first. As the page changes aspect,
        // crop the cover evenly rather than distorting the image or lyrics.
        let scale = (f64::from(w) / f64::from(layer.image.width))
            .max(f64::from(h) / f64::from(layer.image.height));
        let art_w = (f64::from(layer.image.width) * scale).ceil() as i32;
        let art_h = (f64::from(layer.image.height) * scale).ceil() as i32;
        let saved = SaveDC(panel);
        if saved == 0 {
            return false;
        }
        IntersectClipRect(panel, 0, 0, w, h);
        let pixels = stretch_cover(
            panel,
            &layer.image,
            (w - art_w) / 2,
            (h - art_h) / 2,
            art_w,
            art_h,
        );
        RestoreDC(panel, saved);
        if pixels <= 0 {
            return false;
        }
        if step.detail_alpha > 0
            && AlphaBlend(
                panel,
                0,
                0,
                w,
                h,
                detail.dc,
                sx,
                sy,
                sw,
                sh,
                blend(step.detail_alpha, false),
            ) == 0
        {
            return false;
        }
    } else if StretchBlt(panel, 0, 0, w, h, detail.dc, sx, sy, sw, sh, SRCCOPY) == 0 {
        return false;
    }

    if GdiFlush() == 0 {
        return false;
    }
    let stride = layer.surface.width as usize * 4;
    let pixels =
        std::slice::from_raw_parts_mut(layer.surface.bits, stride * layer.surface.height as usize);
    rounded_art::Shape::new(w, h, step.frame.diameter).mask_panel_bgra(pixels, stride);
    AlphaBlend(
        layer.composite.dc,
        step.frame.edges[0] - layer.bounds.left,
        step.frame.edges[1] - layer.bounds.top,
        w,
        h,
        panel,
        0,
        0,
        w,
        h,
        blend(255, true),
    ) != 0
        && page_transition::upload(layer.overlay, &layer.composite, layer.origin)
}

pub(super) unsafe fn begin(owner: HWND, image: Cover, anchor: Frame, direction: Direction) -> bool {
    if !page_transition::eligible(owner) {
        return false;
    }
    cancel(owner);
    page_transition::cancel(owner);
    let Some(bounds) = page_transition::body_bounds(owner, false) else {
        return false;
    };
    let viewport = [bounds.left, bounds.top, bounds.right, bounds.bottom];
    if !anchor.contained_in(viewport) {
        return false;
    }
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
    let dpi = GetDpiForWindow(owner).max(96) as i32;
    let blurred_gallery = if direction == Direction::Open {
        cache_blur(owner, &before, dpi)
    } else {
        None
    };
    let overlay = page_transition::new_window(owner, origin, before.size);
    if overlay.is_null() {
        return false;
    }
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
        blurred_gallery,
        composite,
        refresh: false,
        direction,
        dpi,
        body,
        anchor,
        shown: cover_motion::sample(anchor, body, direction, Duration::ZERO, dpi),
        started: None,
    };
    let show = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW;
    if !page_transition::upload(overlay, &layer.before, origin)
        || !layer.clock.arm(owner, TIMER)
        || SetWindowPos(overlay, HWND_TOP, 0, 0, 0, 0, show) == 0
    {
        KillTimer(owner, TIMER);
        DestroyWindow(overlay);
        return false;
    }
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
            if layer.direction == Direction::Close {
                layer.blurred_gallery = cache_blur(owner, &after, layer.dpi);
            }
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
    let next = cover_motion::sample(
        layer.anchor,
        layer.body,
        layer.direction,
        elapsed,
        layer.dpi,
    );
    if (next != layer.shown || (updated && elapsed > Duration::ZERO)) && !show_frame(&layer, next) {
        retire(layer);
        return;
    }
    if elapsed >= layer.direction.duration() || !layer.clock.arm(owner, TIMER) {
        retire(layer);
    } else {
        layer.shown = next;
        LAYER.replace(Some(layer));
    }
}
