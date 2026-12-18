//! Nonmodal song-request notice anchored to the listen icon. A click captures
//! the review ticket of the card actually painted, not the next pending song.
use super::super::lan_badge_state::Review;
use super::super::listen_icon_vector::{Palette as IconPalette, render as render_anchor};
use super::*;

pub(crate) const LISTEN_ROOM: i32 = 191;
pub(crate) const LISTEN_ACCEPT: i32 = 192;
pub(crate) const LISTEN_DENY: i32 = 193;
pub(crate) const LISTEN_DISMISS: i32 = 194;
const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("KumoriListenNotice");
const WIDTH: i32 = 306;
const HEIGHT: i32 = 126;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ListenRequestNotice {
    pub review: Review,
    pub title: String,
    pub requester: Option<String>,
}

struct Pane {
    owner: HWND,
    notice: Option<ListenRequestNotice>,
    drawn: Option<Review>,
    awaiting: bool,
    event: Option<(Review, Option<bool>)>,
    dpi: i32,
    bounds: Option<(i32, i32, i32, i32)>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct AnchorKey {
    width: i32,
    height: i32,
    palette: IconPalette,
    unread: bool,
    focused: bool,
}

struct AnchorDib {
    key: AnchorKey,
    pixels: Vec<u32>,
    info: BITMAPINFO,
}

thread_local! {
    static ANCHOR_DIB: RefCell<Option<AnchorDib>> = const { RefCell::new(None) };
    static PANES: RefCell<HashMap<usize,Pane>> = RefCell::new(HashMap::new());
    static UNREAD: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn anchor_y(locate_y: i32) -> i32 {
    locate_y - 48
}

fn card_rect(anchor: RECT, canvas: RECT, dpi: i32) -> (i32, i32, i32, i32) {
    let px = |x: i32| x * dpi / 96;
    let (w, h) = (px(WIDTH), px(HEIGHT));
    let y = (anchor.top + anchor.bottom - h) / 2;
    let x = anchor.left - px(8) - w;
    (
        x.clamp(0, (canvas.right - w).max(0)),
        y.clamp(0, (canvas.bottom - h).max(0)),
        w,
        h,
    )
}

pub(super) unsafe fn create(owner: HWND, instance: HINSTANCE) -> HWND {
    static REGISTERED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*REGISTERED.get_or_init(|| {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: CLASS,
            ..zeroed()
        }) != 0
    }) {
        return null_mut();
    }
    let card = CreateWindowExW(
        WS_EX_CONTROLPARENT,
        CLASS,
        null(),
        WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
        0,
        0,
        0,
        0,
        owner,
        null_mut(),
        instance,
        null(),
    );
    if card.is_null() {
        return card;
    }
    PANES.with_borrow_mut(|panes| {
        panes.insert(
            card as usize,
            Pane {
                owner,
                notice: None,
                drawn: None,
                awaiting: false,
                event: None,
                dpi: 96,
                bounds: None,
            },
        );
    });
    UNREAD.set(false);
    for (id, title) in [
        (LISTEN_DENY, "拒绝"),
        (LISTEN_ACCEPT, "接受"),
        (LISTEN_DISMISS, "关闭点歌提示"),
    ] {
        let text = wide(title);
        let child = CreateWindowExW(
            0,
            windows_sys::w!("BUTTON"),
            text.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32,
            0,
            0,
            0,
            0,
            card,
            id as usize as HMENU,
            instance,
            null(),
        );
        if child.is_null() {
            DestroyWindow(card);
            return null_mut();
        }
        SetWindowSubclass(child, Some(button_proc), 1, 0);
    }
    card
}

