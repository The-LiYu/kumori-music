//! Modeless Kumori listening room. The lobby joins by invitation; a separate form configures hosting.
//! queue and permission state; this window only reports explicit user actions.
use super::forward_port::{complete_same_port, external_port};
use super::native::{theme_brand_for, titlebar, titlebar_pixels::CORNER};
use crate::{
    covers::{self, Cover},
    lan_room::{ChatMessage, Member, ParsedInvitation, parse_invitation},
};
use std::{
    cell::RefCell,
    collections::HashMap,
    net::{Ipv4Addr, SocketAddrV4},
    ptr::null_mut,
    sync::{OnceLock, mpsc},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{
        LibraryLoader::GetModuleHandleW,
        SystemServices::{SS_CENTERIMAGE, SS_ENDELLIPSIS, SS_NOPREFIX},
    },
    UI::{
        Controls::*,
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::*,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Host {
        bind: String,
        nickname: String,
        remote: bool,
        split: bool,
        endpoint: String,
    },
    Join {
        invitation: String,
        nickname: String,
    },
    Submit {
        track_id: u64,
    },
    Decide {
        epoch: u64,
        request_id: u64,
        approve: bool,
    },
    Chat {
        text: String,
    },
    Transfer {
        member_id: u64,
    },
    Leave,
    OpenSplitter,
    PlayApproved,
    RenewInvite,
    SubmitCurrent,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    #[default]
    Offline,
    Host,
    Guest,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: u64,
    pub title: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Model {
    pub role: Role,
    pub remote: bool,
    pub invitation: String,
    pub status: String,
    pub members: Vec<Member>, // controller always first, regardless of TCP relay ownership
    pub self_id: u64,
    pub messages: Vec<ChatMessage>,
    pub default_nick: String,
    pub bind_hint: String,
    pub listen_addr: Option<SocketAddrV4>,
    pub can_invite: bool,
    pub is_creator: bool,
    pub host_epoch: Option<u64>,
    pub queue: Vec<String>,
    pub requests: Vec<Request>,
}

const WIDTH: i32 = 856;
const HEIGHT: i32 = 616;
const STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
const HOST: i32 = 200;
const JOIN: i32 = 201;
const SUBMIT: i32 = 202;
const APPROVE: i32 = 203;
const REJECT: i32 = 204;
const LEAVE: i32 = 205;
const COPY: i32 = 206;
const PLAY_APPROVED: i32 = 207;
const SUBMIT_CURRENT: i32 = 208;
const RENEW: i32 = 209;
const SEND: i32 = 210;
const LAN: i32 = 211;
const REMOTE: i32 = 212;
const VPN: i32 = 213;
const TCP: i32 = 214;
const APPLY_PORT: i32 = 215;
const SPLIT_MODE: i32 = 216;
const OPEN_SPLITTER: i32 = 217;
const ENTER_CREATE: i32 = 218;
const BACK_TO_JOIN: i32 = 219;
const NICK: i32 = 221;
const ADDRESS: i32 = 222;
const INVITE_INPUT: i32 = 223;
const SONG: i32 = 224;
const INVITE: i32 = 225;
const MEMBERS: i32 = 226;
const CHATS: i32 = 227;
const MESSAGE: i32 = 228;
const ONLINE_COUNT: i32 = 229;
const REQUEST: i32 = 230;
const STATUS: i32 = 231;
const ROLE: i32 = 232;
const HINT: i32 = 233;
const FOOTER: i32 = 235;
const ENDPOINT: i32 = 236;
const CONNECTION: i32 = 237;
const SUBTITLE: i32 = 238;
const BIND_NOTE: i32 = 239;
const ENDPOINT_LABEL: i32 = 240;
const JOIN_NOTE: i32 = 241;
const SHARING_NOTE: i32 = 242;
const HEADING: i32 = 243;
const JOIN_GUIDE: i32 = 244;
const JOIN_TITLE: i32 = 245;
const LOCAL_NOTE: i32 = 247;
const BIND_LABEL: i32 = 248;
const GUEST_NOTE: i32 = 249;
const PORT_NOTE: i32 = 250;
const SPLIT_NOTE: i32 = 251;
const TUNNEL_GUIDANCE: i32 = 252;
const OPEN_TIMER: usize = 4;
const ONLINE_CARD: [i32; 4] = [236, 14, 604, 524];
const ACTION_LIMIT: usize = 32;
const MEMBER_HEIGHT: i32 = 60;
const MAX_CHAT: usize = 256;
const AVATAR_READY: u32 = WM_APP + 108;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Palette {
    bg: u32,
    panel: u32,
    button: u32,
    press: u32,
    text: u32,
    focus: u32,
    muted: u32,
    mine: u32,
    avatar: u32,
    alert: u32,
    primary: u32,
    hover: u32,
    border: u32,
    dark: bool,
}
const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}
// Use the same preset as the player and Settings, including changes within
// the same light/dark mode. Destructive actions keep their own semantic color.
impl Palette {
    fn new(dark: bool) -> Self {
        let tone = |night, day| if dark { night } else { day };
        let theme = theme_brand_for(dark);
        Self {
            bg: theme.sheet.canvas,
            panel: theme.sheet.card,
            button: theme.sheet.control,
            hover: theme.player.hover,
            border: blend(theme.sheet.card, theme.ink, 34),
            press: theme.pressed,
            text: tone(rgb(255, 255, 255), rgb(31, 34, 37)),
            focus: theme.ink,
            muted: tone(rgb(187, 189, 195), rgb(80, 86, 93)),
            mine: theme.selected,
            avatar: theme.selected,
            alert: tone(rgb(255, 142, 151), rgb(167, 43, 65)),
            primary: theme.selected,
            dark,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Route {
    #[default]
    Local,
    Virtual,
    Forward,
    Split,
}
impl Route {
    fn remote(self) -> bool {
        self != Self::Local
    }
    fn active(self, id: i32) -> bool {
        match id {
            LAN => self == Self::Local,
            REMOTE => self.remote(),
            VPN => self == Self::Virtual,
            TCP => self == Self::Forward,
            SPLIT_MODE => self == Self::Split,
            _ => false,
        }
    }
    fn select(self, id: i32) -> Self {
        match id {
            LAN => Self::Local,
            REMOTE if !self.remote() => Self::Virtual,
            VPN if self.remote() => Self::Virtual,
            TCP if self.remote() => Self::Forward,
            SPLIT_MODE if self.remote() => Self::Split,
            _ => self,
        }
    }
    fn slot(self) -> usize {
        match self {
            Self::Local => 0,
            Self::Virtual => 1,
            Self::Forward => 2,
            Self::Split => 3,
        }
    }
    fn endpoint_slot(self) -> Option<usize> {
        match self {
            Self::Forward => Some(0),
            Self::Split => Some(1),
            Self::Local | Self::Virtual => None,
        }
    }
    fn hint(self, local: &str) -> &str {
        match self {
            Self::Local => local,
            Self::Virtual | Self::Forward => "",
            Self::Split => "127.0.0.1:48370",
        }
    }
    fn defaults(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Local => (
                "和朋友在同一局域网？直接创建，复制完整邀请即可。",
                "局域网地址",
                "复制邀请后私发给朋友。只接受同一私有子网的连接。",
            ),
            Self::Virtual => (
                "你和朋友都已经接入同一个虚拟网络时，选择虚拟组网。",
                "虚拟网卡 IPv4",
                "只填虚拟 IPv4 就能开房，系统自动选可用端口；也可手填 IPv4:端口。",
            ),
            Self::Forward => (
                "Sakura 只转发「一起听」时，不用分流。先让隧道指向房主的本机监听地址。",
                "本机监听地址",
                "请填本地映射目标；同机 Sakura 通常用 127.0.0.1。",
            ),
            Self::Split => (
                "只有同一台电脑上的「一起听」和 Minecraft Java 共用一个 Sakura 入口时才用。",
                "一起听监听地址",
                "本机端口须和分流器的一起听目标一致，不会自动启动。",
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum LobbyPage {
    #[default]
    Join,
    Create,
}

struct Pane {
    owner: HWND,
    hwnd: HWND,
    notify: u32,
    objects: HashMap<i32, HWND>,
    pending: Vec<Action>,
    model: Option<Model>,
    route: Route,
    page: LobbyPage,
    addresses: [String; 4],
    endpoints: [String; 2],
    opening: Option<Instant>,
    hover: i32,
    focused_edit: i32,
    palette: Palette,
    font: HFONT,
    small: HFONT,
    heading: HFONT,
    bold: HFONT,
    background: HBRUSH,
    panel: HBRUSH,
    control: HBRUSH,
    dpi: u32,
    composing: bool,
    cursor: usize,
    bubbles: Vec<Bubble>,
    avatars: HashMap<String, Option<Cover>>,
    avatar_tx: mpsc::Sender<(String, Option<Cover>)>,
    avatar_rx: mpsc::Receiver<(String, Option<Cover>)>,
    active: usize,
}
impl Drop for Pane {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.font);
            DeleteObject(self.small);
            DeleteObject(self.heading);
            DeleteObject(self.bold);
            DeleteObject(self.panel);
            DeleteObject(self.background);
            DeleteObject(self.control);
        }
    }
}
thread_local! {
    static ROOMS:RefCell<HashMap<usize,Pane>>=RefCell::new(HashMap::new());
}
fn read<T>(hwnd: HWND, f: impl FnOnce(&Pane) -> T) -> Option<T> {
    ROOMS.with_borrow(|rooms| rooms.get(&(hwnd as usize)).map(f))
}
fn change<T>(hwnd: HWND, f: impl FnOnce(&mut Pane) -> T) -> Option<T> {
    ROOMS.with_borrow_mut(|rooms| rooms.get_mut(&(hwnd as usize)).map(f))
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn px(v: i32, dpi: u32) -> i32 {
    ((v as i64 * dpi as i64 + 48) / 96) as i32
}
fn private_bind(s: &str) -> bool {
    s.parse::<SocketAddrV4>().is_ok_and(|addr| {
        addr.port() != 0 && addr.ip().is_private() && *addr.ip() != Ipv4Addr::UNSPECIFIED
    })
}
// Syntax only. The transport owns address policy, interface checks,
// DNS and authentication. Neither editing nor switching tabs opens a socket.
fn concrete_bind(s: &str) -> bool {
    s.parse::<SocketAddrV4>().is_ok_and(|a| {
        let ip = *a.ip();
        a.port() != 0
            && !ip.is_unspecified()
            && !ip.is_multicast()
            && !ip.is_broadcast()
            && !ip.is_link_local()
            && ip.octets()[0] != 0
    })
}
fn endpoint_syntax(s: &str) -> bool {
    let Some((name, port)) = s.rsplit_once(':') else {
        return false;
    };
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|x| {
            !x.is_empty()
                && x.len() <= 63
                && !x.starts_with('-')
                && !x.ends_with('-')
                && x.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|p| p != 0)
}
fn virtual_bind(text: &str) -> Option<SocketAddrV4> {
    let trimmed = text.trim();
    let address = if let Ok(ip) = trimmed.parse::<Ipv4Addr>() {
        // Automatic selection happens atomically at the transport bind.
        SocketAddrV4::new(ip, 0)
    } else {
        let explicit = trimmed.parse::<SocketAddrV4>().ok()?;
        if explicit.port() == 0 {
            return None;
        }
        explicit
    };
    let ip = *address.ip();
    let unicast = (1..224).contains(&ip.octets()[0]) && !ip.is_loopback() && !ip.is_link_local();
    unicast.then_some(address)
}
fn host_request(
    route: Route,
    local: &str,
    advertised: &str,
    nickname: String,
) -> Result<Action, &'static str> {
    let local = local.trim();
    let (bind, endpoint) = match route {
        Route::Local if private_bind(local) => (local.to_owned(), ""),
        Route::Local => return Err("请填写本机的局域网 IPv4 和端口，例如 192.168.1.20:48370。"),
        Route::Virtual => {
            let addr = virtual_bind(local)
                .ok_or("请填本机虚拟网卡 IPv4。自动选端口时只填 IP；手填端口需为 1 到 65535。")?;
            (addr.to_string(), "")
        }
        Route::Forward if !concrete_bind(local) => {
            return Err("请填写本机 IPv4:目标端口。端口以 Sakura 等转发工具的本地映射配置为准。");
        }
        Route::Split
            if !local
                .parse::<SocketAddrV4>()
                .is_ok_and(|a| *a.ip() == Ipv4Addr::LOCALHOST && a.port() != 0) =>
        {
            return Err("端口分流请填 127.0.0.1:一起听目标端口，应与分流器设置一致。");
        }
        Route::Forward | Route::Split if !endpoint_syntax(advertised.trim()) => {
            return Err("请填写转发服务给出的域名或 IPv4 和端口，不要添加网址前缀。");
        }
        Route::Forward | Route::Split => (local.to_owned(), advertised.trim()),
    };
    Ok(Action::Host {
        bind,
        nickname,
        remote: route.remote(),
        split: route == Route::Split,
        endpoint: endpoint.into(),
    })
}
fn join_request(raw: &str, nickname: String) -> Result<Action, String> {
    let invitation = raw.trim();
    parse_invitation(invitation)?;
    Ok(Action::Join {
        invitation: invitation.into(),
        nickname,
    })
}
fn song_id(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u64>()
        .ok()
        .filter(|id| (1..=9_007_199_254_740_991).contains(id))
}
fn printable(s: &str, max: usize) -> String {
    s.chars()
        .map(|c| {
            if c.is_control()
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{2028}'|'\u{2029}')
            {
                ' '
            } else {
                c
            }
        })
        .take(max)
        .collect()
}

fn chat_text(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty() && s.chars().count() <= MAX_CHAT && printable(s, MAX_CHAT) == s)
        .then(|| s.to_owned())
}
fn transfer_allowed(model: &Model, target: u64) -> bool {
    model.role == Role::Host
        && model.members.first().is_some_and(|m| m.id == model.self_id)
        && target != model.self_id
        && model.members.iter().skip(1).any(|m| m.id == target)
}
fn cdn_avatar(raw: &str) -> bool {
    let Some((host, path)) = raw.strip_prefix("https://").and_then(|s| s.split_once('/')) else {
        return false;
    };
    let Some(server) = host
        .strip_suffix(".music.126.net")
        .and_then(|h| h.strip_prefix('p'))
    else {
        return false;
    };
    let digits = server.strip_suffix(['a', 'b']).unwrap_or(server);
    raw.len() <= 384
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && !path.is_empty()
        && !path.contains(['?', '#', '\\'])
        && !path.contains("..")
        && path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/_-+=.%~".contains(&c))
}
fn member_at(y: i32, offset: i32, height: i32, count: usize) -> Option<usize> {
    if y < 0 || offset < 0 || height <= 0 {
        return None;
    }
    let idx = ((y + offset) / height) as usize;
    (idx < count).then_some(idx)
}
fn display_name(m: &Member, me: u64) -> String {
    let label = printable(&m.nick, 32);
    if m.id == me {
        format!("{label} · 我")
    } else {
        label
    }
}
fn identity(m: &Member) -> String {
    if let Some(id) = m.netease_id.filter(|v| *v > 0) {
        format!("ID {id}")
    } else {
        format!("访客 · #{}", m.id)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Show {
    Static,
    Offline,
    Entry,
    Creation,
    Direct,
    Remote,
    Forwarded,
    Advertised,
    Split,
    Online,
    Host,
    Guest,
}
#[derive(Clone, Copy)]
enum Kind {
    Label,
    Input(u32),
    List,
    Button,
}
struct View {
    id: i32,
    text: &'static str,
    rect: [i32; 4],
    kind: Kind,
    group: Show,
}
use Kind::*;
use Show::*;
const fn v(id: i32, text: &'static str, rect: [i32; 4], kind: Kind, group: Show) -> View {
    View {
        id,
        text,
        rect,
        kind,
        group,
    }
}
// Input rectangles also include their padded, owner-painted surround.
// The editable child is inset at layout time so IME, focus and Ctrl+V remain native.
const VIEWS: &[View] = &[
    // The two lobby pages share a single card. Page navigation sits beside
    // the inline caption, leaving the 38 DIP close target unobstructed.
    v(
        JOIN_TITLE,
        "一起听  ·  加入房间",
        [40, 24, 300, 38],
        Label,
        Entry,
    ),
    v(ENTER_CREATE, "创建房间", [654, 26, 122, 34], Button, Entry),
    v(
        JOIN_GUIDE,
        "粘贴房主发来的完整邀请，直接加入。",
        [40, 76, 776, 29],
        Label,
        Entry,
    ),
    v(
        INVITE_INPUT,
        "粘贴完整邀请",
        [40, 114, 776, 42],
        Input(768),
        Entry,
    ),
    v(JOIN_NOTE, "", [40, 164, 776, 26], Label, Entry),
    v(
        HEADING,
        "一起听  ·  创建房间",
        [40, 24, 300, 38],
        Label,
        Creation,
    ),
    v(
        BACK_TO_JOIN,
        "‹  返回加入",
        [654, 26, 122, 34],
        Button,
        Creation,
    ),
    v(LAN, "局域网", [40, 76, 382, 38], Button, Creation),
    v(REMOTE, "异地联机", [434, 76, 382, 38], Button, Creation),
    v(VPN, "虚拟组网", [40, 124, 250, 34], Button, Remote),
    v(TCP, "TCP 转发", [302, 124, 252, 34], Button, Remote),
    v(
        SPLIT_MODE,
        "高级：共用一个入口",
        [566, 124, 250, 34],
        Button,
        Remote,
    ),
    v(SUBTITLE, "", [40, 166, 776, 29], Label, Creation),
    v(
        BIND_LABEL,
        "局域网地址",
        [40, 203, 116, 38],
        Label,
        Creation,
    ),
    v(
        ADDRESS,
        "IPv4:端口",
        [168, 203, 648, 38],
        Input(55),
        Creation,
    ),
    v(
        ENDPOINT_LABEL,
        "对外入口",
        [40, 251, 116, 38],
        Label,
        Advertised,
    ),
    v(
        ENDPOINT,
        "转发域名或 IPv4:端口，例如 room.example.org:22001",
        [168, 251, 648, 38],
        Input(260),
        Advertised,
    ),
    v(LOCAL_NOTE, "", [40, 252, 776, 25], Label, Direct),
    v(BIND_NOTE, "", [40, 280, 776, 25], Label, Direct),
    v(PORT_NOTE, "", [40, 298, 612, 28], Label, Forwarded),
    v(
        APPLY_PORT,
        "用对外端口",
        [666, 297, 150, 31],
        Button,
        Forwarded,
    ),
    v(SPLIT_NOTE, "", [40, 298, 612, 28], Label, Split),
    v(
        OPEN_SPLITTER,
        "打开分流器",
        [666, 297, 150, 31],
        Button,
        Split,
    ),
    v(
        TUNNEL_GUIDANCE,
        "使用别人搭建的隧道？向搭建者索取公网地址和端口。",
        [40, 331, 776, 22],
        Label,
        Forwarded,
    ),
    v(2, "我的昵称（选填）", [40, 375, 125, 38], Label, Offline),
    v(
        NICK,
        "留空则显示访客",
        [168, 375, 648, 38],
        Input(40),
        Offline,
    ),
    v(
        3,
        "已登录时，房间会展示你的网易云 ID 和头像。",
        [168, 417, 648, 23],
        Label,
        Offline,
    ),
    v(
        SHARING_NOTE,
        "各自播放，不传音频或登录凭据。请只把邀请发给可信好友。",
        [40, 461, 612, 21],
        Label,
        Offline,
    ),
    v(JOIN, "加入房间", [666, 463, 150, 43], Button, Entry),
    v(HOST, "创建房间", [666, 463, 150, 43], Button, Creation),
    v(ONLINE_COUNT, "在线 0 人", [26, 21, 192, 38], Label, Online),
    v(CONNECTION, "", [26, 62, 198, 26], Label, Online),
    v(MEMBERS, "房间成员", [12, 95, 213, 438], List, Online),
    v(ROLE, "房间聊天", [258, 20, 182, 46], Label, Online),
    v(COPY, "复制邀请", [458, 25, 100, 36], Button, Host),
    v(RENEW, "换邀请码", [568, 25, 100, 36], Button, Host),
    v(LEAVE, "退出房间", [678, 25, 102, 36], Button, Online),
    v(CHATS, "聊天记录", [248, 76, 580, 257], List, Online),
    v(
        MESSAGE,
        "输入消息，按 Enter 发送",
        [258, 343, 458, 38],
        Input(512),
        Online,
    ),
    v(SEND, "发送", [728, 343, 88, 38], Button, Online),
    v(REQUEST, "暂无点歌申请", [258, 400, 558, 30], Label, Host),
    v(APPROVE, "批准并加入队列", [258, 439, 154, 37], Button, Host),
    v(REJECT, "拒绝", [424, 439, 88, 37], Button, Host),
    v(
        PLAY_APPROVED,
        "立即播放点歌",
        [664, 439, 152, 37],
        Button,
        Host,
    ),
    v(
        GUEST_NOTE,
        "选中一首对应曲库的歌，或输入已匹配的歌曲 ID 点歌。",
        [258, 400, 558, 30],
        Label,
        Guest,
    ),
    v(
        SONG,
        "歌曲 ID（也可选歌）",
        [258, 439, 234, 37],
        Input(18),
        Guest,
    ),
    v(SUBMIT, "申请播放", [504, 439, 108, 37], Button, Guest),
    v(
        SUBMIT_CURRENT,
        "申请选中的歌曲",
        [664, 439, 152, 37],
        Button,
        Guest,
    ),
    v(HINT, "", [258, 488, 558, 30], Label, Online),
    v(FOOTER, "", [24, 545, 809, 24], Label, Online),
    v(STATUS, "", [24, 575, 809, 28], Label, Static),
];
fn shown(group: Show, role: Role, route: Route, page: LobbyPage) -> bool {
    let hosting = role == Role::Offline && page == LobbyPage::Create;
    match group {
        Static => true,
        Offline => role == Role::Offline,
        Entry => role == Role::Offline && page == LobbyPage::Join,
        Creation => hosting,
        Direct => hosting && matches!(route, Route::Local | Route::Virtual),
        Remote => hosting && route.remote(),
        Forwarded => hosting && route == Route::Forward,
        Advertised => hosting && route.endpoint_slot().is_some(),
        Split => hosting && route == Route::Split,
        Online => role != Role::Offline,
        Host => role == Role::Host,
        Guest => role == Role::Guest,
    }
}
// One geometry source for the HWNDs, edit surrounds, focus invalidation,
// rules and window height. The longest route is the canonical form. Remove
// only rows not used on this page, without moving the mode selector itself.
#[derive(Clone, Copy, Default)]
struct RoomLayout {
    role: Role,
    route: Route,
    page: LobbyPage,
}
impl RoomLayout {
    fn trim(self) -> i32 {
        if self.page == LobbyPage::Join {
            return 160;
        }
        match self.route {
            Route::Local => 90, // no remote selector, endpoint or tunnel note
            Route::Virtual => 46,
            Route::Split => 22,
            Route::Forward => 0,
        }
    }
    fn height(self) -> i32 {
        if self.role == Role::Offline {
            536 - self.trim()
        } else {
            HEIGHT
        }
    }
    fn card(self) -> [i32; 4] {
        if self.role == Role::Offline {
            [16, 14, WIDTH - 32, self.height() - 28]
        } else {
            ONLINE_CARD
        }
    }
    fn rect(self, view: &View) -> [i32; 4] {
        let mut r = view.rect;
        if self.role == Role::Offline {
            match view.id {
                STATUS => r = [40, 482 - self.trim(), 612, 24],
                2 | NICK | 3 | SHARING_NOTE | JOIN | HOST => r[1] -= self.trim(),
                SUBTITLE | BIND_LABEL | ADDRESS | LOCAL_NOTE | BIND_NOTE
                    if self.route == Route::Local =>
                {
                    r[1] -= 44
                }
                _ => {}
            }
        }
        r
    }
    fn in_card(self, id: i32) -> bool {
        self.role == Role::Offline
            || !matches!(id, ONLINE_COUNT | CONNECTION | MEMBERS | STATUS | FOOTER)
    }
}
impl Pane {
    fn layout(&self) -> RoomLayout {
        RoomLayout {
            role: self.model.as_ref().map(|m| m.role).unwrap_or_default(),
            route: self.route,
            page: self.page,
        }
    }
}

unsafe fn find(owner: HWND) -> Option<HWND> {
    ROOMS.with(|rooms| {
        rooms
            .borrow()
            .values()
            .find(|p| p.owner == owner)
            .map(|p| p.hwnd)
    })
}
fn get_text(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }
    unsafe {
        let mut data = vec![0; (GetWindowTextLengthW(hwnd).clamp(0, 20000) + 1) as usize];
        let count = GetWindowTextW(hwnd, data.as_mut_ptr(), data.len() as i32);
        String::from_utf16_lossy(&data[..count.max(0) as usize])
    }
}
fn set_text(hwnd: HWND, value: &str) {
    if !hwnd.is_null() && get_text(hwnd) != value {
        unsafe {
            SetWindowTextW(hwnd, wide(value).as_ptr());
        }
    }
}

fn style_font(id: i32, p: &Pane) -> HFONT {
    match id {
        HEADING | JOIN_TITLE | ONLINE_COUNT | ROLE => p.heading,
        JOIN_GUIDE => p.bold,
        HINT | FOOTER | CONNECTION | SHARING_NOTE | BIND_NOTE | PORT_NOTE | TUNNEL_GUIDANCE
        | SPLIT_NOTE | JOIN_NOTE | LOCAL_NOTE | 3 => p.small,
        _ => p.font,
    }
}
fn layout_rect(view: &View, dpi: u32, layout: RoomLayout) -> [i32; 4] {
    let [x, y, w, h] = layout.rect(view);
    let [mut left, mut top, mut right, mut bottom] = [x, y, x + w, y + h].map(|n| px(n, dpi));
    if let Input(_) = view.kind {
        left += px(11, dpi);
        right -= px(11, dpi);
        // Single-line EDIT won't centre its text vertically by itself.
        let inner = px(20, dpi);
        top += (bottom - top - inner) / 2;
        bottom = top + inner;
    }
    [left, top, right - left, bottom - top]
}
unsafe fn caption_theme(hwnd: HWND, palette: Palette) {
    titlebar::sheet(hwnd, palette.bg, palette.muted, palette.panel, WIDTH);
    for id in [CHATS, MEMBERS] {
        let child = GetDlgItem(hwnd, id);
        if !child.is_null() {
            let _ = SetWindowTheme(
                child,
                if palette.dark {
                    windows_sys::w!("DarkMode_Explorer")
                } else {
                    windows_sys::w!("Explorer")
                },
                std::ptr::null(),
            );
        }
    }
}
pub(super) fn update_theme(owner: HWND, dark: bool) {
    let Some(hwnd) = (unsafe { find(owner) }) else {
        return;
    };
    let palette = Palette::new(dark);
    if read(hwnd, |p| p.palette) == Some(palette) {
        return;
    }
    unsafe {
        change(hwnd, |p| {
            for (brush, color) in [
                (&mut p.background, palette.bg),
                (&mut p.panel, palette.panel),
                (&mut p.control, palette.button),
            ] {
                let next = CreateSolidBrush(color);
                if !next.is_null() {
                    DeleteObject(std::mem::replace(brush, next));
                }
            }
            p.palette = palette;
        });
        caption_theme(hwnd, palette);
        RedrawWindow(
            hwnd,
            std::ptr::null(),
            null_mut(),
            RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN,
        );
    }
}
fn opening_alpha(progress: f32) -> u8 {
    (255.0 * (1.0 - (1.0 - progress.clamp(0., 1.)).powi(3))).round() as u8
}
unsafe fn end_open(hwnd: HWND) {
    KillTimer(hwnd, OPEN_TIMER);
    change(hwnd, |p| p.opening = None);
    let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    if style & WS_EX_LAYERED as isize != 0 {
        SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style & !(WS_EX_LAYERED as isize));
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        RedrawWindow(
            hwnd,
            std::ptr::null(),
            null_mut(),
            RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN,
        );
    }
}
unsafe fn reveal(hwnd: HWND) {
    if IsWindowVisible(hwnd) == 0 && super::native::client_motion_enabled() {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED as isize);
        if SetLayeredWindowAttributes(hwnd, 0, 0, LWA_ALPHA) != 0
            && SetTimer(hwnd, OPEN_TIMER, 12, None) != 0
        {
            change(hwnd, |p| p.opening = Some(Instant::now()));
        } else {
            end_open(hwnd);
        }
    }
    ShowWindow(hwnd, SW_SHOWNORMAL);
    SetForegroundWindow(hwnd);
}
unsafe fn tick_open(hwnd: HWND) {
    let Some(Some(start)) = read(hwnd, |p| p.opening) else {
        end_open(hwnd);
        return;
    };
    let progress = start.elapsed().as_secs_f32() / 0.150;
    if progress >= 1.0
        || !super::native::client_motion_enabled()
        || SetLayeredWindowAttributes(hwnd, 0, opening_alpha(progress), LWA_ALPHA) == 0
    {
        end_open(hwnd);
    }
}
fn make_font(size: i32, weight: i32, dpi: u32) -> HFONT {
    unsafe {
        CreateFontW(
            -px(size, dpi),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32,
            windows_sys::w!("Microsoft YaHei UI"),
        )
    }
}
unsafe fn resize_room(hwnd: HWND, suggested: RECT, dpi: u32) {
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(
        MonitorFromRect(&suggested, MONITOR_DEFAULTTONEAREST),
        &mut monitor,
    ) == 0
    {
        return;
    }
    let a = monitor.rcWork;
    let mut bounds = RECT::default();
    titlebar::adjust_sheet(&mut bounds, dpi);
    let fw = bounds.right - bounds.left;
    let fh = bounds.bottom - bounds.top;
    let scale = (dpi as i32)
        .min((a.right - a.left - fw) * 96 / WIDTH)
        .min((a.bottom - a.top - fh) * 96 / HEIGHT)
        .max(48) as u32;
    let layout = read(hwnd, Pane::layout).unwrap_or_default();
    let (w, h) = (px(WIDTH, scale) + fw, px(layout.height(), scale) + fh);
    let pos = (
        suggested.left.max(a.left).min((a.right - w).max(a.left)),
        suggested.top.max(a.top).min((a.bottom - h).max(a.top)),
    );
    let Some((objects, fonts, model)) = change(hwnd, |p| {
        p.dpi = scale;
        let old = [
            std::mem::replace(&mut p.font, make_font(14, 400, scale)),
            std::mem::replace(&mut p.small, make_font(12, 400, scale)),
            std::mem::replace(&mut p.heading, make_font(22, 700, scale)),
            std::mem::replace(&mut p.bold, make_font(16, 600, scale)),
        ];
        (p.objects.clone(), old, p.model.clone().unwrap_or_default())
    }) else {
        return;
    };
    SetWindowPos(
        hwnd,
        null_mut(),
        pos.0,
        pos.1,
        w,
        h,
        SWP_NOACTIVATE | SWP_NOZORDER,
    );
    for view in VIEWS {
        let child = objects[&view.id];
        let [x, y, width, height] = layout_rect(view, scale, layout);
        if let Some(font) = read(hwnd, |p| style_font(view.id, p)) {
            SendMessageW(child, WM_SETFONT, font as usize, 0);
        }
        SetWindowPos(
            child,
            null_mut(),
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOREDRAW | SWP_NOACTIVATE,
        );
    }
    for f in fonts {
        DeleteObject(f);
    }
    set_range(
        objects[&MEMBERS],
        px(MEMBER_HEIGHT, scale) * model.members.len() as i32,
        0,
    );
    reset_bubbles(hwnd, objects[&CHATS], &model, false);
    RedrawWindow(
        hwnd,
        std::ptr::null(),
        null_mut(),
        RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_FRAME,
    );
}
/// Opens or reveals the room window without stealing the audio/message loop.
/// The controller owns `notify_message`, normally an unused WM_APP value.
pub(super) fn open(owner: HWND, dark: bool, notify_message: u32) -> bool {
    if let Some(hwnd) = unsafe { find(owner) } {
        update_theme(owner, dark);
        unsafe {
            let newly_shown = IsWindowVisible(hwnd) == 0;
            if newly_shown {
                if let Some((objects, model)) = read(hwnd, |p| {
                    (p.objects.clone(), p.model.clone().unwrap_or_default())
                }) {
                    select_page(hwnd, &objects, &model, LobbyPage::Join);
                }
            }
            reveal(hwnd);
            if newly_shown {
                focus_room_entry(hwnd);
            }
        }
        return true;
    }
    unsafe {
        static CLASS: OnceLock<bool> = OnceLock::new();
        let class = wide("KumoriLanRoomWindow");
        let instance = GetModuleHandleW(std::ptr::null());
        let list_class = wide("KumoriLanList");
        if !*CLASS.get_or_init(|| {
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(wndproc);
            wc.hInstance = instance;
            wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
            wc.lpszClassName = class.as_ptr();
            if RegisterClassW(&wc) == 0 {
                return false;
            }
            wc.lpfnWndProc = Some(list_proc);
            wc.lpszClassName = list_class.as_ptr();
            RegisterClassW(&wc) != 0
        }) {
            return false;
        }
        let native_dpi = GetDpiForWindow(owner).max(96);
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        titlebar::adjust_sheet(&mut frame, native_dpi);
        let fw = frame.right - frame.left;
        let fh = frame.bottom - frame.top;
        let mut parent: RECT = std::mem::zeroed();
        GetWindowRect(owner, &mut parent);
        let mut monitor: MONITORINFO = std::mem::zeroed();
        monitor.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let has_monitor = GetMonitorInfoW(
            MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        ) != 0;
        let area = monitor.rcWork;
        let dpi = if has_monitor {
            (native_dpi as i32)
                .min((area.right - area.left - fw) * 96 / WIDTH)
                .min((area.bottom - area.top - fh) * 96 / HEIGHT)
                .max(48) as u32
        } else {
            native_dpi
        };
        let wr = px(WIDTH, dpi) + fw;
        let layout = RoomLayout::default();
        let hr = px(layout.height(), dpi) + fh;
        let mut x = (parent.left + parent.right - wr) / 2;
        let mut y = (parent.top + parent.bottom - hr) / 2;
        if has_monitor {
            x = x.max(area.left).min((area.right - wr).max(area.left));
            y = y.max(area.top).min((area.bottom - hr).max(area.top));
        }
        let hwnd = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            class.as_ptr(),
            wide("一起听 · Kumori Music").as_ptr(),
            STYLE,
            x,
            y,
            wr,
            hr,
            owner,
            null_mut(),
            instance,
            null_mut(),
        );
        if hwnd.is_null() {
            return false;
        }
        let palette = Palette::new(dark);
        let font = make_font(14, 400, dpi);
        for size in [ICON_BIG, ICON_SMALL] {
            let icon = SendMessageW(owner, WM_GETICON, size as usize, 0);
            if icon != 0 {
                SendMessageW(hwnd, WM_SETICON, size as usize, icon);
            }
        }
        let (tx, rx) = mpsc::channel();
        let mut pane = Pane {
            avatar_tx: tx,
            avatar_rx: rx,
            active: 0,
            cursor: 0,
            composing: false,
            bubbles: Vec::new(),
            avatars: HashMap::new(),
            small: make_font(12, 400, dpi),
            heading: make_font(22, 700, dpi),
            bold: make_font(16, 600, dpi),
            route: Route::Local,
            page: LobbyPage::Join,
            addresses: Default::default(),
            endpoints: Default::default(),
            opening: None,
            hover: 0,
            focused_edit: 0,
            owner,
            hwnd,
            notify: notify_message,
            objects: HashMap::new(),
            pending: Vec::new(),
            model: None,
            palette,
            font,
            background: CreateSolidBrush(palette.bg),
            control: CreateSolidBrush(palette.button),
            panel: CreateSolidBrush(palette.panel),
            dpi,
        };
        for view in VIEWS {
            let (class, style) = match view.kind {
                Label => ("STATIC", SS_CENTERIMAGE | SS_ENDELLIPSIS | SS_NOPREFIX),
                Input(_) => ("EDIT", WS_TABSTOP | ES_LEFT as u32 | ES_AUTOHSCROLL as u32),
                List => ("KumoriLanList", WS_VSCROLL | WS_TABSTOP),
                Button => ("BUTTON", WS_TABSTOP | BS_OWNERDRAW as u32),
            };
            let [x, y, w, h] = layout_rect(view, dpi, layout);
            let label = if matches!(view.kind, Input(_)) {
                ""
            } else {
                view.text
            };
            let child = CreateWindowExW(
                0,
                wide(class).as_ptr(),
                wide(label).as_ptr(),
                WS_CHILD | style,
                x,
                y,
                w,
                h,
                hwnd,
                view.id as usize as HMENU,
                instance,
                null_mut(),
            );
            if child.is_null() {
                DestroyWindow(hwnd);
                return false;
            }
            let face = style_font(view.id, &pane);
            if matches!(view.kind, Button) {
                SetWindowSubclass(child, Some(button_proc), 1, 0);
            }
            SendMessageW(child, WM_SETFONT, face as usize, 0);
            if let Input(cap) = view.kind {
                SetWindowSubclass(child, Some(edit_proc), 1, 0);
                SendMessageW(child, EM_SETLIMITTEXT, cap as usize, 0);
                SendMessageW(child, EM_SETCUEBANNER, 1, wide(view.text).as_ptr() as isize);
                SendMessageW(child, EM_SETMARGINS, 3, 0);
                if view.id == INVITE_INPUT {
                    // Protect the shared secret from shoulder surfing. A separate
                    // label shows only the host and port before connecting.
                    SendMessageW(child, EM_SETPASSWORDCHAR, 0x25cf, 0);
                    SendMessageW(child, EM_EMPTYUNDOBUFFER, 0, 0);
                }
            }
            pane.objects.insert(view.id, child);
        }
        // The invitation is never painted; copy only at the host's explicit request.
        let copy_box = CreateWindowExW(
            0,
            windows_sys::w!("EDIT"),
            std::ptr::null(),
            WS_CHILD | ES_READONLY as u32,
            0,
            0,
            0,
            0,
            hwnd,
            INVITE as usize as HMENU,
            instance,
            null_mut(),
        );
        if copy_box.is_null() {
            DestroyWindow(hwnd);
            return false;
        }
        pane.objects.insert(INVITE, copy_box);
        ROOMS.with(|rooms| rooms.borrow_mut().insert(hwnd as usize, pane));
        caption_theme(hwnd, palette);
        update(owner, &Model::default());
        reveal(hwnd);
        focus_room_entry(hwnd);
        true
    }
}

/// (Is the room foreground?, is the end of the chat visible to the reader?).
pub(super) fn chat_presence(owner: HWND) -> (bool, bool) {
    unsafe {
        let Some(hwnd) = find(owner) else {
            return (false, false);
        };
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 || GetForegroundWindow() != hwnd {
            return (false, false);
        }
        let Some((chat, scale)) = read(hwnd, |p| (p.objects.get(&CHATS).copied(), p.dpi)) else {
            return (true, false);
        };
        let readable = chat.is_some_and(|control| {
            if IsWindowVisible(control) == 0 {
                return false;
            }
            let info = scroll_info(control);
            info.nPos >= max_pos(&info) - px(10, scale)
        });
        (true, readable)
    }
}

pub(super) fn close(owner: HWND) {
    if let Some(hwnd) = unsafe { find(owner) } {
        unsafe {
            DestroyWindow(hwnd);
        }
    }
}

unsafe extern "system" fn button_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    let parent = GetParent(hwnd);
    let item = GetDlgCtrlID(hwnd);
    match msg {
        WM_MOUSEMOVE => {
            let last = change(parent, |p| std::mem::replace(&mut p.hover, item)).unwrap_or(0);
            if last != item {
                if last != 0 {
                    let old = GetDlgItem(parent, last);
                    if !old.is_null() {
                        InvalidateRect(old, std::ptr::null(), 0);
                    }
                }
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut track);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }
        WM_MOUSELEAVE => {
            change(parent, |p| {
                if p.hover == item {
                    p.hover = 0;
                }
            });
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
        WM_UPDATEUISTATE => {
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
        WM_NCDESTROY => {
            RemoveWindowSubclass(hwnd, Some(button_proc), id);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    match msg {
        WM_IME_STARTCOMPOSITION | WM_IME_ENDCOMPOSITION | WM_KILLFOCUS | WM_SETFOCUS => {
            let parent = GetParent(hwnd);
            let edit = GetDlgCtrlID(hwnd);
            change(parent, |p| {
                p.composing = msg == WM_IME_STARTCOMPOSITION;
                if msg == WM_SETFOCUS {
                    p.focused_edit = edit;
                }
                if msg == WM_KILLFOCUS && p.focused_edit == edit {
                    p.focused_edit = 0;
                }
            });
            if matches!(msg, WM_SETFOCUS | WM_KILLFOCUS) {
                if let Some(v) = VIEWS.iter().find(|v| v.id == edit) {
                    let layout = read(parent, Pane::layout).unwrap_or_default();
                    let [x, y, w, h] = layout.rect(v).map(|z| px(z, room_dpi(parent)));
                    InvalidateRect(parent, &rect(x, y, w + 2, h + 2), 0);
                }
            }
        }
        WM_NCDESTROY => {
            RemoveWindowSubclass(hwnd, Some(edit_proc), id);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

/// Keep owner accelerators (especially Space, Esc and media hotkeys) from
/// consuming room input. Dispatch non-dialog keys to their own controls.
pub(super) fn dialog_message(owner: HWND, message: &MSG) -> bool {
    let Some(hwnd) = (unsafe { find(owner) }) else {
        return false;
    };
    unsafe {
        if message.hwnd != hwnd && IsChild(hwnd, message.hwnd) == 0 {
            return false;
        }
        let id = GetDlgCtrlID(message.hwnd);
        if message.message == WM_KEYDOWN {
            let key = message.wParam as u16;
            if read(hwnd, |p| p.composing) == Some(true) {
                TranslateMessage(message);
                DispatchMessageW(message);
                return true;
            }
            if key == VK_ESCAPE {
                ShowWindow(hwnd, SW_HIDE);
                return true;
            }
            if key == VK_RETURN {
                let button = match id {
                    MESSAGE => SEND,
                    SONG => SUBMIT,
                    ADDRESS | ENDPOINT => HOST,
                    APPLY_PORT => APPLY_PORT,
                    OPEN_SPLITTER | ENTER_CREATE | BACK_TO_JOIN => id,
                    INVITE_INPUT => JOIN,
                    _ => 0,
                };
                if button != 0 && IsWindowVisible(GetDlgItem(hwnd, button)) != 0 {
                    if message.lParam & (1 << 30) == 0 {
                        SendMessageW(GetDlgItem(hwnd, button), BM_CLICK, 0, 0);
                    }
                    return true;
                }
            }
        }
        if IsDialogMessageW(hwnd, message) == 0 {
            TranslateMessage(message);
            DispatchMessageW(message);
        }
        true
    }
}

pub(super) fn take_actions(owner: HWND) -> Vec<Action> {
    ROOMS.with_borrow_mut(|rooms| {
        rooms
            .values_mut()
            .find(|p| p.owner == owner)
            .map(|p| std::mem::take(&mut p.pending))
            .unwrap_or_default()
    })
}

/// Avatar URLs are untrusted. The network layer also validates its own
/// payloads. Never send a profile cookie, follow a redirect or fetch an
/// arbitrary host. Keep at most two loads active and only retain this roster.
fn load_avatars(hwnd: HWND) {
    let Some(jobs) = change(hwnd, |p| {
        let mut jobs = Vec::new();
        let Some(m) = p.model.as_ref() else {
            return jobs;
        };
        let keep = |key: &str| {
            m.members
                .iter()
                .any(|u| u.netease_id.is_some() && u.avatar.as_deref() == Some(key))
        };
        p.avatars.retain(|key, _| keep(key));
        while let Ok((url, avatar)) = p.avatar_rx.try_recv() {
            p.active = p.active.saturating_sub(1);
            if keep(&url) {
                p.avatars.insert(url, avatar);
            }
        }
        for member in &m.members {
            if p.active >= 2 {
                break;
            }
            if member.netease_id.is_none() {
                continue;
            }
            let Some(url) = member.avatar.as_ref() else {
                continue;
            };
            if !cdn_avatar(url) || p.avatars.contains_key(url) {
                continue;
            }
            p.avatars.insert(url.clone(), None);
            p.active += 1;
            jobs.push((p.avatar_tx.clone(), url.clone()));
        }
        jobs
    }) else {
        return;
    };
    for (tx, url) in jobs {
        let handle = hwnd as usize;
        if std::thread::Builder::new()
            .name("kumori-room-avatar".into())
            .spawn(move || {
                let avatar = covers::fetch(&url, 96);
                if tx.send((url, avatar)).is_ok() {
                    unsafe {
                        PostMessageW(handle as HWND, AVATAR_READY, 0, 0);
                    }
                }
            })
            .is_err()
        {
            change(hwnd, |p| p.active = p.active.saturating_sub(1));
        }
    }
}

fn refresh_lists(hwnd: HWND) {
    unsafe {
        for id in [MEMBERS, CHATS] {
            InvalidateRect(GetDlgItem(hwnd, id), std::ptr::null(), 0);
        }
    }
}

fn lobby_invite_note(raw: &str) -> String {
    if raw.trim().is_empty() {
        return "局域网、虚拟组网和转发邀请都从这里加入。".into();
    }
    // Preview only the validated endpoint, never the encryption material.
    let source = match crate::lan_room::invitation_source(raw) {
        Ok(crate::lan_room::RoomSource::Catalog(_)) => "授权曲库 · ",
        Ok(crate::lan_room::RoomSource::Lx) => "LX 音源 · ",
        _ => "",
    };
    match parse_invitation(raw) {
        Ok(ParsedInvitation::Lan { addr, .. }) => {
            format!("{source}识别为局域网邀请，将连接：{addr}")
        }
        Ok(
            ParsedInvitation::Remote { endpoint, .. } | ParsedInvitation::Split { endpoint, .. },
        ) => {
            format!("{source}识别为异地邀请，将连接：{endpoint}")
        }
        Err(_) => "公网地址不是完整邀请，请让房主复制「一起听」邀请。".into(),
    }
}
fn invite_preview(hwnd: HWND) {
    let Some(Some((input, note))) = read(hwnd, |p| {
        p.model
            .as_ref()
            .filter(|m| m.role == Role::Offline)
            .map(|_| (p.objects[&INVITE_INPUT], p.objects[&JOIN_NOTE]))
    }) else {
        return;
    };
    set_text(note, &lobby_invite_note(&get_text(input)));
}
// Nothing in this hint refresh may write the user's local bind value. Even a
// legitimate external port can differ from the tunnel's mapped local target.
fn forward_port_note(local: &str, external: &str) -> (String, bool) {
    const DEFAULT: &str = "请填本地映射目标；同机 Sakura 通常用 127.0.0.1。";
    let Some(port) = external_port(external) else {
        return (DEFAULT.into(), false);
    };
    if complete_same_port(local, external).is_some() {
        return (
            format!("同端口建议：{port}，仅在本地映射也是此端口时使用。"),
            true,
        );
    }
    if local.trim().is_empty() {
        return (
            format!("同端口建议：{port}。先填本机 IPv4，再核对实际目标。"),
            false,
        );
    }
    (
        "保留本机输入；本地目标端口不一定等于对外端口。".into(),
        false,
    )
}
fn refresh_forward_port(hwnd: HWND) {
    let Some(Some((address, endpoint, note, apply))) = read(hwnd, |p| {
        (p.page == LobbyPage::Create
            && p.route == Route::Forward
            && p.model.as_ref().is_some_and(|m| m.role == Role::Offline))
        .then(|| {
            (
                p.objects[&ADDRESS],
                p.objects[&ENDPOINT],
                p.objects[&PORT_NOTE],
                p.objects[&APPLY_PORT],
            )
        })
    }) else {
        return;
    };
    let (hint, can_apply) = forward_port_note(&get_text(address), &get_text(endpoint));
    set_text(note, &hint);
    unsafe {
        let visible = GetWindowLongW(apply, GWL_STYLE) as u32 & WS_VISIBLE != 0;
        if visible != can_apply {
            if !can_apply && GetFocus() == apply {
                SetFocus(address);
            }
            ShowWindow(apply, if can_apply { SW_SHOWNA } else { SW_HIDE });
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
    }
}
fn focus_room_entry(hwnd: HWND) {
    let target = read(hwnd, |p| {
        p.objects[&if p.model.as_ref().is_some_and(|m| m.role != Role::Offline) {
            MESSAGE
        } else if p.page == LobbyPage::Join {
            INVITE_INPUT
        } else {
            HOST
        }]
    });
    if let Some(target) = target {
        unsafe {
            if GetActiveWindow() == hwnd {
                SetFocus(target);
            }
        }
    }
}

fn select_page(hwnd: HWND, objects: &HashMap<i32, HWND>, model: &Model, page: LobbyPage) {
    if model.role != Role::Offline
        || change(hwnd, |p| std::mem::replace(&mut p.page, page)) == Some(page)
    {
        return;
    }
    if page == LobbyPage::Create {
        // Entering creation is always LAN by default. Existing edits are saved
        // by select_route rather than leaking into another hosting mode.
        select_route(hwnd, objects, model, LAN);
    }
    let route = read(hwnd, |p| p.route).unwrap_or_default();
    set_text(objects[&STATUS], "");
    apply_visibility(hwnd, objects, model.role, route);
    lobby(hwnd, objects, route);
    focus_room_entry(hwnd);
}

fn apply_visibility(hwnd: HWND, objects: &HashMap<i32, HWND>, role: Role, route: Route) {
    let page = read(hwnd, |p| p.page).unwrap_or_default();
    let layout = RoomLayout { role, route, page };
    let dpi = room_dpi(hwnd);
    // Keep the header anchored when switching routes. Grow downwards unless
    // the longer form would cross the work area (including the taskbar).
    unsafe {
        let mut bounds = RECT::default();
        let client_height = client(hwnd).bottom;
        if GetWindowRect(hwnd, &mut bounds) != 0 && client_height != px(layout.height(), dpi) {
            let height = bounds.bottom - bounds.top - client_height + px(layout.height(), dpi);
            let mut top = bounds.top;
            let mut monitor = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            ) != 0
            {
                top = top
                    .min(monitor.rcWork.bottom - height)
                    .max(monitor.rcWork.top);
            }
            SetWindowPos(
                hwnd,
                null_mut(),
                bounds.left,
                top,
                bounds.right - bounds.left,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOCOPYBITS,
            );
        }
    }
    for view in VIEWS {
        let child = objects[&view.id];
        // The action is only revealed when the current text can be completed.
        let show = view.id != APPLY_PORT && shown(view.group, role, route, page);
        unsafe {
            if show {
                let [x, y, w, h] = layout_rect(view, dpi, layout);
                SetWindowPos(
                    child,
                    null_mut(),
                    x,
                    y,
                    w,
                    h,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW,
                );
            }
            if (GetWindowLongW(child, GWL_STYLE) as u32 & WS_VISIBLE != 0) != show {
                ShowWindow(child, if show { SW_SHOWNA } else { SW_HIDE });
            }
        }
    }
    unsafe {
        RedrawWindow(
            hwnd,
            std::ptr::null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_FRAME,
        );
    }
}
fn lobby(hwnd: HWND, objects: &HashMap<i32, HWND>, route: Route) {
    let (subtitle, label, help) = route.defaults();
    set_text(objects[&SUBTITLE], subtitle);
    set_text(objects[&BIND_LABEL], label);
    set_text(objects[&BIND_NOTE], help);
    set_text(
        objects[&SPLIT_MODE],
        if route == Route::Split {
            "高级：端口分流"
        } else {
            "高级：共用一个入口"
        },
    );
    if route == Route::Split {
        set_text(objects[&SPLIT_NOTE], help);
    }
    let advertised_hint = if route == Route::Split {
        "Sakura 节点提供的域名或 IPv4:对外端口"
    } else {
        "转发域名或 IPv4:端口，例如 room.example.org:22001"
    };
    set_text(
        objects[&LOCAL_NOTE],
        if route.remote() {
            "选本机虚拟网卡的 IPv4；朋友也需连上同一虚拟网络。"
        } else {
            "使用自动识别的本机地址即可。多网卡时，请核对连接朋友的那一张。"
        },
    );
    let cue = match route {
        Route::Local => "本机 IPv4:端口",
        Route::Virtual => "例如 10.10.0.4（不填端口则自动选择）",
        Route::Forward => "本机 IPv4:目标端口",
        Route::Split => "127.0.0.1:一起听目标端口",
    };
    unsafe {
        SendMessageW(
            objects[&ADDRESS],
            EM_SETCUEBANNER,
            1,
            wide(cue).as_ptr() as isize,
        );
        SendMessageW(
            objects[&ENDPOINT],
            EM_SETCUEBANNER,
            1,
            wide(advertised_hint).as_ptr() as isize,
        );
        for id in [LAN, REMOTE, VPN, TCP, SPLIT_MODE] {
            InvalidateRect(objects[&id], std::ptr::null(), 0);
        }
    }
    invite_preview(hwnd);
    refresh_forward_port(hwnd);
}
fn select_route(hwnd: HWND, objects: &HashMap<i32, HWND>, model: &Model, id: i32) {
    if model.role != Role::Offline || read(hwnd, |p| p.page) != Some(LobbyPage::Create) {
        return;
    }
    let previous_bind = get_text(objects[&ADDRESS]);
    let previous_endpoint = get_text(objects[&ENDPOINT]);
    let Some(Some((route, address, endpoint))) = change(hwnd, |p| {
        let next = p.route.select(id);
        if next == p.route {
            return None;
        }
        p.addresses[p.route.slot()] = previous_bind;
        if let Some(i) = p.route.endpoint_slot() {
            p.endpoints[i] = previous_endpoint;
        }
        p.route = next;
        let saved = &p.addresses[next.slot()];
        let address = if saved.is_empty() {
            next.hint(&model.bind_hint).to_owned()
        } else {
            saved.clone()
        };
        let endpoint = next
            .endpoint_slot()
            .map(|i| p.endpoints[i].clone())
            .unwrap_or_default();
        Some((next, address, endpoint))
    }) else {
        return;
    };
    // Only the host form is route-specific. Never reset the shared join edit.
    set_text(objects[&ADDRESS], &address);
    set_text(objects[&ENDPOINT], &endpoint);
    set_text(objects[&STATUS], "");
    apply_visibility(hwnd, objects, model.role, route);
    lobby(hwnd, objects, route);
    unsafe {
        RedrawWindow(
            hwnd,
            std::ptr::null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ALLCHILDREN,
        );
    }
}

fn connection_note(remote: bool, listen_addr: Option<SocketAddrV4>) -> String {
    if !remote {
        return "局域网  ·  加密房间".into();
    }
    listen_addr.filter(|addr| addr.port() != 0).map_or_else(
        || "异地联机  ·  加密房间".into(),
        |addr| format!("已监听 {addr}"),
    )
}

pub(super) fn update(owner: HWND, model: &Model) {
    let Some(hwnd) = (unsafe { find(owner) }) else {
        return;
    };
    let Some(Some((objects, prev))) = change(hwnd, |p| {
        if p.model.as_ref() == Some(model) {
            return None;
        }
        let prev = p.model.replace(model.clone());
        Some((p.objects.clone(), prev))
    }) else {
        return;
    };
    let previous = prev.as_ref();
    let switched = previous.is_none_or(|v| v.role != model.role);
    let route = change(hwnd, |p| {
        // A fresh room always starts local. Network permission never persists.
        if switched && model.role == Role::Offline {
            p.route = Route::Local;
            p.page = LobbyPage::Join;
            p.addresses = Default::default();
            p.endpoints = Default::default();
        }
        p.route
    })
    .unwrap_or_default();
    if switched {
        apply_visibility(hwnd, &objects, model.role, route);
    }
    if model.role == Role::Offline {
        if switched {
            for id in [MESSAGE, SONG, INVITE, INVITE_INPUT, ENDPOINT, ADDRESS] {
                set_text(objects[&id], "");
            }
            change(hwnd, |p| {
                p.bubbles.clear();
                p.avatars.clear();
                p.cursor = 0;
            });
        }
        if get_text(objects[&NICK]).trim().is_empty()
            || previous.is_some_and(|m| m.default_nick != model.default_nick)
        {
            set_text(objects[&NICK], &printable(&model.default_nick, 20));
        }
        if get_text(objects[&ADDRESS]).trim().is_empty() && route == Route::Local {
            set_text(objects[&ADDRESS], &model.bind_hint);
        }
        if switched {
            lobby(hwnd, &objects, route);
        }
    } else {
        if switched {
            set_text(objects[&INVITE_INPUT], "");
            unsafe {
                SendMessageW(objects[&INVITE_INPUT], EM_EMPTYUNDOBUFFER, 0, 0);
            }
        }
        set_text(
            objects[&CONNECTION],
            &connection_note(model.remote, model.listen_addr),
        );
        set_text(
            objects[&ONLINE_COUNT],
            &format!("在线 {} 人", model.members.len()),
        );
        set_text(
            objects[&ROLE],
            if model.role == Role::Host {
                "聊天  ·  房主"
            } else {
                "聊天  ·  成员"
            },
        );
        let first = model.requests.first().filter(|_| model.role == Role::Host);
        let summary = first.map_or_else(
            || "暂无点歌申请".into(),
            |r| {
                format!(
                    "等待审批（{}）：{}",
                    model.requests.len(),
                    printable(&r.title, 70)
                )
            },
        );
        set_text(objects[&REQUEST], &summary);
        let pending = match model.queue.first() {
            Some(track) => format!(
                "已批准 {} 首  ·  下一首：{}",
                model.queue.len(),
                printable(track, 55)
            ),
            None if model.role == Role::Guest && !model.requests.is_empty() => {
                format!("我的点歌申请：{} 首待审核", model.requests.len())
            }
            None => "当前歌单和播放进度请看播放器底部。".to_owned(),
        };
        set_text(objects[&HINT], &pending);
        let footer = match (model.role, model.is_creator) {
            (Role::Host, true) => {
                "右键成员转让房主。点窗口外只收起；本机托管房间，请保持播放器运行。"
            }
            (Role::Guest, true) => "本机仍在托管。退出房间不影响其余成员，关闭播放器会解散房间。",
            (Role::Host, false) => "右键成员可转让房主。请用主播放器控制进度，点窗口外只收起。",
            _ => "点窗口外只收起，音乐继续同步。退出请点右上角「退出房间」。",
        };
        set_text(objects[&FOOTER], footer);
        unsafe {
            EnableWindow(objects[&APPROVE], i32::from(first.is_some()));
            EnableWindow(objects[&REJECT], i32::from(first.is_some()));
            EnableWindow(objects[&PLAY_APPROVED], i32::from(!model.queue.is_empty()));
            EnableWindow(
                objects[&COPY],
                i32::from(model.can_invite && !model.invitation.is_empty()),
            );
            EnableWindow(objects[&RENEW], i32::from(model.can_invite));
        }
        if previous.is_none_or(|old| {
            old.members != model.members || old.self_id != model.self_id || switched
        }) {
            change(hwnd, |p| p.cursor = 0);
            load_avatars(hwnd);
            unsafe {
                let list = objects[&MEMBERS];
                set_range(
                    list,
                    px(MEMBER_HEIGHT, room_dpi(hwnd)) * model.members.len() as i32,
                    if switched { 0 } else { scroll_info(list).nPos },
                );
            }
            refresh_lists(hwnd);
        }
        if previous.is_none_or(|old| old.messages != model.messages || switched) {
            unsafe {
                reset_bubbles(
                    hwnd,
                    objects[&CHATS],
                    model,
                    previous.is_none_or(|m| m.role == Role::Offline),
                );
            }
        }
    }
    set_text(objects[&STATUS], &printable(&model.status, 160));
    if switched {
        unsafe {
            RedrawWindow(
                hwnd,
                std::ptr::null(),
                null_mut(),
                RDW_INVALIDATE | RDW_ALLCHILDREN,
            );
        }
    }
    if switched {
        focus_room_entry(hwnd);
    }
}

fn post(hwnd: HWND, action: Action) -> bool {
    let Some(Some((parent, msg))) = change(hwnd, |p| {
        if p.pending.len() >= ACTION_LIMIT {
            return None;
        }
        p.pending.push(action);
        Some((p.owner, p.notify))
    }) else {
        return false;
    };
    if unsafe { PostMessageW(parent, msg, 0, 0) } == 0 {
        change(hwnd, |p| p.pending.pop());
        return false;
    }
    true
}

fn clicked(hwnd: HWND, id: i32, source: HWND) {
    let Some(Some((objects, model))) = read(hwnd, |p| {
        (p.objects.get(&id) == Some(&source))
            .then(|| (p.objects.clone(), p.model.clone().unwrap_or_default()))
    }) else {
        return;
    };
    // Hidden controls cannot authorize an action even if a stale click is delivered.
    let (route, page) = read(hwnd, |p| (p.route, p.page)).unwrap_or_default();
    if !VIEWS
        .iter()
        .any(|v| v.id == id && shown(v.group, model.role, route, page))
    {
        return;
    }
    let invalid = |info| set_text(objects[&STATUS], info);
    let command = match (model.role, id) {
        (Role::Offline, ENTER_CREATE | BACK_TO_JOIN) => {
            let page = if id == ENTER_CREATE {
                LobbyPage::Create
            } else {
                LobbyPage::Join
            };
            select_page(hwnd, &objects, &model, page);
            return;
        }
        (Role::Offline, LAN | REMOTE | VPN | TCP | SPLIT_MODE) => {
            select_route(hwnd, &objects, &model, id);
            return;
        }
        (Role::Offline, OPEN_SPLITTER) if read(hwnd, |p| p.route) == Some(Route::Split) => {
            Action::OpenSplitter
        }
        (Role::Offline, APPLY_PORT) if read(hwnd, |p| p.route) == Some(Route::Forward) => {
            let address = objects[&ADDRESS];
            // Re-evaluate right at the click, so a stale button event cannot
            // replace a manually filled local port or invent an IP.
            let local = get_text(address);
            let external = get_text(objects[&ENDPOINT]);
            if let Some(value) = complete_same_port(&local, &external) {
                set_text(address, &value);
                invalid("已按同端口建议填写。请核对实际本地映射目标后再开房。");
                unsafe {
                    if GetActiveWindow() == hwnd {
                        SetFocus(address);
                        let end = value.encode_utf16().count();
                        SendMessageW(address, EM_SETSEL, end, end as LPARAM);
                    }
                }
            }
            refresh_forward_port(hwnd);
            return;
        }
        (Role::Offline, HOST | JOIN) => {
            let nickname = get_text(objects[&NICK]).trim().to_owned();
            if nickname.chars().count() > 20 || printable(&nickname, 20) != nickname {
                invalid("昵称最多 20 字，不能包含控制符。");
                return;
            }
            let nickname = if nickname.is_empty() {
                "访客".to_owned()
            } else {
                nickname
            };
            let result = if id == HOST {
                let route = read(hwnd, |p| p.route).unwrap_or_default();
                host_request(
                    route,
                    &get_text(objects[&ADDRESS]),
                    &get_text(objects[&ENDPOINT]),
                    nickname,
                )
                .map_err(str::to_owned)
            } else {
                join_request(&get_text(objects[&INVITE_INPUT]), nickname)
            };
            match result {
                Ok(action) => action,
                Err(note) => {
                    invalid(&note);
                    return;
                }
            }
        }
        (Role::Guest, SUBMIT) => {
            let Some(track_id) = song_id(&get_text(objects[&SONG])) else {
                invalid("请填写有效的歌曲数字 ID，或从曲库中选歌。");
                return;
            };
            Action::Submit { track_id }
        }
        (Role::Guest, SUBMIT_CURRENT) => Action::SubmitCurrent,
        (Role::Host, PLAY_APPROVED) => Action::PlayApproved,
        (Role::Host, RENEW) if model.can_invite => Action::RenewInvite,
        (Role::Host, APPROVE | REJECT) => {
            let (Some(req), Some(epoch)) = (model.requests.first(), model.host_epoch) else {
                return;
            };
            Action::Decide {
                epoch,
                request_id: req.id,
                approve: id == APPROVE,
            }
        }
        (Role::Host, COPY) if model.can_invite && !model.invitation.is_empty() => {
            let field = objects[&INVITE];
            set_text(field, &model.invitation);
            unsafe {
                SendMessageW(field, EM_SETSEL, 0, -1);
                SendMessageW(field, WM_COPY, 0, 0);
            }
            set_text(field, "");
            invalid(if model.remote {
                "异地邀请已复制。请私发给可信好友，直接粘贴完整邀请即可加入。"
            } else {
                "局域网邀请已复制，请只发给同一局域网内的可信好友。"
            });
            return;
        }
        (Role::Host | Role::Guest, SEND) => {
            let Some(text) = chat_text(&get_text(objects[&MESSAGE])) else {
                invalid("请输入 1 到 256 个字符，消息不能包含换行或控制符。");
                return;
            };
            Action::Chat { text }
        }
        (Role::Host | Role::Guest, LEAVE) => Action::Leave,
        _ => return,
    };
    if post(hwnd, command) {
        if id == SEND {
            set_text(objects[&MESSAGE], "");
            unsafe {
                SetFocus(objects[&MESSAGE]);
            }
        }
    } else {
        invalid("正在处理之前的操作，请稍后再试。");
    }
}

fn room_dpi(hwnd: HWND) -> u32 {
    read(hwnd, |p| p.dpi).unwrap_or(96)
}
fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
unsafe fn client(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    GetClientRect(hwnd, &mut r);
    r
}
unsafe fn scroll_info(hwnd: HWND) -> SCROLLINFO {
    let mut s = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_ALL,
        ..Default::default()
    };
    GetScrollInfo(hwnd, SB_VERT, &mut s);
    s
}
fn max_pos(s: &SCROLLINFO) -> i32 {
    (s.nMax + 1 - s.nPage as i32).max(0)
}
unsafe fn set_range(hwnd: HWND, height: i32, offset: i32) {
    let page = client(hwnd).bottom.max(1);
    let s = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
        nMin: 0,
        nMax: height.max(1) - 1,
        nPage: page as u32,
        nPos: offset.clamp(0, (height - page).max(0)),
        ..Default::default()
    };
    SetScrollInfo(hwnd, SB_VERT, &s, 1);
    InvalidateRect(hwnd, std::ptr::null(), 0);
}
unsafe fn scroll(hwnd: HWND, pos: i32) {
    let mut s = scroll_info(hwnd);
    let new = pos.clamp(0, max_pos(&s));
    if s.nPos != new {
        s.nPos = new;
        s.fMask = SIF_POS;
        SetScrollInfo(hwnd, SB_VERT, &s, 1);
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}

struct Bubble {
    id: u64,
    top: i32,
    height: i32,
    width: i32,
    lines: Vec<Vec<u16>>,
}

// GetTextExtentExPoint measures UTF-16 code units, so a width boundary
// must be backed up when it would divide a surrogate pair.
fn split_len(units: &[u16], fit: usize) -> usize {
    let mut n = fit.max(1).min(units.len());
    if n < units.len() && (0xdc00..=0xdfff).contains(&units[n]) {
        n = if n == 1 { 2 } else { n - 1 };
    }
    n
}
unsafe fn measure(dc: HDC, id: u64, text: &str, max_width: i32, dpi: u32, top: i32) -> Bubble {
    let mut lines = Vec::new();
    let mut width = px(16, dpi);
    let data: Vec<_> = printable(text, MAX_CHAT).encode_utf16().collect();
    let mut rest = &data[..];
    while !rest.is_empty() {
        let mut fit = 0;
        let mut size = SIZE::default();
        GetTextExtentExPointW(
            dc,
            rest.as_ptr(),
            rest.len() as i32,
            max_width,
            &mut fit,
            null_mut(),
            &mut size,
        );
        let n = split_len(rest, fit.max(0) as usize);
        let (line, tail) = rest.split_at(n);
        GetTextExtentPoint32W(dc, line.as_ptr(), n as i32, &mut size);
        width = width.max(size.cx.min(max_width));
        lines.push(line.to_owned());
        rest = tail;
    }
    let height = px(47, dpi) + px(22, dpi) * lines.len() as i32;
    Bubble {
        id,
        top,
        height,
        width: width + px(24, dpi),
        lines,
    }
}
fn history_anchor(old: &[Bubble], new: &[Bubble], position: i32, at_end: bool) -> i32 {
    if at_end {
        return i32::MAX;
    }
    if let Some(row) = old.iter().find(|b| b.top + b.height > position)
        && let Some(target) = new.iter().find(|b| b.id == row.id)
    {
        return (target.top + position - row.top).max(0);
    }
    0
}
unsafe fn reset_bubbles(hwnd: HWND, chat: HWND, m: &Model, fresh: bool) {
    let Some((dpi, font)) = read(hwnd, |p| (p.dpi, p.font)) else {
        return;
    };
    let dc = GetDC(chat);
    if dc.is_null() {
        return;
    }
    let prior = SelectObject(dc, font);
    // Width includes a reserve for a scrollbar that may appear after measuring.
    let width = (client(chat).right - px(170, dpi)).max(px(40, dpi));
    let mut next = Vec::with_capacity(m.messages.len());
    let mut top = px(11, dpi);
    for msg in &m.messages {
        let bubble = measure(dc, msg.id, &msg.text, width, dpi, top);
        top += bubble.height;
        next.push(bubble);
    }
    SelectObject(dc, prior);
    ReleaseDC(chat, dc);
    let s = scroll_info(chat);
    let pos = change(hwnd, |p| {
        let end = fresh
            || s.nPos >= max_pos(&s) - px(10, dpi)
            || (p.bubbles.last().map(|b| b.id) != next.last().map(|b| b.id)
                && m.messages.last().is_some_and(|v| v.member_id == m.self_id));
        let offset = history_anchor(&p.bubbles, &next, s.nPos, end);
        p.bubbles = next;
        offset
    })
    .unwrap_or(0);
    set_range(chat, top + px(5, dpi), pos);
}
unsafe fn rounded(dc: HDC, rect: RECT, diameter: i32, color: u32) {
    let old = SelectObject(dc, GetStockObject(DC_BRUSH));
    let pen = SelectObject(dc, GetStockObject(NULL_PEN));
    SetDCBrushColor(dc, color);
    RoundRect(
        dc,
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        diameter,
        diameter,
    );
    SelectObject(dc, pen);
    SelectObject(dc, old);
}
unsafe fn text(dc: HDC, r: RECT, value: &str, font: HFONT, color: u32, align: u32) {
    let mut rect = r;
    let label = wide(value);
    let old = SelectObject(dc, font);
    SetTextColor(dc, color);
    DrawTextW(
        dc,
        label.as_ptr(),
        label.len() as i32 - 1,
        &mut rect,
        DT_NOPREFIX | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | align,
    );
    SelectObject(dc, old);
}
unsafe fn portrait(dc: HDC, p: &Pane, who: Option<&Member>, name: &str, r: RECT) {
    let d = px(20, p.dpi);
    let cover = who
        .filter(|m| m.netease_id.is_some())
        .and_then(|m| m.avatar.as_ref())
        .and_then(|uri| p.avatars.get(uri))
        .and_then(Option::as_ref);
    if let Some(cover) = cover {
        super::native::cover_image(dc, cover, r, d);
    } else {
        rounded(dc, r, d, p.palette.avatar);
        let letter = printable(name, 1);
        text(
            dc,
            r,
            if letter.is_empty() { "♪" } else { &letter },
            p.heading,
            p.palette.focus,
            DT_CENTER,
        );
    }
}
unsafe fn draw_members(dc: HDC, p: &Pane, m: &Model, w: i32, h: i32, offset: i32, focus: bool) {
    let s = |i| px(i, p.dpi);
    let palette = p.palette;
    let row = s(MEMBER_HEIGHT);
    if m.members.is_empty() {
        text(
            dc,
            rect(0, 0, w, h),
            "正在连接…",
            p.font,
            palette.muted,
            DT_CENTER,
        );
    }
    for (i, member) in m.members.iter().enumerate() {
        let y = i as i32 * row - offset;
        if y + row <= 0 || y >= h {
            continue;
        }
        if i == p.cursor && focus {
            rounded(
                dc,
                rect(s(4), y + s(3), w - s(8), row - s(6)),
                s(15),
                palette.press,
            );
        }
        portrait(
            dc,
            p,
            Some(member),
            &member.nick,
            rect(s(11), y + s(11), s(38), s(38)),
        );
        let max = if i == 0 { w - s(114) } else { w - s(68) };
        text(
            dc,
            rect(s(60), y + s(8), max, s(22)),
            &display_name(member, m.self_id),
            p.font,
            palette.text,
            DT_LEFT,
        );
        if i == 0 {
            let badge = rect(w - s(47), y + s(9), s(38), s(20));
            rounded(dc, badge, s(12), palette.mine);
            text(dc, badge, "房主", p.small, palette.focus, DT_CENTER);
        }
        text(
            dc,
            rect(s(60), y + s(31), w - s(65), s(20)),
            &identity(member),
            p.small,
            palette.muted,
            DT_LEFT,
        );
    }
}
unsafe fn draw_chat(dc: HDC, p: &Pane, m: &Model, w: i32, h: i32, offset: i32) {
    let s = |i| px(i, p.dpi);
    let palette = p.palette;
    if m.messages.is_empty() {
        text(
            dc,
            rect(0, h / 2 - s(32), w, s(25)),
            "和大家打个招呼吧",
            p.bold,
            palette.text,
            DT_CENTER,
        );
        text(
            dc,
            rect(0, h / 2, w, s(25)),
            "聊天仅在当前房间内传输",
            p.small,
            palette.muted,
            DT_CENTER,
        );
    }
    for (b, line) in p.bubbles.iter().zip(&m.messages) {
        let y = b.top - offset;
        if y + b.height <= 0 || y >= h {
            continue;
        }
        let mine = line.member_id == m.self_id;
        let who = m.members.iter().find(|u| u.id == line.member_id);
        let x = if mine { w - s(59) - b.width } else { s(59) };
        let bubble = rect(x, y + s(22), b.width, b.height - s(34));
        portrait(
            dc,
            p,
            who,
            &line.nick,
            rect(if mine { w - s(47) } else { s(12) }, y + s(2), s(35), s(35)),
        );
        let sender = if mine {
            "我".to_owned()
        } else {
            printable(&line.nick, 32)
        };
        text(
            dc,
            rect(s(59), y, w - s(118), s(19)),
            &sender,
            p.small,
            palette.muted,
            if mine { DT_RIGHT } else { DT_LEFT },
        );
        rounded(
            dc,
            bubble,
            s(CORNER * 2),
            if mine { palette.mine } else { palette.button },
        );
        let prior = SelectObject(dc, p.font);
        SetTextColor(dc, palette.text);
        for (j, txt) in b.lines.iter().enumerate() {
            let mut r = rect(
                x + s(12),
                y + s(28) + j as i32 * s(22),
                b.width - s(22),
                s(22),
            );
            DrawTextW(
                dc,
                txt.as_ptr(),
                txt.len() as i32,
                &mut r,
                DT_NOPREFIX | DT_SINGLELINE | DT_VCENTER | DT_LEFT,
            );
        }
        SelectObject(dc, prior);
    }
}
unsafe fn paint_list(hwnd: HWND, parent: HWND, id: i32) {
    let mut paint = PAINTSTRUCT::default();
    let target = BeginPaint(hwnd, &mut paint);
    let r = client(hwnd);
    let (w, h) = (r.right, r.bottom);
    if !target.is_null() && w > 0 && h > 0 {
        let scratch = CreateCompatibleDC(target);
        let bitmap = CreateCompatibleBitmap(target, w, h);
        let buffer = !scratch.is_null() && !bitmap.is_null();
        let dc = if buffer { scratch } else { target };
        let previous = if buffer {
            SelectObject(scratch, bitmap)
        } else {
            null_mut()
        };
        let offset = scroll_info(hwnd).nPos;
        let focus = GetFocus() == hwnd;
        SetBkMode(dc, TRANSPARENT as i32);
        read(parent, |p| {
            FillRect(dc, &r, if id == MEMBERS { p.background } else { p.panel });
            let Some(model) = &p.model else {
                return;
            };
            if id == MEMBERS {
                draw_members(dc, p, model, w, h, offset, focus);
            } else {
                draw_chat(dc, p, model, w, h, offset);
            }
        });
        if buffer {
            BitBlt(target, 0, 0, w, h, scratch, 0, 0, SRCCOPY);
            SelectObject(scratch, previous);
        }
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        if !scratch.is_null() {
            DeleteDC(scratch);
        }
    }
    EndPaint(hwnd, &paint);
}

unsafe fn transfer_menu(hwnd: HWND, parent: HWND, lp: LPARAM) {
    let s = scroll_info(hwnd);
    let row = px(MEMBER_HEIGHT, room_dpi(parent));
    let Some(Some((model, cursor))) = read(parent, |p| p.model.clone().map(|m| (m, p.cursor)))
    else {
        return;
    };
    let mut point = POINT {
        x: lp as i16 as i32,
        y: (lp >> 16) as i16 as i32,
    };
    let index = if point.x == -1 && point.y == -1 {
        point.x = client(hwnd).right / 2;
        point.y = cursor as i32 * row - s.nPos + row / 2;
        ClientToScreen(hwnd, &mut point);
        cursor
    } else {
        let mut local = point;
        ScreenToClient(hwnd, &mut local);
        let r = client(hwnd);
        if local.y >= r.bottom || local.x < 0 || local.x >= r.right {
            return;
        }
        let Some(idx) = member_at(local.y, s.nPos, row, model.members.len()) else {
            return;
        };
        idx
    };
    let Some(member) = model.members.get(index) else {
        return;
    };
    if !transfer_allowed(&model, member.id) {
        return;
    }
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    change(parent, |p| p.cursor = index);
    SetFocus(hwnd);
    InvalidateRect(hwnd, std::ptr::null(), 0);
    // Do not interpolate nicknames as menu markup or decide by row number: the
    // roster can change while TrackPopupMenu runs its nested message loop.
    AppendMenuW(menu, MF_STRING, 1, windows_sys::w!("转让房主给此成员"));
    let result = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
        point.x,
        point.y,
        0,
        parent,
        std::ptr::null(),
    );
    DestroyMenu(menu);
    if result == 1
        && read(parent, |p| {
            p.model
                .as_ref()
                .is_some_and(|m| transfer_allowed(m, member.id))
        }) == Some(true)
    {
        post(
            parent,
            Action::Transfer {
                member_id: member.id,
            },
        );
    }
}
unsafe extern "system" fn list_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let parent = GetParent(hwnd);
    let id = GetDlgCtrlID(hwnd);
    let line = if id == MEMBERS { MEMBER_HEIGHT } else { 31 };
    match msg {
        WM_PAINT => {
            paint_list(hwnd, parent, id);
            0
        }
        WM_ERASEBKGND => 1,
        WM_SETFOCUS | WM_KILLFOCUS => {
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            SetFocus(hwnd);
            if id == MEMBERS {
                let y = (lp >> 16) as i16 as i32;
                let pos = scroll_info(hwnd).nPos;
                change(parent, |p| {
                    if let Some(m) = &p.model
                        && let Some(index) =
                            member_at(y, pos, px(MEMBER_HEIGHT, p.dpi), m.members.len())
                    {
                        p.cursor = index;
                    }
                });
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_CONTEXTMENU if id == MEMBERS => {
            transfer_menu(hwnd, parent, lp);
            0
        }
        WM_GETDLGCODE => DLGC_WANTARROWS as isize,
        WM_MOUSEWHEEL => {
            let delta = (wp >> 16) as i16 as i32;
            let s = scroll_info(hwnd);
            scroll(
                hwnd,
                s.nPos - delta * (2 * px(line, room_dpi(parent))) / 120,
            );
            0
        }
        WM_KEYDOWN if id == MEMBERS && matches!(wp as u16, VK_UP | VK_DOWN | VK_HOME | VK_END) => {
            let cursor = change(parent, |p| {
                let last = p
                    .model
                    .as_ref()
                    .map_or(0, |m| m.members.len().saturating_sub(1));
                p.cursor = match wp as u16 {
                    VK_HOME => 0,
                    VK_END => last,
                    VK_DOWN => (p.cursor + 1).min(last),
                    _ => p.cursor.saturating_sub(1),
                };
                p.cursor
            })
            .unwrap_or(0);
            let s = scroll_info(hwnd);
            let row = px(MEMBER_HEIGHT, room_dpi(parent));
            let top = row * cursor as i32;
            if top < s.nPos {
                scroll(hwnd, top);
            } else if top + row > s.nPos + s.nPage as i32 {
                scroll(hwnd, top + row - s.nPage as i32);
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_VSCROLL | WM_KEYDOWN => {
            let action = if msg == WM_KEYDOWN {
                match wp as u16 {
                    VK_PRIOR => SB_PAGEUP,
                    VK_NEXT => SB_PAGEDOWN,
                    VK_HOME => SB_TOP,
                    VK_END => SB_BOTTOM,
                    VK_UP => SB_LINEUP,
                    VK_DOWN => SB_LINEDOWN,
                    _ => return DefWindowProcW(hwnd, msg, wp, lp),
                }
            } else {
                wp as u16 as i32
            };
            let s = scroll_info(hwnd);
            let step = px(line, room_dpi(parent));
            let target = match action {
                SB_TOP => 0,
                SB_BOTTOM => max_pos(&s),
                SB_LINEUP => s.nPos - step,
                SB_LINEDOWN => s.nPos + step,
                SB_PAGEUP => s.nPos - s.nPage as i32,
                SB_PAGEDOWN => s.nPos + s.nPage as i32,
                SB_THUMBPOSITION | SB_THUMBTRACK => s.nTrackPos,
                _ => s.nPos,
            };
            scroll(hwnd, target);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn fill(dc: HDC, r: RECT, c: u32) {
    SetDCBrushColor(dc, c);
    FillRect(dc, &r, GetStockObject(DC_BRUSH) as HBRUSH);
}
fn blend(base: u32, ink: u32, a: u32) -> u32 {
    let channel =
        |shift: u32| (((base >> shift) & 255) * (255 - a) + ((ink >> shift) & 255) * a + 127) / 255;
    rgb(channel(0), channel(8), channel(16))
}
// Analytic edge coverage for solid controls: full rectangles through the
// middle, with one mixed pixel per scanline at each corner. No window regions.
unsafe fn soft(dc: HDC, r: RECT, rad: i32, color: u32, base: u32) {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || h <= 0 {
        return;
    }
    let radius = rad.clamp(0, w.min(h) / 2);
    if radius == 0 {
        fill(dc, r, color);
        return;
    }
    fill(dc, rect(r.left, r.top + radius, w, h - 2 * radius), color);
    let f = radius as f32;
    for j in 0..radius {
        let dy = f - j as f32 - 0.5;
        let distance = f - (f * f - dy * dy).max(0.0).sqrt();
        let inset = distance.ceil() as i32;
        let mix = ((inset as f32 - distance) * 255.0).round() as u32;
        for y in [r.top + j, r.bottom - j - 1] {
            fill(dc, rect(r.left + inset, y, w - 2 * inset, 1), color);
            if inset > 0 && mix > 0 {
                let edge = blend(base, color, mix);
                SetPixelV(dc, r.left + inset - 1, y, edge);
                SetPixelV(dc, r.right - inset, y, edge);
            }
        }
    }
}
unsafe fn buffered(dc: HDC, r: RECT, draw: impl FnOnce(HDC)) {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || h <= 0 {
        return;
    }
    let mem = CreateCompatibleDC(dc);
    let bmp = CreateCompatibleBitmap(dc, w, h);
    if !mem.is_null() && !bmp.is_null() {
        let old = SelectObject(mem, bmp);
        SetViewportOrgEx(mem, -r.left, -r.top, null_mut());
        SetBkMode(mem, TRANSPARENT as i32);
        draw(mem);
        BitBlt(dc, r.left, r.top, w, h, mem, r.left, r.top, SRCCOPY);
        SelectObject(mem, old);
    } else {
        SetBkMode(dc, TRANSPARENT as i32);
        draw(dc);
    }
    if !mem.is_null() {
        DeleteDC(mem);
    }
    if !bmp.is_null() {
        DeleteObject(bmp);
    }
}
unsafe fn paint_surface(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let target = BeginPaint(hwnd, &mut ps);
    if let Some((palette, dpi, role, route, page, focus)) = read(hwnd, |p| {
        (
            p.palette,
            p.dpi,
            p.model.as_ref().map(|m| m.role).unwrap_or_default(),
            p.route,
            p.page,
            p.focused_edit,
        )
    }) {
        let s = |z| px(z, dpi);
        let logical = |[x, y, w, h]: [i32; 4]| rect(s(x), s(y), s(x + w) - s(x), s(y + h) - s(y));
        let layout = RoomLayout { role, route, page };
        let offline = role == Role::Offline;
        buffered(target, ps.rcPaint, |dc| {
            fill(dc, ps.rcPaint, palette.bg);
            let card = logical(layout.card());
            soft(dc, card, s(CORNER), palette.panel, palette.bg);
            titlebar::paint_inline(Some(hwnd), dc, ps.rcPaint);
            if offline {
                for y in [361, 450] {
                    fill(dc, logical([40, y - layout.trim(), 776, 1]), palette.border);
                }
            } else {
                for y in [69, 391, 483] {
                    fill(dc, logical([258, y, 558, 1]), palette.border);
                }
            }
            for v in VIEWS {
                if !matches!(v.kind, Input(_)) || !shown(v.group, role, route, page) {
                    continue;
                }
                let mut r = logical(layout.rect(v));
                if focus == v.id {
                    soft(dc, r, s(CORNER), palette.focus, palette.panel);
                    InflateRect(&mut r, -s(1).max(1), -s(1).max(1));
                    soft(dc, r, s(CORNER - 1), palette.button, palette.focus);
                } else {
                    soft(dc, r, s(CORNER), palette.button, palette.panel);
                }
            }
        });
    }
    EndPaint(hwnd, &ps);
}
unsafe fn paint_control(hwnd: HWND, draw: &DRAWITEMSTRUCT) {
    let Some((p, dpi, font, layout, hover)) = read(hwnd, |pane| {
        (pane.palette, pane.dpi, pane.font, pane.layout(), pane.hover)
    }) else {
        return;
    };
    let id = draw.CtlID as i32;
    let r = draw.rcItem;
    let s = |x| px(x, dpi);
    let pressed = draw.itemState & ODS_SELECTED != 0;
    let focus = draw.itemState & ODS_FOCUS != 0 && draw.itemState & ODS_NOFOCUSRECT == 0;
    let disabled = draw.itemState & ODS_DISABLED != 0;
    let active = layout.route.active(id);
    let primary = active || matches!(id, SEND | HOST | JOIN | SUBMIT | APPROVE);
    let base = if layout.in_card(id) { p.panel } else { p.bg };
    let fill_color = if disabled {
        p.button
    } else if pressed {
        p.press
    } else if primary {
        if hover == id {
            blend(p.primary, p.focus, 23)
        } else {
            p.primary
        }
    } else if hover == id {
        p.hover
    } else {
        p.button
    };
    let color = if disabled {
        p.muted
    } else if primary {
        p.focus
    } else if id == LEAVE {
        p.alert
    } else {
        p.text
    };
    let title = get_text(draw.hwndItem);
    buffered(draw.hDC, r, |dc| {
        fill(dc, r, base);
        if focus {
            soft(dc, r, s(CORNER), p.focus, base);
            let mut inner = r;
            InflateRect(&mut inner, -s(2), -s(2));
            soft(dc, inner, s(CORNER - 2), fill_color, p.focus);
        } else {
            soft(dc, r, s(CORNER), fill_color, base);
        }
        text(dc, r, &title, font, color, DT_CENTER);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND if wp as u16 as i32 == INVITE_INPUT && wp >> 16 == EN_CHANGE as usize => {
            invite_preview(hwnd);
            0
        }
        WM_COMMAND
            if matches!(wp as u16 as i32, ADDRESS | ENDPOINT) && wp >> 16 == EN_CHANGE as usize =>
        {
            refresh_forward_port(hwnd);
            0
        }
        WM_TIMER if wp == OPEN_TIMER => {
            tick_open(hwnd);
            0
        }
        WM_DPICHANGED if lp != 0 => {
            resize_room(hwnd, *(lp as *const RECT), wp as u16 as u32);
            0
        }
        WM_COMMAND
            if (HOST..=BACK_TO_JOIN).contains(&(wp as u16 as i32))
                && wp >> 16 == BN_CLICKED as usize =>
        {
            clicked(hwnd, wp as u16 as i32, lp as HWND);
            0
        }
        WM_CLOSE => {
            ShowWindow(hwnd, SW_HIDE);
            0
        }
        AVATAR_READY => {
            load_avatars(hwnd);
            refresh_lists(hwnd);
            0
        }
        WM_NCDESTROY => {
            ROOMS.with_borrow_mut(|r| r.remove(&(hwnd as usize)));
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint_surface(hwnd);
            0
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
            let Some((palette, bg, panel, ctrl, layout)) = read(hwnd, |p| {
                (p.palette, p.background, p.panel, p.control, p.layout())
            }) else {
                return DefWindowProcW(hwnd, msg, wp, lp);
            };
            let dc = wp as HDC;
            let id = GetDlgCtrlID(lp as HWND);
            let input = msg == WM_CTLCOLOREDIT;
            SetTextColor(
                dc,
                match id {
                    HINT | FOOTER | 3 | SUBTITLE | BIND_NOTE | PORT_NOTE | TUNNEL_GUIDANCE
                    | SPLIT_NOTE | LOCAL_NOTE | JOIN_NOTE | SHARING_NOTE | CONNECTION => {
                        palette.muted
                    }
                    STATUS => palette.focus,
                    _ => palette.text,
                },
            );
            let (surface, color) = if input {
                (ctrl, palette.button)
            } else if layout.in_card(id) {
                (panel, palette.panel)
            } else {
                (bg, palette.bg)
            };
            SetBkColor(dc, color);
            surface as LRESULT
        }
        WM_DRAWITEM if lp != 0 => {
            let draw = &*(lp as *const DRAWITEMSTRUCT);
            paint_control(hwnd, draw);
            1
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_trusted_ipv4_binding_and_numeric_ids_validate() {
        for good in ["192.168.1.2:4321", "10.3.6.9:9898", "172.20.2.22:3000"] {
            assert!(private_bind(good), "{good}");
        }
        for bad in [
            "0.0.0.0:4321",
            "127.0.0.1:2",
            "8.8.8.8:44",
            "192.168.1.3:0",
            "[::]:55",
        ] {
            assert!(!private_bind(bad), "{bad}");
        }
        for bad in [
            "0",
            "+12",
            "https://music.163.com/song?id=1",
            "18446744073709551616",
        ] {
            assert_eq!(song_id(bad), None, "{bad}");
        }
        assert_eq!(song_id("  81923 "), Some(81923));
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "opens an isolated native Win32 room window for real control interaction"]
    fn win32_buttons_route_through_the_room_window() {
        unsafe {
            let owner = CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("Kumori test owner").as_ptr(),
                WS_OVERLAPPED,
                50,
                50,
                700,
                600,
                null_mut(),
                null_mut(),
                GetModuleHandleW(std::ptr::null()),
                null_mut(),
            );
            assert!(!owner.is_null());
            struct Owner(HWND);
            impl Drop for Owner {
                fn drop(&mut self) {
                    close(self.0);
                    unsafe {
                        DestroyWindow(self.0);
                    }
                }
            }
            let _owner = Owner(owner);
            assert!(open(owner, true, WM_APP + 23));
            let hwnd = find(owner).unwrap();
            let control = |id| GetDlgItem(hwnd, id);
            let click_outside = MSG {
                hwnd: owner,
                message: WM_LBUTTONDOWN,
                ..Default::default()
            };
            assert!(!dialog_message(owner, &click_outside));
            assert_ne!(IsWindowVisible(hwnd), 0);
            set_text(control(NICK), "访客");
            let edit = control(INVITE_INPUT);
            let btn = control(JOIN);
            let [lan, vpn, tcp, split] = invite_fixtures();
            for id in [INVITE_INPUT, JOIN, ENTER_CREATE] {
                assert_ne!(IsWindowVisible(control(id)), 0);
            }
            for id in [
                ADDRESS,
                ENDPOINT,
                LAN,
                REMOTE,
                VPN,
                TCP,
                SPLIT_MODE,
                OPEN_SPLITTER,
            ] {
                assert_eq!(IsWindowVisible(control(id)), 0);
            }
            // Try a delayed hidden-control event, then use the user entry point.
            SendMessageW(control(HOST), BM_CLICK, 0, 0);
            assert!(take_actions(owner).is_empty());
            for invitation in [&lan, &vpn, &tcp, &split] {
                set_text(edit, invitation);
                SendMessageW(btn, BM_CLICK, 0, 0);
                assert_eq!(
                    take_actions(owner),
                    vec![Action::Join {
                        invitation: invitation.clone(),
                        nickname: "访客".into(),
                    }]
                );
            }
            set_text(edit, &vpn);
            let note = get_text(control(JOIN_NOTE));
            SendMessageW(control(ENTER_CREATE), BM_CLICK, 0, 0);
            assert_eq!(IsWindowVisible(edit), 0);
            assert_ne!(IsWindowVisible(control(LAN)), 0);
            assert_eq!(IsWindowVisible(control(ENDPOINT)), 0);
            assert_eq!(IsWindowVisible(control(SPLIT_MODE)), 0);
            set_text(control(ADDRESS), "192.168.1.20:48370");
            SendMessageW(control(HOST), BM_CLICK, 0, 0);
            assert!(matches!(take_actions(owner).as_slice(),
                [Action::Host { remote:false, split:false, bind, .. }] if bind=="192.168.1.20:48370"));
            SendMessageW(control(BACK_TO_JOIN), BM_CLICK, 0, 0);
            assert_eq!(control(INVITE_INPUT), edit);
            assert_eq!(control(JOIN), btn);
            assert_ne!(IsWindowVisible(edit), 0);
            assert_eq!(get_text(edit), vpn);
            assert_eq!(get_text(control(JOIN_NOTE)), note);
            set_text(edit, "music.example.org:1234");
            SendMessageW(btn, BM_CLICK, 0, 0);
            assert!(take_actions(owner).is_empty());
            set_text(edit, "KUMORI-REMOTE/1 music.example.org:1234 INCOMPLETE");
            SendMessageW(btn, BM_CLICK, 0, 0);
            assert!(take_actions(owner).is_empty());
            set_text(edit, &vpn);
            let enter_join = MSG {
                hwnd: edit,
                message: WM_KEYDOWN,
                wParam: VK_RETURN as usize,
                ..Default::default()
            };
            assert!(dialog_message(owner, &enter_join));
            assert_eq!(
                take_actions(owner),
                vec![Action::Join {
                    invitation: vpn,
                    nickname: "访客".into()
                }]
            );
            SendMessageW(control(ENTER_CREATE), BM_CLICK, 0, 0);
            SendMessageW(control(REMOTE), BM_CLICK, 0, 0);
            assert_eq!(get_text(control(SPLIT_MODE)), "高级：共用一个入口");
            assert_eq!(IsWindowVisible(control(OPEN_SPLITTER)), 0);
            assert!(take_actions(owner).is_empty());
            assert_ne!(IsWindowVisible(control(VPN)), 0);
            assert_eq!(IsWindowVisible(control(ENDPOINT)), 0);
            assert_eq!(IsWindowVisible(control(APPLY_PORT)), 0);
            set_text(control(ADDRESS), "100.76.8.45");
            SendMessageW(control(HOST), BM_CLICK, 0, 0);
            assert!(matches!(take_actions(owner).as_slice(),
                    [Action::Host { remote:true, bind, endpoint, .. }]
                    if bind=="100.76.8.45:0" && endpoint.is_empty()));
            assert_eq!(get_text(control(ADDRESS)), "100.76.8.45");
            SendMessageW(control(TCP), BM_CLICK, 0, 0);
            assert_ne!(IsWindowVisible(control(ENDPOINT)), 0);
            assert!(get_text(control(ADDRESS)).is_empty());
            assert_eq!(IsWindowVisible(control(APPLY_PORT)), 0);
            set_text(control(ENDPOINT), "music.example.org:1234");
            assert!(get_text(control(PORT_NOTE)).contains("1234"));
            assert!(get_text(control(ADDRESS)).is_empty());
            assert_eq!(IsWindowVisible(control(APPLY_PORT)), 0);
            set_text(control(ADDRESS), "127.0.0.1:48370");
            assert_eq!(IsWindowVisible(control(APPLY_PORT)), 0);
            set_text(control(ENDPOINT), "music.example.org:5678");
            assert_eq!(get_text(control(ADDRESS)), "127.0.0.1:48370");
            assert!(!get_text(control(PORT_NOTE)).contains("5678"));
            set_text(control(ADDRESS), "127.0.0.1");
            assert_ne!(IsWindowVisible(control(APPLY_PORT)), 0);
            assert_eq!(get_text(control(ADDRESS)), "127.0.0.1");
            let enter_apply = MSG {
                hwnd: control(APPLY_PORT),
                message: WM_KEYDOWN,
                wParam: VK_RETURN as usize,
                ..Default::default()
            };
            assert!(dialog_message(owner, &enter_apply));
            assert_eq!(get_text(control(ADDRESS)), "127.0.0.1:5678");
            assert_eq!(get_text(control(ENDPOINT)), "music.example.org:5678");
            assert_eq!(IsWindowVisible(control(APPLY_PORT)), 0);
            assert!(take_actions(owner).is_empty());
            set_text(control(ADDRESS), "127.0.0.1:48370");
            SendMessageW(control(APPLY_PORT), BM_CLICK, 0, 0);
            assert_eq!(get_text(control(ADDRESS)), "127.0.0.1:48370");
            SendMessageW(control(HOST), BM_CLICK, 0, 0);
            assert!(
                matches!(take_actions(owner).as_slice(),[Action::Host{remote:true,endpoint,bind,..}] if endpoint=="music.example.org:5678" && bind=="127.0.0.1:48370")
            );
            SendMessageW(control(SPLIT_MODE), BM_CLICK, 0, 0);
            assert_eq!(get_text(control(SPLIT_MODE)), "高级：端口分流");
            assert_ne!(IsWindowVisible(control(OPEN_SPLITTER)), 0);
            assert_eq!(IsWindowVisible(control(APPLY_PORT)), 0);
            assert!(get_text(control(ENDPOINT)).is_empty());
            assert_eq!(get_text(control(ADDRESS)), "127.0.0.1:48370");
            assert!(
                take_actions(owner).is_empty(),
                "tab selection must not launch anything"
            );
            SendMessageW(control(OPEN_SPLITTER), BM_CLICK, 0, 0);
            assert_eq!(take_actions(owner), vec![Action::OpenSplitter]);
            set_text(control(ENDPOINT), "mixed.example.org:4401");
            SendMessageW(control(HOST), BM_CLICK, 0, 0);
            assert!(matches!(take_actions(owner).as_slice(),
                [Action::Host {remote:true,split:true,bind,endpoint,..}]
                if bind=="127.0.0.1:48370" && endpoint=="mixed.example.org:4401"));
            SendMessageW(control(TCP), BM_CLICK, 0, 0);
            assert_eq!(get_text(control(ENDPOINT)), "music.example.org:5678");
            SendMessageW(control(SPLIT_MODE), BM_CLICK, 0, 0);
            assert_eq!(get_text(control(ENDPOINT)), "mixed.example.org:4401");
            update_theme(owner, false);
            assert_eq!(read(hwnd, |p| p.palette.dark), Some(false));
            update(
                owner,
                &Model {
                    role: Role::Guest,
                    ..Model::default()
                },
            );
            assert_ne!(IsWindowVisible(control(SUBMIT)), 0);
            assert_eq!(IsWindowVisible(control(APPROVE)), 0);
            set_text(control(MESSAGE), "配乐很好听");
            let enter = MSG {
                hwnd: control(MESSAGE),
                message: WM_KEYDOWN,
                wParam: VK_RETURN as usize,
                ..Default::default()
            };
            assert!(dialog_message(owner, &enter));
            assert_eq!(
                take_actions(owner),
                vec![Action::Chat {
                    text: "配乐很好听".into()
                }]
            );
            assert_eq!(get_text(control(MESSAGE)), "");
            set_text(control(SONG), "123456");
            SendMessageW(control(SUBMIT), BM_CLICK, 0, 0);
            assert_eq!(
                take_actions(owner),
                vec![Action::Submit { track_id: 123456 }]
            );
            update(
                owner,
                &Model {
                    role: Role::Host,
                    can_invite: true,
                    host_epoch: Some(5),
                    queue: vec!["已审核".to_owned()],
                    requests: vec![Request {
                        id: 71,
                        title: "收到的申请".into(),
                    }],
                    ..Model::default()
                },
            );
            SendMessageW(control(APPROVE), BM_CLICK, 0, 0);
            SendMessageW(control(PLAY_APPROVED), BM_CLICK, 0, 0);
            SendMessageW(control(RENEW), BM_CLICK, 0, 0);
            assert_eq!(
                take_actions(owner),
                vec![
                    Action::Decide {
                        epoch: 5,
                        request_id: 71,
                        approve: true
                    },
                    Action::PlayApproved,
                    Action::RenewInvite,
                ]
            );
            let outside = MSG {
                hwnd: owner,
                message: WM_LBUTTONDOWN,
                ..Default::default()
            };
            assert!(!dialog_message(owner, &outside));
            assert_ne!(IsWindowVisible(hwnd), 0);
            assert!(take_actions(owner).is_empty());
            assert!(open(owner, true, WM_APP + 23));
            assert_eq!(get_text(control(REQUEST)), "等待审批（1）：收到的申请");
            SendMessageW(control(LEAVE), BM_CLICK, 0, 0);
            assert_eq!(take_actions(owner), vec![Action::Leave]);
            SendMessageW(hwnd, WM_CLOSE, 0, 0);
            assert_eq!(IsWindowVisible(hwnd), 0);
            assert!(take_actions(owner).is_empty());
        }
    }

    #[test]
    fn only_real_room_host_can_transfer_to_another_current_member() {
        let mk = |id| Member {
            id,
            nick: "同名用户".into(),
            netease_id: None,
            avatar: None,
        };
        let mut m = Model {
            role: Role::Host,
            members: vec![mk(1), mk(2), mk(3)],
            self_id: 1,
            ..Default::default()
        };
        assert!(transfer_allowed(&m, 2));
        assert!(!transfer_allowed(&m, 1));
        assert!(!transfer_allowed(&m, 42));
        m.members.remove(1); // nested menu no longer targets a valid ID
        assert!(!transfer_allowed(&m, 2));
        assert!(transfer_allowed(&m, 3));
        m.members.swap(0, 1);
        assert!(!transfer_allowed(&m, 3));
        m.role = Role::Guest;
        assert!(!transfer_allowed(&m, 3));
        assert_eq!(identity(&mk(11)), "访客 · #11");
        let id = Member {
            netease_id: Some(801),
            ..mk(2)
        };
        assert_eq!(identity(&id), "ID 801");
    }

    #[test]
    fn typed_messages_are_bounded_and_do_not_split_surrogates() {
        assert!(chat_text(" \t ").is_none());
        assert!(chat_text("\u{202e}伪装").is_none());
        assert!(chat_text("Line1\nLine2").is_none());
        assert!(chat_text(&"歌".repeat(257)).is_none());
        assert_eq!(chat_text("  🎧 & 你好! "), Some("🎧 & 你好!".into()));
        assert_eq!(chat_text(&"🎧".repeat(256)), Some("🎧".repeat(256)));
        let mut text: Vec<u16> = "歌🎧音乐🎧同听".encode_utf16().collect();
        let mut result = String::new();
        while !text.is_empty() {
            let take = split_len(&text, 2);
            result.push_str(&String::from_utf16(&text[..take]).unwrap());
            text.drain(..take);
        }
        assert_eq!(result, "歌🎧音乐🎧同听");
    }

    #[test]
    fn roster_scroll_hit_testing_tracks_dpi_and_empty_space() {
        for dpi in [72, 96, 120, 144, 168, 192, 240] {
            let h = px(MEMBER_HEIGHT, dpi);
            assert_eq!(member_at(h, 0, h, 12), Some(1));
            assert_eq!(member_at(2 * h + 1, 4 * h, h, 12), Some(6));
            assert_eq!(member_at(h / 2, 6 * h, h, 3), None);
            assert_eq!(member_at(-1, 0, h, 12), None);
        }
    }

    #[test]
    fn history_does_not_jump_while_reading_backscroll() {
        let row = |id, top| Bubble {
            id,
            top,
            width: 100,
            height: 60,
            lines: vec![],
        };
        let old = vec![row(1, 10), row(2, 70), row(3, 130)];
        let new = vec![row(2, 10), row(3, 70), row(4, 130)];
        assert_eq!(history_anchor(&old, &new, 84, false), 24);
        assert_eq!(history_anchor(&old, &new, 11, false), 0);
        assert_eq!(history_anchor(&old, &new, 84, true), i32::MAX);
    }

    #[test]
    fn avatars_must_be_https_netease_cdn_without_query() {
        for good in [
            "https://p1.music.126.net/abc==/1099.jpg",
            "https://p12a.music.126.net/demo.webp",
        ] {
            assert!(cdn_avatar(good));
        }
        for bad in [
            "https://example.org/user1.png",
            "http://p1.music.126.net/u.jpeg",
            "https://p1.music.126.net/u.jpg?token=private",
            "https://p1.music.126.net/#h",
            "https://bad@p1.music.126.net/id",
            "https://p1.music.126.net:8888/face.png",
            "https://p1.music.126.net/../fake",
        ] {
            assert!(!cdn_avatar(bad), "{bad}");
        }
    }

    #[test]
    fn layout_and_controls_distinguish_guest_and_host() {
        for role in [Role::Offline, Role::Host, Role::Guest] {
            for page in [LobbyPage::Join, LobbyPage::Create] {
                for route in [Route::Local, Route::Virtual, Route::Forward, Route::Split] {
                    let layout = RoomLayout { role, route, page };
                    let visible: Vec<_> = VIEWS
                        .iter()
                        .filter(|v| shown(v.group, role, route, page))
                        .collect();
                    let has = |id| visible.iter().any(|v| v.id == id);
                    assert_eq!(
                        has(INVITE_INPUT) && has(JOIN) && has(ENTER_CREATE),
                        role == Role::Offline && page == LobbyPage::Join
                    );
                    assert_eq!(
                        has(ADDRESS) && has(LAN) && has(BACK_TO_JOIN),
                        role == Role::Offline && page == LobbyPage::Create
                    );
                    assert_eq!(
                        has(SPLIT_MODE),
                        role == Role::Offline && page == LobbyPage::Create && route.remote()
                    );
                    for (i, a) in visible.iter().enumerate() {
                        let [x, y, w, h] = layout_rect(a, 96, layout);
                        assert!(x >= 0 && y >= 0 && x + w <= WIDTH && y + h <= layout.height());
                        for b in &visible[i + 1..] {
                            let [u, v, a_w, b_h] = layout_rect(b, 96, layout);
                            assert!(
                                x + w <= u || u + a_w <= x || y + h <= v || v + b_h <= y,
                                "{role:?}: ids {} and {} overlap",
                                a.id,
                                b.id
                            );
                        }
                    }
                    assert_eq!(visible.iter().any(|v| v.id == APPROVE), role == Role::Host);
                    assert_eq!(visible.iter().any(|v| v.id == SUBMIT), role == Role::Guest);
                    assert_eq!(
                        visible.iter().any(|v| v.id == ENDPOINT),
                        role == Role::Offline
                            && page == LobbyPage::Create
                            && route.endpoint_slot().is_some()
                    );
                    assert_eq!(
                        visible.iter().any(|v| v.id == OPEN_SPLITTER),
                        role == Role::Offline && page == LobbyPage::Create && route == Route::Split
                    );
                    assert_eq!(
                        visible
                            .iter()
                            .any(|v| v.id == APPLY_PORT || v.id == PORT_NOTE),
                        role == Role::Offline
                            && page == LobbyPage::Create
                            && route == Route::Forward
                    );
                    for dpi in [48, 72, 96, 120, 144, 168, 192, 240] {
                        for v in &visible {
                            let [x, y, w, h] = layout_rect(v, dpi, layout);
                            assert!(
                                w > 0
                                    && h > 0
                                    && x + w <= px(WIDTH, dpi)
                                    && y + h <= px(layout.height(), dpi)
                            );
                            if layout.in_card(v.id) {
                                let [cx, cy, cw, ch] = layout.card();
                                assert!(
                                    x >= px(cx, dpi)
                                        && y >= px(cy, dpi)
                                        && x + w <= px(cx + cw, dpi)
                                        && y + h <= px(cy + ch, dpi),
                                    "card overflow {}",
                                    v.id
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    fn invite_fixtures() -> [String; 4] {
        let code = "1A".repeat(64);
        [
            format!("192.168.1.20:48370 {code}"),
            format!("KUMORI-REMOTE/1 10.0.1.4:33333 {code}"),
            format!("KUMORI-REMOTE/1 music.example.org:1234 {code}"),
            format!("KUMORI-SPLIT/1 shared.example.org:4437 {code}"),
        ]
    }
    #[test]
    fn join_uses_the_same_command_for_all_invites() {
        let [lan, vpn, tcp, split] = invite_fixtures();
        let lx = format!("KUMORI-LX/2 {split}");
        for invitation in [&lan, &vpn, &tcp, &split, &lx] {
            assert_eq!(
                join_request(&format!("   {invitation}\n"), "Ada".into()).unwrap(),
                Action::Join {
                    invitation: invitation.clone(),
                    nickname: "Ada".into()
                }
            );
        }
        for bad in [
            "",
            "192.168.1.20:48370",
            "KUMORI-REMOTE/1 10.0.1.4:33333",
            "短邀请码",
        ] {
            assert!(join_request(bad, "Ada".into()).is_err());
        }
        assert_eq!(Route::Local.select(TCP), Route::Local);
        assert_eq!(
            Route::Local.select(REMOTE).select(TCP).select(LAN),
            Route::Local
        );
    }
    #[test]
    fn join_preview_is_route_independent_and_never_displays_the_secret() {
        let code = "1A".repeat(64);
        let fixtures = invite_fixtures();
        for (invitation, (kind, endpoint)) in fixtures.iter().zip([
            ("局域网", "192.168.1.20:48370"),
            ("异地", "10.0.1.4:33333"),
            ("异地", "music.example.org:1234"),
            ("异地", "shared.example.org:4437"),
        ]) {
            let hint = lobby_invite_note(invitation);
            assert!(hint.contains(kind) && hint.contains(endpoint));
            assert!(!hint.contains(&code));
        }
        assert!(lobby_invite_note("").contains("从这里加入"));
        let garbled = format!("KUMORI-REMOTE/1 {code}");
        assert!(!lobby_invite_note(&garbled).contains(&code));
        let lx = lobby_invite_note(&format!("KUMORI-LX/2 {}", fixtures[3]));
        assert!(lx.contains("LX 音源") && lx.contains("异地"));
        assert!(!lx.contains(&code));
    }
    #[test]
    fn split_host_mode_is_opt_in_and_requires_a_loopback_backend() {
        assert_eq!(Route::Local.select(SPLIT_MODE), Route::Local);
        assert_eq!(Route::Local.select(REMOTE).select(SPLIT_MODE), Route::Split);
        let example = "music.example.org:4411";
        for input in [
            "",
            "48370",
            "0.0.0.0:48370",
            "127.0.0.2:48370",
            "192.168.1.4:48370",
            "127.0.0.1:0",
            "[::1]:48370",
        ] {
            assert!(
                host_request(Route::Split, input, example, "Fly".into()).is_err(),
                "{input}"
            );
        }
        assert!(host_request(Route::Split, "127.0.0.1:48370", "", "Fly".into()).is_err());
        assert!(
            matches!(host_request(Route::Split,"127.0.0.1:48370",example,"Fly".into()),
            Ok(Action::Host{split:true,remote:true,bind,endpoint,..}) if bind=="127.0.0.1:48370"&&endpoint==example)
        );
        assert!(matches!(
            host_request(Route::Forward, "127.0.0.1:48370", example, "Fly".into()),
            Ok(Action::Host {
                split: false,
                remote: true,
                ..
            })
        ));
        assert_eq!(Route::Forward.endpoint_slot(), Some(0));
        assert_eq!(Route::Split.endpoint_slot(), Some(1));
        assert_eq!(Route::Virtual.endpoint_slot(), None);
    }

    #[test]
    fn remote_listener_and_advertisement_are_distinct() {
        let r = host_request(
            Route::Forward,
            "127.0.0.1:48370",
            "music.example.org:6031",
            "Ada".into(),
        )
        .unwrap();
        assert!(
            matches!(r,Action::Host{remote:true,endpoint,bind,..} if endpoint=="music.example.org:6031"&&bind=="127.0.0.1:48370")
        );
        let v = host_request(Route::Virtual, "100.76.8.45:48370", "ignore", "A".into()).unwrap();
        assert!(matches!(v,Action::Host{remote:true,endpoint,bind,..}
            if endpoint.is_empty() && bind == "100.76.8.45:48370"));
        for bad in [
            "0.0.0.0:48370",
            "127.0.0.1:48370",
            "224.0.0.1:48370",
            "10.0.0.1:0",
        ] {
            assert!(host_request(Route::Virtual, bad, "", "A".into()).is_err());
        }
        for bad in [
            "",
            "a:70000",
            "a:-1",
            "http://h:1/",
            "foo bar:12",
            "user@host:1234",
            "127.0.0.1:0",
        ] {
            assert!(host_request(Route::Forward, "127.0.0.1:48370", bad, "A".into()).is_err());
        }
        let local = host_request(Route::Local, "192.168.0.40:5019", "ignore", "A".into()).unwrap();
        assert!(matches!(local,Action::Host{remote:false,endpoint,..}if endpoint.is_empty()));
    }
    #[test]
    fn virtual_host_auto_port_is_requested_only_when_no_port_was_entered() {
        for (input, expected) in [
            ("100.76.8.45", "100.76.8.45:0"),
            (" 10.10.0.4 ", "10.10.0.4:0"),
            ("10.10.0.4:49101", "10.10.0.4:49101"),
            ("10.10.0.4:65535", "10.10.0.4:65535"),
        ] {
            assert!(
                matches!(host_request(Route::Virtual,input,"unused.example:9999","Fly".into()),
                    Ok(Action::Host {bind,nickname,remote:true,split:false,endpoint})
                    if bind==expected && nickname=="Fly" && endpoint.is_empty())
            );
        }
        for value in [
            "",
            "127.0.0.2",
            "0.1.2.3",
            "169.254.2.3",
            "255.255.255.255",
            "224.0.0.1",
            "10.10.0.4:0",
            "10.10.0.4:",
            "10.10.0.4:65536",
            "::1",
            "another.example",
            "10.10.0.400",
            "https://10.10.0.4",
        ] {
            assert!(
                host_request(Route::Virtual, value, "", "Fly".into()).is_err(),
                "{value}"
            );
        }
        assert!(host_request(Route::Local, "192.168.0.2", "", "Fly".into()).is_err());
        assert!(
            host_request(
                Route::Forward,
                "127.0.0.1",
                "room.example:6380",
                "Fly".into()
            )
            .is_err()
        );
    }

    #[test]
    fn connection_hint_shows_only_the_assigned_nonzero_listener_port() {
        let bind = "100.76.8.45:59383".parse().unwrap();
        assert_eq!(
            connection_note(true, Some(bind)),
            "已监听 100.76.8.45:59383"
        );
        assert_eq!(
            connection_note(true, Some("100.76.8.45:0".parse().unwrap())),
            "异地联机  ·  加密房间"
        );
        assert_eq!(connection_note(true, None), "异地联机  ·  加密房间");
        assert_eq!(connection_note(false, Some(bind)), "局域网  ·  加密房间");
    }

    #[test]
    fn port_hint_is_informational_and_only_offers_a_safe_local_fill() {
        let (empty, enabled) = forward_port_note("", "room.example.org:52710");
        assert!(empty.contains("52710") && empty.contains("本机 IPv4"));
        assert!(!enabled);
        for input in ["127.0.0.1", "192.168.1.4:"] {
            let (hint, enabled) = forward_port_note(input, "room.example.org:52710");
            assert!(hint.contains("同端口建议：52710") && enabled);
        }
        for input in ["127.0.0.1:9090", "192.168.1.4:0", "no-ip-here"] {
            let (hint, enabled) = forward_port_note(input, "room.example.org:52710");
            assert!(!hint.contains("52710") && !enabled);
        }
        let (hint, enabled) = forward_port_note("127.0.0.1", "https://room.example.org:52710");
        assert!(!hint.contains("52710") && !enabled);
    }

    #[test]
    fn compact_lobby_keeps_native_controls_inside_their_painted_rows() {
        for (page, route, expected) in [
            (LobbyPage::Join, Route::Forward, 376),
            (LobbyPage::Create, Route::Local, 446),
            (LobbyPage::Create, Route::Virtual, 490),
            (LobbyPage::Create, Route::Split, 514),
            (LobbyPage::Create, Route::Forward, 536),
        ] {
            let layout = RoomLayout {
                role: Role::Offline,
                route,
                page,
            };
            assert_eq!(layout.height(), expected);
            let [cx, cy, cw, ch] = layout.card();
            assert_eq!(WIDTH - cw, 2 * cx);
            assert_eq!(expected - ch, 2 * cy);
            let controls: Vec<_> = VIEWS
                .iter()
                .filter(|v| shown(v.group, Role::Offline, route, page))
                .collect();
            for dpi in 48..=288 {
                for (i, view) in controls.iter().enumerate() {
                    let [l, t, w, h] = layout.rect(view);
                    let [x, y, a, b] = layout_rect(view, dpi, layout);
                    assert!(x >= px(l, dpi) && y >= px(t, dpi));
                    assert!(x + a <= px(l + w, dpi) && y + b <= px(t + h, dpi));
                    if t < 62 {
                        // The close button shares this line. Allow rounding at both edges.
                        assert!(x + a + 1 < px(WIDTH, dpi) - px(26, dpi) - px(38, dpi));
                    }
                    if matches!(view.id, HOST | JOIN) {
                        assert_eq!(expected - (t + h), 30);
                    }
                    for next in &controls[i + 1..] {
                        let [u, v, w2, h2] = layout.rect(next);
                        assert!(
                            px(l + w, dpi) <= px(u, dpi)
                                || px(u + w2, dpi) <= px(l, dpi)
                                || px(t + h, dpi) <= px(v, dpi)
                                || px(v + h2, dpi) <= px(t, dpi),
                            "overlapping rows at {dpi} dpi: {} and {}",
                            view.id,
                            next.id
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn forward_listen_field_uses_full_width_and_action_is_below_at_any_dpi() {
        let layout = RoomLayout {
            role: Role::Offline,
            route: Route::Forward,
            page: LobbyPage::Create,
        };
        let field = VIEWS.iter().find(|v| v.id == ADDRESS).unwrap();
        let apply = VIEWS.iter().find(|v| v.id == APPLY_PORT).unwrap();
        let note = VIEWS.iter().find(|v| v.id == PORT_NOTE).unwrap();
        for dpi in 48..=240 {
            let [x, y, w, h] = layout_rect(field, dpi, layout);
            let [nx, _, nw, _] = layout_rect(note, dpi, layout);
            let [ax, ay, aw, ah] = layout_rect(apply, dpi, layout);
            let [l, _, ww, _] = field.rect;
            assert_eq!(x + w, px(l + ww, dpi) - px(11, dpi));
            assert!(y + h < ay && nx + nw < ax && ax + aw < px(WIDTH, dpi));
            assert!(ay + ah < px(331, dpi), "tunnel guidance safe");
        }
    }

    #[test]
    fn application_style_and_motion_are_consistent() {
        for dark in [true, false] {
            let p = Palette::new(dark);
            let theme = theme_brand_for(dark);
            assert_eq!(p.bg, theme.sheet.canvas);
            assert_eq!(p.panel, theme.sheet.card);
            assert_eq!(p.focus, theme.ink);
            assert_eq!(p.primary, theme.selected);
            assert_ne!(p.focus, p.primary);
            assert_eq!(blend(p.bg, p.focus, 0), p.bg);
            assert_eq!(blend(p.bg, p.focus, 255), p.focus);
        }
        let full = (0..=100)
            .map(|i| opening_alpha(i as f32 / 100.))
            .collect::<Vec<_>>();
        assert_eq!(full[0], 0);
        assert_eq!(full[100], 255);
        assert!(full.windows(2).all(|q| q[1] >= q[0]));
    }
}
