//! Shared non-client surface. Keep the native HWND styles, system menu and
//! window commands, but own the metrics, rendering and pointer targets.
use super::rounded_art::Shape;
use super::titlebar_pixels::{
    Button, Metrics, Placement, corner_pixel, mix, paint_button, solid_inset,
};
use super::*;
use std::rc::Rc;
use windows_sys::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
};

const ID: usize = 0x4b4d_5442;
// UxTheme's classic themed-caption messages. If passed through, they may
// redraw the legacy strip independently of WM_NCPAINT on a custom chrome.
const NATIVE_DRAW_CAPTION: u32 = 0x00AE;
const NATIVE_DRAW_FRAME: u32 = 0x00AF;
const FRAME_CHANGE: u32 =
    SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Colors {
    bg: u32,
    text: u32,
    footer: u32,
    controls: u32,
}

struct Chrome {
    placement: Placement,
    colors: Cell<Colors>,
    active: Cell<bool>,
    hot: Cell<Option<Button>>,
    down: Cell<Option<Button>>,
    clip: Cell<(i32, i32, i32)>,
    fringe: Cell<[HWND; 4]>,
    tile: Cell<Option<(i32, Colors)>>,
    updating: Cell<bool>,
    writing_metadata: Cell<bool>,
}

thread_local! {
    // Win32 can re-enter us during SetWindowRgn, SetCapture, or even WM_SETTEXT.
    // Never hold the map borrow while calling into User32.
    static FRAMES: RefCell<HashMap<usize,Rc<Chrome>>> = RefCell::new(HashMap::new());
}

impl Chrome {
    unsafe fn palette(&self) -> Colors {
        if high_contrast_enabled() {
            let bg = GetSysColor(COLOR_ACTIVECAPTION);
            Colors {
                bg,
                text: GetSysColor(COLOR_CAPTIONTEXT),
                footer: bg,
                controls: bg,
            }
        } else {
            self.colors.get()
        }
    }
}

fn lookup(hwnd: HWND) -> Option<Rc<Chrome>> {
    FRAMES.with_borrow(|all| all.get(&(hwnd as usize)).cloned())
}

pub(crate) fn adjust(r: &mut RECT, dpi: u32) {
    let m = Metrics::new(dpi as i32, false);
    r.left -= m.side;
    r.top -= m.bar;
    r.right += m.side;
    r.bottom += m.side;
}

pub(crate) fn adjust_sheet(r: &mut RECT, dpi: u32) {
    let m = Metrics::new(dpi as i32, false);
    adjust(r, dpi);
    r.top += m.bar - m.side;
}

pub(crate) unsafe fn theme(hwnd: HWND, bg: u32, text: u32, footer: u32) {
    install(
        hwnd,
        Placement::Caption,
        Colors {
            bg,
            text,
            footer,
            controls: bg,
        },
    )
}

pub(crate) unsafe fn player(hwnd: HWND, bg: u32, text: u32, footer: u32) {
    install(
        hwnd,
        Placement::Player,
        Colors {
            bg,
            text,
            footer,
            controls: bg,
        },
    )
}

pub(crate) unsafe fn sheet(hwnd: HWND, bg: u32, text: u32, panel: u32, width: i32) {
    install(
        hwnd,
        Placement::Sheet(width),
        Colors {
            bg,
            text,
            footer: bg,
            controls: panel,
        },
    )
}

unsafe fn install(hwnd: HWND, placement: Placement, colors: Colors) {
    if let Some(state) = lookup(hwnd) {
        if state.colors.replace(colors) != colors {
            sync(hwnd, &state);
            paint(hwnd, &state);
        }
        return;
    }
    if SetWindowSubclass(hwnd, Some(procedure), ID, 0) == 0 {
        return;
    }
    let state = Rc::new(Chrome {
        placement,
        colors: Cell::new(colors),
        active: Cell::new(GetActiveWindow() == hwnd),
        hot: Cell::new(None),
        down: Cell::new(None),
        clip: Cell::new((0, 0, 0)),
        fringe: Cell::new([null_mut(); 4]),
        tile: Cell::new(None),
        updating: Cell::new(false),
        writing_metadata: Cell::new(false),
    });
    FRAMES.with_borrow_mut(|all| all.insert(hwnd as usize, state.clone()));
    // Don't allow the compositor to draw a second caption or impose its own
    // corner radius on the app's card shape. Alt+Space and Alt+F4 stay native.
    let flags = WTNCA_NODRAWCAPTION | WTNCA_NODRAWICON;
    let opts = WTA_OPTIONS {
        dwFlags: flags,
        dwMask: flags,
    };
    SetWindowThemeAttribute(
        hwnd,
        WTA_NONCLIENT,
        (&opts as *const WTA_OPTIONS).cast(),
        size_of::<WTA_OPTIONS>() as u32,
    );
    for (attr, val) in [
        (DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED),
        (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND),
    ] {
        DwmSetWindowAttribute(hwnd, attr as u32, (&val as *const i32).cast(), 4);
    }
    SetWindowPos(hwnd, null_mut(), 0, 0, 0, 0, FRAME_CHANGE);
    sync(hwnd, &state);
}

