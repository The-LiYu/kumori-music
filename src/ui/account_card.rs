use super::*;

#[derive(Clone, Copy)]
pub(super) struct Card {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Card {
    pub fn login(layout: Geometry, method: LoginMethod, connected: bool) -> Self {
        let w = (layout.right - layout.main).clamp(360, 504);
        let h = match (connected, method) {
            (true, _) => 216,
            (false, LoginMethod::Qr) => 366,
            (false, LoginMethod::Email) => 367,
            (false, LoginMethod::Phone) => 424,
        };
        let x = (layout.width - w) / 2;
        let y = 65 + ((layout.footer - 65 - h) / 3).max(10);
        Self { x, y, w, h }
    }

    pub fn field(self, index: i32) -> (i32, i32, i32) {
        (self.x + 28, self.y + 172 + 60 * index, self.w - 56)
    }

    pub fn submit(self, method: LoginMethod) -> (i32, i32, i32) {
        match method {
            LoginMethod::Qr => (self.x + 241, self.y + 256, self.w - 269),
            LoginMethod::Email => (self.x + 28, self.y + 302, self.w - 56),
            LoginMethod::Phone => (self.x + 28, self.y + 362, self.w - 56),
        }
    }
}

pub(super) unsafe fn paint(hdc: HDC, state: &Visual) {
    let connected = state.account.is_some();
    let method = state.auth_method;
    let Card { x, y, w, h } = Card::login(state.layout, method, connected);
    let card = Card { x, y, w, h };
    let p = |n| n * state.dpi / 96;
    let rect = |x, y, w, h| RECT {
        left: p(x),
        top: p(y),
        right: p(x + w),
        bottom: p(y + h),
    };
    let write = |label: &str, x, y, w, h, font, color, flags| {
        text(hdc, label, rect(x, y, w, h), font, color, flags);
    };
    rounded(hdc, rect(x, y, w, h), p(24), BORDER);
    rounded(hdc, rect(x + 1, y + 1, w - 2, h - 2), p(24), PANEL);
    rounded(hdc, rect(x + 28, y + 24, 44, 44), p(14), SELECTED);
    draw_mark(hdc, x + 50, y + 46, 20, state.dpi, "\u{e77b}", PINK);
    write(
        if connected {
            "网易云账号"
        } else {
            "登录网易云"
        },
        x + 85,
        y + 17,
        w - 112,
        40,
        state.bold,
        TEXT,
        0,
    );
    write(
        if connected {
            "Kumori Music  ·  已连接"
        } else {
            "同步歌单、收藏和播放记录"
        },
        x + 85,
        y + 52,
        w - 112,
        22,
        state.small,
        MUTED,
        0,
    );
    if let Some(account) = &state.account {
        rounded(hdc, rect(x + 28, y + 88, w - 56, 55), p(13), CONTROL);
        if let Some(cover) = &state.avatar {
            cover_image(hdc, cover, rect(x + 39, y + 98, 35, 35), p(35));
        } else {
            circle(hdc, p(x + 39), p(y + 98), p(35), HOVER);
            draw_mark(hdc, x + 56, y + 115, 16, state.dpi, "\u{e77b}", MUTED);
        }
        write(account, x + 85, y + 92, w - 123, 46, state.bold, TEXT, 0);
        return;
    }
    rounded(hdc, rect(x + 28, y + 95, w - 56, 43), p(15), CONTROL);
    if method == LoginMethod::Qr {
        let tile = rect(x + 28, y + 155, 188, 188);
        rounded(hdc, tile, p(18), CONTROL);
        if let Some((size, pixels)) = &state.qr {
            let size = *size;
            // Whole modules, four-module quiet zone, no image interpolation.
            let module = (p(164) / (size + 8)).max(1);
            let extent = module * (size + 8);
            let left = (tile.left + tile.right - extent) / 2;
            let top = (tile.top + tile.bottom - extent) / 2;
            fill(
                hdc,
                &RECT {
                    left,
                    top,
                    right: left + extent,
                    bottom: top + extent,
                },
                rgb(254, 254, 254),
            );
            for (index, dark) in pixels.iter().enumerate() {
                if *dark {
                    let x = left + (4 + index as i32 % size) * module;
                    let y = top + (4 + index as i32 / size) * module;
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
            draw_mark(hdc, x + 122, y + 230, 30, state.dpi, "\u{ed14}", MUTED);
            write(
                "等待生成二维码",
                x + 33,
                y + 254,
                178,
                26,
                state.small,
                MUTED,
                DT_CENTER,
            );
        }
        let col = x + 241;
        let col_width = w - 269;
        write(
            "用手机扫码",
            col,
            y + 166,
            col_width,
            32,
            state.bold,
            TEXT,
            0,
        );
        write(
            "打开网易云音乐 App",
            col,
            y + 203,
            col_width,
            22,
            state.small,
            MUTED,
            0,
        );
        write(
            "扫描后在手机上确认登录",
            col,
            y + 226,
            col_width,
            22,
            state.small,
            MUTED,
            0,
        );
        return;
    }
    let labels = match method {
        LoginMethod::Phone => ["中国大陆手机号", "密码（使用验证码时可留空）", "短信验证码"],
        _ => ["网易云账号邮箱", "密码", ""],
    };
    let count = if method == LoginMethod::Phone { 3 } else { 2 };
    for (i, label) in labels[..count].iter().enumerate() {
        let (fx, fy, fw) = card.field(i as i32);
        let input_w = if i == 2 { fw - 116 } else { fw };
        write(label, fx, fy - 22, fw, 20, state.small, MUTED, 0);
        rounded(hdc, rect(fx, fy, input_w, 35), p(11), CONTROL);
    }
}

pub(super) unsafe fn draw_button(draw: &DRAWITEMSTRUCT, state: &Visual) -> bool {
    let id = draw.CtlID as i32;
    let tab = matches!(id, QR | PHONE | EMAIL);
    if !tab && !matches!(id, AUTH_SUBMIT | AUTH_LOGOUT | SEND_CODE) {
        return false;
    }
    let rect = draw.rcItem;
    let dc = draw.hDC;
    let p = |v| v * state.dpi / 96;
    let hover = POINTER.get() == draw.hwndItem;
    let pressed = draw.itemState & ODS_SELECTED != 0;
    let disabled = draw.itemState & ODS_DISABLED != 0;
    let current = matches!(
        (state.auth_method, id),
        (LoginMethod::Qr, QR) | (LoginMethod::Phone, PHONE) | (LoginMethod::Email, EMAIL)
    );
    let surface = if tab { CONTROL } else { PANEL };
    fill(dc, &rect, surface);
    let color = if disabled {
        surface
    } else if id == AUTH_SUBMIT {
        PINK
    } else if pressed || current {
        SELECTED
    } else if hover {
        HOVER
    } else {
        surface
    };
    rounded(dc, rect, p(11), color);
    let label = if id == AUTH_SUBMIT && state.auth_method == LoginMethod::Qr && state.qr.is_some() {
        "刷新二维码".to_owned()
    } else {
        value(draw.hwndItem)
    };
    let color = if disabled {
        DISABLED
    } else if id == AUTH_SUBMIT {
        INK
    } else if current {
        TEXT
    } else {
        MUTED
    };
    text(dc, &label, rect, state.font, color, DT_CENTER);
    button_focus(dc, draw, state.dpi);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_cards_fit_without_covering_player_at_minimum_client_size() {
        for (width, height) in [(1000, 575), (1054, 588), (1200, 660), (1900, 1060)] {
            let geometry = Geometry {
                width,
                height,
                main: 62,
                right: width - 62,
                footer: height - 64,
                lyrics: false,
            };
            for method in [LoginMethod::Qr, LoginMethod::Email, LoginMethod::Phone] {
                let card = Card::login(geometry, method, false);
                assert_eq!(2 * card.x + card.w, width);
                assert!(card.y + card.h < geometry.footer - 5);
                let (x, y, w) = card.submit(method);
                assert!(x >= card.x + 24 && x + w <= card.x + card.w - 24);
                assert!(y + 40 <= card.y + card.h - 20);
                if method == LoginMethod::Phone {
                    assert!(card.field(2).1 + 35 < y);
                }
            }
        }
    }
}
