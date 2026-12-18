//! Opaque shared-image navigation. The viewport reveal and cover geometry
//! use the same progress, while all other detail UI stays at its real scale.
use super::cover_motion::{self, CoverFrames, Direction, Frame, Motion, Shot};
use super::{cover_pixels, *};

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
    pub(super) clicked: Option<CoverFrames>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    owner: HWND,
    viewport: [i32; 4],
    view: View,
    category: HomeFeed,
    scroll: i32,
    dpi: i32,
}

struct Surfaces {
    gallery: ArtSurface,
    detail: ArtSurface,
    canvas: ArtSurface,
}

impl Surfaces {
    unsafe fn new(reference: HDC, bounds: RECT) -> Option<Self> {
        let size = page_transition::bounds_size(bounds);
        let make = || ArtSurface::new(reference, size.cx, size.cy);
        Some(Self {
            gallery: make()?,
            detail: make()?,
            canvas: make()?,
        })
    }
}

struct Prepared {
    key: Key,
    surface: Surfaces,
    clock: page_transition::SceneClock,
}

struct Layer {
    owner: HWND,
    overlay: HWND,
    surfaces: Surfaces,
    origin: POINT,
    bounds: RECT,
    body: Frame,
    card: CoverFrames,
    hero: Frame,
    image: Option<Cover>,
    composer: cover_pixels::Composer,
    motion: Motion,
    shown: Shot,
    dirty_from: [i32; 4],
    progress: f64,
    started: Option<Instant>,
    paired: bool,
    clock: page_transition::SceneClock,
}

thread_local! {
    static LAYER: RefCell<Option<Layer>> = const { RefCell::new(None) };
    static PREPARED: RefCell<Option<Prepared>> = const { RefCell::new(None) };
}

fn edges(r: RECT) -> [i32; 4] {
    [r.left, r.top, r.right, r.bottom]
}

fn state_key(owner: HWND, bounds: RECT) -> Option<Key> {
    VISUAL.with_borrow(|s| {
        (s.view.gallery() && !s.layout.lyrics).then_some(Key {
            owner,
            viewport: edges(bounds),
            view: s.view,
            category: s.explore_feed,
            scroll: s.scroll,
            dpi: s.dpi,
        })
    })
}

pub(in crate::ui) fn discard_prepared(owner: HWND) {
    PREPARED.with_borrow_mut(|slot| {
        if slot.as_ref().is_some_and(|p| p.key.owner == owner) {
            *slot = None;
        }
    });
}

