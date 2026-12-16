//! v3: isolated LAN by default. A separate, opt-in remote profile supports
//! a reachable overlay address or an existing raw TCP mapping. No port mapping,
//! interface reconfiguration, rendezvous service or reverse tunnel is started.
//! The Noise prologue binds the profile and the advertised remote endpoint.
//! The invite carries an ephemeral server static public key and 256-bit PSK.
//! No profile or application message is sent before completing the handshake.
//! This is transport security: the coordinator and joined members can read chat.
//! Display profiles are self-asserted, never an authority for playback controls.
use rand::{TryRngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, ToSocketAddrs},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};
const VERSION: u16 = 3;
const MAX_PEERS: usize = 12;
const MAX_FRAME: usize = 60 * 1024;
const MAX_WRITE: usize = MAX_FRAME * 4;
const MAX_QUEUE: usize = 24;
const MAX_MESSAGES: usize = 20;
const MAX_PLAYLIST: usize = 2000;
const PULSE: Duration = Duration::from_millis(10);
const HELLO_LIMIT: u64 = 4000;
const IDLE_LIMIT: u64 = 9000;
const INVITE_LIFETIME_MS: u64 = 30 * 60 * 1000;
const MAX_SONG: u64 = 9_007_199_254_740_991;
const MAX_POSITION: u64 = 86_400_000;
const NOISE: &str = "Noise_NKpsk0_25519_ChaChaPoly_SHA256";
const DOMAIN: &[u8] = b"Kumori-LAN-v3";
const PROBE_PERIOD: u64 = 1200;
const PROBE_TIMEOUT: u64 = 3000;
const PROBE_FRESH: u64 = 4000;
const CATALOG_LABEL: &str = "KUMORI-CATALOG/1";
const LX_LABEL: &str = "KUMORI-LX/2";
pub const CATALOG_BIT: u64 = 1 << 52;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RoomSource {
    NetEase,
    Catalog(u128),
    Lx,
}