pub(super) unsafe fn layout(card: HWND, anchor: HWND, canvas: RECT, dpi: i32) {
    if card.is_null() || anchor.is_null() {
        return;
    }
    let mut r = RECT::default();
    if GetWindowRect(anchor, &mut r) == 0 {
        return;
    }
    MapWindowPoints(null_mut(), GetParent(card), (&mut r as *mut RECT).cast(), 2);
    let bounds = card_rect(r, canvas, dpi);
    let changed = PANES.with_borrow_mut(|panes| {
        let Some(p) = panes.get_mut(&(card as usize)) else {
            return false;
        };
        if p.dpi == dpi && p.bounds == Some(bounds) {
            return false;
        }
        p.dpi = dpi;
        p.bounds = Some(bounds);
        true
    });
    if !changed {
        return;
    }
    let (x, y, w, h) = bounds;
    let px = |v: i32| v * dpi / 96;
    SetWindowPos(
        card,
        HWND_TOP,
        x,
        y,
        w,
        h,
        SWP_NOACTIVATE | SWP_NOOWNERZORDER,
    );
    let region = CreateRoundRectRgn(0, 0, w + 1, h + 1, px(24), px(24));
    if !region.is_null() && SetWindowRgn(card, region, 1) == 0 {
        DeleteObject(region);
    }
    for (id, x, y, w, h) in [
        (LISTEN_DENY, 138, 84, 70, 30),
        (LISTEN_ACCEPT, 221, 84, 70, 30),
        (LISTEN_DISMISS, 263, 10, 30, 29),
    ] {
        SetWindowPos(
            GetDlgItem(card, id),
            null_mut(),
            px(x),
            px(y),
            px(w),
            px(h),
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
    sync_visibility(card);
    InvalidateRect(card, null(), 0);
}

unsafe fn sync_visibility(card: HWND) {
    let Some((owner, eligible)) = PANES.with_borrow(|panes| {
        panes.get(&(card as usize)).map(|p| {
            (
                p.owner,
                p.bounds.is_some() && p.notice.is_some() && !p.awaiting,
            )
        })
    }) else {
        return;
    };
    let show = eligible && IsIconic(owner) == 0 && IsWindowVisible(owner) != 0;
    let visible = GetWindowLongW(card, GWL_STYLE) as u32 & WS_VISIBLE != 0;
    if show == visible {
        return;
    }
    if show {
        SetWindowPos(
            card,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
    } else {
        let focus = GetFocus();
        if !focus.is_null() && IsChild(card, focus) != 0 {
            SetFocus(GetDlgItem(owner, LISTEN_ROOM));
        }
        ShowWindow(card, SW_HIDE);
        PANES.with_borrow_mut(|panes| {
            if let Some(p) = panes.get_mut(&(card as usize)) {
                p.drawn = None;
            }
        });
    }
}

pub(super) unsafe fn set(
    card: HWND,
    anchor: HWND,
    unread: bool,
    notice: Option<&ListenRequestNotice>,
) {
    if UNREAD.replace(unread) != unread && !anchor.is_null() {
        // Only repaints the small button, not the main page or lyrics.
        InvalidateRect(anchor, null(), 0);
    }
    if card.is_null() {
        return;
    }
    let changed = PANES.with_borrow_mut(|panes| {
        let Some(p) = panes.get_mut(&(card as usize)) else {
            return false;
        };
        // A held action stays bound to the old ticket until the app consumes it.
        // The next update after consumption owns any dismiss/retry state.
        let resumed = p.awaiting && p.event.is_none();
        if resumed {
            p.awaiting = false;
        }
        if p.notice.as_ref() == notice {
            return resumed;
        }
        if p.drawn != notice.map(|n| n.review) {
            p.drawn = None;
        }
        p.notice = notice.cloned();
        true
    });
    sync_visibility(card);
    if changed && IsWindowVisible(card) != 0 {
        InvalidateRect(card, null(), 0);
    }
}

pub(super) fn take(card: HWND) -> Option<(Review, Option<bool>)> {
    PANES.with_borrow_mut(|p| p.get_mut(&(card as usize))?.event.take())
}

fn anchor_surface(state: &Visual) -> u32 {
    // The rectangular native hit area surrounds the drawn circle, but its
    // pixels must match the actual canvas at this position. In lyrics mode,
    // this is the same cover tint used by pages::paint_lyrics, not flat BG.
    if state.layout.lyrics {
        lyrics_base(state)
    } else {
        BG
    }
}

fn dib_info(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    }
}

unsafe fn paint_anchor_dib(hdc: HDC, rect: RECT, key: AnchorKey) -> bool {
    ANCHOR_DIB.with_borrow_mut(|cache| {
        if cache.as_ref().is_none_or(|bitmap| bitmap.key != key) {
            let (width, height) = (key.width as u32, key.height as u32);
            let pixels = render_anchor(width, height, key.palette, key.unread, key.focused);
            if pixels.len() != (width as usize).saturating_mul(height as usize) {
                return false;
            }
            *cache = Some(AnchorDib {
                key,
                pixels,
                info: dib_info(key.width, key.height),
            });
        }
        let Some(bitmap) = cache.as_ref() else {
            return false;
        };
        // Already rendered at device resolution. The top-down buffer is
        // precomposited onto the exact backdrop; SRCCOPY introduces neither
        // resampling nor a black alpha matte.
        StretchDIBits(
            hdc,
            rect.left,
            rect.top,
            key.width,
            key.height,
            0,
            0,
            key.width,
            key.height,
            bitmap.pixels.as_ptr().cast(),
            &bitmap.info,
            DIB_RGB_COLORS,
            SRCCOPY,
        ) > 0
    })
}

pub(super) unsafe fn draw_anchor(hdc: HDC, draw: &DRAWITEMSTRUCT, state: &Visual) {
    let r = draw.rcItem;
    let (width, height) = (r.right - r.left, r.bottom - r.top);
    if width <= 0 || height <= 0 {
        return;
    }
    let hot = button_hovered(draw.hwndItem);
    let down = draw.itemState & ODS_SELECTED != 0;
    let (surface, mark) = if down {
        (SELECTED, PINK)
    } else if hot {
        (HOVER, TEXT)
    } else {
        (CONTROL, MUTED)
    };
    let backdrop = themed(anchor_surface(state));
    let ink = rgb(246, 240, 237);
    let (face, glyph) = if state.layout.lyrics && !high_contrast_enabled() {
        // The room button is a quiet monoline control on the lyric sheet.
        // Keep its hit area and unread badge; only hover/press gains a disk.
        (
            titlebar_pixels::mix(
                backdrop,
                ink,
                if down {
                    42
                } else if hot {
                    27
                } else {
                    0
                },
            ),
            titlebar_pixels::mix(backdrop, ink, if down || hot { 255 } else { 223 }),
        )
    } else {
        (themed(surface), themed(mark))
    };
    let key = AnchorKey {
        width,
        height,
        palette: IconPalette {
            backdrop,
            face,
            glyph,
            dot: themed(rgb(240, 66, 88)),
            focus: themed(ACCENT),
        },
        unread: UNREAD.get(),
        focused: draw.itemState & (ODS_FOCUS | ODS_DISABLED) == ODS_FOCUS && KEYBOARD_FOCUS.get(),
    };
    if !paint_anchor_dib(hdc, r, key) {
        fill(hdc, &r, backdrop);
    }
}

unsafe fn paint(card: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(card, &mut ps);
    let snapshot = PANES.with_borrow(|p| {
        p.get(&(card as usize))
            .and_then(|p| Some((p.notice.clone()?, p.dpi)))
    });
    if let Some((n, dpi)) = snapshot {
        let px = |i: i32| i * dpi / 96;
        let inset = |x: i32, y: i32, w: i32, h: i32| RECT {
            left: px(x),
            top: px(y),
            right: px(x + w),
            bottom: px(y + h),
        };
        let mut full = RECT::default();
        GetClientRect(card, &mut full);
        let (bold, font, small) = VISUAL.with_borrow(|v| (v.bold, v.font, v.small));
        buffer_paint(hdc, full, |dc| {
            fill(dc, &full, BORDER);
            rounded(dc, inset(1, 1, WIDTH - 2, HEIGHT - 2), px(22), PANEL);
            text(dc, "点歌申请", inset(15, 9, 235, 24), bold, PINK, 0);
            let title = if n.title.trim().is_empty() {
                "网易云歌曲"
            } else {
                &n.title
            };
            text(dc, title, inset(15, 35, WIDTH - 30, 23), font, TEXT, 0);
            if let Some(name) = n.requester.as_deref().filter(|s| !s.trim().is_empty()) {
                text(
                    dc,
                    &format!("来自 {name}"),
                    inset(15, 58, WIDTH - 30, 18),
                    small,
                    MUTED,
                    0,
                );
            }
        });
        PANES.with_borrow_mut(|p| {
            if let Some(p) = p.get_mut(&(card as usize)) {
                p.drawn = Some(n.review);
            }
        });
    }
    EndPaint(card, &ps);
}

unsafe fn paint_action(draw: &DRAWITEMSTRUCT, dpi: i32) {
    let px = |i: i32| (i * dpi / 96).max(1);
    let id = draw.CtlID as i32;
    let r = draw.rcItem;
    let selected = draw.itemState & ODS_SELECTED != 0;
    let hot = button_hovered(draw.hwndItem);
    let surface = if selected {
        SELECTED
    } else if hot {
        HOVER
    } else if id == LISTEN_ACCEPT {
        SELECTED
    } else if id == LISTEN_DISMISS {
        PANEL
    } else {
        CONTROL
    };
    let mark = if id == LISTEN_ACCEPT || selected {
        PINK
    } else if hot {
        TEXT
    } else {
        MUTED
    };
    let font = VISUAL.with_borrow(|v| v.font);
    buffer_paint(draw.hDC, r, |dc| {
        fill(dc, &r, PANEL);
        rounded(dc, r, px(10), surface);
        let label = match id {
            LISTEN_ACCEPT => "接受",
            LISTEN_DENY => "拒绝",
            _ => "×",
        };
        text(dc, label, r, font, mark, DT_CENTER);
        button_focus(dc, draw, dpi);
    });
}

unsafe fn click(card: HWND, id: i32, button: HWND) {
    let owner = PANES.with_borrow_mut(|panes| {
        let p = panes.get_mut(&(card as usize))?;
        let review = p.drawn?;
        if p.notice.as_ref()?.review != review || p.awaiting || p.event.is_some() {
            return None;
        }
        let approval = match id {
            LISTEN_ACCEPT => Some(true),
            LISTEN_DENY => Some(false),
            LISTEN_DISMISS => None,
            _ => return None,
        };
        p.event = Some((review, approval));
        p.awaiting = true;
        Some(p.owner)
    });
    if let Some(owner) = owner {
        sync_visibility(card);
        if PostMessageW(owner, WM_COMMAND, id as usize, button as LPARAM) == 0 {
            PANES.with_borrow_mut(|p| {
                if let Some(p) = p.get_mut(&(card as usize)) {
                    p.event = None;
                    p.awaiting = false;
                }
            });
            sync_visibility(card);
        }
    }
}

unsafe extern "system" fn proc(card: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND if lp != 0 && (wp >> 16) == BN_CLICKED as usize => {
            let id = wp as u16 as i32;
            if matches!(id, LISTEN_ACCEPT | LISTEN_DENY | LISTEN_DISMISS)
                && GetDlgItem(card, id) == lp as HWND
            {
                click(card, id, lp as HWND);
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint(card);
            0
        }
        WM_DRAWITEM if lp != 0 => {
            let dpi = PANES.with_borrow(|p| p.get(&(card as usize)).map(|p| p.dpi).unwrap_or(96));
            paint_action(&*(lp as *const DRAWITEMSTRUCT), dpi);
            1
        }
        WM_NCDESTROY => {
            PANES.with_borrow_mut(|p| p.remove(&(card as usize)));
            DefWindowProcW(card, msg, wp, lp)
        }
        _ => DefWindowProcW(card, msg, wp, lp),
    }
}

#[cfg(test)]
#[test]
fn listen_icon_stays_above_locate_and_notification_stays_left_at_common_dpi() {
    for dpi in [96, 120, 144, 168, 192, 240] {
        let s = |x: i32| x * dpi / 96;
        for (width, height) in [(1080, 620), (1366, 900), (1920, 1080)] {
            let locate = height - 64 - 63;
            let x = width - 62 + (62 - 42) / 2;
            let y = anchor_y(locate);
            let a = RECT {
                left: s(x),
                top: s(y),
                right: s(x + 42),
                bottom: s(y + 42),
            };
            let c = RECT {
                left: 0,
                top: 0,
                right: s(width),
                bottom: s(height),
            };
            let (l, t, w, h) = card_rect(a, c, dpi);
            assert!(a.bottom < s(locate));
            assert!(l >= 0 && t >= 0 && l + w < a.left && t + h < s(height - 64 - 9));
            assert_eq!(a.left + a.right, s(x) + s(x + 42));
        }
    }
}

#[cfg(test)]
#[test]
fn listen_dib_corners_match_the_actual_playback_surface() {
    // Real GDI, no screen, player window, GPU, audio device, or network.
    struct Target(HDC, HBITMAP, HGDIOBJ);
    impl Drop for Target {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.0, self.2);
                DeleteObject(self.1);
                DeleteDC(self.0);
            }
        }
    }
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        assert!(!dc.is_null());
        let mut pixels = null_mut();
        let bmp = CreateDIBSection(
            dc,
            &dib_info(78, 78),
            DIB_RGB_COLORS,
            &mut pixels,
            null_mut(),
            0,
        );
        if bmp.is_null() {
            DeleteDC(dc);
            panic!("test DIB allocation failed");
        }
        let previous = SelectObject(dc, bmp);
        let _target = Target(dc, bmp, previous);
        let old_theme = PALETTE.get();
        let mut state = Visual::default();
        let draw = DRAWITEMSTRUCT {
            rcItem: RECT {
                left: 5,
                top: 7,
                right: 68,
                bottom: 70,
            },
            ..Default::default()
        };
        for (light, lyrics, tint) in [
            (false, false, rgb(35, 25, 42)),
            (true, false, rgb(48, 34, 30)),
            (false, true, rgb(54, 31, 77)),
            (true, true, rgb(33, 50, 55)),
        ] {
            PALETTE.set((light, Accent::Mint));
            state.layout.lyrics = lyrics;
            state.lyrics_surface = tint;
            paint_anchor_case(dc, &draw, &state, themed(if lyrics { tint } else { BG }));
        }
        PALETTE.set(old_theme);
    }
}