fn buttons(style: u32) -> &'static [Button] {
    use Button::*;
    match (style & WS_MAXIMIZEBOX != 0, style & WS_MINIMIZEBOX != 0) {
        (true, true) => &[Close, Maximize, Minimize],
        (true, false) => &[Close, Maximize],
        (false, true) => &[Close, Minimize],
        _ => &[Close],
    }
}

unsafe fn style(hwnd: HWND) -> u32 {
    GetWindowLongW(hwnd, GWL_STYLE) as u32
}
unsafe fn framed(hwnd: HWND) -> bool {
    style(hwnd) & WS_CAPTION == WS_CAPTION
}
unsafe fn metrics(hwnd: HWND) -> Metrics {
    Metrics::new(GetDpiForWindow(hwnd).max(96) as i32, IsZoomed(hwnd) != 0)
}

// Maximized overlapped windows extend outside the work area. Use the visible
// rectangle consistently for hit-testing, non-client painting and the client.
unsafe fn visible(hwnd: HWND, mut r: RECT) -> RECT {
    if IsZoomed(hwnd) != 0 {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..zeroed()
        };
        if GetMonitorInfoW(MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST), &mut info) != 0 {
            let mut inner = RECT::default();
            if IntersectRect(&mut inner, &r, &info.rcWork) != 0 {
                r = inner;
            }
        }
    }
    r
}

pub(super) unsafe fn bottom_gutter(hwnd: HWND) -> i32 {
    if lookup(hwnd).is_some() && framed(hwnd) {
        metrics(hwnd).side
    } else {
        0
    }
}

pub(super) unsafe fn close_motion_outer_rect(hwnd: HWND) -> Option<RECT> {
    let mut bounds = RECT::default();
    if GetWindowRect(hwnd, &mut bounds) == 0 {
        return None;
    }
    Some(visible(hwnd, bounds))
}

unsafe fn hit(hwnd: HWND, pt: POINT) -> u32 {
    let mut r = RECT::default();
    GetWindowRect(hwnd, &mut r);
    let r = visible(hwnd, r);
    let (w, h, x, y) = (
        r.right - r.left,
        r.bottom - r.top,
        pt.x - r.left,
        pt.y - r.top,
    );
    let m = metrics(hwnd);
    let flags = style(hwnd);
    if !m.contains(w, h, x, y) {
        return HTNOWHERE;
    }
    if flags & WS_THICKFRAME != 0 && !m.maximized {
        let edge = m.side.max(m.px(5));
        let zone = m.radius + edge;
        let l = x < edge;
        let t = y < edge;
        let b = y >= h - edge;
        let right = x >= w - edge;
        if t || b || l || right {
            return match (x < zone, x >= w - zone, y < zone, y >= h - zone) {
                (true, _, true, _) => HTTOPLEFT,
                (_, true, true, _) => HTTOPRIGHT,
                (true, _, _, true) => HTBOTTOMLEFT,
                (_, true, _, true) => HTBOTTOMRIGHT,
                _ if t => HTTOP,
                _ if b => HTBOTTOM,
                _ if l => HTLEFT,
                _ => HTRIGHT,
            };
        }
    }
    let placement = lookup(hwnd).map_or(Placement::Caption, |state| state.placement);
    let (btn, top) = placement.controls(m, w);
    if y >= top + btn.bar {
        return HTCLIENT;
    }
    if placement != Placement::Caption {
        let mut local = pt;
        ScreenToClient(hwnd, &mut local);
        let child = ChildWindowFromPointEx(hwnd, local, CWP_SKIPINVISIBLE);
        if !child.is_null() && child != hwnd {
            return HTCLIENT;
        }
        // In a maximized window, retain the top-right corner target.
        let y = if m.maximized { y.max(top) } else { y };
        return match btn.button_at(w, x, y - top, buttons(flags)) {
            Some(Button::Close) => HTCLOSE,
            Some(Button::Maximize) => HTMAXBUTTON,
            Some(Button::Minimize) => HTMINBUTTON,
            None => HTCAPTION,
        };
    }
    match m.button_at(w, x, y, buttons(flags)) {
        Some(Button::Close) => HTCLOSE,
        Some(Button::Maximize) => HTMAXBUTTON, // Win11 snap-layout affordance
        Some(Button::Minimize) => HTMINBUTTON,
        _ if x < m.bar && flags & WS_SYSMENU != 0 => HTSYSMENU,
        _ => HTCAPTION,
    }
}

fn button(code: u32) -> Option<Button> {
    match code {
        HTCLOSE => Some(Button::Close),
        HTMAXBUTTON => Some(Button::Maximize),
        HTMINBUTTON => Some(Button::Minimize),
        _ => None,
    }
}

struct Bitmap {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    ptr: *mut u32,
    len: usize,
}
impl Bitmap {
    unsafe fn new(w: i32, h: i32) -> Option<Self> {
        if w <= 0 || h <= 0 || i64::from(w) * i64::from(h) > 16_777_216 {
            return None;
        }
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..zeroed()
            },
            ..zeroed()
        };
        let mut ptr = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
        let old = if bmp.is_null() {
            null_mut()
        } else {
            SelectObject(dc, bmp)
        };
        if old.is_null() || ptr.is_null() {
            DeleteDC(dc);
            DeleteObject(bmp);
            return None;
        }
        Some(Self {
            dc,
            bmp,
            old,
            ptr: ptr.cast(),
            len: (w * h) as usize,
        })
    }
    unsafe fn pixels(&mut self) -> &mut [u32] {
        std::slice::from_raw_parts_mut(self.ptr, self.len)
    }
}
impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

