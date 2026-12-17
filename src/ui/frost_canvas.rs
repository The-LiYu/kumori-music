//! One cached blurred matte per current image/size/theme; normal scrolling
//! and owner draw copy only the dirty pixels. No compositor hacks or screen reads.
use super::{frost_pixels, wallpaper_pixels, *};
use crate::appearance::{Profile, Slot};
use std::sync::Arc;
use wallpaper_pixels::Material;

struct Canvas {
    bitmap: HBITMAP,
    memory: HDC,
    previous: HGDIOBJ,
}

impl Canvas {
    unsafe fn render(
        hdc: HDC,
        size: (i32, i32),
        source: (i32, i32),
        pixels: &[u32],
    ) -> Option<Self> {
        let (w, h) = size;
        let memory = CreateCompatibleDC(hdc);
        if memory.is_null() {
            return None;
        }
        let bitmap = CreateCompatibleBitmap(hdc, w, h);
        let previous = if bitmap.is_null() {
            null_mut()
        } else {
            SelectObject(memory, bitmap)
        };
        if previous.is_null() {
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            DeleteDC(memory);
            return None;
        }
        let canvas = Self {
            bitmap,
            memory,
            previous,
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: source.0,
                biHeight: -source.1,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..zeroed()
            },
            ..zeroed()
        };
        SetStretchBltMode(memory, HALFTONE);
        SetBrushOrgEx(memory, 0, 0, null_mut());
        if StretchDIBits(
            memory,
            0,
            0,
            w,
            h,
            0,
            0,
            source.0,
            source.1,
            pixels.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        ) <= 0
        {
            return None;
        }
        Some(canvas)
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.memory, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.memory);
        }
    }
}

struct Cached {
    art: Arc<[u8]>,
    art_size: (i32, i32),
    size: (i32, i32),
    dpi: i32,
    base: u32,
    light: bool,
    look: Option<Profile>,
    canvas: Canvas,
}

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static ALLOW_IMAGE: Cell<bool> = const { Cell::new(true) };
    static LYRICS_CACHE: RefCell<Option<Cached>> = const { RefCell::new(None) };
    static RESIZING: Cell<bool> = const { Cell::new(false) };
    static CACHE: RefCell<Option<Cached>> = const { RefCell::new(None) };
    static PREVIEW: RefCell<Option<Cached>> = const { RefCell::new(None) };
    static PROFILE: Cell<Option<(Slot,Profile)>> = const { Cell::new(None) };
    static IMAGES: RefCell<[Option<Cover>;2]> = const { RefCell::new([None,None]) };
}

pub(super) fn use_profile(slot: Slot, profile: Profile) -> bool {
    let next = Some((slot, profile));
    let changed = PROFILE.replace(next) != next;
    if changed {
        clear();
    }
    changed
}

pub(super) fn set_image(slot: Slot, image: Option<Cover>) {
    IMAGES.with_borrow_mut(|images| images[slot.index()] = image);
    PREVIEW.with_borrow_mut(|cache| {
        cache.take();
    });
    clear();
}

pub(super) fn player_skin(dark: bool) -> visual_metrics::PlayerSurfaces {
    visual_metrics::player_surfaces(dark)
}

pub(super) fn sheet_skin(dark: bool) -> visual_metrics::SheetSurfaces {
    visual_metrics::sheet_surfaces(dark)
}

pub(super) fn has_wallpaper() -> bool {
    ALLOW_IMAGE.get()
        && PROFILE
            .get()
            .filter(|(_, look)| look.image)
            .is_some_and(|(slot, _)| IMAGES.with_borrow(|images| images[slot.index()].is_some()))
}