/// Copy the back buffer that already drew the gallery, before its normal blit.
/// The click handler need not repaint each thumbnail, allocate the backing
/// surfaces, or query the monitor clock a second time.
pub(super) unsafe fn remember_gallery(owner: HWND, back_buffer: HDC, dirty: RECT) {
    if running(owner) {
        return;
    }
    if !client_motion_enabled() {
        discard_prepared(owner);
        return;
    }
    let Some(bounds) = page_transition::body_bounds(owner, false) else {
        return;
    };
    let Some(key) = state_key(owner, bounds) else {
        discard_prepared(owner);
        return;
    };
    let part = RECT {
        left: dirty.left.max(bounds.left),
        top: dirty.top.max(bounds.top),
        right: dirty.right.min(bounds.right),
        bottom: dirty.bottom.min(bounds.bottom),
    };
    if part.left >= part.right || part.top >= part.bottom {
        return;
    }
    PREPARED.with_borrow_mut(|slot| {
        if slot.as_ref().is_none_or(|p| p.key != key) {
            if edges(part) != edges(bounds) {
                *slot = None; // Don't promote an incomplete or scrolled frame.
                return;
            }
            if let Some(old) = slot
                .as_mut()
                .filter(|p| p.key.viewport == key.viewport && p.key.owner == owner)
            {
                old.key = key;
            } else {
                *slot = Surfaces::new(back_buffer, bounds).map(|surface| Prepared {
                    key,
                    surface,
                    clock: page_transition::SceneClock::new(
                        owner,
                        page_transition::bounds_size(bounds),
                    ),
                });
            }
        }
        if let Some(prepared) = slot.as_ref()
            && BitBlt(
                prepared.surface.gallery.dc,
                part.left - bounds.left,
                part.top - bounds.top,
                part.right - part.left,
                part.bottom - part.top,
                back_buffer,
                part.left,
                part.top,
                SRCCOPY,
            ) == 0
        {
            *slot = None;
        }
    });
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

pub(super) unsafe fn confirm_destination(owner: HWND, frames: Option<CoverFrames>) {
    let mismatch = LAYER.with_borrow_mut(|slot| {
        let Some(layer) = slot
            .as_mut()
            .filter(|l| l.owner == owner && l.motion.direction == Direction::Close)
        else {
            return false;
        };
        let Some(mut frames) = frames else {
            return true;
        };
        let Some(visible) = frames.visible.clipped_to(layer.body.edges) else {
            return true;
        };
        frames.visible = visible;
        if layer.progress < 1.0 && layer.card != frames {
            return true;
        }
        layer.card = frames;
        false
    });
    if mismatch {
        cancel(owner);
    }
}

unsafe fn retire(layer: Layer) {
    KillTimer(layer.owner, TIMER);
    // Commit the actual destination at its unchanged UI scale. Paint while
    // the last opaque overlay is still covering the native child controls.
    page_transition::present_live(layer.owner, layer.bounds);
    DestroyWindow(layer.overlay);
}

pub(in crate::ui) unsafe fn cancel(owner: HWND) {
    if running(owner)
        && let Some(layer) = LAYER.with_borrow_mut(Option::take)
    {
        retire(layer);
    }
}

unsafe fn capture(owner: HWND, target: &ArtSurface, bounds: RECT, detail_art: bool) {
    let save = SaveDC(target.dc);
    if save == 0 {
        return;
    }
    SetViewportOrgEx(target.dc, -bounds.left, -bounds.top, null_mut());
    IntersectClipRect(
        target.dc,
        bounds.left,
        bounds.top,
        bounds.right,
        bounds.bottom,
    );
    paint_view(target.dc, bounds, false, None, detail_art);
    page_transition::paint_children(owner, target.dc, bounds);
    RestoreDC(target.dc, save);
}

unsafe fn upload(layer: &Layer, dc: HDC, dirty: Option<RECT>) -> bool {
    let size = page_transition::bounds_size(layer.bounds);
    let zero = POINT::default();
    if let Some(dirty) = dirty
        && UpdateLayeredWindowIndirect(
            layer.overlay,
            &UPDATELAYEREDWINDOWINFO {
                cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                pptDst: &layer.origin,
                psize: &size,
                hdcSrc: dc,
                pptSrc: &zero,
                dwFlags: ULW_OPAQUE,
                prcDirty: &dirty,
                ..zeroed()
            },
        ) != 0
    {
        return true;
    }
    UpdateLayeredWindow(
        layer.overlay,
        null_mut(),
        &layer.origin,
        &size,
        dc,
        &zero,
        0,
        null(),
        ULW_OPAQUE,
    ) != 0
}

fn local(mut f: Frame, bounds: RECT) -> Frame {
    f.edges[0] -= bounds.left;
    f.edges[2] -= bounds.left;
    f.edges[1] -= bounds.top;
    f.edges[3] -= bounds.top;
    f
}

unsafe fn draw_frame(layer: &mut Layer, shot: Shot) -> bool {
    let Shot::Panel { frame, artwork } = shot else {
        let dc = if shot == Shot::Gallery {
            layer.surfaces.gallery.dc
        } else {
            layer.surfaces.detail.dc
        };
        return upload(layer, dc, None);
    };
    let panel = local(frame, layer.bounds);
    let hero = local(artwork, layer.bounds);
    let display = &layer.surfaces.canvas;
    let size = [display.width, display.height];
    let len = size[0] as usize * size[1] as usize * 4;
    let gallery = std::slice::from_raw_parts(layer.surfaces.gallery.bits, len);
    let detail = std::slice::from_raw_parts(layer.surfaces.detail.bits, len);
    let canvas = std::slice::from_raw_parts_mut(display.bits, len);
    let tint = themed(CONTROL);
    let art = layer
        .image
        .as_ref()
        .filter(|c| {
            c.width > 0 && c.height > 0 && c.bgra.len() == c.width as usize * c.height as usize * 4
        })
        .map_or_else(
            || cover_pixels::Art::Placeholder([(tint >> 16) as u8, (tint >> 8) as u8, tint as u8]),
            |c| {
                cover_pixels::Art::Image(cover_pixels::Picture {
                    size: [c.width, c.height],
                    bgra: &c.bgra,
                })
            },
        );
    let [left, top, right, bottom] = layer.composer.render(
        size,
        canvas,
        gallery,
        detail,
        layer.dirty_from,
        panel,
        hero,
        art,
    );
    layer.dirty_from = panel.edges;
    upload(
        layer,
        display.dc,
        Some(RECT {
            left,
            top,
            right,
            bottom,
        }),
    )
}

unsafe fn reverse(owner: HWND, card: CoverFrames) -> bool {
    let layer = LAYER.with_borrow_mut(|slot| {
        if slot.as_ref().is_some_and(|l| {
            l.owner == owner && l.motion.direction == Direction::Open && l.card == card
        }) {
            slot.take()
        } else {
            None
        }
    });
    let Some(mut layer) = layer else {
        return false;
    };
    layer.motion = Motion::from(Direction::Close, layer.progress);
    layer.started = None;
    if !layer.clock.arm(owner, TIMER) {
        retire(layer);
    } else {
        LAYER.replace(Some(layer));
    }
    true
}

pub(super) unsafe fn begin(
    owner: HWND,
    mut card: CoverFrames,
    hero: Frame,
    image: Option<Cover>,
    direction: Direction,
) -> bool {
    if !page_transition::eligible(owner) {
        cancel(owner);
        return false;
    }
    let Some(bounds) = page_transition::body_bounds(owner, false) else {
        cancel(owner);
        return false;
    };
    let body = Frame {
        edges: edges(bounds),
        diameter: 0,
    };
    let Some(start) = card.visible.clipped_to(body.edges) else {
        cancel(owner);
        return false;
    };
    if hero.clipped_to(body.edges).is_none() {
        cancel(owner);
        return false;
    }
    card.visible = start;
    if direction == Direction::Close && reverse(owner, card) {
        return true;
    }
    cancel(owner);
    page_transition::cancel(owner);
    lyrics_transition::cancel(owner);
    let mut origin = POINT {
        x: bounds.left,
        y: bounds.top,
    };
    if ClientToScreen(owner, &mut origin) == 0 {
        return false;
    }
    let size = page_transition::bounds_size(bounds);
    let warm = PREPARED.with_borrow_mut(Option::take);
    let (surfaces, clock, uses_cached_gallery) = match warm {
        Some(warm)
            if Some(warm.key) == state_key(owner, bounds) && direction == Direction::Open =>
        {
            (warm.surface, warm.clock, true)
        }
        _ => {
            let dc = GetDC(owner);
            if dc.is_null() {
                return false;
            }
            let surface = Surfaces::new(dc, bounds);
            ReleaseDC(owner, dc);
            let Some(surface) = surface else {
                return false;
            };
            (
                surface,
                page_transition::SceneClock::new(owner, size),
                false,
            )
        }
    };
    let initial = if direction == Direction::Open {
        &surfaces.gallery
    } else {
        &surfaces.detail
    };
    if uses_cached_gallery {
        // The warmed custom paint doesn't include HWND buttons (e.g. My
        // Playlists). Print just the intersecting child controls.
        page_transition::paint_children(owner, initial.dc, bounds);
    } else {
        capture(owner, initial, bounds, true);
    }
    let overlay = page_transition::new_window(owner, origin, size);
    if overlay.is_null() {
        return false;
    }
    let (shown, progress) = if direction == Direction::Open {
        (Shot::Gallery, 0.0)
    } else {
        (Shot::Detail, 1.0)
    };
    let mut layer = Layer {
        owner,
        overlay,
        surfaces,
        origin,
        bounds,
        body,
        card,
        hero,
        image,
        composer: cover_pixels::Composer::default(),
        motion: Motion::new(direction),
        shown,
        dirty_from: local(
            if direction == Direction::Open {
                card.visible
            } else {
                body
            },
            bounds,
        )
        .edges,
        progress,
        started: None,
        paired: false,
        clock,
    };
    layer
        .composer
        .reserve(card.full.width().max(hero.width()).max(0) as usize);
    let before = if direction == Direction::Open {
        layer.surfaces.gallery.dc
    } else {
        layer.surfaces.detail.dc
    };
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW;
    let presented = upload(&layer, before, None);
    if presented && direction == Direction::Close {
        // The overlay already contains the complete starting frame. Before
        // switching the live page, record its actual matte without the hero;
        // a flat BG erase would expose a solid rectangle as the hero shrinks.
        capture(owner, &layer.surfaces.detail, bounds, false);
    }
    if !presented
        || !layer.clock.arm(owner, TIMER)
        || SetWindowPos(overlay, HWND_TOP, 0, 0, 0, 0, flags) == 0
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
    if !client_motion_enabled()
        || IsWindowVisible(owner) == 0
        || IsIconic(owner) != 0
        || layer.motion.duration().is_zero()
    {
        retire(layer);
        return;
    }
    if !layer.paired {
        if layer.motion.direction == Direction::Open {
            capture(owner, &layer.surfaces.detail, layer.bounds, false);
        } else {
            capture(owner, &layer.surfaces.gallery, layer.bounds, true);
            // The detail backing already contains the original blurred
            // background captured without the hero in begin().
        }
        // One unscaled initialization. Subsequent frames only change the
        // expanding/shrinking panel and the actual area the cover moves in.
        let c = &layer.surfaces.canvas;
        BitBlt(
            c.dc,
            0,
            0,
            c.width,
            c.height,
            layer.surfaces.gallery.dc,
            0,
            0,
            SRCCOPY,
        );
        if GdiFlush() == 0 {
            retire(layer);
            return;
        }
        layer.paired = true;
    }
    let started = *layer.started.get_or_insert_with(Instant::now);
    let elapsed = started.elapsed();
    if elapsed >= layer.motion.duration() {
        retire(layer);
        return;
    }
    let progress = layer.motion.at(elapsed);
    let next = cover_motion::shot(layer.card, layer.body, layer.hero, progress);
    if (next != layer.shown && !draw_frame(&mut layer, next)) || !layer.clock.arm(owner, TIMER) {
        retire(layer);
    } else {
        layer.progress = progress;
        layer.shown = next;
        LAYER.replace(Some(layer));
    }
}
#[cfg(test)]
mod windows_smoke {
    use super::*;
    use std::thread::sleep;

    #[test]
    #[ignore = "Run explicitly on an interactive Windows desktop; uses an offscreen Win32 window."]
    fn explicit_motion_animates_real_cover_open_and_return() {
        unsafe {
            let instance = GetModuleHandleW(null());
            let owner = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                windows_sys::w!("STATIC"),
                windows_sys::w!("Kumori isolated motion test"),
                WS_POPUP,
                -28900,
                -28900,
                900,
                600,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            assert!(!owner.is_null());
            struct Cleanup(HWND);
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    unsafe {
                        cancel(self.0);
                        DestroyWindow(self.0);
                    }
                }
            }
            let _cleanup = Cleanup(owner);
            ShowWindow(owner, SW_SHOWNOACTIVATE);
            SetActiveWindow(owner);
            VISUAL.with_borrow_mut(|state| {
                state.layout = Geometry {
                    width: 900,
                    height: 600,
                    main: 62,
                    right: 838,
                    footer: 536,
                    lyrics: false,
                };
            });
            let anchor = Frame {
                edges: [260, 125, 380, 245],
                diameter: 22,
            };
            let card = CoverFrames {
                visible: anchor,
                full: anchor,
            };
            let hero = Frame {
                edges: [62, 67, 280, 285],
                diameter: 22,
            };
            assert!(
                !high_contrast_enabled(),
                "requires a non-high-contrast test session"
            );
            let system = system_client_animations_enabled();
            set_animation_preference(AnimationMode::System);
            assert_eq!(client_motion_enabled(), system);
            if !system {
                assert!(!begin(owner, card, hero, None, Direction::Open));
            }
            set_animation_preference(AnimationMode::Always);
            assert!(begin(owner, card, hero, None, Direction::Open));

            let frame_width = |expected: Direction| {
                LAYER.with_borrow(|state| {
                    let l = state.as_ref().expect("animation has a real layered window");
                    assert_ne!(IsWindowVisible(l.overlay), 0);
                    assert_eq!(l.motion.direction, expected);
                    match l.shown {
                        Shot::Panel { artwork, .. } => artwork.width(),
                        _ => 0,
                    }
                })
            };

            let measure = |direction: Direction| {
                tick(owner); // Commit the target and establish the clock epoch.
                sleep(Duration::from_millis(100));
                tick(owner);
                let first = frame_width(direction);
                sleep(Duration::from_millis(100));
                tick(owner);
                let second = frame_width(direction);
                (first, second)
            };
            let (a, b) = measure(Direction::Open);
            assert!(anchor.width() < a && a < b);
            sleep(Duration::from_millis(270));
            tick(owner);
            assert!(!running(owner));
            assert!(begin(owner, card, hero, None, Direction::Close));
            confirm_destination(owner, Some(card));
            let (c, d) = measure(Direction::Close);
            assert!(c > d && d > anchor.width());
            sleep(Duration::from_millis(440));
            tick(owner);
            assert!(!running(owner));

            set_animation_preference(AnimationMode::Off);
            assert!(!begin(owner, card, hero, None, Direction::Open));
            println!(
                "Windows system motion={system}; card widths: open {a}->{b}px, return {c}->{d}px; app Off: no layer"
            );
            set_animation_preference(AnimationMode::System);
        }
    }
}