/// Draw buttons into the same buffered pass as their hosting toolbar. No
/// extra title strip, divider, second app name or overlay HWND over the UI.
pub(crate) unsafe fn paint_inline(owner: Option<HWND>, dc: HDC, dirty: RECT) {
    let hwnd = if let Some(hwnd) = owner {
        hwnd
    } else {
        let Some(hwnd) = FRAMES.with_borrow(|map| {
            map.iter()
                .find(|(_, s)| s.placement == Placement::Player)
                .map(|(&k, _)| k as HWND)
        }) else {
            return;
        };
        hwnd
    };
    let Some(state) = lookup(hwnd) else { return };
    if state.placement == Placement::Caption || !framed(hwnd) || IsIconic(hwnd) != 0 {
        return;
    }
    let mut client = RECT::default();
    GetClientRect(hwnd, &mut client);
    let base = metrics(hwnd);
    let width = client.right + 2 * base.side;
    let (m, top) = state.placement.controls(base, width);
    let row = top - base.side;
    if dirty.bottom <= row || dirty.top >= row + m.bar || dirty.right < client.right - m.px(160) {
        return;
    }
    let colors = state.palette();
    let bg = colors.controls;
    let Some(mut layer) = Bitmap::new(m.button, m.bar) else {
        return;
    };
    let ink = if state.active.get() {
        colors.text
    } else {
        mix(bg, colors.text, 172)
    };
    for (i, &b) in buttons(style(hwnd)).iter().enumerate() {
        let left = m.left(width, i) - base.side;
        if left < 0 || left >= dirty.right || left + m.button <= dirty.left {
            continue;
        }
        let (fill, fg) = button_colors(&state, b, bg, colors.text, ink);
        let pixels = layer.pixels();
        pixels.fill(bg.swap_bytes() >> 8);
        paint_button(pixels, m.button as usize, m, b, bg, fill, fg);
        BitBlt(dc, left, row, m.button, m.bar, layer.dc, 0, 0, SRCCOPY);
        GdiFlush();
    }
}

fn button_colors(state: &Chrome, b: Button, bg: u32, text: u32, ink: u32) -> (u32, u32) {
    let down = state.down.get() == Some(b);
    match (state.hot.get() == Some(b), b) {
        (true, Button::Close) => (
            if down {
                rgb(189, 45, 59)
            } else {
                rgb(219, 56, 73)
            },
            rgb(255, 255, 255),
        ),
        (true, _) => (mix(bg, text, if down { 64 } else { 32 }), text),
        _ => (bg, ink),
    }
}

/// Called before BeginPaint so a small exposed rectangle (for example an
/// auto-hidden panel uncovering the top edge) can restore the whole header.
/// No synchronous redraw, no z-order change, and no repaint of the song area.
pub(super) unsafe fn repair_exposed_header(hwnd: HWND) {
    let Some(state) = lookup(hwnd) else { return };
    if !maximized_player_frame(hwnd, &state) {
        return;
    }
    let Some(header) = maximized_header(hwnd) else {
        return;
    };
    let mut damage = RECT::default();
    if GetUpdateRect(hwnd, &mut damage, 0) != 0
        && super::titlebar_pixels::header_exposed(damage.top, damage.bottom, header.bottom)
        && (damage.left > header.left
            || damage.right < header.right
            || damage.top > header.top
            || damage.bottom < header.bottom)
    {
        invalidate_maximized_header(hwnd, &header);
    }
}

unsafe fn maximized_player_frame(hwnd: HWND, state: &Chrome) -> bool {
    state.placement == Placement::Player
        && framed(hwnd)
        && IsZoomed(hwnd) != 0
        && IsWindowVisible(hwnd) != 0
        && IsIconic(hwnd) == 0
}

unsafe fn maximized_header(hwnd: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    if GetClientRect(hwnd, &mut r) == 0 || r.right <= 0 || r.bottom <= 0 {
        return None;
    }
    r.bottom = r.bottom.min(super::titlebar_pixels::player_header_bottom(
        metrics(hwnd),
        r.right,
    ));
    Some(r)
}

unsafe fn invalidate_maximized_header(hwnd: HWND, header: &RECT) {
    RedrawWindow(
        hwnd,
        header,
        null_mut(),
        RDW_INVALIDATE | RDW_NOERASE | RDW_ALLCHILDREN,
    );
}