pub(super) unsafe fn preview(hdc: HDC, rect: RECT, slot: Slot, look: Profile) {
    let skin = visual_metrics::player_surfaces(slot.dark());
    fill(hdc, &rect, skin.canvas);
    if !ALLOW_IMAGE.get() || !look.image {
        return;
    }
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w <= 0 || h <= 0 {
        return;
    }
    IMAGES.with_borrow(|images| {
        let Some(art) = &images[slot.index()] else {
            return;
        };
        PREVIEW.with_borrow_mut(|cache| {
            let light = !slot.dark();
            if !cache.as_ref().is_some_and(|c| {
                c.size == (w, h)
                    && c.base == skin.canvas
                    && c.look == Some(look)
                    && c.light == light
                    && Arc::ptr_eq(&art.bgra, &c.art)
            }) {
                let Some((source, pixels)) = wallpaper_pixels::render(
                    art,
                    (w as u32, h as u32),
                    skin.canvas,
                    light,
                    look,
                    Material::Preview,
                    ENABLED.get(),
                ) else {
                    return;
                };
                let Some(canvas) = Canvas::render(hdc, (w, h), source, &pixels) else {
                    return;
                };
                *cache = Some(Cached {
                    art: art.bgra.clone(),
                    art_size: (art.width, art.height),
                    size: (w, h),
                    dpi: 96,
                    light,
                    base: skin.canvas,
                    look: Some(look),
                    canvas,
                });
            }
            if let Some(c) = cache.as_ref() {
                BitBlt(
                    hdc,
                    rect.left,
                    rect.top,
                    w,
                    h,
                    c.canvas.memory,
                    0,
                    0,
                    SRCCOPY,
                );
            }
        });
    });
}

pub(super) unsafe fn update_preference() {
    use windows_sys::Win32::System::Registry::*;
    let mut enabled = 1u32;
    let mut size = 4;
    let _ = RegGetValueW(
        HKEY_CURRENT_USER,
        windows_sys::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
        windows_sys::w!("EnableTransparency"),
        RRF_RT_REG_DWORD,
        null_mut(),
        (&mut enabled as *mut u32).cast(),
        &mut size,
    );
    let high_contrast = high_contrast_enabled();
    let allow = !high_contrast;
    let blur = frost_pixels::should_blur(enabled != 0, high_contrast);
    if (ALLOW_IMAGE.replace(allow) != allow) | (ENABLED.replace(blur) != blur) {
        clear();
        PREVIEW.with_borrow_mut(|cache| {
            cache.take();
        });
    }
}

pub(super) fn set_resizing(active: bool) {
    RESIZING.set(active);
}

pub(super) fn clear() {
    CACHE.with_borrow_mut(|cache| {
        cache.take();
    });
    LYRICS_CACHE.with_borrow_mut(|cache| {
        cache.take();
    });
}

pub(super) unsafe fn paint_control(hdc: HDC, state: &Visual, hwnd: HWND, dirty: &RECT) {
    if !has_wallpaper() {
        return;
    }
    let mut origin = POINT::default();
    MapWindowPoints(hwnd, GetParent(hwnd), &mut origin, 1);
    paint(hdc, state, dirty, origin);
}

pub(super) unsafe fn paint(hdc: HDC, state: &Visual, dirty: &RECT, origin: POINT) -> bool {
    if ALLOW_IMAGE.get() {
        if let Some((slot, look)) = PROFILE.get().filter(|(_, look)| look.image) {
            if let Some(painted) = IMAGES.with_borrow(|images| {
                images[slot.index()]
                    .as_ref()
                    .map(|art| paint_image(hdc, state, dirty, origin, art, Some(look)))
            }) {
                return painted;
            }
        }
    }
    if !ENABLED.get() || state.layout.lyrics {
        return false;
    }
    let art = if pages::detail_visible(state) {
        pages::frosted_cover(state)
    } else if state.view.gallery() {
        state.gallery_glass_art.as_ref()
    } else {
        None
    };
    let Some(art) = art else {
        CACHE.with_borrow_mut(|cache| {
            cache.take();
        });
        return false;
    };
    paint_image(hdc, state, dirty, origin, art, None)
}

