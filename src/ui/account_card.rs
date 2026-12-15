use super::*;

const CARD_H: i32 = 404;
const GAP: i32 = 18;
const INSET: i32 = 26;
const QR_SIDE: i32 = 198;

#[derive(Clone, Copy)]
pub(super) struct Card {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Card {
    pub fn login(layout: Geometry, connected: bool) -> Self {
        let max_width = if connected { 504 } else { 796 };
        let w = (layout.right - layout.main).min(max_width);
        let h = if connected { 216 } else { CARD_H };
        let x = layout.main + (layout.right - layout.main - w) / 2;
        let y = 66 + ((layout.footer - 66 - h) / 3).max(10);
        Self { x, y, w, h }
    }

    pub fn left(self) -> Self {
        Self {
            w: (self.w * 2 / 5).min(312),
            ..self
        }
    }

    pub fn right(self) -> Self {
        let offset = self.left().w + GAP;
        Self {
            x: self.x + offset,
            w: self.w - offset,
            ..self
        }
    }

    // All rectangles use logical pixels. Native controls and painted
    // backgrounds share these anchors, avoiding drift at fractional DPI.
    pub fn rect(self, x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
        (self.x + x, self.y + y, w, h)
    }

    pub fn tile(self) -> (i32, i32, i32, i32) {
        let side = QR_SIDE.min(self.w - 2 * INSET);
        self.rect((self.w - side) / 2, 82, side, side)
    }

    pub fn refresh(self) -> (i32, i32, i32, i32) {
        let w = 198.min(self.w - 2 * INSET);
        self.rect((self.w - w) / 2, 316, w, 41)
    }

    pub fn selector(self, email: bool) -> (i32, i32, i32, i32) {
        self.rect(INSET + if email { 84 } else { 4 }, 85, 78, 28)
    }

    pub fn field(self, index: usize) -> (i32, i32, i32, i32) {
        let width = self.w - 2 * INSET - if index == 2 { 122 } else { 0 };
        self.rect(INSET, 144 + index as i32 * 58, width, 35)
    }

    pub fn send_code(self) -> (i32, i32, i32, i32) {
        self.rect(self.w - INSET - 110, 260, 110, 35)
    }

    pub fn submit(self) -> (i32, i32, i32, i32) {
        self.rect(INSET, 316, self.w - 2 * INSET, 41)
    }