unsafe fn paint(hwnd: HWND, state: &Chrome) {
    if !framed(hwnd) || IsIconic(hwnd) != 0 || IsWindowVisible(hwnd) == 0 {
        return;
    }
    let mut bounds = RECT::default();
    GetWindowRect(hwnd, &mut bounds);
    let mut r = visible(hwnd, bounds);
    OffsetRect(&mut r, -bounds.left, -bounds.top);
    let w = r.right - r.left;
    let m = metrics(hwnd);
    let colors = state.palette();
    if state.placement != Placement::Caption {
        if maximized_player_frame(hwnd, state) {
            if let Some(header) = maximized_header(hwnd) {
                invalidate_maximized_header(hwnd, &header);
            }
            return;
        }
        // The native border is only the thin anti-aliased surround.
        if m.side > 0 {
            let dc = GetWindowDC(hwnd);
            if !dc.is_null() {
                let brush = GetStockObject(DC_BRUSH) as HBRUSH;
                ExcludeClipRect(
                    dc,
                    r.left + m.side,
                    r.top + m.side,
                    r.right - m.side,
                    r.bottom - m.side,
                );
                SetDCBrushColor(dc, colors.bg);
                FillRect(dc, &r, brush);
                if colors.footer != colors.bg {
                    let mut strip = r;
                    strip.top = strip.top.max(strip.bottom - m.side - m.px(64));
                    SetDCBrushColor(dc, colors.footer);
                    FillRect(dc, &strip, brush);
                }
                ReleaseDC(hwnd, dc);
            }
        }
        // Caption controls are painted only in the client back buffer, never
        // through GetDC on top of children while Windows commits a size.
        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client);
        let (buttons, top) = state.placement.controls(m, client.right + 2 * m.side);
        let area = RECT {
            left: (client.right - m.px(160)).max(0),
            top: top - m.side,
            right: client.right,
            bottom: top - m.side + buttons.bar,
        };
        InvalidateRect(hwnd, &area, 0);
        return;
    }
    let Some(mut bar) = Bitmap::new(w, m.bar) else {
        return;
    };
    let controls = buttons(style(hwnd));
    let dc = bar.dc;
    let pixels = bar.pixels();
    pixels.fill(colors.bg.swap_bytes() >> 8);
    let ink = if state.active.get() {
        colors.text
    } else {
        mix(colors.bg, colors.text, 172)
    };
    let mut title_end = w;
    for (i, &b) in controls.iter().enumerate() {
        let left = m.left(w, i);
        if left < 0 {
            break;
        }
        title_end = left;
        let (bg, fg) = button_colors(state, b, colors.bg, colors.text, ink);
        paint_button(
            &mut pixels[left as usize..],
            w as usize,
            m,
            b,
            colors.bg,
            bg,
            fg,
        );
    }
    let icon = LoadIconW(GetModuleHandleW(null()), 101usize as *const u16);
    let side = m.px(18);
    if !icon.is_null() {
        DrawIconEx(
            dc,
            m.px(14),
            (m.bar - side) / 2,
            icon,
            side,
            side,
            0,
            null_mut(),
            DI_NORMAL,
        );
    }
    let font = CreateFontW(
        -m.px(13),
        0,
        0,
        0,
        500,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        0,
        0,
        CLEARTYPE_QUALITY as u32,
        0,
        windows_sys::w!("Microsoft YaHei UI"),
    );
    let old = SelectObject(dc, font);
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, ink);
    let mut caption = [0u16; 512];
    let n = GetWindowTextW(hwnd, caption.as_mut_ptr(), caption.len() as i32);
    let mut text = RECT {
        left: m.px(41),
        top: 0,
        right: title_end - m.px(6),
        bottom: m.bar,
    };
    if n > 0 && text.right > text.left {
        DrawTextW(
            dc,
            caption.as_ptr(),
            n,
            &mut text,
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
    }
    SelectObject(dc, old);
    DeleteObject(font);
    let target = GetWindowDC(hwnd);
    if target.is_null() {
        return;
    }
    BitBlt(target, r.left, r.top, w, m.bar, dc, 0, 0, SRCCOPY);
    if m.side > 0 {
        let brush = GetStockObject(DC_BRUSH) as HBRUSH;
        let mut strip = RECT {
            top: r.top + m.bar,
            ..r
        };
        ExcludeClipRect(
            target,
            r.left + m.side,
            strip.top,
            r.right - m.side,
            r.bottom - m.side,
        );
        SetDCBrushColor(target, colors.bg);
        FillRect(target, &strip, brush);
        if colors.footer != colors.bg {
            strip.top = strip.top.max(r.bottom - m.side - m.px(64));
            SetDCBrushColor(target, colors.footer);
            FillRect(target, &strip, brush);
        }
    }
    ReleaseDC(hwnd, target);
}

// A GDI region alone has a binary, jagged boundary; a full layered player
// would break live child HWNDs/video. Keep its opaque interior native and
// composite just the partial pixels in four tiny, click-through owned tiles.
// The tiles never take focus, never appear in Alt+Tab, and are destroyed
// automatically with the owner. No desktop capture or matched wallpaper.
unsafe fn clip(hwnd: HWND, w: i32, h: i32, r: i32) -> bool {
    if r == 0 {
        return SetWindowRgn(hwnd, null_mut(), 0) != 0;
    }
    let shape = Shape::new(2 * r, 2 * r, 2 * r);
    let body = CreateRectRgn(0, r, w, h - r);
    let row = CreateRectRgn(0, 0, 0, 0);
    if body.is_null() || row.is_null() {
        DeleteObject(row);
        DeleteObject(body);
        return false;
    }
    for y in 0..r {
        let skip = solid_inset(&shape, r, y);
        for j in [y, h - 1 - y] {
            SetRectRgn(row, skip, j, w - skip, j + 1);
            CombineRgn(body, body, row, RGN_OR);
        }
    }
    DeleteObject(row);
    if SetWindowRgn(hwnd, body, 0) == 0 {
        DeleteObject(body);
        return false;
    }
    true // User32 owns the region from here
}