#[cfg(test)]
unsafe fn paint_anchor_case(hdc: HDC, draw: &DRAWITEMSTRUCT, state: &Visual, expected: u32) {
    draw_anchor(hdc, draw, state);
    let r = draw.rcItem;
    for x in [r.left, r.right - 1] {
        for y in [r.top, r.bottom - 1] {
            assert_eq!(GetPixel(hdc, x, y), expected, "corner at {x},{y}");
        }
    }
    let middle = (r.left + r.right) / 2;
    let center = (r.top + r.bottom) / 2;
    // The lyric control is intentionally monoline at rest: its center stays
    // transparent. Detect the actual glyph ink instead of requiring the old
    // filled button, and keep the exact background/corner assertions above.
    let mut painted = 0;
    let mut backdrop = 0;
    for y in center - 15..=center + 15 {
        for x in middle - 15..=middle + 15 {
            let pixel = GetPixel(hdc, x, y);
            assert_ne!(pixel, CLR_INVALID);
            painted += usize::from(pixel != expected);
            backdrop += usize::from(pixel == expected);
        }
    }
    assert!(painted > 24, "headphone glyph missing: {painted} pixels");
    if state.layout.lyrics {
        assert_eq!(GetPixel(hdc, middle, center), expected);
        assert!(backdrop > 160, "lyrics headphone should have no solid disk");
    }
}