unsafe fn paint_image(
    hdc: HDC,
    state: &Visual,
    dirty: &RECT,
    origin: POINT,
    art: &Cover,
    look: Option<Profile>,
) -> bool {
    let (w, h) = (state.layout.width, state.layout.height);
    let pw = w * state.dpi / 96;
    let ph = h * state.dpi / 96;
    let (aw, ah) = (art.width, art.height);
    // Be conservative when Windows requests painting during initial scaling.
    if w <= 0 || h <= 0 || aw <= 0 || ah <= 0 || i64::from(pw) * i64::from(ph) > 16_777_216 {
        return false;
    }
    // Header, side anchors, status and footer exactly match their base skin.
    // Avoid touching the content-sized cache when repainting those controls.
    let dx = dirty.left + origin.x;
    let dy = dirty.top + origin.y;
    let lyrics = state.layout.lyrics;
    let (top, bottom) = if lyrics {
        (48, 3)
    } else if look.is_some() {
        (56, 88)
    } else {
        (60, 90)
    };
    if dirty.bottom + origin.y < top * state.dpi / 96 || dy >= ph - bottom * state.dpi / 96 {
        return false;
    }
    let base = if lyrics {
        lyrics_base(state)
    } else {
        themed(BG)
    };
    let light = PALETTE.get().0;
    let flag = if lyrics {
        Material::Lyrics
    } else {
        Material::Gallery
    };
    let target = if lyrics { &LYRICS_CACHE } else { &CACHE };
    target.with_borrow_mut(|cache| {
        if !cache.as_ref().is_some_and(|c| {
            (c.size == (pw, ph) || RESIZING.get())
                && c.art_size == (aw, ah)
                && c.dpi == state.dpi
                && c.base == base
                && c.light == light
                && c.look == look
                && Arc::ptr_eq(&c.art, &art.bgra)
        }) {
            let material = if let Some(look) = look {
                wallpaper_pixels::render(
                    art,
                    (w as u32, h as u32),
                    base,
                    light,
                    look,
                    flag,
                    ENABLED.get(),
                )
            } else {
                frost_pixels::backdrop(
                    &art.bgra,
                    (aw as usize, ah as usize),
                    (w as u32, h as u32),
                    base,
                    light,
                )
                .map(|pixels| {
                    (
                        (frost_pixels::WIDTH as i32, frost_pixels::HEIGHT as i32),
                        pixels,
                    )
                })
            };
            let Some((source, pixels)) = material else {
                return false;
            };
            let Some(canvas) = Canvas::render(hdc, (pw, ph), source, &pixels) else {
                return false;
            };
            *cache = Some(Cached {
                art: art.bgra.clone(),
                art_size: (aw, ah),
                size: (pw, ph),
                dpi: state.dpi,
                base,
                light,
                look,
                canvas,
            });
        }
        let c = cache.as_ref().unwrap();
        let (width, height) = (dirty.right - dirty.left, dirty.bottom - dirty.top);
        // During resize Windows can expose a sliver outside rounded DIP bounds.
        // The caller has already painted the solid fallback there.
        let width = width.min(pw - dx);
        let height = height.min(ph - dy);
        if width <= 0 || height <= 0 || dx < 0 || dy < 0 {
            return false;
        }
        if c.size != (pw, ph) {
            // Keeping the same low-frequency matte throughout the resize
            // avoids allocating a new desktop-sized bitmap every drag tick.
            let saved = SaveDC(hdc);
            if saved == 0 {
                return false;
            }
            IntersectClipRect(
                hdc,
                dirty.left,
                dirty.top,
                dirty.left + width,
                dirty.top + height,
            );
            SetStretchBltMode(hdc, COLORONCOLOR);
            let ok = StretchBlt(
                hdc,
                -origin.x,
                -origin.y,
                pw,
                ph,
                c.canvas.memory,
                0,
                0,
                c.size.0,
                c.size.1,
                SRCCOPY,
            ) != 0;
            RestoreDC(hdc, saved);
            ok
        } else {
            BitBlt(
                hdc,
                dirty.left,
                dirty.top,
                width,
                height,
                c.canvas.memory,
                dx,
                dy,
                SRCCOPY,
            ) != 0
        }
    })
}