unsafe fn sync(hwnd: HWND, state: &Chrome) {
    if state.updating.replace(true) {
        return;
    }
    let mut rect = RECT::default();
    GetWindowRect(hwnd, &mut rect);
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    let mut tiles = state.fringe.get();
    let iconic = IsIconic(hwnd) != 0;
    let radius = if !iconic && framed(hwnd) {
        metrics(hwnd).radius.min(w / 2).min(h / 2).max(0)
    } else {
        0
    };
    let show = radius > 0
        && IsWindowVisible(hwnd) != 0
        && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYERED == 0;
    if !show {
        for t in tiles {
            if !t.is_null() && IsWindowVisible(t) != 0 {
                ShowWindow(t, SW_HIDE);
            }
        }
    }
    let key = (w, h, radius);
    if !iconic && key != state.clip.get() && clip(hwnd, w, h, radius) {
        state.clip.set(key);
    }
    if show && state.clip.get() == key {
        let colors = state.palette();
        let key = Some((radius, colors));
        let redraw = state.tile.get() != key;
        let mut ok = true;
        for (i, t) in tiles.iter_mut().enumerate() {
            if t.is_null() {
                *t = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                    windows_sys::w!("STATIC"),
                    null(),
                    WS_POPUP | WS_DISABLED,
                    0,
                    0,
                    0,
                    0,
                    hwnd,
                    null_mut(),
                    GetModuleHandleW(null()),
                    null(),
                );
                if t.is_null() {
                    ok = false;
                    continue;
                }
            }
            let r = radius;
            let right = i & 1 != 0;
            let bottom = i & 2 != 0;
            let origin = POINT {
                x: if right { rect.right - r } else { rect.left },
                y: if bottom { rect.bottom - r } else { rect.top },
            };
            if redraw {
                let Some(mut surface) = Bitmap::new(r, r) else {
                    ok = false;
                    continue;
                };
                let shape = Shape::new(2 * r, 2 * r, 2 * r);
                let pixels = surface.pixels();
                for y in 0..r {
                    for x in 0..r {
                        let sx = if right { r - x - 1 } else { x };
                        let sy = if bottom { r - y - 1 } else { y };
                        pixels[(y * r + x) as usize] = corner_pixel(
                            &shape,
                            sx,
                            sy,
                            if bottom { colors.footer } else { colors.bg },
                        );
                    }
                }
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                if UpdateLayeredWindow(
                    *t,
                    null_mut(),
                    &origin,
                    &SIZE { cx: r, cy: r },
                    surface.dc,
                    &POINT::default(),
                    0,
                    &blend,
                    ULW_ALPHA,
                ) == 0
                {
                    ok = false;
                    continue;
                }
            }
            SetWindowPos(
                *t,
                null_mut(),
                origin.x,
                origin.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
            );
        }
        state.fringe.set(tiles);
        if ok {
            state.tile.set(key);
        }
    }
    state.updating.set(false);
}

// Expose screen-space button locations to Windows accessibility and shell
// clients instead of reporting the metrics of the hidden system caption.
unsafe fn describe(hwnd: HWND, state: &Chrome, info: &mut TITLEBARINFOEX) {
    let m = metrics(hwnd);
    let mut bounds = RECT::default();
    GetWindowRect(hwnd, &mut bounds);
    let r = visible(hwnd, bounds);
    let (m, offset) = state.placement.controls(m, r.right - r.left);
    info.rcTitleBar = RECT {
        left: r.left,
        top: r.top + offset,
        right: r.right,
        bottom: r.top + offset + m.bar,
    };
    info.rgrect.fill(RECT::default());
    info.rgstate.fill(STATE_SYSTEM_INVISIBLE);
    info.rgstate[0] = 0;
    for (i, &b) in buttons(style(hwnd)).iter().enumerate() {
        let slot = match b {
            Button::Minimize => 2,
            Button::Maximize => 3,
            Button::Close => 5,
        };
        let left = r.left + m.left(r.right - r.left, i);
        info.rgrect[slot] = RECT {
            left,
            right: left + m.button,
            top: r.top + offset,
            bottom: r.top + offset + m.bar,
        };
        info.rgstate[slot] = if state.down.get() == Some(b) {
            STATE_SYSTEM_PRESSED
        } else if state.hot.get() == Some(b) {
            STATE_SYSTEM_HOTTRACKED
        } else {
            0
        };
    }
}

fn unpack(lp: LPARAM) -> POINT {
    POINT {
        x: lp as i16 as i32,
        y: (lp >> 16) as i16 as i32,
    }
}

unsafe fn update_window_metadata(
    hwnd: HWND,
    state: &Chrome,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    if state.writing_metadata.get() || style(hwnd) & WS_VISIBLE == 0 {
        return DefSubclassProc(hwnd, msg, wp, lp);
    }
    // DefWindowProc(WM_SETTEXT/WM_SETICON) can paint directly over the client.
    // Temporarily suppress that drawing while updating the real taskbar text.
    // Like the scoped redraw lock in Chromium's Win32 custom frame, updating
    // this style bit is not a ShowWindow call or a frame/region change.
    state.writing_metadata.set(true);
    SetWindowLongW(hwnd, GWL_STYLE, (style(hwnd) & !WS_VISIBLE) as i32);
    let result = DefSubclassProc(hwnd, msg, wp, lp);
    if lookup(hwnd).is_some_and(|current| std::ptr::eq(&*current, state)) {
        SetWindowLongW(hwnd, GWL_STYLE, (style(hwnd) | WS_VISIBLE) as i32);
        state.writing_metadata.set(false);
        // Inline frames have no native title label to redraw. Its foreground
        // controls remain in the same buffered paint as the application.
        if state.placement == Placement::Caption {
            paint(hwnd, state);
        }
    }
    result
}