fn mode_domain(domain: &[u8], source: RoomSource) -> Vec<u8> {
    let mut bytes = domain.to_vec();
    match source {
        RoomSource::NetEase => {}
        RoomSource::Catalog(pin) => {
            bytes.push(0);
            bytes.extend_from_slice(CATALOG_LABEL.as_bytes());
            bytes.extend_from_slice(&pin.to_be_bytes());
        }
        RoomSource::Lx => {
            bytes.push(0);
            bytes.extend_from_slice(LX_LABEL.as_bytes());
        }
    }
    bytes
}
fn mode_accepts(source: RoomSource, id: u64) -> bool {
    valid_song(id) && (id >= CATALOG_BIT) == matches!(source, RoomSource::Catalog(_))
}
/// Validate without network I/O. Do not silently treat an unknown or malformed
/// source as a NetEase room. The transport parser checks the remaining fields.
pub fn invitation_source(raw: &str) -> Result<RoomSource, String> {
    if raw.len() > 1024 {
        return Err("邀请过长，请重新复制。".into());
    }
    let mut fields = raw.split_whitespace();
    match fields.next() {
        Some(LX_LABEL) => return Ok(RoomSource::Lx),
        Some(CATALOG_LABEL) => {}
        _ => return Ok(RoomSource::NetEase),
    }
    let hex = fields
        .next()
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("授权曲库标识无效，请完整复制邀请。")?;
    u128::from_str_radix(hex, 16)
        .map(RoomSource::Catalog)
        .map_err(|_| "曲库标识无效。".to_owned())
}
const REMOTE_LABEL: &str = "KUMORI-REMOTE/1";
const SPLIT_LABEL: &str = "KUMORI-SPLIT/1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RemoteRoute {
    Direct,
    Split,
}
impl RemoteRoute {
    const fn label(self) -> &'static str {
        match self {
            Self::Direct => REMOTE_LABEL,
            Self::Split => SPLIT_LABEL,
        }
    }
}
type RemoteAnnouncement = (RemoteRoute, String);
fn now() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RoomRole {
    Host,
    Guest,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub id: u64,
    pub nick: String,
    pub netease_id: Option<u64>,
    pub avatar: Option<String>,
}
impl Member {
    fn new(id: u64, nick: String) -> Self {
        Self {
            id,
            nick,
            netease_id: None,
            avatar: None,
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatMessage {
    pub id: u64,
    pub member_id: u64,
    pub nick: String,
    pub text: String,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SongRequest {
    pub id: u64,
    pub song_id: u64,
    pub by: String,
    #[serde(skip)]
    by_id: u64,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum RoomAudio {
    Lx(String),
    NetEase,
}
impl RoomAudio {
    fn valid(&self) -> bool {
        match self {
            Self::NetEase => true,
            Self::Lx(raw) => {
                raw.len() <= 2048
                    && valid_text(raw, 2048)
                    && url::Url::parse(raw).is_ok_and(|url| {
                        url.scheme() == "https"
                            && url.port_or_known_default() == Some(443)
                            && matches!(url.host(), Some(url::Host::Domain(_)))
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url.fragment().is_none()
                    })
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Playback {
    pub song_id: Option<u64>,
    pub position_ms: u64,
    pub playing: bool,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<RoomAudio>,
    sampled_at_ms: u64,
}
impl Playback {
    fn estimated(&self, t: u64) -> u64 {
        self.position_ms
            .saturating_add(if self.playing {
                t.saturating_sub(self.sampled_at_ms)
            } else {
                0
            })
            .min(MAX_POSITION)
    }
}
#[derive(Clone, Debug)]
pub struct RoomView {
    pub role: RoomRole,
    pub connected: bool,
    pub error: Option<String>,
    pub self_id: u64,
    pub members: Vec<Member>,
    pub requests: Vec<SongRequest>,
    pub queue: Vec<SongRequest>,
    pub messages: Vec<ChatMessage>,
    pub playlist: Vec<u64>,
    pub playlist_index: Option<usize>,
    pub playback: Option<Playback>,
    pub estimated_position_ms: Option<u64>,
    pub uncertainty_ms: Option<u64>,
    /// Authenticated application round trip to the current playback controller.
    /// Not the error in the playback clock, nor the hop to the room coordinator.
    pub host_rtt_ms: Option<u64>,
    rtt_measured_at: u64,
    clock_offset_ms: Option<i64>,
    term: u64,
}
impl RoomView {
    pub fn host_epoch(&self) -> Option<u64> {
        (self.connected && self.role == RoomRole::Host).then_some(self.term)
    }

    fn new(role: RoomRole) -> Self {
        Self {
            role,
            connected: false,
            error: None,
            self_id: 0,
            members: vec![],
            requests: vec![],
            queue: vec![],
            messages: vec![],
            playlist: vec![],
            playlist_index: None,
            playback: None,
            estimated_position_ms: None,
            uncertainty_ms: None,
            host_rtt_ms: None,
            rtt_measured_at: 0,
            clock_offset_ms: (role == RoomRole::Host).then_some(0),
            term: 1,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", deny_unknown_fields)]
pub enum LanAction {
    Chat {
        text: String,
    },
    Transfer {
        member_id: u64,
    },
    Profile {
        netease_id: Option<u64>,
        avatar: Option<String>,
    },
    Playlist {
        song_ids: Vec<u64>,
        index: Option<usize>,
    },
    Request {
        song_id: u64,
    },
    Approve {
        request_id: u64,
    },
    Reject {
        request_id: u64,
    },
    PopQueue,
    RenewInvite,
    Publish {
        song_id: Option<u64>,
        position_ms: u64,
        playing: bool,
        discontinuity: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audio: Option<RoomAudio>,
    },
}
impl LanAction {
    fn uses_source(&self, source: RoomSource) -> bool {
        match self {
            Self::Request { song_id } => mode_accepts(source, *song_id),
            Self::Publish { song_id, audio, .. } => {
                song_id.is_none_or(|id| mode_accepts(source, id))
                    && (audio.is_none() || source == RoomSource::Lx && song_id.is_some())
            }
            Self::Playlist { song_ids, .. } => song_ids.iter().all(|id| mode_accepts(source, *id)),
            _ => true,
        }
    }

    fn allowed_from_guest(&self) -> bool {
        matches!(
            self,
            Self::Request { .. } | Self::Chat { .. } | Self::Profile { .. }
        )
    }
    fn valid(&self) -> bool {
        match self {
            Self::Chat { text } => valid_text(text, 256),
            Self::Transfer { member_id } => *member_id > 0,
            Self::Playlist { song_ids, index } => valid_playlist(song_ids, *index),
            Self::Profile { netease_id, avatar } => valid_profile(*netease_id, avatar.as_deref()),
            Self::Request { song_id } => valid_song(*song_id),
            Self::Publish {
                song_id,
                position_ms,
                playing,
                audio,
                ..
            } => {
                valid_timing(*song_id, *position_ms, *playing)
                    && audio.as_ref().is_none_or(RoomAudio::valid)
            }
            _ => true,
        }
    }
}
fn valid_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= max
        && !text.chars().any(|c| {
            c.is_control()
                || matches!(c,'\u{202A}'..='\u{202E}'|'\u{2066}'..='\u{2069}'|'\u{2028}'|'\u{2029}')
        })
}
fn nickname(nick: &str) -> Result<String, String> {
    let n = nick.trim();
    if valid_text(n, 20) {
        Ok(n.into())
    } else {
        Err("昵称需为 1–20 个字符，不能含控制字符。".into())
    }
}
fn valid_song(song: u64) -> bool {
    (1..=MAX_SONG).contains(&song)
}
fn valid_playlist(ids: &[u64], idx: Option<usize>) -> bool {
    ids.len() <= MAX_PLAYLIST
        && ids.iter().copied().all(valid_song)
        && idx.is_none_or(|i| i < ids.len())
}
fn valid_timing(id: Option<u64>, pos: u64, playing: bool) -> bool {
    pos <= MAX_POSITION
        && match id {
            Some(v) => valid_song(v),
            None => !playing && pos == 0,
        }
}
fn valid_profile(id: Option<u64>, avatar: Option<&str>) -> bool {
    if !id.is_none_or(valid_song) {
        return false;
    }
    let Some(raw) = avatar else { return true };
    if id.is_none()
        || raw.len() > 384
        || !raw.is_ascii()
        || !raw.starts_with("https://")
        || raw
            .bytes()
            .any(|x| x <= 32 || x == 127 || matches!(x, b'\\' | b'@' | b'#' | b'?' | b'"'))
    {
        return false;
    }
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    if url.as_str() != raw || url.port().is_some() || url.path().len() < 2 {
        return false;
    }
    let Some(prefix) = url
        .host_str()
        .and_then(|host| host.strip_suffix(".music.126.net"))
        .and_then(|host| host.strip_prefix('p'))
    else {
        return false;
    };
    let digits = prefix.strip_suffix(['a', 'b']).unwrap_or(prefix);
    !digits.is_empty() && digits.bytes().all(|d| d.is_ascii_digit())
}
fn private(ip: Ipv4Addr) -> bool {
    ip.is_private() || (cfg!(test) && ip.is_loopback())
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Prefix {
    ip: Ipv4Addr,
    len: u8,
}
impl Prefix {
    fn contains(self, peer: Ipv4Addr) -> bool {
        if !private(peer) || !private(self.ip) || !(8..=30).contains(&self.len) {
            return false;
        }
        let mask = u32::MAX << (32 - self.len);
        let addr = u32::from(peer);
        (addr & mask) == (u32::from(self.ip) & mask) && addr & !mask != 0 && addr & !mask != !mask
    }
}
fn interfaces() -> Vec<Prefix> {
    let mut result: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| i.is_oper_up() && !i.is_p2p() && !i.is_loopback() && i.mac_addr().is_some())
        .filter_map(|i| {
            if let if_addrs::IfAddr::V4(v) = i.addr {
                Some(Prefix {
                    ip: v.ip,
                    len: v.prefixlen,
                })
            } else {
                None
            }
        })
        .filter(|p| p.contains(p.ip))
        .collect();
    result.sort_by_key(|p| std::cmp::Reverse(p.len));
    #[cfg(test)]
    result.push(Prefix {
        ip: Ipv4Addr::LOCALHOST,
        len: 8,
    });
    result
}
pub fn default_bind_ip() -> Option<Ipv4Addr> {
    interfaces().first().map(|p| p.ip)
}
// A private / overlay address is allowed only when explicitly specified.
// A DNS invitation cannot silently resolve to a local/intranet address.
fn remote_unicast(ip: Ipv4Addr) -> bool {
    let a = ip.octets();
    !ip.is_loopback()
        && !ip.is_link_local()
        && a[0] != 0
        && a[0] < 224
        && ip != Ipv4Addr::new(100, 100, 100, 200)
}
fn remote_target(ip: Ipv4Addr, from_dns: bool) -> bool {
    #[cfg(test)]
    if !from_dns && ip == Ipv4Addr::LOCALHOST {
        return true;
    }
    remote_unicast(ip)
        && (!from_dns || (!ip.is_private() && !matches!(ip.octets(), [100, 64..=127, _, _])))
}
fn remote_local(ip: Ipv4Addr) -> bool {
    ip == Ipv4Addr::LOCALHOST
        || (remote_unicast(ip)
            && if_addrs::get_if_addrs()
                .unwrap_or_default()
                .iter()
                .any(|i| {
                    i.is_oper_up() && matches!(&i.addr, if_addrs::IfAddr::V4(v) if v.ip == ip)
                }))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RemoteEndpoint {
    host: String,
    port: u16,
}
impl RemoteEndpoint {
    fn parse(text: &str) -> Result<Self, String> {
        const BAD: &str =
            "异地入口应为可达的 IPv4:端口 或 域名:端口，请勿填写网址、本机回环或空地址。";
        let raw = text.trim();
        let (host, port) = raw.rsplit_once(':').ok_or(BAD)?;
        if host.len() > 253
            || port.len() > 5
            || port.is_empty()
            || !port.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(BAD.into());
        }
        let port = port.parse::<u16>().ok().filter(|v| *v > 0).ok_or(BAD)?;
        let host = host.to_ascii_lowercase();
        if let Ok(ip) = host.parse::<Ipv4Addr>() {
            if !remote_target(ip, false) {
                return Err(BAD.into());
            }
        } else {
            // Do not pass ambiguous single labels or numeric forms to OS DNS.
            let ok = host.contains('.')
                && !host.ends_with(".localhost")
                && !host.ends_with(".local")
                && host.rsplit('.').next().is_some_and(|label| {
                    label
                        .bytes()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic())
                })
                && host.split('.').all(|p| {
                    (1..=63).contains(&p.len())
                        && !p.starts_with('-')
                        && !p.ends_with('-')
                        && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                });
            if !ok {
                return Err(BAD.into());
            }
        }
        Ok(Self { host, port })
    }
    fn canonical(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
    #[cfg(test)]
    fn prologue(&self) -> Vec<u8> {
        self.prologue_for(RemoteRoute::Direct)
    }
    fn prologue_for(&self, route: RemoteRoute) -> Vec<u8> {
        // Direct uses its original bytes exactly. The distinct route label is
        // authenticated in the unchanged Noise handshake along with the endpoint.
        format!("Kumori-Remote-v3\0{}\0{}", route.label(), self.canonical()).into_bytes()
    }
    fn resolve(&self, stop: &AtomicBool) -> Result<Vec<SocketAddrV4>, String> {
        if let Ok(ip) = self.host.parse::<Ipv4Addr>() {
            return Ok(vec![SocketAddrV4::new(ip, self.port)]);
        }
        // getaddrinfo can block independently of the stream. Keep it off the
        // Win32 event thread, limit outstanding OS lookups, and honour Leave.
        static OUTSTANDING: AtomicUsize = AtomicUsize::new(0);
        OUTSTANDING
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < 4).then_some(n + 1)
            })
            .map_err(|_| "正在等待之前的域名解析，请稍后重试。")?;
        struct LookupPermit;
        impl Drop for LookupPermit {
            fn drop(&mut self) {
                OUTSTANDING.fetch_sub(1, Ordering::Relaxed);
            }
        }
        let permit = LookupPermit;
        let host = self.host.clone();
        let port = self.port;
        let (tx, rx) = sync_channel(1);
        thread::Builder::new()
            .name("kumori-room-resolver".into())
            .spawn(move || {
                let _permit = permit;
                let mut results = Vec::new();
                if let Ok(addrs) = (host.as_str(), port).to_socket_addrs() {
                    for addr in addrs {
                        if let SocketAddr::V4(a) = addr
                            && remote_target(*a.ip(), true)
                            && !results.contains(&a)
                        {
                            results.push(a);
                            if results.len() == 4 {
                                break;
                            }
                        }
                    }
                }
                let _ = tx.send(results);
            })
            .map_err(|_| "无法启动房间域名解析。")?;
        for _ in 0..60 {
            if stop.load(Ordering::Acquire) {
                return Err("已取消连接。".into());
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(v) if !v.is_empty() => return Ok(v),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                _ => {
                    return Err(
                        "无法解析公网 IPv4。虚拟组网请直接填写对方可达的虚拟 IPv4:端口。".into(),
                    );
                }
            }
        }
        Err("异地入口域名解析超时。".into())
    }
}

enum Access {
    Lan(Prefix),
    Remote { local: Ipv4Addr, prologue: Vec<u8> },
}
impl Access {
    fn current(&self) -> bool {
        match self {
            Self::Lan(p) => interfaces().contains(p),
            Self::Remote { local, .. } => remote_local(*local),
        }
    }
    fn accepts(&self, peer: Ipv4Addr) -> bool {
        match self {
            Self::Lan(p) => p.contains(peer),
            Self::Remote { local, .. } if local.is_loopback() => peer.is_loopback(),
            Self::Remote { .. } => remote_unicast(peer),
        }
    }
    fn remote(&self) -> bool {
        matches!(self, Self::Remote { .. })
    }
    fn domain(&self) -> &[u8] {
        match self {
            Self::Lan(_) => DOMAIN,
            Self::Remote { prologue, .. } => prologue,
        }
    }
}

fn ioerr() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Kumori LAN protocol")
}
fn builder(domain: &[u8]) -> io::Result<snow::Builder<'_>> {
    snow::Builder::new(NOISE.parse().map_err(|_| ioerr())?)
        .prologue(domain)
        .map_err(|_| ioerr())
}
struct RoomKey {
    private: Vec<u8>,
    public: Vec<u8>,
    secret: [u8; 32],
    expires: u64,
    serial: u64,
}
impl RoomKey {
    fn fresh() -> io::Result<Self> {
        let key = builder(DOMAIN)?.generate_keypair().map_err(|_| ioerr())?;
        let mut s = Self {
            private: key.private,
            public: key.public,
            secret: [0; 32],
            expires: 0,
            serial: 0,
        };
        s.rotate()?;
        Ok(s)
    }
    fn rotate(&mut self) -> io::Result<()> {
        OsRng
            .try_fill_bytes(&mut self.secret)
            .map_err(|_| ioerr())?;
        self.expires = now() + INVITE_LIFETIME_MS;
        self.serial += 1;
        Ok(())
    }
    fn invite(&self) -> String {
        self.public
            .iter()
            .chain(&self.secret)
            .map(|b| format!("{b:02X}"))
            .collect()
    }
    fn responder(&self, domain: &[u8]) -> io::Result<snow::HandshakeState> {
        builder(domain)?
            .local_private_key(&self.private)
            .and_then(|b| b.psk(0, &self.secret))
            .and_then(|b| b.build_responder())
            .map_err(|_| ioerr())
    }
}
/// The explicit transport encoded by a copied invitation. Virtual-network
/// and forwarded rooms deliberately share the same remote format and handshake.
///
/// Do not derive Debug: the invitation contains the room's preshared key.
pub enum ParsedInvitation<'a> {
    Lan { addr: SocketAddrV4, code: &'a str },
    Remote { endpoint: String, code: &'a str },
    Split { endpoint: String, code: &'a str },
}

/// Validate a whole clipboard invitation without touching the network. A
/// missing or unsupported mode never falls back to another transport.
pub fn parse_invitation(raw: &str) -> Result<ParsedInvitation<'_>, String> {
    const FORMAT: &str = "请粘贴房主复制的完整房间邀请，不能只填邀请码。";
    const BAD_CODE: &str = "邀请码不完整或有误，请重新向房主复制整条邀请。";
    // An IPv4 or DNS invitation contains at most about 410 ASCII bytes.
    // Leave ample room for spaces or newlines added by a messenger.
    if raw.len() > 1024 {
        return Err(FORMAT.into());
    }
    let mut fields = raw.split_whitespace();
    match invitation_source(raw)? {
        RoomSource::NetEase => {}
        RoomSource::Lx => {
            fields.next();
        }
        RoomSource::Catalog(_) => {
            fields.next();
            fields.next();
        }
    }
    let label = fields.next().ok_or(FORMAT)?;
    if matches!(label, REMOTE_LABEL | SPLIT_LABEL) {
        let endpoint = fields.next().ok_or(FORMAT)?;
        let code = fields.next().ok_or(FORMAT)?;
        if fields.next().is_some() {
            return Err(FORMAT.into());
        }
        if !valid_code(code) {
            return Err(BAD_CODE.into());
        }
        let endpoint = RemoteEndpoint::parse(endpoint)?.canonical();
        return Ok(if label == SPLIT_LABEL {
            ParsedInvitation::Split { endpoint, code }
        } else {
            ParsedInvitation::Remote { endpoint, code }
        });
    }
    if label.starts_with("KUMORI-") {
        return Err("不支持这条房间邀请的格式，请核对双方 Kumori 版本。".into());
    }
    let code = fields.next().ok_or(FORMAT)?;
    if fields.next().is_some() {
        return Err(FORMAT.into());
    }
    if !valid_code(code) {
        return Err(BAD_CODE.into());
    }
    let addr = label
        .parse::<SocketAddrV4>()
        .ok()
        .filter(|addr| addr.port() != 0 && private(*addr.ip()))
        .ok_or("这不是有效的局域网邀请。异地房间请让房主复制完整邀请。")?;
    Ok(ParsedInvitation::Lan { addr, code })
}

fn valid_code(code: &str) -> bool {
    code.len() == 128 && code.bytes().all(|b| b.is_ascii_hexdigit())
}
fn parse_code(code: &str) -> io::Result<[u8; 64]> {
    if !valid_code(code) {
        return Err(ioerr());
    }
    let mut key = [0; 64];
    for (i, b) in key.iter_mut().enumerate() {
        *b = u8::from_str_radix(&code[2 * i..2 * i + 2], 16).map_err(|_| ioerr())?;
    }
    Ok(key)
}
fn initiator(key: &[u8; 64], domain: &[u8]) -> io::Result<snow::HandshakeState> {
    builder(domain)?
        .remote_public_key(&key[..32])
        .and_then(|b| b.psk(0, key[32..].try_into().unwrap()))
        .and_then(|b| b.build_initiator())
        .map_err(|_| ioerr())
}
type Pending = (u64, LanAction);
type Ticket = Arc<Mutex<Option<(SocketAddrV4, String, u64)>>>;
pub struct LanSession {
    source: RoomSource,
    actions: SyncSender<Pending>,
    view: Arc<Mutex<RoomView>>,
    stop: Arc<AtomicBool>,
    invite: Ticket,
    remote_endpoint: Option<RemoteAnnouncement>,
    bound_addr: Option<SocketAddrV4>,
}
impl LanSession {
    #[cfg(test)]
    pub fn host(bind: Ipv4Addr, port: u16, nick: &str) -> Result<Self, String> {
        Self::host_for_source(RoomSource::NetEase, bind, port, nick)
    }
    pub fn host_for_source(
        source: RoomSource,
        bind: Ipv4Addr,
        port: u16,
        nick: &str,
    ) -> Result<Self, String> {
        let nick = nickname(nick)?;
        let prefix = interfaces()
            .into_iter()
            .find(|p| p.ip == bind)
            .ok_or("请选择本机同一局域网内有效的私有 IPv4 地址。")?;
        Self::listen(source, bind, port, nick, |_| (Access::Lan(prefix), None))
    }
    #[cfg(test)]
    pub fn host_remote(
        bind: Ipv4Addr,
        port: u16,
        endpoint: &str,
        nick: &str,
    ) -> Result<Self, String> {
        Self::host_remote_for_source(RoomSource::NetEase, bind, port, endpoint, nick)
    }
    pub fn host_remote_for_source(
        source: RoomSource,
        bind: Ipv4Addr,
        port: u16,
        endpoint: &str,
        nick: &str,
    ) -> Result<Self, String> {
        let nick = nickname(nick)?;
        let endpoint = RemoteEndpoint::parse(endpoint)?;
        if !remote_local(bind) || (port == 0 && !cfg!(test)) {
            return Err("请指定本机启用的网卡 IPv4 和端口；同机 TCP 转发可监听 127.0.0.1。".into());
        }
        Self::listen(source, bind, port, nick, |_| {
            Self::remote_listener_parameters(bind, endpoint, RemoteRoute::Direct)
        })
    }

    /// The backend of the optional local splitter is only on loopback.
    /// Its invitation advertises the public entry and authenticates the split
    /// route, not the local backend address. Starting a room never starts a splitter.
    #[cfg(test)]
    pub fn host_split(
        bind: Ipv4Addr,
        port: u16,
        endpoint: &str,
        nick: &str,
    ) -> Result<Self, String> {
        Self::host_split_for_source(RoomSource::NetEase, bind, port, endpoint, nick)
    }
    pub fn host_split_for_source(
        source: RoomSource,
        bind: Ipv4Addr,
        port: u16,
        endpoint: &str,
        nick: &str,
    ) -> Result<Self, String> {
        let nick = nickname(nick)?;
        let endpoint = RemoteEndpoint::parse(endpoint)?;
        if bind != Ipv4Addr::LOCALHOST || (port == 0 && !cfg!(test)) {
            return Err("端口分流的一起听后端须为 127.0.0.1 和有效的本机端口。".into());
        }
        Self::listen(source, bind, port, nick, |_| {
            Self::remote_listener_parameters(bind, endpoint, RemoteRoute::Split)
        })
    }

    /// Host over an actively assigned virtual-network IPv4. Zero asks the OS
    /// for a port on the room's final listener; no probe/rebind race and no scan.
    #[cfg(test)]
    pub fn host_virtual(bind: Ipv4Addr, port: u16, nick: &str) -> Result<Self, String> {
        Self::host_virtual_for_source(RoomSource::NetEase, bind, port, nick)
    }
    pub fn host_virtual_for_source(
        source: RoomSource,
        bind: Ipv4Addr,
        port: u16,
        nick: &str,
    ) -> Result<Self, String> {
        let nick = nickname(nick)?;
        if !remote_target(bind, false) || !remote_local(bind) {
            return Err("请输入本机已启用的虚拟网卡 IPv4，不能使用回环或空地址。".into());
        }
        Self::listen(source, bind, port, nick, |addr| {
            let endpoint = RemoteEndpoint {
                host: addr.ip().to_string(),
                port: addr.port(),
            };
            Self::remote_listener_parameters(*addr.ip(), endpoint, RemoteRoute::Direct)
        })
    }

    fn remote_listener_parameters(
        local: Ipv4Addr,
        endpoint: RemoteEndpoint,
        route: RemoteRoute,
    ) -> (Access, Option<RemoteAnnouncement>) {
        (
            Access::Remote {
                local,
                prologue: endpoint.prologue_for(route),
            },
            Some((route, endpoint.canonical())),
        )
    }
    fn listen(
        source: RoomSource,
        bind: Ipv4Addr,
        port: u16,
        nick: String,
        parameters: impl FnOnce(SocketAddrV4) -> (Access, Option<RemoteAnnouncement>),
    ) -> Result<Self, String> {
        let listener =
            TcpListener::bind((bind, port)).map_err(|_| "无法监听所选本机地址和端口。")?;
        listener
            .set_nonblocking(true)
            .map_err(|_| "无法启动房间监听。")?;
        let SocketAddr::V4(addr) = listener.local_addr().map_err(|_| "无法读取房间地址。")?
        else {
            return Err("房间必须使用 IPv4。".into());
        };
        // Derive the remote handshake endpoint from the address of this
        // reserved listener, not from the user's tentative port (which may be 0).
        let (access, remote_endpoint) = parameters(addr);
        let keys = RoomKey::fresh().map_err(|_| "无法生成安全邀请码。")?;
        let ticket = Some((addr, keys.invite(), keys.expires));
        let mut session = Self::spawn(
            source,
            RoomRole::Host,
            ticket,
            remote_endpoint,
            move |ctx| {
                let mut room = Room::new(nick, keys);
                room.source = source;
                room.run(listener, access, &ctx)
            },
        )?;
        session.bound_addr = Some(addr);
        Ok(session)
    }
    #[cfg(test)]
    pub fn join_remote(endpoint: &str, code: &str, nick: &str) -> Result<Self, String> {
        Self::join_remote_for(
            RoomSource::NetEase,
            endpoint,
            code,
            nick,
            RemoteRoute::Direct,
        )
    }

    fn join_remote_for(
        source: RoomSource,
        endpoint: &str,
        code: &str,
        nick: &str,
        route: RemoteRoute,
    ) -> Result<Self, String> {
        let nick = nickname(nick)?;
        let endpoint = RemoteEndpoint::parse(endpoint)?;
        let code = parse_code(code.trim()).map_err(|_| "请复制完整的异地加密邀请。")?;
        Self::spawn(
            source,
            RoomRole::Guest,
            None,
            Some((route, endpoint.canonical())),
            move |ctx| {
                let targets = endpoint.resolve(&ctx.stop)?;
                let budget = Instant::now() + Duration::from_secs(8);
                for address in targets {
                    if ctx.stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    let timeout = budget
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_secs(4));
                    if timeout.is_zero() {
                        break;
                    }
                    // Dial only the numeric address we validated. Never resolve
                    // the name again between checking it and opening this stream.
                    if let Ok(mut stream) = TcpStream::connect_timeout(&address.into(), timeout) {
                        if ctx.stop.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        let SocketAddr::V4(local) =
                            stream.local_addr().map_err(|_| "无法读取本机网络地址。")?
                        else {
                            return Err("当前仅支持 IPv4。".into());
                        };
                        if !remote_local(*local.ip()) {
                            return Err("异地连接的本机网卡已不可用。".into());
                        }
                        if route == RemoteRoute::Split {
                            // This is only a public route marker. The host
                            // still verifies the invitation through Noise.
                            stream
                                .set_write_timeout(Some(Duration::from_secs(2)))
                                .and_then(|()| stream.write_all(crate::port_split::KUMORI_PREFACE))
                                .and_then(|()| stream.set_write_timeout(None))
                                .map_err(|_| "无法向端口分流入口发送连接标记。")?;
                        }
                        let access = Access::Remote {
                            local: *local.ip(),
                            prologue: endpoint.prologue_for(route),
                        };
                        return guest(stream, address, access, code, nick, &ctx);
                    }
                }
                Err(match route {
                    RemoteRoute::Direct => {
                        "无法连接异地房间，请核对虚拟网络或 TCP 转发入口是否可达。"
                    }
                    RemoteRoute::Split => {
                        "无法连接端口分流入口，请确认房主已启动端口分流并核对转发目标。"
                    }
                }
                .into())
            },
        )
    }
    pub fn join_invitation(raw: &str, nick: &str) -> Result<Self, String> {
        let source = invitation_source(raw)?;
        match parse_invitation(raw)? {
            ParsedInvitation::Lan { addr, code } => Self::join_for_source(source, addr, code, nick),
            ParsedInvitation::Remote { endpoint, code } => {
                Self::join_remote_for(source, &endpoint, code, nick, RemoteRoute::Direct)
            }
            ParsedInvitation::Split { endpoint, code } => {
                Self::join_remote_for(source, &endpoint, code, nick, RemoteRoute::Split)
            }
        }
    }
    #[cfg(test)]
    pub fn join(address: SocketAddrV4, code: &str, nick: &str) -> Result<Self, String> {
        Self::join_for_source(RoomSource::NetEase, address, code, nick)
    }
    pub fn join_for_source(
        source: RoomSource,
        address: SocketAddrV4,
        code: &str,
        nick: &str,
    ) -> Result<Self, String> {
        let nick = nickname(nick)?;
        if address.port() == 0 || !interfaces().into_iter().any(|p| p.contains(*address.ip())) {
            return Err("只允许加入同一局域网子网中的房间。".into());
        }
        let code = parse_code(code.trim()).map_err(|_| "请复制完整的加密邀请。")?;
        Self::spawn(source, RoomRole::Guest, None, None, move |ctx| {
            let stream = TcpStream::connect_timeout(&address.into(), Duration::from_secs(3))
                .map_err(|_| "无法连接房间。请确认局域网、邀请码和防火墙设置。")?;
            if ctx.stop.load(Ordering::Acquire) {
                return Ok(());
            }
            let SocketAddr::V4(local) =
                stream.local_addr().map_err(|_| "无法读取本机网络地址。")?
            else {
                return Err("仅支持局域网 IPv4。".into());
            };
            let prefix = interfaces()
                .into_iter()
                .find(|p| p.ip == *local.ip() && p.contains(*address.ip()))
                .ok_or("房间不在本机直连局域网内。")?;
            guest(stream, address, Access::Lan(prefix), code, nick, &ctx)
        })
    }
    fn spawn(
        source: RoomSource,
        role: RoomRole,
        ticket: Option<(SocketAddrV4, String, u64)>,
        remote_endpoint: Option<RemoteAnnouncement>,
        f: impl FnOnce(Worker) -> Result<(), String> + Send + 'static,
    ) -> Result<Self, String> {
        let view = Arc::new(Mutex::new(RoomView::new(role)));
        let stop = Arc::new(AtomicBool::new(false));
        let invite = Arc::new(Mutex::new(ticket));
        let (actions, rx) = sync_channel(48);
        let ctx = Worker {
            source,
            view: view.clone(),
            stop: stop.clone(),
            rx,
            invite: invite.clone(),
        };
        let out = view.clone();
        thread::Builder::new()
            .name("kumori-lan-room".into())
            .spawn(move || {
                let result = f(ctx);
                let mut v = out.lock().unwrap_or_else(|e| e.into_inner());
                v.connected = false;
                if let Err(error) = result {
                    v.error = Some(error);
                }
            })
            .map_err(|_| "无法启动局域网房间线程。")?;
        Ok(Self {
            source,
            actions,
            view,
            stop,
            invite,
            remote_endpoint,
            bound_addr: None,
        })
    }
    /// The creator's OS-assigned listening address, available before the
    /// worker's first room snapshot. Guests never expose a listening address.
    pub fn bound_addr(&self) -> Option<SocketAddrV4> {
        self.bound_addr
    }
    pub fn is_remote(&self) -> bool {
        self.remote_endpoint.is_some()
    }
    pub fn uses_catalog(&self) -> bool {
        matches!(self.source, RoomSource::Catalog(_))
    }
    pub fn requires_lx(&self) -> bool {
        self.source == RoomSource::Lx
    }
    pub fn invitation_text(&self) -> Option<String> {
        self.invite
            .lock()
            .ok()?
            .as_ref()
            .map(|(addr, code, _)| match &self.remote_endpoint {
                Some((route, endpoint)) => format!("{} {endpoint} {code}", route.label()),
                None => format!("{addr} {code}"),
            })
            .map(|raw| match self.source {
                RoomSource::Catalog(pin) => format!("{CATALOG_LABEL} {pin:032x} {raw}"),
                RoomSource::Lx => format!("{LX_LABEL} {raw}"),
                RoomSource::NetEase => raw,
            })
    }
    #[cfg(test)]
    pub fn invite(&self) -> Option<(SocketAddrV4, String)> {
        if self.is_remote() {
            return None;
        }
        self.invite
            .lock()
            .ok()?
            .as_ref()
            .map(|(addr, code, _)| (*addr, code.clone()))
    }
    pub fn invite_remaining_ms(&self) -> Option<u64> {
        self.invite
            .lock()
            .ok()?
            .as_ref()
            .map(|(_, _, expires)| expires.saturating_sub(now()))
    }
    pub fn send(&self, action: LanAction) -> Result<(), String> {
        let v = self.view.lock().unwrap_or_else(|e| e.into_inner());
        if v.role != RoomRole::Host && !action.allowed_from_guest() {
            return Err("只有房主可以控制播放和审核申请。".into());
        }
        if !action.valid() || !action.uses_source(self.source) {
            return Err("请检查消息长度、歌曲编号或播放进度。".into());
        }
        self.actions
            .try_send((v.term, action))
            .map_err(|_| "房间已关闭或操作过于频繁。".into())
    }
    /// Local UI approvals use the authority actually displayed on the button.
    /// Never retag an old approval with a newer transfer term.
    pub fn send_review(&self, epoch: u64, request_id: u64, approve: bool) -> Result<(), String> {
        let v = self.view.lock().unwrap_or_else(|e| e.into_inner());
        if v.host_epoch() != Some(epoch) {
            return Err("房主权限已变化，未处理这条点歌申请。".into());
        }
        if !v.requests.iter().any(|request| request.id == request_id) {
            return Err("这条点歌申请已处理或失效。".into());
        }
        if approve && v.queue.len() >= MAX_QUEUE {
            return Err("已批准队列已满，请先播放其中一首。".into());
        }
        let action = if approve {
            LanAction::Approve { request_id }
        } else {
            LanAction::Reject { request_id }
        };
        self.actions
            .try_send((epoch, action))
            .map_err(|_| "房间已关闭或操作过于频繁。".into())
    }

    pub fn view(&self) -> RoomView {
        let mut v = self.view.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if !v.connected
            || v.role == RoomRole::Host
            || now().saturating_sub(v.rtt_measured_at) > PROBE_FRESH
        {
            v.host_rtt_ms = None;
        }
        if v.connected
            && let Some(p) = &v.playback
        {
            v.estimated_position_ms = v
                .clock_offset_ms
                .map(|offset| p.estimated(now().saturating_add_signed(offset)));
        }
        v
    }
}
impl Drop for LanSession {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release)
    }
}
struct Worker {
    source: RoomSource,
    view: Arc<Mutex<RoomView>>,
    stop: Arc<AtomicBool>,
    rx: Receiver<Pending>,
    invite: Ticket,
}
impl Worker {
    fn snapshot(&self, id: u64, state: &Snapshot, playlist: &[u64]) {
        let mut v = self.view.lock().unwrap_or_else(|e| e.into_inner());
        v.connected = true;
        v.self_id = id;
        v.role = if id == state.members[0].id {
            RoomRole::Host
        } else {
            RoomRole::Guest
        };
        if v.term != state.term || v.role == RoomRole::Host {
            v.host_rtt_ms = None;
        }
        v.term = state.term;
        v.members.clone_from(&state.members);
        v.requests.clone_from(&state.requests);
        v.queue.clone_from(&state.queue);
        v.messages.clone_from(&state.messages);
        v.playback.clone_from(&state.playback);
        v.playlist.clear();
        v.playlist.extend_from_slice(playlist);
        v.playlist_index = state.playlist_index;
    }
    fn clock(&self, info: Option<(i64, u64)>) {
        let mut v = self.view.lock().unwrap_or_else(|e| e.into_inner());
        v.clock_offset_ms = info.map(|i| i.0);
        v.uncertainty_ms = info.map(|i| i.1);
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    term: u64,
    members: Vec<Member>,
    requests: Vec<SongRequest>,
    queue: Vec<SongRequest>,
    messages: Vec<ChatMessage>,
    playback: Option<Playback>,
    playlist_index: Option<usize>,
}
impl Snapshot {
    fn valid(&self, id: u64, playlist: &[u64]) -> bool {
        self.term > 0
            && (1..=MAX_PEERS + 1).contains(&self.members.len())
            && self.members.iter().any(|m| m.id == id)
            && self.members.iter().enumerate().all(|(i, m)| {
                m.id != 0
                    && nickname(&m.nick).is_ok()
                    && valid_profile(m.netease_id, m.avatar.as_deref())
                    && !self.members[..i].iter().any(|p| p.id == m.id)
            })
            && [&self.requests, &self.queue].iter().all(|q| {
                q.len() <= MAX_QUEUE
                    && q.iter()
                        .all(|s| s.id > 0 && valid_song(s.song_id) && nickname(&s.by).is_ok())
            })
            && self.playback.as_ref().is_none_or(|p| {
                valid_timing(p.song_id, p.position_ms, p.playing)
                    && p.audio.as_ref().is_none_or(RoomAudio::valid)
            })
            && self.messages.len() <= MAX_MESSAGES
            && self.messages.iter().all(|m| {
                m.id > 0 && m.member_id > 0 && nickname(&m.nick).is_ok() && valid_text(&m.text, 256)
            })
            && self.playlist_index.is_none_or(|i| i < playlist.len())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
enum ToHost {
    Hello { version: u16, nick: String },
    Act { term: u64, command: LanAction },
    Ping { t0: u64 },
    Probe { term: u64, nonce: u64 },
    Echo { term: u64, ticket: u64 },
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
enum ToGuest {
    Welcome { version: u16, id: u64 },
    State { state: Snapshot },
    Songs { ids: Vec<u64> },
    Invite { code: String, remaining_ms: u64 },
    Pong { t0: u64, t1: u64, t2: u64 },
    Challenge { term: u64, ticket: u64 },
    Returned { term: u64, nonce: u64 },
}

// Coordinator clock sync and controller latency are separate. Each client
// times its own challenge. After a handoff, the coordinator must forward the
// probe to the actual controller and accept only that controller's echo.
// Neither a remote timestamp nor a latency value is trusted.
#[derive(Default)]
struct ProbeClient {
    term: u64,
    next: u64,
    pending: Option<(u64, u64)>, // (nonce, local sent time)
}
impl ProbeClient {
    fn start(&mut self, ctx: &Worker) -> Option<(u64, u64)> {
        let v = ctx.view.lock().unwrap_or_else(|e| e.into_inner());
        if v.term != self.term {
            self.pending = None;
            self.next = 0;
            self.term = v.term;
        }
        let t = now();
        if !v.connected
            || v.role != RoomRole::Guest
            || t < self.next
            || self
                .pending
                .is_some_and(|(_, sent)| t.saturating_sub(sent) < PROBE_TIMEOUT)
        {
            return None;
        }
        let nonce = rand::random();
        self.next = t + PROBE_PERIOD;
        self.pending = Some((nonce, t));
        Some((self.term, nonce))
    }
    fn receive(&mut self, ctx: &Worker, term: u64, nonce: u64) {
        let Some((expected, sent)) = self.pending else {
            return;
        };
        if term != self.term || nonce != expected {
            return;
        }
        self.pending = None;
        let t = now();
        let mut v = ctx.view.lock().unwrap_or_else(|e| e.into_inner());
        let ms = t.saturating_sub(sent);
        if v.connected && v.term == term && v.role == RoomRole::Guest && ms < PROBE_TIMEOUT {
            v.host_rtt_ms = Some(ms.max(1));
            v.rtt_measured_at = t;
        }
    }
}
enum ProbeState {
    Queued,
    Waiting,
    Complete,
}
struct ProbeRoute {
    origin: u64,
    nonce: u64,
    since: u64,
    ticket: u64,
    state: ProbeState,
}

// Length-prefixed Noise messages with bounded, nonblocking per-peer I/O.
// We accept no user data as handshake payload. After converting to stateful
// transport, snow authenticates and counts every frame in each direction.
struct Wire {
    stream: TcpStream,
    rx: Vec<u8>,
    tx: Vec<u8>,
    sent: usize,
    expires: u64,
    rate_since: u64,
    rate: u32,
    handshake: Option<snow::HandshakeState>,
    transport: Option<snow::TransportState>,
}
impl Wire {
    fn new(stream: TcpStream, hs: snow::HandshakeState, remote: bool) -> io::Result<Self> {
        if !remote {
            stream.set_ttl(1)?;
        }
        stream.set_nonblocking(true)?;
        stream.set_nodelay(true)?;
        let start = hs.is_initiator();
        let t = now();
        let mut w = Self {
            stream,
            rx: vec![],
            tx: vec![],
            sent: 0,
            expires: t + HELLO_LIMIT,
            rate_since: t,
            rate: 0,
            handshake: Some(hs),
            transport: None,
        };
        if start {
            w.issue_handshake()?
        }
        Ok(w)
    }
    fn issue_handshake(&mut self) -> io::Result<()> {
        let mut msg = [0; 128];
        let len = self
            .handshake
            .as_mut()
            .ok_or_else(ioerr)?
            .write_message(&[], &mut msg)
            .map_err(|_| ioerr())?;
        self.frame(&msg[..len])
    }
    fn decrypt(&mut self, record: &[u8]) -> io::Result<Option<Vec<u8>>> {
        if self.handshake.is_some() {
            if record.len() != 48 {
                return Err(ioerr());
            }
            let hs = self.handshake.as_mut().unwrap();
            if hs
                .read_message(record, &mut [0; 128])
                .map_err(|_| ioerr())?
                != 0
            {
                return Err(ioerr());
            }
            if !hs.is_handshake_finished() {
                self.issue_handshake()?;
            }
            self.transport = Some(
                self.handshake
                    .take()
                    .ok_or_else(ioerr)?
                    .into_transport_mode()
                    .map_err(|_| ioerr())?,
            );
            return Ok(None);
        }
        let mut plain = vec![0; record.len()];
        let n = self
            .transport
            .as_mut()
            .ok_or_else(ioerr)?
            .read_message(record, &mut plain)
            .map_err(|_| ioerr())?;
        plain.truncate(n);
        Ok(Some(plain))
    }
    fn frame(&mut self, cipher: &[u8]) -> io::Result<()> {
        if self.sent > 0 {
            self.tx.drain(..self.sent);
            self.sent = 0;
        }
        if cipher.len() > MAX_FRAME + 16 || self.tx.len() + cipher.len() + 4 > MAX_WRITE {
            return Err(ioerr());
        }
        self.tx
            .extend_from_slice(&(cipher.len() as u32).to_be_bytes());
        self.tx.extend_from_slice(cipher);
        Ok(())
    }
    fn enqueue(&mut self, message: &impl Serialize) -> io::Result<()> {
        let plain = serde_json::to_vec(message).map_err(|_| ioerr())?;
        if plain.len() > MAX_FRAME {
            return Err(ioerr());
        }
        let mut buf = vec![0; plain.len() + 16];
        let n = self
            .transport
            .as_mut()
            .ok_or_else(ioerr)?
            .write_message(&plain, &mut buf)
            .map_err(|_| ioerr())?;
        self.frame(&buf[..n])
    }
    fn flush(&mut self) -> io::Result<()> {
        while self.sent < self.tx.len() {
            match self.stream.write(&self.tx[self.sent..]) {
                Ok(0) => return Err(ioerr()),
                Ok(n) => self.sent += n,
                Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        self.tx.clear();
        self.sent = 0;
        Ok(())
    }
    fn receive<M: serde::de::DeserializeOwned>(&mut self) -> io::Result<Vec<M>> {
        let t = now();
        if t >= self.expires {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if t.saturating_sub(self.rate_since) >= 1000 {
            self.rate_since = t;
            self.rate = 0;
        }
        let mut out = vec![];
        let mut chunk = [0; 8192];
        for _ in 0..12 {
            match self.stream.read(&mut chunk) {
                Ok(0) if out.is_empty() => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(0) => break,
                Ok(n) => self.rx.extend_from_slice(&chunk[..n]),
                Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
            while let Some(h) = self.rx.get(..4) {
                let n = u32::from_be_bytes(h.try_into().unwrap()) as usize;
                if !(17..=MAX_FRAME + 16).contains(&n) || (self.handshake.is_some() && n != 48) {
                    return Err(ioerr());
                }
                if self.rx.len() < n + 4 {
                    break;
                }
                self.rate += 1;
                if self.rate > 40 {
                    return Err(ioerr());
                }
                let frame = self.rx[4..4 + n].to_vec();
                self.rx.drain(..4 + n);
                if let Some(plain) = self.decrypt(&frame)? {
                    out.push(serde_json::from_slice(&plain).map_err(|_| ioerr())?);
                }
            }
        }
        if !out.is_empty() {
            self.expires = t + IDLE_LIMIT;
        }
        Ok(out)
    }
}
#[derive(Default)]
struct Gates {
    request: u64,
    chat: u64,
    profile: u64,
    invite: u64,
    probe: u64,
    probe_term: u64,
}
impl Gates {
    fn allow(&mut self, action: &LanAction) -> bool {
        let (after, delay) = match action {
            LanAction::Request { .. } => (&mut self.request, 500),
            LanAction::Chat { .. } => (&mut self.chat, 150),
            LanAction::Profile { .. } => (&mut self.profile, 500),
            LanAction::RenewInvite => (&mut self.invite, 500),
            _ => return true,
        };
        let t = now();
        if t < *after {
            return false;
        }
        *after = t + delay;
        true
    }
}
struct Peer {
    wire: Wire,
    id: Option<u64>,
    serial: u64,
    gates: Gates,
    playlist_rev: u64,
}
struct Room {
    source: RoomSource,
    keys: RoomKey,
    members: Vec<Member>,
    peers: Vec<Peer>,
    requests: Vec<SongRequest>,
    queue: Vec<SongRequest>,
    playlist: Vec<u64>,
    playlist_index: Option<usize>,
    playlist_rev: u64,
    probes: Vec<ProbeRoute>,
    messages: VecDeque<ChatMessage>,
    playback: Option<Playback>,
    next_id: u64,
    term: u64,
}
impl Room {
    fn new(nick: String, keys: RoomKey) -> Self {
        Self {
            source: RoomSource::NetEase,
            keys,
            members: vec![Member::new(1, nick)],
            peers: vec![],
            requests: vec![],
            queue: vec![],
            playlist: vec![],
            playlist_index: None,
            playlist_rev: 1,
            probes: Vec::new(),
            messages: VecDeque::new(),
            playback: None,
            next_id: 2,
            term: 1,
        }
    }
    fn alloc(&mut self) -> u64 {
        let v = self.next_id;
        self.next_id += 1;
        v
    }
    fn snapshot(&self, recipient: u64) -> Snapshot {
        Snapshot {
            term: self.term,
            members: self.members.clone(),
            requests: self
                .requests
                .iter()
                .filter(|r| self.members[0].id == recipient || r.by_id == recipient)
                .cloned()
                .collect(),
            queue: self.queue.clone(),
            messages: self
                .messages
                .iter()
                .filter(|m| m.id > recipient)
                .cloned()
                .collect(),
            playback: self.playback.clone(),
            playlist_index: self.playlist_index,
        }
    }
    fn promote(&mut self, target: u64) -> io::Result<()> {
        if let Some(index) = self.members.iter().position(|m| m.id == target) {
            self.keys.rotate()?;
            let new = self.members.remove(index);
            self.members.sort_by_key(|m| m.id);
            self.members.insert(0, new);
            self.term += 1;
            self.probes.clear();
        }
        Ok(())
    }
    fn remove(&mut self, id: u64) -> io::Result<()> {
        let owned = self.members.first().is_some_and(|m| m.id == id);
        self.members.retain(|m| m.id != id);
        self.requests.retain(|r| r.by_id != id);
        self.probes.retain(|r| r.origin != id);
        if owned && let Some(next) = self.members.iter().map(|m| m.id).min() {
            self.promote(next)?;
        }
        Ok(())
    }
    fn apply(
        &mut self,
        id: u64,
        term: u64,
        action: LanAction,
        gate: &mut Gates,
    ) -> io::Result<bool> {
        if !action.valid() || !action.uses_source(self.source) {
            return Err(ioerr());
        }
        let Some(index) = self.members.iter().position(|m| m.id == id) else {
            return Err(ioerr());
        };
        // Recheck authorization here, not just when the UI queued a command.
        // A previous owner may have pending packets in flight during a handoff.
        if !action.allowed_from_guest() && (index != 0 || self.term != term) {
            return Ok(false);
        }
        if !gate.allow(&action) {
            return Ok(false);
        }
        let nick = self.members[index].nick.clone();
        match action {
            LanAction::Profile { netease_id, avatar } => {
                self.members[index].netease_id = netease_id;
                self.members[index].avatar = avatar;
            }
            LanAction::Transfer { member_id } => {
                if member_id != id {
                    self.promote(member_id)?
                }
            }
            LanAction::Chat { text } => {
                let seq = self.alloc();
                if self.messages.len() == MAX_MESSAGES {
                    self.messages.pop_front();
                }
                self.messages.push_back(ChatMessage {
                    id: seq,
                    member_id: id,
                    nick,
                    text: text.trim().into(),
                });
            }
            LanAction::Playlist { song_ids, index } => {
                if self.playlist != song_ids {
                    self.playlist = song_ids;
                    self.playlist_rev += 1;
                }
                self.playlist_index = index;
            }
            LanAction::Request { song_id } => {
                if self.requests.len() < MAX_QUEUE
                    && !self
                        .requests
                        .iter()
                        .any(|r| r.song_id == song_id && r.by_id == id)
                    && self.requests.iter().filter(|r| r.by_id == id).count() < 6
                {
                    let seq = self.alloc();
                    self.requests.push(SongRequest {
                        id: seq,
                        song_id,
                        by: nick,
                        by_id: id,
                    });
                }
            }
            LanAction::Approve { request_id } => {
                if self.queue.len() < MAX_QUEUE
                    && let Some(i) = self.requests.iter().position(|r| r.id == request_id)
                {
                    self.queue.push(self.requests.remove(i));
                }
            }
            LanAction::Reject { request_id } => self.requests.retain(|r| r.id != request_id),
            LanAction::PopQueue => {
                if !self.queue.is_empty() {
                    self.queue.remove(0);
                }
            }
            LanAction::RenewInvite => self.keys.rotate()?,
            LanAction::Publish {
                song_id,
                position_ms,
                playing,
                discontinuity,
                audio,
            } => {
                let revision = self.playback.as_ref().map_or(1, |old| {
                    old.revision
                        + u64::from(
                            discontinuity
                                || old.song_id != song_id
                                || old.playing != playing
                                || old.audio != audio,
                        )
                });
                self.playback = Some(Playback {
                    song_id,
                    position_ms,
                    playing,
                    revision,
                    audio,
                    sampled_at_ms: now(),
                });
            }
        }
        Ok(true)
    }
    fn request_probe(&mut self, origin: u64, term: u64, nonce: u64) {
        if term != self.term
            || self.members[0].id == origin
            || self
                .probes
                .iter()
                .any(|p| p.origin == origin && now().saturating_sub(p.since) < PROBE_TIMEOUT)
        {
            return;
        }
        self.probes.retain(|p| p.origin != origin);
        self.probes.push(ProbeRoute {
            origin,
            nonce,
            since: now(),
            ticket: rand::random(),
            state: if self.members[0].id == 1 {
                ProbeState::Complete
            } else {
                ProbeState::Queued
            },
        });
    }
    fn accept_echo(&mut self, sender: u64, term: u64, ticket: u64) {
        if self.term == term
            && self.members[0].id == sender
            && let Some(probe) = self
                .probes
                .iter_mut()
                .find(|p| p.ticket == ticket && matches!(p.state, ProbeState::Waiting))
        {
            probe.state = ProbeState::Complete;
        }
    }
    fn relay_probes(&mut self, local: bool, probe: &mut ProbeClient, ctx: &Worker) {
        if local && let Some((term, nonce)) = probe.start(ctx) {
            self.request_probe(1, term, nonce)
        }
        let t = now();
        let term = self.term;
        let owner = self.members[0].id;
        let peers = &mut self.peers;
        self.probes.retain_mut(|p| {
            if t.saturating_sub(p.since) >= PROBE_TIMEOUT {
                return false;
            }
            let (target, msg) = match p.state {
                ProbeState::Queued => (
                    owner,
                    ToGuest::Challenge {
                        term,
                        ticket: p.ticket,
                    },
                ),
                ProbeState::Waiting => return true,
                ProbeState::Complete if p.origin == 1 => {
                    if local {
                        probe.receive(ctx, term, p.nonce);
                    }
                    return false;
                }
                ProbeState::Complete => (
                    p.origin,
                    ToGuest::Returned {
                        term,
                        nonce: p.nonce,
                    },
                ),
            };
            let Some(peer) = peers.iter_mut().find(|peer| peer.id == Some(target)) else {
                return false;
            };
            if peer
                .wire
                .enqueue(&msg)
                .and_then(|_| peer.wire.flush())
                .is_err()
            {
                peer.wire.expires = 0;
                return false;
            }
            if matches!(p.state, ProbeState::Queued) {
                p.state = ProbeState::Waiting;
                true
            } else {
                false
            }
        });
    }
    fn process(&mut self, p: &mut Peer) -> io::Result<bool> {
        let mut changed = false;
        for msg in p.wire.receive::<ToHost>()? {
            match (p.id, msg) {
                (
                    None,
                    ToHost::Hello {
                        version: VERSION,
                        nick,
                    },
                ) if p.serial == self.keys.serial && now() < self.keys.expires => {
                    let name = nickname(&nick).map_err(|_| ioerr())?;
                    let id = self.alloc();
                    p.wire.enqueue(&ToGuest::Welcome {
                        version: VERSION,
                        id,
                    })?;
                    self.members.push(Member::new(id, name));
                    p.id = Some(id);
                    changed = true;
                }
                (Some(id), ToHost::Act { term, command }) => {
                    changed |= self.apply(id, term, command, &mut p.gates)?
                }
                (Some(id), ToHost::Probe { term, nonce }) => {
                    let t = now();
                    if term == self.term && (p.gates.probe_term != term || t >= p.gates.probe) {
                        p.gates.probe_term = term;
                        p.gates.probe = t + 850;
                        self.request_probe(id, term, nonce);
                    }
                }
                (Some(id), ToHost::Echo { term, ticket }) => self.accept_echo(id, term, ticket),
                (Some(_), ToHost::Ping { t0 }) => p.wire.enqueue(&ToGuest::Pong {
                    t0,
                    t1: now(),
                    t2: now(),
                })?,
                _ => return Err(ioerr()),
            }
        }
        p.wire.flush()?;
        Ok(changed)
    }
    fn notify(&self, p: &mut Peer) -> io::Result<()> {
        let Some(id) = p.id else { return Ok(()) };
        if p.playlist_rev != self.playlist_rev {
            p.wire.enqueue(&ToGuest::Songs {
                ids: self.playlist.clone(),
            })?;
            p.playlist_rev = self.playlist_rev;
        }
        if self.members[0].id == id && p.serial != self.keys.serial {
            p.wire.enqueue(&ToGuest::Invite {
                code: self.keys.invite(),
                remaining_ms: self.keys.expires.saturating_sub(now()),
            })?;
            p.serial = self.keys.serial;
        }
        p.wire.enqueue(&ToGuest::State {
            state: self.snapshot(id),
        })?;
        p.wire.flush()
    }

    fn run(&mut self, listener: TcpListener, access: Access, ctx: &Worker) -> Result<(), String> {
        let mut dirty = true;
        let mut broadcast = 0;
        let mut local = true;
        let mut local_gates = Gates::default();
        let mut probe = ProbeClient::default();
        let SocketAddr::V4(addr) = listener.local_addr().map_err(|_| "无法读取监听地址。")?
        else {
            return Err("房间仅支持 IPv4。".into());
        };
        let mut check = now() + 3000;
        ctx.snapshot(1, &self.snapshot(1), &self.playlist);
        loop {
            if now() >= check {
                if !access.current() {
                    return Err("本地网络已改变，房间已关闭。".into());
                }
                check = now() + 3000;
            }
            if local {
                for (term, action) in ctx.rx.try_iter().take(48) {
                    dirty |= self
                        .apply(1, term, action, &mut local_gates)
                        .map_err(|_| "房间控制失败。")?;
                }
                if ctx.stop.load(Ordering::Acquire) {
                    if self.members[0].id == 1 {
                        return Ok(());
                    }
                    // A transferred room remains connected until the other
                    // members leave, provided that the original process runs.
                    self.remove(1).map_err(|_| "房间关闭。")?;
                    local = false;
                    dirty = true;
                }
            }
            if self.members.is_empty() {
                return Ok(());
            }
            for _ in 0..8 {
                match listener.accept() {
                    Ok((socket, SocketAddr::V4(other)))
                        if self.peers.len() < MAX_PEERS
                            && access.accepts(*other.ip())
                            && now() < self.keys.expires =>
                    {
                        if let Ok(wire) = self
                            .keys
                            .responder(&mode_domain(access.domain(), ctx.source))
                            .and_then(|hs| Wire::new(socket, hs, access.remote()))
                        {
                            self.peers.push(Peer {
                                wire,
                                id: None,
                                serial: self.keys.serial,
                                gates: Gates::default(),
                                playlist_rev: 0,
                            });
                        }
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return Err("房间监听已中断。".into()),
                }
            }
            for mut peer in std::mem::take(&mut self.peers) {
                match self.process(&mut peer) {
                    Ok(changed) => {
                        dirty |= changed;
                        self.peers.push(peer);
                    }
                    Err(_) => {
                        if let Some(id) = peer.id {
                            self.remove(id).map_err(|_| "房主交接失败。")?;
                            dirty = true;
                        }
                    }
                }
            }
            if self.members.is_empty() {
                return Ok(());
            }
            let t = now();
            if t >= broadcast + if dirty { 60 } else { 500 } {
                dirty = false;
                if local {
                    *ctx.invite.lock().unwrap_or_else(|e| e.into_inner()) = (self.members[0].id
                        == 1)
                        .then(|| (addr, self.keys.invite(), self.keys.expires));
                    ctx.snapshot(1, &self.snapshot(1), &self.playlist);
                }
                for mut p in std::mem::take(&mut self.peers) {
                    if self.notify(&mut p).is_ok() {
                        self.peers.push(p);
                    } else if let Some(id) = p.id {
                        self.remove(id).map_err(|_| "房主交接失败。")?;
                        dirty = true;
                    }
                    if self.members.is_empty() {
                        return Ok(());
                    }
                }
                broadcast = t;
            }
            self.relay_probes(local, &mut probe, ctx);
            thread::sleep(PULSE)
        }
    }
}
fn guest(
    stream: TcpStream,
    address: SocketAddrV4,
    access: Access,
    key: [u8; 64],
    nick: String,
    ctx: &Worker,
) -> Result<(), String> {
    let mut wire = initiator(&key, &mode_domain(access.domain(), ctx.source))
        .and_then(|hs| Wire::new(stream, hs, access.remote()))
        .map_err(|_| "无法建立加密连接。")?;
    let mut id = None;
    let connected_at = now();
    let mut check = now() + 3000;
    let mut ping_at = 0;
    let mut pending_ping = None;
    let mut probe = ProbeClient::default();
    let mut name = Some(nick);
    let mut playlist = Vec::new();
    let mut samples: VecDeque<(u64, i64, u64)> = VecDeque::new();
    while !ctx.stop.load(Ordering::Acquire) {
        if now() >= check {
            if !access.current() {
                return Err("本地网络已改变，已退出房间。".into());
            }
            check = now() + 3000;
        }
        let messages = wire.receive::<ToGuest>().map_err(|_| {
            if id.is_some() {
                "房间已断开。"
            } else {
                "加密认证失败，邀请可能无效、已过期或房间已满。"
            }
        })?;
        if wire.transport.is_some()
            && let Some(nick) = name.take()
        {
            wire.enqueue(&ToHost::Hello {
                version: VERSION,
                nick,
            })
            .map_err(|_| "发送加入请求失败。")?;
        }
        for msg in messages {
            match msg {
                ToGuest::Welcome {
                    version: VERSION,
                    id: assigned,
                } if id.is_none() && assigned >= 2 => {
                    id = Some(assigned);
                    let t0 = now();
                    wire.enqueue(&ToHost::Ping { t0 })
                        .map_err(|_| "同步房间时钟失败。")?;
                    pending_ping = Some(t0);
                    ping_at = t0;
                }
                ToGuest::Songs { ids }
                    if id.is_some()
                        && valid_playlist(&ids, None)
                        && ids.iter().all(|n| mode_accepts(ctx.source, *n)) =>
                {
                    playlist = ids
                }
                ToGuest::Invite { code, remaining_ms }
                    if id.is_some()
                        && remaining_ms <= INVITE_LIFETIME_MS
                        && parse_code(&code).is_ok() =>
                {
                    *ctx.invite.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some((address, code, now() + remaining_ms));
                }
                ToGuest::State { state }
                    if id.is_some_and(|i| state.valid(i, &playlist))
                        && state
                            .requests
                            .iter()
                            .chain(&state.queue)
                            .all(|s| mode_accepts(ctx.source, s.song_id))
                        && state.playback.as_ref().is_none_or(|p| {
                            p.song_id.is_none_or(|n| mode_accepts(ctx.source, n))
                                && (p.audio.is_none()
                                    || ctx.source == RoomSource::Lx && p.song_id.is_some())
                        }) =>
                {
                    if Some(state.members[0].id) != id {
                        *ctx.invite.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    }
                    ctx.snapshot(id.unwrap(), &state, &playlist);
                }
                ToGuest::Challenge { term, ticket } if id.is_some() => {
                    let owner = {
                        let v = ctx.view.lock().unwrap_or_else(|e| e.into_inner());
                        v.term == term && v.role == RoomRole::Host
                    };
                    if owner {
                        wire.enqueue(&ToHost::Echo { term, ticket })
                            .map_err(|_| "房主延迟回测失败。")?;
                    }
                }
                ToGuest::Returned { term, nonce } if id.is_some() => {
                    probe.receive(ctx, term, nonce)
                }
                ToGuest::Pong { t0, t1, t2 } if id.is_some() && pending_ping == Some(t0) => {
                    let t3 = now();
                    pending_ping = None;
                    if let Some((offset, uncertainty)) = timing(t0, t1, t2, t3) {
                        samples.push_back((t3, offset, uncertainty));
                        while samples.len() > 8 {
                            samples.pop_front();
                        }
                    }
                }
                _ => return Err("收到无效的房间数据。".into()),
            }
        }
        let t = now();
        if id.is_none() && t >= connected_at + HELLO_LIMIT {
            return Err("房间验证超时。".into());
        }
        if id.is_some() {
            if let Some((term, nonce)) = probe.start(ctx) {
                wire.enqueue(&ToHost::Probe { term, nonce })
                    .map_err(|_| "房主延迟测量失败。")?;
            }
            if t >= ping_at + 800 && (pending_ping.is_none() || t >= ping_at + 2500) {
                wire.enqueue(&ToHost::Ping { t0: t })
                    .map_err(|_| "同步房间时钟失败。")?;
                pending_ping = Some(t);
                ping_at = t;
            }
            samples.retain(|(received, _, _)| t.saturating_sub(*received) <= 8000);
            ctx.clock(
                samples
                    .iter()
                    .min_by_key(|(_, _, u)| *u)
                    .map(|(_, d, u)| (*d, *u)),
            );
            for (term, command) in ctx.rx.try_iter().take(24) {
                wire.enqueue(&ToHost::Act { term, command })
                    .map_err(|_| "房间操作过于频繁。")?;
            }
        }
        wire.flush().map_err(|_| "房间连接已断开。")?;
        thread::sleep(PULSE);
    }
    Ok(())
}

fn timing(t0: u64, t1: u64, t2: u64, t3: u64) -> Option<(i64, u64)> {
    let server_time = t2.checked_sub(t1)?;
    let elapsed = t3.checked_sub(t0)?;
    if elapsed > 2500 {
        return None;
    }
    let trip = elapsed.checked_sub(server_time)?;
    let offset = (i128::from(t1) - i128::from(t0) + i128::from(t2) - i128::from(t3)) / 2;
    // ms quantization and the sleep cadence add uncertainty independently of RTT.
    Some((
        i64::try_from(offset).ok()?,
        trip.div_ceil(2) + PULSE.as_millis() as u64 + 1,
    ))
}
#[cfg(test)]
mod tests {
    use super::*;

    fn wait(mut predicate: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(4);
        while !predicate() {
            assert!(Instant::now() < until, "room event timed out");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn lx_room_shares_host_audio_and_fallback_with_members_without_scripts() {
        let host =
            LanSession::host_for_source(RoomSource::Lx, Ipv4Addr::LOCALHOST, 0, "Host").unwrap();
        let invitation = host.invitation_text().unwrap();
        assert_eq!(invitation_source(&invitation).unwrap(), RoomSource::Lx);
        assert!(!invitation.contains("https://"));
        assert_ne!(
            mode_domain(DOMAIN, RoomSource::Lx),
            mode_domain(DOMAIN, RoomSource::NetEase)
        );

        let guest = LanSession::join_invitation(&invitation, "Guest without LX").unwrap();
        wait(|| guest.view().connected && host.view().members.len() == 2);
        assert!(guest.requires_lx());
        assert!(
            guest
                .send(LanAction::Request {
                    song_id: CATALOG_BIT + 42
                })
                .is_err()
        );
        let shared = RoomAudio::Lx("https://audio.example.com/song.flac?ticket=example".into());
        host.send(LanAction::Publish {
            song_id: Some(42),
            position_ms: 0,
            playing: true,
            discontinuity: true,
            audio: Some(shared.clone()),
        })
        .unwrap();
        wait(|| {
            guest
                .view()
                .playback
                .as_ref()
                .is_some_and(|p| p.song_id == Some(42) && p.audio.as_ref() == Some(&shared))
        });
        host.send(LanAction::Transfer {
            member_id: guest.view().self_id,
        })
        .unwrap();
        wait(|| guest.view().role == RoomRole::Host && guest.invitation_text().is_some());
        assert_eq!(
            invitation_source(&guest.invitation_text().unwrap()).unwrap(),
            RoomSource::Lx
        );
        guest
            .send(LanAction::Publish {
                song_id: Some(42),
                position_ms: 250,
                playing: true,
                discontinuity: false,
                audio: Some(RoomAudio::NetEase),
            })
            .unwrap();
        wait(|| {
            host.view()
                .playback
                .as_ref()
                .is_some_and(|p| p.song_id == Some(42) && p.audio == Some(RoomAudio::NetEase))
        });
    }

    #[test]
    fn catalog_invites_bind_recordings_and_block_provider_downgrades() {
        let pin = RoomSource::Catalog(0x1234);
        let creator = LanSession::host_for_source(pin, Ipv4Addr::LOCALHOST, 0, "Creator").unwrap();
        let invite = creator.invitation_text().unwrap();
        assert_eq!(invitation_source(&invite).unwrap(), pin);
        assert!(parse_invitation(&invite).is_ok());
        assert!(
            parse_invitation(&invite.replace("00000000000000000000000000001234", "xy")).is_err()
        );
        assert!(!invite.contains("https://"));
        let guest = LanSession::join_invitation(&invite, "Guest").unwrap();
        wait(|| guest.view().connected);
        assert!(guest.uses_catalog());
        assert!(guest.send(LanAction::Request { song_id: 42 }).is_err());
        assert!(
            creator
                .send(LanAction::Playlist {
                    song_ids: vec![42],
                    index: Some(0)
                })
                .is_err()
        );
        let id = CATALOG_BIT + 433;
        guest.send(LanAction::Request { song_id: id }).unwrap();
        wait(|| creator.view().requests.len() == 1);
        let r = creator.view();
        creator
            .send_review(r.host_epoch().unwrap(), r.requests[0].id, true)
            .unwrap();
        wait(|| guest.view().queue.first().is_some_and(|q| q.song_id == id));
        creator
            .send(LanAction::Playlist {
                song_ids: vec![id, id + 1],
                index: Some(0),
            })
            .unwrap();
        creator
            .send(LanAction::Publish {
                song_id: Some(id),
                position_ms: 2200,
                playing: true,
                discontinuity: true,
                audio: None,
            })
            .unwrap();
        wait(|| {
            guest.view().playlist.len() == 2
                && guest.view().playback.as_ref().and_then(|p| p.song_id) == Some(id)
        });
        assert!(guest.view().estimated_position_ms.unwrap_or(0) >= 2200);
        let downgraded = invite
            .split_whitespace()
            .skip(2)
            .collect::<Vec<_>>()
            .join(" ");
        let attacker = LanSession::join_invitation(&downgraded, "wrong audio").unwrap();
        wait(|| attacker.view().error.is_some());
        assert!(!attacker.view().connected);
        assert_eq!(creator.view().members.len(), 2);
        let changed = invite.replacen(
            "00000000000000000000000000001234",
            "00000000000000000000000000001235",
            1,
        );
        let wrong = LanSession::join_invitation(&changed, "wrong catalog").unwrap();
        wait(|| wrong.view().error.is_some());
        assert!(!wrong.view().connected);
    }
    #[test]
    fn remote_catalog_handoff_keeps_mode_and_account_rooms_stay_separate() {
        let pin = RoomSource::Catalog(0x991);
        let a = LanSession::host_virtual_for_source(pin, Ipv4Addr::LOCALHOST, 0, "A").unwrap();
        let invite = a.invitation_text().unwrap();
        let b = LanSession::join_invitation(&invite, "B").unwrap();
        wait(|| b.view().connected);
        a.send(LanAction::Transfer {
            member_id: b.view().self_id,
        })
        .unwrap();
        wait(|| b.view().host_epoch().is_some() && b.invitation_text().is_some());
        let next = b.invitation_text().unwrap();
        assert_eq!(invitation_source(&next).unwrap(), pin);
        let c = LanSession::join_invitation(&next, "C").unwrap();
        wait(|| c.view().connected);
        let ordinary = LanSession::host(Ipv4Addr::LOCALHOST, 0, "Ordinary").unwrap();
        assert_eq!(
            invitation_source(&ordinary.invitation_text().unwrap()).unwrap(),
            RoomSource::NetEase
        );
        assert!(
            ordinary
                .send(LanAction::Request {
                    song_id: CATALOG_BIT + 1
                })
                .is_err()
        );
    }
    #[test]
    fn one_parser_accepts_legacy_lan_virtual_network_and_forwarded_invites() {
        let pin = "A5".repeat(64);
        let lan = format!("  192.168.4.15:48370\r\n{pin}  ");
        match parse_invitation(&lan).ok().unwrap() {
            ParsedInvitation::Lan { addr, code } => {
                assert_eq!(addr.to_string(), "192.168.4.15:48370");
                assert_eq!(code, pin);
            }
            _ => panic!("LAN invite routed into another transport"),
        }

        for (pasted, canonical) in [
            ("100.85.4.9:48370", "100.85.4.9:48370"),
            ("192.168.4.15:48370", "192.168.4.15:48370"),
            (
                "My-Forwarder.Example.NET:04837",
                "my-forwarder.example.net:4837",
            ),
        ] {
            let remote = format!("{REMOTE_LABEL}\t{pasted}\u{3000}{pin}\n");
            match parse_invitation(&remote).ok().unwrap() {
                ParsedInvitation::Remote { endpoint, code } => {
                    assert_eq!(endpoint, canonical);
                    assert_eq!(code, pin);
                }
                _ => panic!("direct remote invite routed into another transport"),
            }
        }
    }

    #[test]
    fn malformed_or_wrong_mode_invites_fail_before_any_join_worker() {
        let pin = "a5".repeat(64);
        let bad = [
            String::new(),
            pin.clone(),
            format!("KUMORI-REMOTE/2 10.50.1.3:48370 {pin}"),
            format!("{REMOTE_LABEL} 10.50.1.3:48370 {pin} extra"),
            format!("{REMOTE_LABEL} https://example.net:443 {pin}"),
            format!("{REMOTE_LABEL} EXAMPLE.NET:0 {pin}"),
            format!("{REMOTE_LABEL} example.net:4837 {}Z", &pin[..127]),
            format!("{REMOTE_LABEL} example.net:4837 {}", &pin[..126]),
            format!("100.85.4.9:48370 {pin}"),
            format!("dispatcher.example.net:4847 {pin}"),
            format!("192.168.4.15:0 {pin}"),
            format!("192.168.4.15:48370 {pin} {}", " ".repeat(1024)),
        ];
        for raw in bad {
            assert!(parse_invitation(&raw).is_err());
            assert!(LanSession::join_invitation(&raw, "no-room-dial").is_err());
        }
    }

    #[test]
    fn virtual_host_auto_ports_remain_bound_and_invites_join_each_room() {
        let one = LanSession::host_virtual(Ipv4Addr::LOCALHOST, 0, "virtual-one").unwrap();
        let two = LanSession::host_virtual(Ipv4Addr::LOCALHOST, 0, "virtual-two").unwrap();
        let a = one.bound_addr().unwrap();
        let b = two.bound_addr().unwrap();
        assert_ne!(a.port(), 0);
        assert_ne!(b.port(), 0);
        assert_ne!(a, b);
        assert!(TcpListener::bind(a).is_err());
        assert!(TcpListener::bind(b).is_err());
        for (host, addr, nick) in [(&one, a, "peer-one"), (&two, b, "peer-two")] {
            let invite = host.invitation_text().unwrap();
            let Some(ParsedInvitation::Remote { endpoint, .. }) = parse_invitation(&invite).ok()
            else {
                panic!("virtual invite missing remote mode");
            };
            assert_eq!(endpoint, addr.to_string());
            let guest = LanSession::join_invitation(&invite, nick).unwrap();
            assert_eq!(guest.bound_addr(), None);
            wait(|| guest.view().members.len() == 2);
            assert_eq!(guest.view().members[1].nick, nick);
            assert!(TcpListener::bind(addr).is_err());
        }
    }

    #[test]
    fn virtual_host_retains_explicit_port_and_does_not_fallback_on_occupied_port() {
        let fixture = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = fixture.local_addr().unwrap().port();
        assert!(LanSession::host_virtual(Ipv4Addr::LOCALHOST, port, "blocked").is_err());
        drop(fixture);
        let host = LanSession::host_virtual(Ipv4Addr::LOCALHOST, port, "manual").unwrap();
        assert_eq!(host.bound_addr().unwrap().port(), port);
        let invite = host.invitation_text().unwrap();
        assert!(invite.starts_with(&format!("{REMOTE_LABEL} 127.0.0.1:{port} ")));
        assert!(LanSession::host_virtual(Ipv4Addr::LOCALHOST, port, "still-blocked").is_err());
        assert!(LanSession::host_virtual(Ipv4Addr::UNSPECIFIED, 0, "no-bind").is_err());
    }

    #[test]
    fn live_room_two_guests_request_review_queue_clock_seek_and_disconnect() {
        let host = LanSession::host(Ipv4Addr::LOCALHOST, 0, "房主").unwrap();
        let (addr, code) = host.invite().unwrap();
        let one = LanSession::join_invitation(&host.invitation_text().unwrap(), "访客一").unwrap();
        let two = LanSession::join(addr, &code, "访客二").unwrap();
        wait(|| {
            host.view().members.len() == 3
                && one.view().members.len() == 3
                && one.view().uncertainty_ms.is_some()
                && two.view().uncertainty_ms.is_some()
        });
        assert!(two.send(LanAction::Approve { request_id: 1 }).is_err());
        assert!(
            two.send(LanAction::Publish {
                song_id: Some(99),
                position_ms: 0,
                playing: true,
                discontinuity: true,
                audio: None,
            })
            .is_err()
        );
        one.send(LanAction::Request { song_id: 123 }).unwrap();
        two.send(LanAction::Request { song_id: 456 }).unwrap();
        wait(|| host.view().requests.len() == 2 && two.view().requests.len() == 1);
        assert_eq!(two.view().requests[0].song_id, 456);
        assert!(two.send(LanAction::RenewInvite).is_err());
        let requests = host.view().requests;
        let request = |song| requests.iter().find(|r| r.song_id == song).unwrap().id;
        host.send(LanAction::Approve {
            request_id: request(123),
        })
        .unwrap();
        host.send(LanAction::Reject {
            request_id: request(456),
        })
        .unwrap();
        wait(|| {
            one.view().queue.first().is_some_and(|r| r.song_id == 123)
                && two.view().requests.is_empty()
        });
        host.send(LanAction::PopQueue).unwrap();
        host.send(LanAction::Publish {
            song_id: Some(123),
            position_ms: 32_000,
            playing: true,
            discontinuity: true,
            audio: None,
        })
        .unwrap();
        wait(|| {
            one.view().queue.is_empty()
                && two
                    .view()
                    .estimated_position_ms
                    .is_some_and(|ms| ms >= 32_000)
        });
        let h = host.view();
        let a = one.view();
        let b = two.view();
        let estimates = [
            h.estimated_position_ms.unwrap(),
            a.estimated_position_ms.unwrap(),
            b.estimated_position_ms.unwrap(),
        ];
        let spread = estimates.iter().max().unwrap() - estimates.iter().min().unwrap();
        let u1 = a.uncertainty_ms.unwrap();
        let u2 = b.uncertainty_ms.unwrap();
        eprintln!("loopback clock position spread: {spread} ms; Pong uncertainty {u1} / {u2} ms");
        assert!(spread <= u1 + u2 + 100, "clock estimates diverged");
        let rev = two.view().playback.unwrap().revision;
        host.send(LanAction::Publish {
            song_id: Some(123),
            position_ms: 32_130,
            playing: true,
            discontinuity: false,
            audio: None,
        })
        .unwrap();
        wait(|| two.view().playback.is_some_and(|p| p.position_ms == 32_130));
        assert_eq!(two.view().playback.unwrap().revision, rev);
        host.send(LanAction::Publish {
            song_id: Some(123),
            position_ms: 80_000,
            playing: true,
            discontinuity: true,
            audio: None,
        })
        .unwrap();
        wait(|| two.view().playback.is_some_and(|p| p.revision == rev + 1));
        host.send(LanAction::Publish {
            song_id: Some(123),
            position_ms: 81_000,
            playing: false,
            discontinuity: false,
            audio: None,
        })
        .unwrap();
        wait(|| two.view().estimated_position_ms == Some(81_000));
        drop(two);
        wait(|| host.view().members.len() == 2 && one.view().members.len() == 2);
        drop(host);
        wait(|| !one.view().connected && one.view().error.is_some());
    }

    #[test]
    fn exact_review_cannot_survive_handoff_or_process_two_requests_at_once() {
        with_host(|creator, address, invite| {
            let guest = LanSession::join(address, invite, "Guest").unwrap();
            wait(|| guest.view().connected && creator.view().members.len() == 2);
            guest.send(LanAction::Request { song_id: 345 }).unwrap();
            wait(|| creator.view().requests.len() == 1);
            thread::sleep(Duration::from_millis(520));
            guest.send(LanAction::Request { song_id: 346 }).unwrap();
            wait(|| creator.view().requests.len() == 2);
            let old = creator.view();
            let epoch = old.host_epoch().unwrap();
            let a = old.requests.iter().find(|r| r.song_id == 345).unwrap().id;
            let b = old.requests.iter().find(|r| r.song_id == 346).unwrap().id;
            let member = guest.view().self_id;
            assert!(guest.send_review(epoch, a, true).is_err());
            creator
                .send(LanAction::Transfer { member_id: member })
                .unwrap();
            wait(|| creator.view().host_epoch().is_none() && guest.view().host_epoch().is_some());
            assert!(creator.send_review(epoch, a, false).is_err());
            let creator_id = creator.view().self_id;
            guest
                .send(LanAction::Transfer {
                    member_id: creator_id,
                })
                .unwrap();
            wait(|| {
                creator
                    .view()
                    .host_epoch()
                    .is_some_and(|current| current != epoch)
            });
            let current = creator.view().host_epoch().unwrap();
            assert!(creator.send_review(epoch, a, false).is_err());
            assert!(creator.send_review(current, b + 50, false).is_err());
            creator.send_review(current, b, true).unwrap();
            wait(|| creator.view().queue.iter().any(|r| r.id == b));
            assert!(creator.send_review(current, b, true).is_err());
            assert_eq!(
                creator
                    .view()
                    .requests
                    .iter()
                    .map(|r| r.id)
                    .collect::<Vec<_>>(),
                vec![a]
            );
            creator.send_review(current, a, false).unwrap();
            wait(|| creator.view().requests.is_empty());
            assert_eq!(
                creator
                    .view()
                    .queue
                    .iter()
                    .map(|r| r.id)
                    .collect::<Vec<_>>(),
                vec![b]
            );
        });
    }

    fn with_host(test: impl FnOnce(&LanSession, SocketAddrV4, &str)) {
        let host = LanSession::host(Ipv4Addr::LOCALHOST, 0, "Host").unwrap();
        let (addr, code) = host.invite().unwrap();
        test(&host, addr, &code);
    }

    fn send_raw(stream: &mut TcpStream, value: serde_json::Value) {
        let payload = serde_json::to_vec(&value).unwrap();
        stream
            .write_all(&(payload.len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(&payload).unwrap();
    }

    fn wait_close(stream: &mut TcpStream) {
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut data = [0_u8; 2048];
        loop {
            let read = stream.read(&mut data);
            if matches!(read, Ok(0))
                || matches!(read, Err(ref e) if e.kind() == io::ErrorKind::ConnectionReset)
            {
                break;
            }
            assert!(read.is_ok(), "{read:?}");
        }
    }

    #[test]
    fn authenticated_room_profiles_chat_playlist_transfer_and_host_exit() {
        let first = LanSession::host(Ipv4Addr::LOCALHOST, 0, "创建").unwrap();
        let (addr, code) = first.invite().unwrap();
        let second = LanSession::join(addr, &code, "小雨").unwrap();
        let third = LanSession::join(addr, &code, "小云").unwrap();
        wait(|| second.view().members.len() == 3 && third.view().members.len() == 3);
        let second_id = second.view().self_id;
        let third_id = third.view().self_id;
        second
            .send(LanAction::Profile {
                netease_id: Some(7531),
                avatar: Some("https://p2a.music.126.net/a/hello.jpg".into()),
            })
            .unwrap();
        third
            .send(LanAction::Chat {
                text: "一起听 🎵".into(),
            })
            .unwrap();
        first
            .send(LanAction::Playlist {
                song_ids: vec![1, 3, 7],
                index: Some(1),
            })
            .unwrap();
        wait(|| {
            third.view().playlist == [1, 3, 7]
                && second.view().messages.len() == 1
                && first
                    .view()
                    .members
                    .iter()
                    .any(|m| m.id == second_id && m.netease_id == Some(7531))
        });
        let msg = first.view().messages[0].clone();
        assert_eq!((msg.member_id, msg.text), (third_id, "一起听 🎵".into()));
        assert_eq!(third.view().playlist_index, Some(1));
        assert!(
            third
                .send(LanAction::Transfer {
                    member_id: third_id
                })
                .is_err()
        );
        first
            .send(LanAction::Transfer {
                member_id: second_id,
            })
            .unwrap();
        wait(|| {
            second.view().role == RoomRole::Host
                && first.view().role == RoomRole::Guest
                && third.view().members[0].id == second_id
        });
        assert!(first.invite().is_none());
        assert!(first.send(LanAction::PopQueue).is_err());
        assert!(first.send(LanAction::RenewInvite).is_err());
        assert_eq!(second.view().playlist, vec![1, 3, 7]);
        let (_, new_code) = second.invite().unwrap();
        assert_ne!(code, new_code);
        // Even if a client bypasses its local permission check, the coordinator
        // will not accept a stale owner term or a non-owner playback command.
        first
            .actions
            .try_send((
                1,
                LanAction::Playlist {
                    song_ids: vec![999],
                    index: None,
                },
            ))
            .unwrap();
        third
            .actions
            .try_send((
                2,
                LanAction::Transfer {
                    member_id: third_id,
                },
            ))
            .unwrap();
        second
            .send(LanAction::Publish {
                song_id: Some(3),
                position_ms: 4040,
                playing: false,
                discontinuity: true,
                audio: None,
            })
            .unwrap();
        wait(|| {
            third.view().estimated_position_ms == Some(4040)
                && first.view().estimated_position_ms == Some(4040)
        });
        assert_eq!(third.view().playlist, vec![1, 3, 7]);
        assert_eq!(third.view().role, RoomRole::Guest);
        let expired = LanSession::join(addr, &code, "旧码").unwrap();
        wait(|| expired.view().error.is_some());
        drop(first);
        wait(|| second.view().members.len() == 2 && third.view().members.len() == 2);
        let fourth = LanSession::join(addr, &new_code, "新").unwrap();
        wait(|| fourth.view().members.len() == 3);
        assert!(
            fourth.view().messages.is_empty(),
            "new participants must not receive earlier chat"
        );
        drop(second);
        wait(|| third.view().role == RoomRole::Host && fourth.view().members.len() == 2);
        assert!(third.invite().is_some());
        assert_eq!(fourth.view().members[0].id, third_id);
        third
            .send(LanAction::Chat {
                text: "仍在线".into(),
            })
            .unwrap();
        wait(|| {
            fourth
                .view()
                .messages
                .last()
                .is_some_and(|m| m.text == "仍在线")
        });
    }
    #[test]
    fn wrong_pin_psk_plaintext_and_rotated_code_denied() {
        with_host(|host, addr, code| {
            for index in [0, 127] {
                let mut wrong = code.to_owned();
                wrong.replace_range(
                    index..index + 1,
                    if code.as_bytes()[index] == b'0' {
                        "1"
                    } else {
                        "0"
                    },
                );
                let invalid = LanSession::join(addr, &wrong, "访客").unwrap();
                wait(|| invalid.view().error.is_some());
                assert!(!invalid.view().connected);
            }
            let mut plain = TcpStream::connect(addr).unwrap();
            send_raw(
                &mut plain,
                serde_json::json!({"type":"Hello","version":2,"nick":"test"}),
            );
            wait_close(&mut plain);
            let mut oversized = TcpStream::connect(addr).unwrap();
            oversized.write_all(&0xffff_ffffu32.to_be_bytes()).unwrap();
            wait_close(&mut oversized);
            assert_eq!(host.view().members.len(), 1);
            let valid = LanSession::join(addr, code, "访客").unwrap();
            wait(|| valid.view().connected);
            host.send(LanAction::RenewInvite).unwrap();
            wait(|| host.invite().unwrap().1 != code);
            assert!(host.invite_remaining_ms().unwrap() > 0);
            let old = LanSession::join(addr, code, "过期").unwrap();
            wait(|| old.view().error.is_some());
            assert!(valid.view().connected);
        });
    }
    fn wire_pair() -> (Wire, Wire) {
        let k = RoomKey::fresh().unwrap();
        let addr = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let sock = TcpStream::connect(addr.local_addr().unwrap()).unwrap();
        let (other, _) = addr.accept().unwrap();
        let mut a = Wire::new(
            sock,
            initiator(&parse_code(&k.invite()).unwrap(), DOMAIN).unwrap(),
            false,
        )
        .unwrap();
        let mut b = Wire::new(other, k.responder(DOMAIN).unwrap(), false).unwrap();
        a.flush().unwrap();
        wait(|| {
            assert!(b.receive::<ToHost>().unwrap().is_empty());
            b.transport.is_some()
        });
        b.flush().unwrap();
        wait(|| {
            assert!(a.receive::<ToGuest>().unwrap().is_empty());
            a.transport.is_some()
        });
        (a, b)
    }
    #[test]
    fn encrypted_transport_does_not_expose_messages_and_refuses_replay_and_modification() {
        for replay in [true, false] {
            let (mut a, mut b) = wire_pair();
            let marker = "private-chat-86109";
            a.enqueue(&ToHost::Act {
                term: 1,
                command: LanAction::Chat {
                    text: marker.into(),
                },
            })
            .unwrap();
            let mut frame = a.tx.clone();
            assert!(!frame.windows(marker.len()).any(|w| w == marker.as_bytes()));
            if replay {
                a.flush().unwrap();
                wait(
                    || matches!(b.receive::<ToHost>().unwrap().as_slice(),[ToHost::Act{command:LanAction::Chat{text},..}]if text==marker),
                );
            } else {
                *frame.last_mut().unwrap() ^= 1;
            }
            a.stream.write_all(&frame[..2]).unwrap();
            assert!(b.receive::<ToHost>().unwrap().is_empty());
            a.stream.write_all(&frame[2..]).unwrap();
            wait(|| b.receive::<ToHost>().is_err());
        }
    }
    #[test]
    fn subnet_and_user_input_limits() {
        let prefix = Prefix {
            ip: Ipv4Addr::new(192, 168, 21, 4),
            len: 23,
        };
        assert!(prefix.contains(Ipv4Addr::new(192, 168, 20, 10)));
        for s in [
            "192.168.22.4",
            "192.168.21.255",
            "192.168.20.0",
            "192.169.20.4",
            "8.8.8.8",
        ] {
            assert!(!prefix.contains(s.parse().unwrap()));
        }
        assert!(valid_profile(
            Some(2345),
            Some("https://p1.music.126.net/A/test.jpg")
        ));
        for s in [
            "http://p1.music.126.net/test",
            "https://p1.music.126.net.attacker.invalid/a",
            "https://p1.music.126.net@127.0.0.1/x",
            "https://p3.music.126.net/x?token=y",
            "https://localhost/",
            "file:///etc/passwd",
        ] {
            assert!(!valid_profile(Some(111), Some(s)));
        }
        assert!(
            !LanAction::Chat {
                text: "\u{202a}test".into()
            }
            .valid()
        );
        assert!(
            !LanAction::Chat {
                text: "x".repeat(257)
            }
            .valid()
        );
        assert!(!valid_playlist(&[23], Some(1)));
        assert!(!valid_playlist(&vec![75; MAX_PLAYLIST + 1], None));
    }
    #[test]
    fn owner_playback_term_checked_during_repeated_transfer() {
        let mut room = Room::new("Creator".into(), RoomKey::fresh().unwrap());
        room.members.push(Member::new(2, "Second".into()));
        let mut gates = Gates::default();
        room.apply(1, 1, LanAction::Transfer { member_id: 2 }, &mut gates)
            .unwrap();
        room.apply(2, 2, LanAction::Transfer { member_id: 1 }, &mut gates)
            .unwrap();
        assert!(
            !room
                .apply(1, 1, LanAction::Request { song_id: 0 }, &mut gates)
                .is_ok()
        );
        assert!(
            !room
                .apply(1, 1, LanAction::Transfer { member_id: 2 }, &mut gates)
                .unwrap()
        );
        assert_eq!(room.members[0].id, 1);
    }

    #[test]
    fn network_and_clock_guards() {
        assert!(private(Ipv4Addr::new(10, 0, 2, 1)));
        assert!(private(Ipv4Addr::new(172, 16, 1, 1)));
        assert!(private(Ipv4Addr::new(192, 168, 1, 1)));
        assert!(!private(Ipv4Addr::UNSPECIFIED));
        assert!(!private(Ipv4Addr::new(8, 8, 8, 8)));
        assert!(!private(Ipv4Addr::new(169, 254, 0, 1)));
        assert!(nickname("").is_err());
        assert!(nickname("bad\u{202e}name").is_err());
        assert_eq!(timing(100, 614, 617, 131), Some((500, 25)));
        assert_eq!(timing(500, 10, 14, 534), Some((-505, 26)));
        assert_eq!(timing(100, 614, 612, 131), None);
        assert_eq!(timing(100, 614, 617, 5000), None);
    }

    #[test]
    fn remote_endpoints_are_explicit_and_do_not_weaken_lan_guards() {
        let canonical = RemoteEndpoint::parse("Node-01.Example.NET:23000").unwrap();
        assert_eq!(canonical.canonical(), "node-01.example.net:23000");
        assert_eq!(
            canonical.prologue(),
            RemoteEndpoint::parse("NODE-01.EXAMPLE.NET:23000")
                .unwrap()
                .prologue()
        );
        assert_ne!(canonical.prologue(), DOMAIN);
        for good in [
            "100.78.12.9:48370",
            "26.117.5.91:48370",
            "10.2.17.9:34238",
            "192.168.1.167:33333",
            "tunnel-a.example.net:20050",
        ] {
            assert!(RemoteEndpoint::parse(good).is_ok(), "{good}");
        }
        for bad in [
            "0.0.0.0:48370",
            "224.1.2.3:5",
            "255.255.255.255:22",
            "100.100.100.200:80",
            "169.254.169.254:8080",
            "127.0.0.2:2",
            "example.net:0",
            "example.net:65536",
            "example.net:+20",
            "example.net:1?q=x",
            "https://one.com:123",
            "name@example.com:55555",
            "none:2",
            "localhost:7",
            "a.localhost:42",
            "test.local:88",
            "example..net:9999",
            "065.001.002.003:12345",
            "00151515:9",
            "example.net:89/path",
            "127.1:80",
            "[::1]:443",
            "a.b.c:4:5",
            "node .example:80",
            "http:443",
        ] {
            assert!(RemoteEndpoint::parse(bad).is_err(), "{bad}");
        }
        let loopback = Ipv4Addr::LOCALHOST;
        assert!(!remote_unicast(loopback));
        assert!(!remote_target(loopback, true));
        assert!(!remote_target(Ipv4Addr::new(10, 1, 1, 2), true));
        assert!(!remote_target(Ipv4Addr::new(100, 90, 1, 2), true));
        assert!(remote_target(Ipv4Addr::new(100, 90, 1, 2), false));
        assert!(
            LanSession::host_remote(
                Ipv4Addr::UNSPECIFIED,
                48370,
                "node.example:5468",
                "禁止全网绑定"
            )
            .is_err()
        );
        assert!(
            LanSession::join(
                "100.82.11.4:1222".parse().unwrap(),
                &"00".repeat(64),
                "局域网"
            )
            .is_err()
        );
        assert!(LanSession::join_remote("node.example:5468", "incomplete", "访客").is_err());
        let access = Access::Remote {
            local: loopback,
            prologue: canonical.prologue(),
        };
        assert!(access.accepts(loopback));
        assert!(!access.accepts(Ipv4Addr::new(10, 0, 1, 3)));
    }

    #[test]
    fn lan_and_remote_cannot_be_relabelled_and_endpoint_is_authenticated() {
        let a = LanSession::host(Ipv4Addr::LOCALHOST, 0, "局域网").unwrap();
        assert!(!a.is_remote());
        let (addr, key) = a.invite().unwrap();
        assert_eq!(a.invitation_text().unwrap(), format!("{addr} {key}"));
        let fake = LanSession::join_remote(&addr.to_string(), &key, "模式不匹配").unwrap();
        wait(|| fake.view().error.is_some());
        assert_eq!(a.view().members.len(), 1);
        let c = LanSession::host_remote(Ipv4Addr::LOCALHOST, 0, "proxy.example:48511", "异地端")
            .unwrap();
        assert!(c.is_remote());
        assert!(c.invite().is_none());
        let (local, secret, _) = c.invite.lock().unwrap().clone().unwrap();
        assert_eq!(
            c.invitation_text().unwrap(),
            format!("{REMOTE_LABEL} proxy.example:48511 {secret}")
        );
        let spoof = LanSession::join(local, &secret, "降级").unwrap();
        let wrong = LanSession::join_remote(&local.to_string(), &secret, "入口不匹配").unwrap();
        wait(|| spoof.view().error.is_some() && wrong.view().error.is_some());
        assert_eq!(c.view().members.len(), 1);
    }

    #[test]
    fn latency_to_controller_is_measured_after_transfer_including_creator() {
        let a = LanSession::host(Ipv4Addr::LOCALHOST, 0, "创房人").unwrap();
        let (addr, code) = a.invite().unwrap();
        let b = LanSession::join(addr, &code, "二").unwrap();
        let c = LanSession::join(addr, &code, "三").unwrap();
        wait(|| b.view().host_rtt_ms.is_some() && c.view().host_rtt_ms.is_some());
        assert_eq!(a.view().host_rtt_ms, None);
        a.send(LanAction::Transfer {
            member_id: b.view().self_id,
        })
        .unwrap();
        wait(|| {
            b.view().role == RoomRole::Host
                && a.view().host_rtt_ms.is_some()
                && c.view()
                    .members
                    .first()
                    .is_some_and(|m| m.id == b.view().self_id)
                && c.view().host_rtt_ms.is_some()
        });
        let ar = a.view().host_rtt_ms.unwrap();
        let cr = c.view().host_rtt_ms.unwrap();
        assert_eq!(b.view().host_rtt_ms, None);
        assert!(ar > 0 && cr > 0);
        eprintln!(
            "loopback RTT after handover: creator {ar} ms, third client via original coordinator {cr} ms"
        );
        let before = c.view().rtt_measured_at;
        drop(a);
        wait(|| b.view().members.len() == 2 && c.view().rtt_measured_at > before);
        let owner = c.view().self_id;
        b.send(LanAction::Transfer { member_id: owner }).unwrap();
        wait(|| c.view().role == RoomRole::Host && b.view().host_rtt_ms.is_some());
        assert_eq!(c.view().host_rtt_ms, None);
        drop(c);
        wait(|| b.view().role == RoomRole::Host);
        assert_eq!(b.view().host_rtt_ms, None);
    }

    #[test]
    fn foreign_echo_or_a_previous_controller_term_cannot_report_latency() {
        let mut room = Room::new("甲".to_owned(), RoomKey::fresh().unwrap());
        room.members.push(Member::new(2, "乙".into()));
        room.members.push(Member::new(3, "丙".into()));
        room.promote(2).unwrap();
        let term = room.term;
        room.request_probe(3, term, 20);
        assert_eq!(room.probes.len(), 1);
        let ticket = room.probes[0].ticket;
        room.probes[0].state = ProbeState::Waiting;
        room.accept_echo(3, term, ticket);
        room.accept_echo(2, term - 1, ticket);
        room.accept_echo(2, term, ticket ^ 1);
        assert!(matches!(room.probes[0].state, ProbeState::Waiting));
        room.accept_echo(2, term, ticket);
        assert!(matches!(room.probes[0].state, ProbeState::Complete));
        room.promote(1).unwrap();
        assert!(room.probes.is_empty());
        room.accept_echo(2, term, ticket);
        assert!(room.probes.is_empty());
    }

    #[test]
    fn split_invitation_and_java_status_share_only_the_fixed_local_ingress() {
        use crate::port_split::{Config, Service};

        fn put_varint(buf: &mut Vec<u8>, mut n: u32) {
            loop {
                let byte = (n & 0x7f) as u8;
                n >>= 7;
                buf.push(byte | if n == 0 { 0 } else { 0x80 });
                if n == 0 {
                    break;
                }
            }
        }

        fn frame(id: u8, data: &[u8]) -> Vec<u8> {
            let mut result = Vec::new();
            put_varint(&mut result, (data.len() + 1) as u32);
            result.push(id);
            result.extend_from_slice(data);
            result
        }

        // All listeners and clients in this test are owned loopback fixtures.
        // Exercise an ordinary Java handshake, status request and ping.
        let ip = Ipv4Addr::LOCALHOST;
        let java = TcpListener::bind((ip, 0)).unwrap();
        let reserved_entry = TcpListener::bind((ip, 0)).unwrap();
        let entry = reserved_entry.local_addr().unwrap();
        let host = LanSession::host_split(ip, 0, &entry.to_string(), "creator").unwrap();
        let invitation = host.invitation_text().unwrap();
        assert!(matches!(
            parse_invitation(&invitation).unwrap(),
            ParsedInvitation::Split { endpoint, .. } if endpoint == entry.to_string()
        ));
        let endpoint = RemoteEndpoint::parse(&entry.to_string()).unwrap();
        assert_ne!(
            endpoint.prologue_for(RemoteRoute::Split),
            endpoint.prologue()
        );
        assert_ne!(endpoint.prologue_for(RemoteRoute::Split), DOMAIN);

        let mut handshake = Vec::new();
        put_varint(&mut handshake, 765);
        let name = b"localhost";
        put_varint(&mut handshake, name.len() as u32);
        handshake.extend_from_slice(name);
        handshake.extend_from_slice(&entry.port().to_be_bytes());
        put_varint(&mut handshake, 1);
        let mut initial = frame(0, &handshake);
        initial.extend(frame(0, &[]));

        let status_json = br#"{"version":{"name":"fixture","protocol":765},"players":{"max":5,"online":0},"description":{"text":"loopback"}}"#;
        let mut status_body = Vec::new();
        put_varint(&mut status_body, status_json.len() as u32);
        status_body.extend_from_slice(status_json);
        let status = frame(0, &status_body);
        let ping = frame(1, &42u64.to_be_bytes());

        let (expected_initial, expected_status, expected_ping) =
            (initial.clone(), status.clone(), ping.clone());
        let java_port = java.local_addr().unwrap().port();
        java.set_nonblocking(true).unwrap();
        let backend = thread::spawn(move || {
            let mut con = None;
            wait(|| match java.accept() {
                Ok((stream, peer)) => {
                    assert!(peer.ip().is_loopback());
                    con = Some(stream);
                    true
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => false,
                Err(e) => panic!("Java loopback fixture accept: {e}"),
            });
            let mut peer = con.unwrap();
            // Windows accepted sockets inherit the listener's nonblocking mode.
            // This fixture intentionally uses blocking reads with a finite timeout.
            peer.set_nonblocking(false).unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
            peer.set_write_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut received = vec![0; expected_initial.len()];
            peer.read_exact(&mut received).unwrap();
            assert_eq!(received, expected_initial);
            peer.write_all(&expected_status).unwrap();
            let mut received = vec![0; expected_ping.len()];
            peer.read_exact(&mut received).unwrap();
            assert_eq!(received, expected_ping);
            peer.write_all(&expected_ping).unwrap();
            match peer.read(&mut [0; 1]) {
                Ok(0) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                    ) => {}
                other => panic!("splitter did not close its owned Java connection: {other:?}"),
            }
        });

        drop(reserved_entry);
        let mut splitter = Service::start(Config {
            ingress_port: entry.port(),
            kumori_port: host.bound_addr().unwrap().port(),
            java_port,
        })
        .unwrap();
        let mut game = TcpStream::connect_timeout(&entry, Duration::from_secs(2)).unwrap();
        game.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        game.write_all(&initial).unwrap();
        let guest = LanSession::join_invitation(&invitation, "listener").unwrap();
        wait(|| host.view().members.len() == 2 && guest.view().connected);
        let mut got = vec![0; status.len()];
        game.read_exact(&mut got).unwrap();
        assert_eq!(got, status);
        guest
            .send(LanAction::Chat {
                text: "split room normal chat".into(),
            })
            .unwrap();
        wait(|| {
            host.view()
                .messages
                .iter()
                .any(|m| m.text == "split room normal chat")
        });
        // This is a supported-error compatibility check against this test's
        // own endpoints. Old direct invites cannot select the new split route.
        let direct_label = invitation.replacen(SPLIT_LABEL, REMOTE_LABEL, 1);
        let old = LanSession::join_invitation(&direct_label, "direct").unwrap();
        wait(|| old.view().error.is_some());
        assert!(!old.view().connected);
        assert_eq!(host.view().members.len(), 2);
        // Closing the player-owned room closes music, not the independent Java pipe.
        drop(host);
        wait(|| !guest.view().connected);
        game.write_all(&ping).unwrap();
        let mut pong = vec![0; ping.len()];
        game.read_exact(&mut pong).unwrap();
        assert_eq!(pong, ping);
        splitter.stop();
        backend.join().unwrap();
    }

    // Transparent test-only forwarder. It is hard-wired to loopback and one
    // local TCP connection, has no Kumori keys, and only records test bytes.
    fn blind_copy(mut src: TcpStream, mut dst: TcpStream) -> Vec<u8> {
        let mut capture = Vec::new();
        let mut buf = [0; 8192];
        src.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        while let Ok(n) = src.read(&mut buf) {
            if n == 0 {
                break;
            }
            capture.extend_from_slice(&buf[..n]);
            if dst.write_all(&buf[..n]).is_err() {
                break;
            }
        }
        let _ = dst.shutdown(std::net::Shutdown::Write);
        capture
    }

    #[test]
    fn external_mode_cross_process_over_blind_tcp_forwarder() {
        const CHILD: &str = "KUMORI_ROOM_TEST_GUEST_ON_LOOPBACK";
        const MARKER: &str = "encrypted-guest-chat-654712";
        if std::env::var_os(CHILD).is_some() {
            let mut text = String::new();
            io::stdin().read_line(&mut text).unwrap();
            let mut parts = text.split_ascii_whitespace();
            assert_eq!(parts.next(), Some(REMOTE_LABEL));
            let endpoint = parts.next().unwrap();
            assert_eq!(
                *endpoint.parse::<SocketAddrV4>().unwrap().ip(),
                Ipv4Addr::LOCALHOST
            );
            assert!(parts.next().is_some());
            assert!(parts.next().is_none());
            let guest = LanSession::join_invitation(&text, "process-guest").unwrap();
            wait(|| {
                guest.view().playlist == [5601, 5602, 5601]
                    && guest.view().host_rtt_ms.is_some()
                    && guest.view().estimated_position_ms == Some(9876)
            });
            assert_eq!(guest.view().playlist_index, Some(2));
            assert_eq!(guest.view().role, RoomRole::Guest);
            assert!(guest.invitation_text().is_none());
            guest
                .send(LanAction::Chat {
                    text: MARKER.into(),
                })
                .unwrap();
            guest.send(LanAction::Request { song_id: 6502 }).unwrap();
            wait(|| guest.view().role == RoomRole::Host && guest.invitation_text().is_some());
            let updated = guest.invitation_text().unwrap();
            assert!(updated.starts_with(&format!("{REMOTE_LABEL} {endpoint} ")));
            assert_ne!(updated, text.trim());
            assert_eq!(guest.view().host_rtt_ms, None);
            guest
                .send(LanAction::Publish {
                    song_id: Some(5601),
                    position_ms: 7654,
                    playing: false,
                    discontinuity: true,
                    audio: None,
                })
                .unwrap();
            wait(|| {
                guest
                    .view()
                    .messages
                    .iter()
                    .any(|m| m.text == "latency-received")
            });
            return;
        }
        let entry = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = entry.local_addr().unwrap().to_string();
        let host = LanSession::host_remote(Ipv4Addr::LOCALHOST, 0, &endpoint, "cross-process-host")
            .unwrap();
        let destination = host.invite.lock().unwrap().as_ref().unwrap().0;
        let invite = host.invitation_text().unwrap();
        let pipe = thread::spawn(move || {
            let (incoming, _) = entry.accept().unwrap();
            let upstream = TcpStream::connect(destination).unwrap();
            let r = incoming.try_clone().unwrap();
            let w = upstream.try_clone().unwrap();
            let reverse = thread::spawn(move || blind_copy(w, r));
            let mut traffic = blind_copy(incoming, upstream);
            traffic.extend(reverse.join().unwrap());
            traffic
        });
        host.send(LanAction::Playlist {
            song_ids: vec![5601, 5602, 5601],
            index: Some(2),
        })
        .unwrap();
        host.send(LanAction::Publish {
            song_id: Some(5601),
            position_ms: 9876,
            playing: false,
            discontinuity: true,
            audio: None,
        })
        .unwrap();
        let test_path = format!(
            "{}::external_mode_cross_process_over_blind_tcp_forwarder",
            module_path!().split_once("::").unwrap().1
        );
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_path.as_str(), "--nocapture"])
            .env(CHILD, "1")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{invite}").unwrap();
        wait(|| {
            host.view().messages.iter().any(|m| m.text == MARKER) && host.view().requests.len() == 1
        });
        let request = host.view().requests[0].clone();
        host.send(LanAction::Approve {
            request_id: request.id,
        })
        .unwrap();
        let id = host.view().members[1].id;
        host.send(LanAction::Transfer { member_id: id }).unwrap();
        wait(|| {
            host.view().role == RoomRole::Guest
                && host.view().host_rtt_ms.is_some()
                && host.view().estimated_position_ms == Some(7654)
        });
        assert_eq!(host.view().queue[0].song_id, 6502);
        host.send(LanAction::Chat {
            text: "latency-received".into(),
        })
        .unwrap();
        assert!(child.wait().unwrap().success());
        let capture = pipe.join().unwrap();
        assert!(capture.len() > 128);
        for s in [
            MARKER,
            "process-guest",
            "cross-process-host",
            "latency-received",
            "\"position_ms\"",
            "\"song_id\"",
            invite.split_ascii_whitespace().nth(2).unwrap(),
        ] {
            assert!(!capture.windows(s.len()).any(|w| w == s.as_bytes()));
        }
        eprintln!(
            "fully encrypted forwarding: {} bytes observed via isolated loopback",
            capture.len()
        );
    }
}