    pub fn status(self) -> (i32, i32, i32, i32) {
        self.rect(INSET, 367, self.w - 2 * INSET, 22)
    }
}

fn dpi_rect((x, y, w, h): (i32, i32, i32, i32), dpi: i32) -> RECT {
    let p = |n| n * dpi / 96;
    RECT {
        left: p(x),
        top: p(y),
        right: p(x + w),
        bottom: p(y + h),
    }
}

pub(super) fn status_rect(state: &Visual, qr: bool) -> RECT {
    let card = Card::login(state.layout, false);
    dpi_rect(
        if qr { card.left() } else { card.right() }.status(),
        state.dpi,
    )
}

unsafe fn panel(hdc: HDC, card: Card, dpi: i32) {
    let p = |n| n * dpi / 96;
    rounded(
        hdc,
        dpi_rect((card.x, card.y, card.w, card.h), dpi),
        p(24),
        BORDER,
    );
    rounded(
        hdc,
        dpi_rect(card.rect(1, 1, card.w - 2, card.h - 2), dpi),
        p(24),
        PANEL,
    );
}

pub(super) unsafe fn paint(hdc: HDC, state: &Visual) {
    let connected = state.account.is_some();
    let card = Card::login(state.layout, connected);
    let p = |n| n * state.dpi / 96;
    let r = |rect| dpi_rect(rect, state.dpi);
    let text_in = |label, rect, font, color, flags| {
        text(hdc, label, r(rect), font, color, flags);
    };

    if let Some(account) = &state.account {
        panel(hdc, card, state.dpi);
        let (x, y, w) = (card.x, card.y, card.w);
        rounded(hdc, r(card.rect(28, 24, 44, 44)), p(14), SELECTED);
        draw_mark(hdc, x + 50, y + 46, 20, state.dpi, "\u{e77b}", PINK);
        text_in(
            "网易云账号",
            card.rect(85, 17, w - 112, 40),
            state.bold,
            TEXT,
            0,
        );
        text_in(
            "Kumori Music  ·  已连接",
            card.rect(85, 52, w - 112, 22),
            state.small,
            MUTED,
            0,
        );
        rounded(hdc, r(card.rect(28, 88, w - 56, 55)), p(13), CONTROL);
        if let Some(cover) = &state.avatar {
            cover_image(hdc, cover, r(card.rect(39, 98, 35, 35)), p(35));
        } else {
            circle(hdc, p(x + 39), p(y + 98), p(35), HOVER);
            draw_mark(hdc, x + 56, y + 115, 16, state.dpi, "\u{e77b}", MUTED);
        }
        text_in(account, card.rect(85, 92, w - 123, 46), state.bold, TEXT, 0);
        return;
    }

    let left = card.left();
    let right = card.right();
    for (section, label, sub, glyph) in [
        (left, "扫码登录", "使用网易云音乐 App", "\u{ed14}"),
        (right, "账号密码登录", "使用网易云手机号或邮箱", "\u{e77b}"),
    ] {
        panel(hdc, section, state.dpi);
        rounded(hdc, r(section.rect(INSET, 25, 36, 36)), p(13), SELECTED);
        draw_mark(
            hdc,
            section.x + INSET + 18,
            section.y + 43,
            17,
            state.dpi,
            glyph,
            PINK,
        );
        text_in(
            label,
            section.rect(74, 21, section.w - 92, 30),
            state.bold,
            TEXT,
            0,
        );
        text_in(
            sub,
            section.rect(74, 49, section.w - 92, 21),
            state.small,
            MUTED,
            0,
        );
    }
    let tile = r(left.tile());
    rounded(hdc, tile, p(19), CONTROL);
    if let Some((size, pixels)) = &state.qr {
        // Draw whole QR modules on a high-contrast square. The four clear
        // modules on every edge remain white regardless of app theme.
        let size = *size;
        let module = ((tile.right - tile.left - p(10)) / (size + 8)).max(1);
        let extent = module * (size + 8);
        let origin_x = (tile.left + tile.right - extent) / 2;
        let origin_y = (tile.top + tile.bottom - extent) / 2;
        fill(
            hdc,
            &RECT {
                left: origin_x,
                top: origin_y,
                right: origin_x + extent,
                bottom: origin_y + extent,
            },
            rgb(254, 254, 254),
        );
        for (index, dark) in pixels.iter().enumerate() {
            if *dark {
                let x = origin_x + (4 + index as i32 % size) * module;
                let y = origin_y + (4 + index as i32 / size) * module;
                fill(
                    hdc,
                    &RECT {
                        left: x,
                        top: y,
                        right: x + module,
                        bottom: y + module,
                    },
                    rgb(1, 1, 1),
                );
            }
        }
    } else {
        draw_mark(
            hdc,
            left.x + left.w / 2,
            left.y + 172,
            31,
            state.dpi,
            "\u{ed14}",
            MUTED,
        );
        text_in(
            "等待生成二维码",
            left.rect(INSET, 193, left.w - 2 * INSET, 23),
            state.small,
            MUTED,
            DT_CENTER,
        );
    }
    text_in(
        "扫码后在手机上确认",
        left.rect(INSET, 282, left.w - 2 * INSET, 23),
        state.small,
        MUTED,
        DT_CENTER,
    );
    text_in(
        &state.qr_status,
        left.status(),
        state.small,
        MUTED,
        DT_CENTER,
    );

    let phone = state.auth_method == LoginMethod::Phone;
    rounded(hdc, r(right.rect(INSET, 81, 168, 36)), p(11), CONTROL);
    let labels = if phone {
        ["中国大陆手机号", "密码（也可用短信验证码）", "短信验证码"]
    } else {
        ["网易云账号邮箱", "密码", ""]
    };
    for (index, label) in labels
        .into_iter()
        .filter(|label| !label.is_empty())
        .enumerate()
    {
        let (x, y, w, h) = right.field(index);
        text_in(label, (x, y - 22, w, 20), state.small, MUTED, 0);
        rounded(hdc, r((x, y, w, h)), p(11), CONTROL);
    }
    text_in(
        &state.account_status,
        right.status(),
        state.small,
        MUTED,
        DT_CENTER,
    );
}

pub(super) unsafe fn draw_button(dc: HDC, draw: &DRAWITEMSTRUCT, state: &Visual) -> bool {
    let id = draw.CtlID as i32;
    let selector = matches!(id, PHONE | EMAIL);
    if !selector && !matches!(id, QR | AUTH_SUBMIT | AUTH_LOGOUT | SEND_CODE) {
        return false;
    }
    let rect = draw.rcItem;
    let p = |v| v * state.dpi / 96;
    let hover = POINTER.get() == draw.hwndItem;
    let pressed = draw.itemState & ODS_SELECTED != 0;
    let disabled = draw.itemState & ODS_DISABLED != 0;
    let current = (id == PHONE && state.auth_method == LoginMethod::Phone)
        || (id == EMAIL && state.auth_method != LoginMethod::Phone);
    let surface = if selector { CONTROL } else { PANEL };
    // Draw into the same buffer as the other owner-drawn controls. Writing
    // directly to draw.hDC here leaves the later BitBlt full of black pixels.
    fill(dc, &rect, surface);
    let color = if disabled {
        surface
    } else if id == AUTH_SUBMIT {
        if pressed {
            rgb(239, 110, 138)
        } else {
            ACCENT_FILL
        }
    } else if pressed || current {
        SELECTED
    } else if hover {
        HOVER
    } else {
        CONTROL
    };
    rounded(dc, rect, p(11), color);
    let color = if disabled {
        DISABLED
    } else if id == AUTH_SUBMIT {
        INK
    } else {
        TEXT
    };
    text(
        dc,
        &value(draw.hwndItem),
        rect,
        state.font,
        color,
        DT_CENTER,
    );
    button_focus(dc, draw, state.dpi);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_column_controls_fit_at_supported_dpi() {
        for (width, height) in [(1000, 575), (1054, 588), (1200, 660), (1900, 1060)] {
            let g = Geometry {
                width,
                height,
                main: 62,
                right: width - 62,
                footer: height - 64,
                lyrics: false,
            };
            let card = Card::login(g, false);
            let (left, right) = (card.left(), card.right());
            assert_eq!(2 * card.x + card.w, width);
            for dpi in [96, 120, 144, 168, 192, 240, 288] {
                let bounds = |pane: Card| dpi_rect((pane.x, pane.y, pane.w, pane.h), dpi);
                let (l, r) = (bounds(left), bounds(right));
                let inside = |pane: RECT, rect: RECT| {
                    pane.left < rect.left
                        && rect.left < rect.right
                        && rect.right < pane.right
                        && pane.top < rect.top
                        && rect.top < rect.bottom
                        && rect.bottom < pane.bottom
                };
                assert!(l.right < r.left);
                for region in [left.tile(), left.refresh(), left.status()] {
                    assert!(inside(l, dpi_rect(region, dpi)));
                }
                for region in [
                    right.selector(false),
                    right.selector(true),
                    right.field(0),
                    right.field(1),
                    right.field(2),
                    right.send_code(),
                    right.submit(),
                    right.status(),
                ] {
                    assert!(inside(r, dpi_rect(region, dpi)));
                }
                assert!(dpi_rect(left.tile(), dpi).bottom < dpi_rect(left.refresh(), dpi).top);
                assert!(
                    dpi_rect(right.field(2), dpi).right < dpi_rect(right.send_code(), dpi).left
                );
                assert!(dpi_rect(right.field(2), dpi).bottom < dpi_rect(right.submit(), dpi).top);
                assert!(r.bottom < (g.footer - 10) * dpi / 96);
            }
        }
    }

    #[test]
    fn refresh_and_submit_paint_into_the_buffer_in_both_themes() {
        unsafe {
            let surface_dc = GetDC(null_mut());
            let dc = CreateCompatibleDC(surface_dc);
            let bitmap = CreateCompatibleBitmap(surface_dc, 110, 40);
            ReleaseDC(null_mut(), surface_dc);
            assert!(!dc.is_null() && !bitmap.is_null());
            let old = SelectObject(dc, bitmap);
            let rect = RECT {
                left: 0,
                top: 0,
                right: 110,
                bottom: 40,
            };
            let old_palette = PALETTE.get();
            for light in [false, true] {
                PALETTE.set((light, Accent::Mint));
                for id in [QR, AUTH_SUBMIT, PHONE, EMAIL, SEND_CODE] {
                    fill(dc, &rect, rgb(32, 1, 99));
                    let draw = DRAWITEMSTRUCT {
                        CtlType: ODT_BUTTON,
                        CtlID: id as u32,
                        hDC: dc,
                        rcItem: rect,
                        ..zeroed()
                    };
                    super::super::draw_button(&draw);
                    // Check both the rounded button's body and the card pixels at
                    // its corner. The former bug copied solid black over both.
                    assert_eq!(
                        GetPixel(dc, 55, 5),
                        themed(if id == AUTH_SUBMIT {
                            ACCENT_FILL
                        } else if id == EMAIL {
                            SELECTED
                        } else {
                            CONTROL
                        })
                    );
                    assert_eq!(
                        GetPixel(dc, 0, 0),
                        themed(if matches!(id, PHONE | EMAIL) {
                            CONTROL
                        } else {
                            PANEL
                        })
                    );
                }
            }
            PALETTE.set(old_palette);
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
        }
    }
}