/// The close target of an owned sheet is the sheet itself. Don't forward
/// an unhandled system command through its owner or let a fading sheet
/// pass the same pointer click to the player's transport or chrome.
fn caption_command(placement: Placement, button: Button, zoomed: bool) -> (u32, usize) {
    if matches!(placement, Placement::Sheet(_)) && button == Button::Close {
        return (WM_CLOSE, 0);
    }
    let command = match button {
        Button::Close => SC_CLOSE,
        Button::Minimize => SC_MINIMIZE,
        Button::Maximize if zoomed => SC_RESTORE,
        Button::Maximize => SC_MAXIMIZE,
    };
    (WM_SYSCOMMAND, command as usize)
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    let Some(state) = lookup(hwnd) else {
        return DefSubclassProc(hwnd, msg, wp, lp);
    };
    match msg {
        WM_NCDESTROY => {
            FRAMES.with_borrow_mut(|all| all.remove(&(hwnd as usize)));
            RemoveWindowSubclass(hwnd, Some(procedure), ID);
            return DefSubclassProc(hwnd, msg, wp, lp);
        }
        WM_STYLECHANGED if state.writing_metadata.get() => {
            return DefSubclassProc(hwnd, msg, wp, lp);
        }
        WM_WINDOWPOSCHANGING if lp != 0 && state.placement == Placement::Player && framed(hwnd) => {
            let pos = &mut *(lp as *mut WINDOWPOS);
            if pos.flags & SWP_NOSIZE == 0 {
                pos.flags |= SWP_DEFERERASE | SWP_NOCOPYBITS;
            }
        }
        WM_WINDOWPOSCHANGED | WM_DPICHANGED | WM_SHOWWINDOW | WM_STYLECHANGED => {
            let result = DefSubclassProc(hwnd, msg, wp, lp);
            if IsWindow(hwnd) != 0 && !state.updating.get() {
                sync(hwnd, &state);
                if msg != WM_WINDOWPOSCHANGED
                    || lp == 0
                    || (*(lp as *const WINDOWPOS)).flags
                        & (SWP_NOSIZE | SWP_SHOWWINDOW | SWP_FRAMECHANGED)
                        != SWP_NOSIZE
                {
                    let changed_size = msg == WM_WINDOWPOSCHANGED
                        && lp != 0
                        && (*(lp as *const WINDOWPOS)).flags & SWP_NOSIZE == 0
                        && state.placement == Placement::Player
                        && framed(hwnd)
                        && IsWindowVisible(hwnd) != 0
                        && IsIconic(hwnd) == 0;
                    if changed_size {
                        RedrawWindow(
                            hwnd,
                            null(),
                            null_mut(),
                            RDW_INVALIDATE
                                | RDW_NOERASE
                                | RDW_ALLCHILDREN
                                | RDW_FRAME
                                | RDW_UPDATENOW,
                        );
                    } else {
                        paint(hwnd, &state);
                    }
                }
            }
            return result;
        }
        _ if !framed(hwnd) => return DefSubclassProc(hwnd, msg, wp, lp),
        WM_NCCALCSIZE if lp != 0 => {
            // RECT is also the first field of NCCALCSIZE_PARAMS when wp != 0.
            let previous = if wp != 0 {
                Some((*(lp as *const NCCALCSIZE_PARAMS)).rgrc[2])
            } else {
                None
            };
            let r = &mut *(lp as *mut RECT);
            let m = metrics(hwnd);
            *r = visible(hwnd, *r);
            r.left += m.side;
            r.top += state.placement.top(m);
            r.right = (r.right - m.side).max(r.left);
            r.bottom = (r.bottom - m.side).max(r.top);
            if state.placement == Placement::Player
                && previous.is_some_and(|old| {
                    old.right - old.left != r.right - r.left
                        || old.bottom - old.top != r.bottom - r.top
                })
            {
                return WVR_REDRAW as LRESULT;
            }
            return 0;
        }
        WM_GETTITLEBARINFOEX if lp != 0 => {
            let info = &mut *(lp as *mut TITLEBARINFOEX);
            if info.cbSize == size_of::<TITLEBARINFOEX>() as u32 {
                describe(hwnd, &state, info);
                return 0;
            }
        }
        NATIVE_DRAW_CAPTION | NATIVE_DRAW_FRAME => return 0,
        WM_NCPAINT => {
            if !state.writing_metadata.get() {
                paint(hwnd, &state);
            }
            return 0;
        }
        WM_NCACTIVATE => {
            state.active.set(wp != 0);
            if wp == 0 {
                state.hot.set(None);
            }
            // The maximized player has no native non-client pixels on screen;
            // allow the activation change without invoking classic caption
            // drawing. Normal and minimized windows keep their old path.
            if maximized_player_frame(hwnd, &state) {
                paint(hwnd, &state);
                return 1;
            }
            let result = DefSubclassProc(hwnd, msg, wp, -1);
            paint(hwnd, &state);
            return result;
        }
        WM_SETTEXT | WM_SETICON => return update_window_metadata(hwnd, &state, msg, wp, lp),
        WM_THEMECHANGED | WM_SYSCOLORCHANGE | WM_SETTINGCHANGE => {
            let result = DefSubclassProc(hwnd, msg, wp, lp);
            sync(hwnd, &state);
            paint(hwnd, &state);
            return result;
        }
        WM_NCHITTEST => {
            if settings::is_closing_window(hwnd) {
                return HTCLIENT as LRESULT;
            }
            return hit(hwnd, unpack(lp)) as LRESULT;
        }
        WM_NCMOUSEMOVE => {
            let hot = button(wp as u32);
            if state.hot.replace(hot) != hot {
                if hot.is_some() {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_NONCLIENT | TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut track);
                }
                paint(hwnd, &state);
            }
            // Let Windows see hover tracking over HTMAXBUTTON for Snap.
            if hot.is_some() && hot != Some(Button::Maximize) {
                return 0;
            }
        }
        WM_NCMOUSELEAVE => {
            if state.down.get().is_none() && state.hot.take().is_some() {
                paint(hwnd, &state);
            }
        }
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if button(wp as u32).is_some() => {
            SetCapture(hwnd);
            if GetCapture() == hwnd {
                state.down.set(button(wp as u32));
                state.hot.set(state.down.get());
                paint(hwnd, &state);
            }
            return 0;
        }
        WM_MOUSEMOVE | WM_LBUTTONUP if state.down.get().is_some() => {
            let mut pt = unpack(lp);
            ClientToScreen(hwnd, &mut pt);
            let hovered = button(hit(hwnd, pt));
            let held = state.down.get();
            if msg == WM_LBUTTONUP {
                state.down.set(None);
                state.hot.set(None);
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
                if let Some(b) = held.filter(|_| held == hovered) {
                    let (message, param) = caption_command(state.placement, b, IsZoomed(hwnd) != 0);
                    PostMessageW(hwnd, message, param, 0);
                }
                paint(hwnd, &state);
            } else {
                let hot = hovered.filter(|_| held == hovered);
                if state.hot.replace(hot) != hot {
                    paint(hwnd, &state);
                }
            }
            return 0;
        }
        WM_CANCELMODE | WM_CAPTURECHANGED if state.down.take().is_some() => {
            state.hot.set(None);
            if msg == WM_CANCELMODE && GetCapture() == hwnd {
                ReleaseCapture();
            }
            paint(hwnd, &state);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maximized_header_handles_focus_and_narrow_top_edge_exposure() {
        thread_local! { static SYSTEM_NCA: Cell<usize> = const { Cell::new(0) }; }
        unsafe extern "system" fn owner_proc(
            hwnd: HWND,
            msg: u32,
            wp: WPARAM,
            lp: LPARAM,
        ) -> LRESULT {
            if msg == WM_NCACTIVATE {
                SYSTEM_NCA.with(|n| n.set(n.get() + 1));
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = windows_sys::w!("Kumori.MaximizedHeaderTest");
            let definition = WNDCLASSW {
                hInstance: instance,
                lpszClassName: class,
                lpfnWndProc: Some(owner_proc),
                ..zeroed()
            };
            assert_ne!(RegisterClassW(&definition), 0);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class,
                null(),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                30,
                32,
                634,
                452,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            assert!(!hwnd.is_null());
            player(hwnd, rgb(31, 34, 38), rgb(220, 226, 230), rgb(30, 34, 37));
            ShowWindow(hwnd, SW_MAXIMIZE);
            assert_ne!(IsZoomed(hwnd), 0);
            let header = maximized_header(hwnd).expect("maximized player header");
            assert_eq!(metrics(hwnd).radius, 0);
            for flag in [0, 1, 0] {
                ValidateRect(hwnd, null());
                let calls = SYSTEM_NCA.with(Cell::get);
                assert_eq!(SendMessageW(hwnd, WM_NCACTIVATE, flag, 0), 1);
                assert_eq!(
                    SYSTEM_NCA.with(Cell::get),
                    calls,
                    "native caption must not paint"
                );
                let mut damage = RECT::default();
                assert_ne!(GetUpdateRect(hwnd, &mut damage, 0), 0);
                assert!(damage.left <= 0 && damage.right >= header.right);
            }
            for narrow in [
                RECT {
                    left: 11,
                    top: 0,
                    right: 14,
                    bottom: 3,
                },
                RECT {
                    left: header.right - 9,
                    top: 2,
                    right: header.right,
                    bottom: 4,
                },
            ] {
                ValidateRect(hwnd, null());
                InvalidateRect(hwnd, &narrow, 0);
                repair_exposed_header(hwnd);
                let mut damage = RECT::default();
                assert_ne!(GetUpdateRect(hwnd, &mut damage, 0), 0);
                assert_eq!(
                    [damage.left, damage.top, damage.right, damage.bottom],
                    [header.left, header.top, header.right, header.bottom]
                );
            }
            ValidateRect(hwnd, null());
            let body = RECT {
                left: 11,
                top: header.bottom + 10,
                right: 14,
                bottom: header.bottom + 16,
            };
            InvalidateRect(hwnd, &body, 0);
            repair_exposed_header(hwnd);
            let mut damage = RECT::default();
            assert_ne!(GetUpdateRect(hwnd, &mut damage, 0), 0);
            assert_eq!(
                damage.top, body.top,
                "lyric scroll shouldn't repaint the caption"
            );
            let hot = lookup(hwnd).unwrap();
            assert!(
                caption_command(hot.placement, Button::Maximize, true).1 == SC_RESTORE as usize
            );
            DestroyWindow(hwnd);
            UnregisterClassW(class, instance);
        }
    }

    #[test]
    fn sheet_close_and_player_buttons_use_separate_commands() {
        for zoomed in [false, true] {
            for width in [760, 900] {
                assert_eq!(
                    caption_command(Placement::Sheet(width), Button::Close, zoomed),
                    (WM_CLOSE, 0)
                );
            }
            for (button, command) in [
                (Button::Close, SC_CLOSE),
                (Button::Minimize, SC_MINIMIZE),
                (
                    Button::Maximize,
                    if zoomed { SC_RESTORE } else { SC_MAXIMIZE },
                ),
            ] {
                assert_eq!(
                    caption_command(Placement::Player, button, zoomed),
                    (WM_SYSCOMMAND, command as usize)
                );
            }
        }
    }

    // Keys the regression to the same message that player() sends when
    // clicking a different track. Runnable on Windows, even without audio.
    #[test]
    fn now_playing_metadata_keeps_hidden_and_visible_window_states() {
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = windows_sys::w!("Kumori.NativeMetadataTest");
            let def = WNDCLASSW {
                lpfnWndProc: Some(DefWindowProcW),
                hInstance: instance,
                lpszClassName: class,
                ..zeroed()
            };
            if RegisterClassW(&def) == 0 {
                panic!("register metadata test window");
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class,
                windows_sys::w!("Kumori Music"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                280,
                160,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            assert!(!hwnd.is_null());
            player(hwnd, themed(BG), themed(MUTED), themed(PANEL));
            for shown in [false, true, false] {
                ShowWindow(hwnd, if shown { SW_SHOWNOACTIVATE } else { SW_HIDE });
                let before = style(hwnd);
                assert_eq!(before & WS_VISIBLE != 0, shown);
                for name in [
                    "Kumori Music",
                    "夜色 - Kumori Music",
                    "Another Track - Kumori Music",
                ] {
                    let wide = wide(name);
                    assert_ne!(SetWindowTextW(hwnd, wide.as_ptr()), 0);
                    assert_eq!(value(hwnd), name);
                    assert_eq!(style(hwnd), before);
                    assert!(!lookup(hwnd).unwrap().writing_metadata.get());
                }
            }
            DestroyWindow(hwnd);
            UnregisterClassW(class, instance);
        }
    }

    #[test]
    fn native_frame_keeps_shell_targets_and_removes_the_clip_in_fullscreen() {
        unsafe {
            let class = windows_sys::w!("Kumori.TitlebarTest");
            let instance = GetModuleHandleW(null());
            let def = WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: Some(DefWindowProcW),
                hInstance: instance,
                lpszClassName: class,
                ..zeroed()
            };
            RegisterClassW(&def);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class,
                windows_sys::w!("Kumori Music"),
                WS_OVERLAPPEDWINDOW,
                64,
                64,
                1000,
                600,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            assert!(!hwnd.is_null());
            player(hwnd, BG, MUTED, PANEL);
            let mut info = TITLEBARINFOEX {
                cbSize: size_of::<TITLEBARINFOEX>() as u32,
                ..zeroed()
            };
            SendMessageW(
                hwnd,
                WM_GETTITLEBARINFOEX,
                0,
                (&mut info as *mut TITLEBARINFOEX) as LPARAM,
            );
            for (i, code) in [(2, HTMINBUTTON), (3, HTMAXBUTTON), (5, HTCLOSE)] {
                let r = info.rgrect[i];
                let x = (r.left + r.right) / 2;
                let y = (r.top + r.bottom) / 2;
                let lp = ((y as u16 as u32) << 16) | x as u16 as u32;
                assert_eq!(
                    SendMessageW(hwnd, WM_NCHITTEST, 0, lp as isize),
                    code as isize
                );
            }
            assert_ne!(info.rgstate[4] & STATE_SYSTEM_INVISIBLE, 0);
            let mut before = RECT::default();
            GetClientRect(hwnd, &mut before);
            let region = CreateRectRgn(0, 0, 0, 0);
            assert_ne!(GetWindowRgn(hwnd, region), 0);
            assert_eq!(PtInRegion(region, 0, 0), 0);
            assert_ne!(PtInRegion(region, 200, 200), 0);
            SetWindowLongW(hwnd, GWL_STYLE, (style(hwnd) & !WS_OVERLAPPEDWINDOW) as i32);
            SetWindowPos(hwnd, null_mut(), 0, 0, 0, 0, FRAME_CHANGE);
            let mut after = RECT::default();
            GetClientRect(hwnd, &mut after);
            assert!(after.bottom > before.bottom);
            assert_eq!(GetWindowRgn(hwnd, region), 0);
            DeleteObject(region);
            DestroyWindow(hwnd);
            assert!(lookup(hwnd).is_none());
            UnregisterClassW(class, instance);
        }
    }
}
