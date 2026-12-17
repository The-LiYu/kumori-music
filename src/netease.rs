use crate::{
    covers::{self, Section},
    music::{self, Origin, Result, Track},
};
use md5::{Digest, Md5};
use ncm_api_rs::{ApiClient, ApiResponse, NcmError, Query};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    io::{Read, Seek, Write},
    path::Path,
    ptr::{null, null_mut},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};

pub mod intelligence;
pub mod linked_library;

static RUNTIME: OnceLock<std::result::Result<tokio::runtime::Runtime, std::io::Error>> =
    OnceLock::new();

fn execute(
    future: impl Future<Output = ncm_api_rs::error::Result<ApiResponse>>,
) -> Result<ApiResponse> {
    execute_with_error(future, |_| "网易云请求失败，请稍后重试。".to_owned())
}

fn execute_with_error(
    future: impl Future<Output = ncm_api_rs::error::Result<ApiResponse>>,
    error_message: impl FnOnce(NcmError) -> String,
) -> Result<ApiResponse> {
    let runtime = RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
        })
        .as_ref()
        .map_err(|_| "无法启动在线服务。".to_owned())?;
    runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(15), future).await })
        .map_err(|_| "连接网易云超时。".to_owned())?
        .map_err(error_message)
}

fn body(response: ApiResponse) -> Result<Value> {
    let payload = response.body;
    if payload["code"].as_i64() == Some(200) || response.status == 200 && payload["code"].is_null()
    {
        return Ok(payload);
    }
    let message = payload["message"]
        .as_str()
        .or_else(|| payload["msg"].as_str());
    Err(message
        .filter(|message| !message.is_empty() && message.chars().count() <= 70)
        .unwrap_or("网易云暂时无法提供此内容，请检查登录状态。")
        .to_owned())
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    cookie: String,
    pub user_id: u64,
    pub nickname: String,
    #[serde(default)]
    avatar_url: Option<String>,
}

impl Session {
    pub fn id(&self) -> u64 {
        self.user_id
    }
    // The room only receives a public CDN path, never account/session data.
    pub(crate) fn room_avatar(&self) -> Option<String> {
        crate::lan_adapters::public_avatar(self.avatar_url.as_deref()?)
    }
    pub(crate) fn cache_avatar_url(&mut self, raw: String) {
        if let Some(url) = crate::lan_adapters::public_avatar(&raw) {
            self.avatar_url = Some(url);
        }
    }
    pub fn read(library: &Path) -> Option<Self> {
        let mut bytes = std::fs::read(library.with_file_name("session.dat")).ok()?;
        let mut clear = dpapi(&mut bytes, false).ok()?;
        let result = serde_json::from_slice(&clear).ok();
        clear.fill(0);
        result
    }

    pub fn save(&self, library: &Path) -> std::io::Result<()> {
        let target = library.with_file_name("session.dat");
        let parent = target.parent().expect("session path has a parent");
        std::fs::create_dir_all(parent)?;
        let mut clear = serde_json::to_vec(self)?;
        let encrypted = dpapi(&mut clear, true);
        clear.fill(0);
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&encrypted?)?;
        file.as_file().sync_all()?;
        file.persist(target)?;
        Ok(())
    }

    pub fn remove(library: &Path) -> std::io::Result<()> {
        match std::fs::remove_file(library.with_file_name("session.dat")) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

pub(crate) fn dpapi(bytes: &mut [u8], encrypt: bool) -> std::io::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    unsafe {
        let success = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if success == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let blob = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = blob.to_vec();
        blob.fill(0);
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

fn client(session: Option<&Session>) -> ApiClient {
    static CLIENTS: OnceLock<Mutex<HashMap<Option<String>, ApiClient>>> = OnceLock::new();
    let cookie = session.map(|session| session.cookie.clone());
    let clients = CLIENTS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut clients = match clients.lock() {
        Ok(clients) => clients,
        Err(poisoned) => poisoned.into_inner(),
    };
    clients
        .entry(cookie.clone())
        .or_insert_with(|| ncm_api_rs::create_client(cookie))
        .clone()
}

pub enum Login {
    PhoneCode(String, String),
    PhonePassword(String, String),
    Email(String, String),
}

fn login_code_message(code: i64, sms: bool) -> String {
    match code {
        501 => "网易云未找到此账号，请检查手机号或邮箱。".into(),
        502 | 520 if sms => "网易云未接受短信验证码，请检查验证码及其有效期。".into(),
        502 | 520 => "网易云未接受账号或密码，请检查后再试。".into(),
        400 => "网易云拒绝此登录请求（400）。可尝试短信验证码或扫码登录。".into(),
        8821 => "网易云要求进行安全验证。请在网易云官方客户端完成验证，或使用扫码登录。".into(),
        403 | 415 => "网易云拒绝这次登录。若官方客户端要求安全验证，请完成验证后再试。".into(),
        429 | 503 => "网易云暂时限制登录请求，请稍后再试。".into(),
        _ => format!("网易云未完成请求（返回代码 {code}）。"),
    }
}

fn login_request(
    future: impl Future<Output = ncm_api_rs::error::Result<ApiResponse>>,
    sms: bool,
) -> Result<ApiResponse> {
    let response = execute_with_error(future, |error| match error {
        NcmError::Api { code, .. } => login_code_message(code, sms),
        NcmError::RateLimited(_) => login_code_message(503, sms),
        NcmError::InvalidParam(_) => login_code_message(400, sms),
        NcmError::Timeout(_) => "连接网易云超时。".into(),
        NcmError::Http(err) if err.is_timeout() => "连接网易云超时。".into(),
        NcmError::Http(err) if err.is_connect() => "无法连接网易云登录服务器，请检查网络。".into(),
        _ => "网易云登录请求失败，请稍后重试。".into(),
    })?;
    check_login_response(response, sms)
}

fn check_login_response(response: ApiResponse, sms: bool) -> Result<ApiResponse> {
    let code = response.body["code"]
        .as_i64()
        .or_else(|| {
            response.body["code"]
                .as_str()
                .and_then(|value| value.parse().ok())
        })
        .or_else(|| (response.status != 200).then_some(response.status))
        .ok_or_else(|| "网易云未返回有效的登录结果。".to_owned())?;
    if code != 200 {
        let needs_verification = ["message", "msg"].iter().any(|key| {
            response.body[*key].as_str().is_some_and(|message| {
                ["行为验证码", "安全验证", "环境风险", "云盾验证"]
                    .iter()
                    .any(|&text| message.contains(text))
            })
        });
        if needs_verification {
            return Err(login_code_message(8821, sms));
        }
        return Err(login_code_message(code, sms));
    }
    Ok(response)
}

fn phone_login_payload(phone: &str) -> Value {
    serde_json::json!({
        "type": "1",
        "https": "true",
        "phone": phone,
        "countrycode": "86",
        "rememberLogin": "true",
    })
}

fn sms_login_payload(phone: &str, code: &str) -> Value {
    let mut payload = phone_login_payload(phone);
    payload["captcha"] = Value::String(code.to_owned());
    payload
}

const PHONE_LOGIN: &str = "https://music.163.com/weapi/w/login/cellphone";
const SEND_SMS: &str = "https://music.163.com/weapi/sms/captcha/sent";

fn phone_auth(endpoint: &str, mut payload: Value, sms: bool) -> Result<ApiResponse> {
    payload["csrf_token"] = Value::String(String::new());
    let encrypted = ncm_api_rs::crypto::weapi(&payload);
    let form: Vec<_> = encrypted
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(15))
        .redirects(0)
        .build();
    let response = match agent
        .post(endpoint)
        .set("Referer", "https://music.163.com/")
        .set("Accept", "application/json")
        .set(
            "User-Agent",
            ncm_api_rs::util::config::choose_user_agent("weapi", "pc"),
        )
        .send_form(&form)
    {
        Ok(response) | Err(ureq::Error::Status(_, response)) => response,
        Err(ureq::Error::Transport(_)) => {
            return Err("无法连接网易云登录服务器，请检查网络。".into());
        }
    };
    let status = i64::from(response.status());
    if (300..400).contains(&status) {
        return Err("网易云要求在浏览器或官方客户端继续验证，可改用扫码登录。".into());
    }
    let cookie = response
        .all("Set-Cookie")
        .into_iter()
        .map(str::to_owned)
        .collect();
    // The SDK remaps application codes above 599 to 400. Keep the original
    // body for phone authentication so account challenges remain distinguishable.
    let body =
        serde_json::from_reader(response.into_reader().take(256 * 1024)).unwrap_or(Value::Null);
    check_login_response(
        ApiResponse {
            status,
            body,
            cookie,
        },
        sms,
    )
}

pub fn send_code(phone: &str) -> Result<()> {
    phone_auth(
        SEND_SMS,
        serde_json::json!({
            "ctcode": "86",
            "secrete": "music_middleuser_pclogin",
            "cellphone": phone,
        }),
        true,
    )?;
    Ok(())
}

fn finish_login(response: ApiResponse) -> Result<Session> {
    // Keep authentication cookies only. Set-Cookie attributes are server metadata.
    let cookie = response
        .cookie
        .iter()
        .filter_map(|entry| entry.split(';').next())
        .filter(|entry| {
            entry.split_once('=').is_some_and(|(name, value)| {
                matches!(name, "MUSIC_U" | "__csrf") && !value.is_empty()
            })
        })
        .collect::<Vec<_>>()
        .join("; ");
    if !cookie.contains("MUSIC_U=") {
        return Err("登录未完成，网易云没有返回会话。".into());
    }
    let profile = if response.body["profile"]["userId"].is_u64() {
        response.body["profile"].clone()
    } else {
        let account = body(execute(
            ncm_api_rs::create_client(Some(cookie.clone())).user_account(&Query::new()),
        )?)?;
        account["profile"].clone()
    };
    let user_id = profile["userId"]
        .as_u64()
        .ok_or_else(|| "网易云没有返回有效的账号资料。".to_owned())?;
    Ok(Session {
        avatar_url: avatar_url(&profile, user_id),
        cookie,
        user_id,
        nickname: profile["nickname"]
            .as_str()
            .unwrap_or("网易云用户")
            .to_owned(),
    })
}

fn avatar_url(profile: &Value, user_id: u64) -> Option<String> {
    if profile["userId"].as_u64() != Some(user_id) {
        return None;
    }
    profile["avatarUrl"]
        .as_str()
        .filter(|url| !url.is_empty())
        .map(str::to_owned)
}

pub fn profile_avatar(session: &Session) -> Option<(covers::Cover, String)> {
    let id = session.id();
    let fetch = |url: &str| covers::fetch(url, 96).map(|cover| (cover, url.to_owned()));
    let public = execute(client(None).user_detail(&Query::new().param("uid", &id.to_string())))
        .and_then(body)
        .ok()
        .and_then(|payload| avatar_url(&payload["profile"], id));
    public
        .as_deref()
        .and_then(fetch)
        .or_else(|| {
            session
                .avatar_url
                .as_deref()
                .filter(|url| Some(*url) != public.as_deref())
                .and_then(fetch)
        })
        .or_else(|| {
            let payload =
                body(execute(client(Some(session)).user_account(&Query::new())).ok()?).ok()?;
            fetch(&avatar_url(&payload["profile"], id)?)
        })
}

pub fn login(credentials: Login) -> Result<Session> {
    let client = client(None);
    let response = match credentials {
        Login::Email(email, password) => login_request(
            client.login(
                &Query::new()
                    .param("email", &email)
                    .param("password", &password),
            ),
            false,
        ),
        Login::PhonePassword(phone, password) => {
            let mut payload = phone_login_payload(&phone);
            payload["password"] = Value::String(format!("{:x}", Md5::digest(password.as_bytes())));
            phone_auth(PHONE_LOGIN, payload, false)
        }
        Login::PhoneCode(phone, code) => {
            phone_auth(PHONE_LOGIN, sms_login_payload(&phone, &code), true)
        }
    }?;
    finish_login(response)
}

pub fn qr_start() -> Result<(String, qrcode::QrCode)> {
    let response = body(execute(client(None).login_qr_key(&Query::new()))?)?;
    let key = response["unikey"]
        .as_str()
        .or_else(|| response["data"]["unikey"].as_str())
        .ok_or_else(|| "网易云没有返回二维码。".to_owned())?;
    let address = format!("https://music.163.com/login?codekey={key}");
    let code = qrcode::QrCode::new(address).map_err(|_| "无法生成登录二维码。".to_owned())?;
    Ok((key.to_owned(), code))
}

pub enum QrCheck {
    Expired,
    Waiting,
    Scanned,
    Authenticated(Session),
}

pub fn qr_check(key: &str) -> Result<QrCheck> {
    let response = execute(client(None).login_qr_check(&Query::new().param("key", key)))?;
    match response.body["code"].as_i64() {
        Some(800) => Ok(QrCheck::Expired),
        Some(801) => Ok(QrCheck::Waiting),
        Some(802) => Ok(QrCheck::Scanned),
        Some(803) => finish_login(response).map(QrCheck::Authenticated),
        _ => Err("暂时无法查询扫码状态。".into()),
    }
}

pub fn logout(session: Session) {
    let _ = execute(client(Some(&session)).logout(&Query::new()));
}

fn parse_stream(payload: Value) -> Option<String> {
    let track = &payload["data"][0];
    if !track["freeTrialInfo"].is_null() {
        return None;
    }
    media_url(&track["url"])
}

pub fn stream(
    session: &Session,
    id: u64,
    quality: music::Quality,
    cancelled: &AtomicBool,
) -> Result<Option<String>> {
    let net = client(Some(session));
    let bitrate = match quality {
        music::Quality::Standard => "128000",
        music::Quality::High => "320000",
        music::Quality::Lossless => "999000",
    };
    let legacy = || {
        execute(net.song_url(&id_query(id).param("br", bitrate)))
            .and_then(body)
            .map(parse_stream)
    };
    let modern = || {
        execute(net.song_url_v1(&id_query(id).param("level", quality.network())))
            .and_then(body)
            .map(parse_stream)
    };
    let lossless = quality == music::Quality::Lossless;
    let first = if lossless { modern() } else { legacy() };
    if cancelled.load(Ordering::Acquire) {
        return Err("已取消播放。".into());
    }
    if matches!(first, Ok(Some(_))) {
        return first;
    }
    let second = if lossless { legacy() } else { modern() };
    match (second, first) {
        (Ok(data), _) => Ok(data),
        (Err(_), Ok(data)) => Ok(data),
        (Err(error), Err(_)) => Err(error),
    }
}

fn media_url(value: &Value) -> Option<String> {
    let url = url::Url::parse(value.as_str()?).ok()?;
    let host = url.host_str()?;
    (matches!(url.scheme(), "https" | "http")
        && (host.ends_with(".music.126.net") || host.ends_with(".music.163.com")))
    .then(|| url.into())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SearchType {
    Song,
    Playlist,
    Album,
    Artist,
    Video,
}

impl SearchType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Song => "歌曲",
            Self::Playlist => "歌单",
            Self::Album => "专辑",
            Self::Artist => "歌手",
            Self::Video => "MV",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Feed {
    MyPlaylists,
    Daily,
    Radio,
    Cloud,
    Recent,
    LikedAlbums,
    LikedArtists,
    LikedVideos,
}

impl Feed {
    pub fn title(self) -> &'static str {
        match self {
            Self::MyPlaylists => "我的歌单",
            Self::Daily => "每日推荐",
            Self::Radio => "私人 FM",
            Self::Cloud => "音乐云盘",
            Self::Recent => "最近播放",
            Self::LikedAlbums => "收藏的专辑",
            Self::LikedArtists => "关注的歌手",
            Self::LikedVideos => "收藏的 MV",
        }
    }
}

fn id_query(id: u64) -> Query {
    Query::new().param("id", &id.to_string())
}

fn catalog(items: &Value, kind: SearchType) -> Vec<Track> {
    if kind == SearchType::Song {
        return music::track_list(items);
    }
    items
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let id = item["id"]
                .as_u64()
                .or_else(|| item["vid"].as_str()?.parse().ok())?;
            let origin = match kind {
                SearchType::Playlist => Origin::Playlist(id),
                SearchType::Album => Origin::Album(id),
                SearchType::Artist => Origin::Artist(id),
                SearchType::Video => Origin::Video(id),
                SearchType::Song => unreachable!(),
            };
            let name = item["name"]
                .as_str()
                .or_else(|| item["title"].as_str())?
                .to_owned();
            let artist = item["artist"]["name"]
                .as_str()
                .or_else(|| item["artistName"].as_str())
                .or_else(|| item["creator"]["nickname"].as_str())
                .unwrap_or_default()
                .to_owned();
            Some(Track {
                origin,
                name,
                artist,
                artists: Vec::new(),
                album_id: None,
                album: kind.label().to_owned(),
                milliseconds: item["duration"].as_u64().unwrap_or_default(),
                art: item["coverImgUrl"]
                    .as_str()
                    .or_else(|| item["picUrl"].as_str())
                    .or_else(|| item["img1v1Url"].as_str())
                    .or_else(|| item["cover"].as_str())
                    .or_else(|| item["imgurl16v9"].as_str())
                    .or_else(|| item["imgurl"].as_str())
                    .map(str::to_owned),
            })
        })
        .collect()
}

pub fn search(
    text: &str,
    kind: SearchType,
    session: Option<&Session>,
) -> Result<(String, Vec<Track>)> {
    let (kind_code, key) = match kind {
        SearchType::Playlist => ("1000", "playlists"),
        SearchType::Album => ("10", "albums"),
        SearchType::Artist => ("100", "artists"),
        SearchType::Video => ("1004", "mvs"),
        SearchType::Song => ("1", "songs"),
    };
    let query = Query::new()
        .param("keywords", text)
        .param("type", kind_code)
        .param("limit", "60");
    let response = execute(client(session).cloudsearch(&query)).and_then(body);
    match response {
        Ok(response) => Ok((
            format!("{}搜索结果", kind.label()),
            catalog(&response["result"][key], kind),
        )),
        Err(_) if kind == SearchType::Song => music::search(text),
        Err(error) => Err(error),
    }
}

pub fn feed(which: Feed, session: Option<&Session>) -> Result<(String, Vec<Track>)> {
    if session.is_none() {
        return Err("请先打开网易云账号并登录。".into());
    }
    let net = client(session);
    let query = Query::new().param("limit", "100");
    let (items, kind) = match which {
        Feed::MyPlaylists => {
            let query = query.param(
                "uid",
                &session.expect("account required").user_id.to_string(),
            );
            (
                body(execute(net.user_playlist(&query))?)?["playlist"].clone(),
                SearchType::Playlist,
            )
        }
        Feed::Daily => (
            body(execute(net.recommend_songs(&query))?)?["data"]["dailySongs"].clone(),
            SearchType::Song,
        ),
        Feed::Radio => (
            body(execute(net.personal_fm(&query))?)?["data"].clone(),
            SearchType::Song,
        ),
        Feed::Cloud => {
            let entries = body(execute(net.user_cloud(&query))?)?;
            (Value::Array(entries["data"].as_array().into_iter().flatten().map(|item| {
                let mut song = item["simpleSong"].clone();
                if song["id"].is_null() { song = serde_json::json!({ "id": item["songId"], "name": item["songName"] }); }
                song
            }).collect()), SearchType::Song)
        }
        Feed::Recent => {
            let entries = body(execute(net.record_recent_song(&query))?)?;
            (
                Value::Array(
                    entries["data"]["list"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|item| item["data"].clone())
                        .collect(),
                ),
                SearchType::Song,
            )
        }
        Feed::LikedAlbums => (
            body(execute(net.album_sublist(&query))?)?["data"].clone(),
            SearchType::Album,
        ),
        Feed::LikedArtists => (
            body(execute(net.artist_sublist(&query))?)?["data"].clone(),
            SearchType::Artist,
        ),
        Feed::LikedVideos => (
            body(execute(net.mv_sublist(&query))?)?["data"].clone(),
            SearchType::Video,
        ),
    };
    Ok((which.title().to_string(), catalog(&items, kind)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryPlaylistKind {
    Custom,
    Subscribed,
    Protected,
}

fn library_playlist_kind(item: &Value, uid: u64) -> LibraryPlaylistKind {
    let owner = item["userId"]
        .as_u64()
        .or_else(|| item["creator"]["userId"].as_u64());
    match owner {
        Some(owner) if owner != uid => LibraryPlaylistKind::Subscribed,
        Some(_) if item["specialType"].as_u64() == Some(0) => LibraryPlaylistKind::Custom,
        // Keep the built-in Likes playlist and uncertain records out of the
        // destructive path; the spelling of the playlist name is not evidence.
        _ => LibraryPlaylistKind::Protected,
    }
}

pub struct LibraryPlaylists {
    pub section: Section,
    pub kinds: HashMap<u64, LibraryPlaylistKind>,
}

pub fn library_playlists(session: &Session) -> Result<LibraryPlaylists> {
    let client = client(Some(session));
    let mut tiles = Vec::new();
    let mut kinds = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    let take = 50;
    let mut offset = 0;
    loop {
        let params = Query::new()
            .param("uid", &session.user_id.to_string())
            .param("limit", &take.to_string())
            .param("offset", &offset.to_string());
        let payload = body(execute(client.user_playlist(&params))?)?;
        let items = payload["playlist"]
            .as_array()
            .ok_or_else(|| "网易云没有返回账号歌单，请重新登录。".to_owned())?;
        let previous = tiles.len();
        tiles.extend(items.iter().filter_map(|item| {
            let mut tile = covers::playlist_card(item)?;
            if !seen.insert(tile.id) {
                return None;
            }
            if let Some(count) = item["trackCount"].as_u64() {
                tile.caption = format!("{count} 首");
            }
            kinds.insert(tile.id, library_playlist_kind(item, session.user_id));
            Some(tile)
        }));
        if tiles.len() == previous || !payload["more"].as_bool().unwrap_or(false) {
            break;
        }
        offset += items.len();
    }
    Ok(LibraryPlaylists {
        section: Section {
            title: "我的歌单",
            columns: 5,
            tiles,
        },
        kinds,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn phone_login_preserves_security_challenges_instead_of_reporting_bad_parameters() {
        use super::*;

        for body in [
            serde_json::json!({"code": 8821, "message": "需要行为验证码验证"}),
            serde_json::json!({"code": 400, "msg": "登录需要安全验证"}),
        ] {
            let response = ApiResponse {
                status: 400,
                body,
                cookie: Vec::new(),
            };
            let message = check_login_response(response, false).unwrap_err();
            assert!(message.contains("安全验证"));
        }
    }

    #[test]
    #[ignore = "makes a live NetEase request with a non-dialable placeholder"]
    fn phone_login_reaches_netease_with_placeholder_credentials() {
        use super::*;

        let result = login(Login::PhonePassword(
            "00000000000".into(),
            "invalid-fixture".into(),
        ));
        let Err(message) = result else {
            panic!("a placeholder must not authenticate")
        };
        assert!(message.contains("账号或密码"), "{message}");
    }

    #[test]
    fn sms_and_password_rejections_are_reported_by_login_method() {
        use super::*;
        use std::future::ready;

        let payload = sms_login_payload("00000000000", "012345");
        assert_eq!(payload["captcha"], "012345");
        assert!(payload.get("password").is_none());

        let sdk_error = NcmError::Api {
            code: 501,
            msg: "Unknown error".into(),
        };
        assert!(
            login_request(ready(Err(sdk_error)), false)
                .unwrap_err()
                .contains("未找到此账号")
        );

        let rejected = ApiResponse {
            status: 200,
            body: serde_json::json!({"code": "502"}),
            cookie: Vec::new(),
        };
        assert!(
            login_request(ready(Ok(rejected.clone())), false)
                .unwrap_err()
                .contains("密码")
        );
        assert!(
            login_request(ready(Ok(rejected)), true)
                .unwrap_err()
                .contains("验证码")
        );
    }

    #[test]
    fn password_login_keeps_only_authentication_cookies_from_a_successful_response() {
        use super::*;
        use std::future::ready;

        let response = ApiResponse {
            status: 200,
            body: serde_json::json!({"code": "200", "profile": {"userId": 42, "nickname": "Fixture"}}),
            cookie: vec![
                "MUSIC_U=fixture; Path=/; Secure".into(),
                "__csrf=fixture; Path=/".into(),
                "other=unused; Path=/".into(),
            ],
        };
        let session = finish_login(login_request(ready(Ok(response)), false).unwrap()).unwrap();
        assert_eq!(session.user_id, 42);
        assert_eq!(session.cookie, "MUSIC_U=fixture; __csrf=fixture");
    }
    use super::*;
    use serde_json::json;

    #[test]
    fn library_delete_only_offered_for_confirmed_custom_lists() {
        let cases = [
            (
                json!({"userId":7, "specialType":0}),
                LibraryPlaylistKind::Custom,
            ),
            (
                json!({"userId":7, "specialType":5}),
                LibraryPlaylistKind::Protected,
            ),
            (json!({"userId":7}), LibraryPlaylistKind::Protected),
            (
                json!({"creator":{"userId":9}, "specialType":0}),
                LibraryPlaylistKind::Subscribed,
            ),
            (json!({"specialType":0}), LibraryPlaylistKind::Protected),
        ];
        for (record, expected) in cases {
            assert_eq!(library_playlist_kind(&record, 7), expected);
        }
    }

    #[test]
    fn playlist_first_page_keeps_server_order_and_defers_missing_ids() {
        let page = playlist_page(
            &json!({
                "trackIds": [{"id": 2}, {"id": 1}, {"id": 3}, {"id": 4}],
                "tracks": [{"id": 4, "name":"four"}, {"id": 1, "name":"one"}, {"id": 2, "name":"two"}]
            }),
            "test",
        );
        assert_eq!(
            page.tracks
                .iter()
                .map(|track| track.name.as_str())
                .collect::<Vec<_>>(),
            ["two", "one"]
        );
        assert_eq!(page.remaining_ids, [3, 4]);
        assert_eq!(page.total, 4);
    }

    #[test]
    fn cloud_likes_distinguish_an_empty_list_from_an_invalid_response() {
        assert_eq!(
            parse_liked_ids(&json!({"ids":[1, "2", 1]})).unwrap(),
            HashSet::from([1, 2])
        );
        assert!(parse_liked_ids(&json!({"ids":[]})).unwrap().is_empty());
        assert!(parse_liked_ids(&json!({"code": 200})).is_err());
    }

    #[test]
    fn account_source_rejects_trial_and_unrelated_hosts() {
        let url = "https://m7.music.126.net/song.mp3";
        assert_eq!(
            parse_stream(json!({"data":[{"url":url,"freeTrialInfo":null}]})),
            Some(url.into())
        );
        assert_eq!(
            parse_stream(json!({"data":[{"url":url,"freeTrialInfo":{"start":10,"end":45}}]})),
            None
        );
        assert_eq!(
            parse_stream(
                json!({"data":[{"url":"https://example.org/song.mp3","freeTrialInfo":null}]})
            ),
            None
        );
    }
}

pub fn open_collection(
    origin: &Origin,
    name: &str,
    session: Option<&Session>,
) -> Result<music::Collection> {
    let client = client(session);
    let collection = match *origin {
        Origin::Playlist(id) => {
            let response = execute(client.request(
                "/api/v6/playlist/detail",
                serde_json::json!({"id": id.to_string(), "n": FIRST_PLAYLIST_PAGE, "s": 0}),
                Default::default(),
            ))
            .and_then(body);
            let payload = match response {
                Ok(payload) if payload["playlist"].is_object() => payload,
                _ if session.is_none() => return music::public_playlist(id),
                _ => body(execute(client.playlist_detail(&id_query(id)))?)?,
            };
            let detail = &payload["playlist"];
            if !detail.is_object() {
                return Err("网易云没有返回歌单详情。".into());
            }
            let mut collection = playlist_page(detail, name);
            if collection.tracks.is_empty() && !collection.remaining_ids.is_empty() {
                let count = collection.remaining_ids.len().min(FIRST_PLAYLIST_PAGE);
                collection.tracks = collection_tracks(&collection.remaining_ids[..count], session)?;
                collection.remaining_ids.drain(..count);
            }
            collection
        }
        Origin::Album(id) => {
            let result = body(execute(client.album(&id_query(id)))?)?;
            music::Collection::from_payload(
                &result["album"],
                name,
                music::track_list(&result["songs"]),
            )
        }
        Origin::Artist(id) => {
            let result = body(execute(client.artists(&id_query(id)))?)?;
            music::Collection::from_payload(
                &result["artist"],
                name,
                music::track_list(&result["hotSongs"]),
            )
        }
        _ => return Err("请选择歌单、专辑或歌手。".into()),
    };
    Ok(collection)
}

const FIRST_PLAYLIST_PAGE: usize = 48;
pub const PLAYLIST_BATCH: usize = 100;

fn playlist_page(detail: &Value, title: &str) -> music::Collection {
    let inline = music::track_list(&detail["tracks"]);
    let ids = detail["trackIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["id"].as_u64().or_else(|| entry.as_u64()))
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return music::Collection::from_payload(detail, title, inline);
    }
    let by_id = tracks_by_id(inline);
    let tracks = ids
        .iter()
        .take(FIRST_PLAYLIST_PAGE)
        .map_while(|id| by_id.get(id).cloned())
        .collect::<Vec<_>>();
    let shown = tracks.len();
    let mut collection = music::Collection::from_payload(detail, title, tracks);
    collection.total = ids.len();
    collection.remaining_ids = ids[shown..].to_vec();
    collection
}

fn tracks_by_id(tracks: Vec<Track>) -> HashMap<u64, Track> {
    tracks
        .into_iter()
        .filter_map(|track| match track.origin {
            Origin::NetEase(id) => Some((id, track)),
            _ => None,
        })
        .collect()
}

pub fn collection_tracks(ids: &[u64], session: Option<&Session>) -> Result<Vec<Track>> {
    let serialized = ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
    let payload = body(execute(
        client(session).song_detail(&Query::new().param("ids", &serialized)),
    )?)?;
    let songs = payload["songs"]
        .as_array()
        .ok_or_else(|| "网易云没有返回这一批歌曲。".to_owned())?;
    let by_id = tracks_by_id(music::track_list(&Value::Array(songs.clone())));
    Ok(ids.iter().filter_map(|id| by_id.get(id).cloned()).collect())
}

fn parse_liked_ids(payload: &Value) -> Result<HashSet<u64>> {
    let ids = payload["ids"]
        .as_array()
        .ok_or_else(|| "网易云没有返回喜欢列表，请检查登录。".to_owned())?;
    Ok(ids
        .iter()
        .filter_map(|item| item.as_u64().or_else(|| item.as_str()?.parse().ok()))
        .collect())
}

pub fn liked_ids(session: &Session) -> Result<HashSet<u64>> {
    let params = Query::new().param("uid", &session.id().to_string());
    let payload = body(execute(client(Some(session)).likelist(&params))?)?;
    parse_liked_ids(&payload)
}

pub fn mv_url(id: u64, session: Option<&Session>) -> Result<String> {
    let payload = body(execute(
        client(session).mv_url(&id_query(id).param("r", "720")),
    )?)?;
    media_url(&payload["data"]["url"]).ok_or_else(|| "网易云未提供可播放的 MV。".into())
}

pub fn like(session: &Session, id: u64, enabled: bool) -> Result<()> {
    body(execute(client(Some(session)).like(
        &id_query(id).param("like", if enabled { "true" } else { "false" }),
    ))?)?;
    Ok(())
}

pub enum Edit {
    Create(String),
    Delete(u64),
    Follow(Origin, bool),
    Tracks { playlist: u64, song: u64, add: bool },
    CloudDelete(u64),
}

pub fn edit(session: &Session, edit: Edit) -> Result<()> {
    let client = client(Some(session));
    let response = match edit {
        Edit::Create(name) => execute(client.playlist_create(&Query::new().param("name", &name))),
        Edit::Delete(id) => execute(client.playlist_delete(&id_query(id))),
        Edit::Follow(origin, enable) => {
            let toggle = if enable { "1" } else { "0" };
            match origin {
                Origin::Playlist(id) => {
                    execute(client.playlist_subscribe(&id_query(id).param("t", toggle)))
                }
                Origin::Album(id) => execute(client.album_sub(&id_query(id).param("t", toggle))),
                Origin::Artist(id) => execute(client.artist_sub(&id_query(id).param("t", toggle))),
                Origin::Video(id) => execute(
                    client.mv_sub(
                        &id_query(id)
                            .param("mvid", &id.to_string())
                            .param("t", toggle),
                    ),
                ),
                _ => return Err("请选择歌单、专辑、歌手或 MV。".into()),
            }
        }
        Edit::Tracks {
            playlist,
            song,
            add,
        } => execute(
            client.playlist_tracks(
                &Query::new()
                    .param("op", if add { "add" } else { "del" })
                    .param("pid", &playlist.to_string())
                    .param("tracks", &song.to_string()),
            ),
        ),
        Edit::CloudDelete(id) => execute(client.user_cloud_del(&id_query(id))),
    }?;
    body(response)?;
    Ok(())
}

pub fn upload(session: &Session, path: &Path) -> Result<()> {
    upload_cloud(session, path, None).map(|_| ())
}

struct CloudMetadata<'a> {
    title: &'a str,
    artist: &'a str,
    album: &'a str,
}

fn upload_cloud(
    session: &Session,
    path: &Path,
    metadata_override: Option<CloudMetadata<'_>>,
) -> Result<Option<u64>> {
    use md5::{Digest, Md5};
    let mut audio = std::fs::File::open(path).map_err(|_| "无法读取要上传的音频。".to_owned())?;
    let size = audio
        .metadata()
        .map_err(|_| "无法读取音频大小。".to_owned())?
        .len();
    if size == 0 || size > 256 * 1024 * 1024 {
        return Err("请选择大小不超过 256 MiB 的音频文件。".into());
    }
    let filename = path
        .file_name()
        .ok_or_else(|| "音频文件名无效。".to_owned())?
        .to_string_lossy();
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let content_type = match ext.as_str() {
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "aac" => "audio/aac",
        "ogg" => "audio/ogg",
        "aif" | "aiff" => "audio/aiff",
        _ => return Err("此文件格式无法上传至云盘。".into()),
    };
    let mut hash = Md5::new();
    let mut block = [0u8; 32 * 1024];
    loop {
        let read = audio
            .read(&mut block)
            .map_err(|_| "无法读取音频。".to_owned())?;
        if read == 0 {
            break;
        }
        hash.update(&block[..read]);
    }
    audio.rewind().map_err(|_| "无法读取音频。".to_owned())?;
    let hash = format!("{:x}", hash.finalize());
    let client = client(Some(session));
    let check = body(execute(
        client.cloud_upload_check(
            &Query::new()
                .param("length", &size.to_string())
                .param("md5", &hash),
        ),
    )?)?;
    let incoming = body(execute(
        client.cloud_upload_token_alloc(
            &Query::new()
                .param("filename", &filename)
                .param("md5", &hash),
        ),
    )?)?;
    let metadata = &incoming["result"];
    let field = |object: &Value, key: &str| {
        object[key]
            .as_str()
            .map(str::to_owned)
            .or_else(|| object[key].as_u64().map(|value| value.to_string()))
            .ok_or_else(|| "网易云未返回完整的云盘上传信息。".to_owned())
    };
    let resource_id = field(metadata, "resourceId")?;
    if check["needUpload"].as_bool().unwrap_or(false) {
        let token = field(metadata, "token")?;
        let object = field(metadata, "objectKey")?;
        let bucket = "jd-musicrep-privatecloud-audio-public";
        let network = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(90))
            .redirects(0)
            .build();
        let response: Value = network
            .get("https://wanproxy.127.net/lbs")
            .query("version", "1.0")
            .query("bucketname", bucket)
            .call()
            .map_err(|_| "无法获取网易云文件服务器。".to_owned())?
            .into_json()
            .map_err(|_| "无法读取网易云文件服务器地址。".to_owned())?;
        let mut address = response["upload"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| url::Url::parse(entry.as_str()?).ok())
            .find(|address| {
                address
                    .host_str()
                    .is_some_and(|host| host.ends_with(".127.net") || host.ends_with(".126.net"))
            })
            .ok_or_else(|| "网易云未返回有效的文件服务器。".to_owned())?;
        address
            .set_scheme("https")
            .map_err(|_| "文件服务器地址无效。".to_owned())?;
        address
            .path_segments_mut()
            .map_err(|_| "上传路径无效。".to_owned())?
            .clear()
            .push(bucket)
            .push(&object);
        network
            .post(address.as_str())
            .query("offset", "0")
            .query("complete", "true")
            .query("version", "1.0")
            .set("X-NOS-Token", &token)
            .set("Content-MD5", &hash)
            .set("Content-Type", content_type)
            .set("Content-Length", &size.to_string())
            .send(audio)
            .map_err(|_| "网易云文件上传失败。".to_owned())?;
    }
    let verify_cloud_id = metadata_override.is_some();
    let imported_track = metadata_override
        .is_none()
        .then(|| music::import(vec![path.to_owned()]).into_iter().next())
        .flatten();
    let cloud_metadata = metadata_override.unwrap_or_else(|| CloudMetadata {
        title: imported_track
            .as_ref()
            .map_or(filename.as_ref(), |track| track.name.as_str()),
        artist: imported_track
            .as_ref()
            .map_or("未知艺术家", |track| track.artist.as_str()),
        album: imported_track
            .as_ref()
            .map_or("未知专辑", |track| track.album.as_str()),
    });
    let info = body(execute(
        client.cloud_upload_info(
            &Query::new()
                .param("md5", &hash)
                .param("songId", &field(&check, "songId")?)
                .param("filename", &filename)
                .param("resourceId", &resource_id)
                .param("song", cloud_metadata.title)
                .param("artist", cloud_metadata.artist)
                .param("album", cloud_metadata.album),
        ),
    )?)?;
    let cloud_id = field(&info, "songId")?;
    let published = body(execute(
        client.cloud_publish(&Query::new().param("songId", &cloud_id)),
    )?)?;
    if !verify_cloud_id {
        return Ok(None);
    }
    // The upload token resource ID and the preflight song ID are not playlist
    // targets. Confirm the published ID in the signed-in user's cloud library.
    let Some(candidate) = published_cloud_id(&published, &cloud_id) else {
        return Ok(None);
    };
    let detail = execute(client.user_cloud_detail(&id_query(candidate))).and_then(body);
    Ok(detail.ok().and_then(|payload| {
        verified_cloud_id(
            &payload,
            candidate,
            cloud_metadata.title,
            cloud_metadata.artist,
            cloud_metadata.album,
            &hash,
        )
    }))
}

fn positive_song_id(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|&id| id != 0)
}

fn published_cloud_id(payload: &Value, committed_id: &str) -> Option<u64> {
    // Newer replies can include the published private-cloud row explicitly.
    // Never take an ID from an embedded simpleSong, which may be a different
    // public-catalog song. Conflicting candidate IDs fail closed.
    let paths = [
        &payload["privateCloud"]["songId"],
        &payload["data"]["privateCloud"]["songId"],
        &payload["songId"],
    ];
    let mut candidates = paths.into_iter().filter_map(positive_song_id);
    if let Some(id) = candidates.next() {
        return candidates.all(|other| other == id).then_some(id);
    }
    committed_id.parse().ok().filter(|&id| id != 0)
}

fn verified_cloud_id(
    payload: &Value,
    candidate: u64,
    name: &str,
    artist: &str,
    album: &str,
    md5: &str,
) -> Option<u64> {
    let mut rows = payload["data"]
        .as_array()?
        .iter()
        .filter(|row| positive_song_id(&row["songId"]) == Some(candidate));
    let row = rows.next()?;
    if rows.next().is_some() {
        return None;
    }
    // Confirm the upload's display metadata on the cloud entry, not the
    // matched public recording. Where available, corroborate the file hash.
    let matches = |field: &str, expected: &str| {
        row[field]
            .as_str()
            .filter(|actual| !actual.trim().is_empty())
            .is_some_and(|actual| actual.trim() == expected.trim())
    };
    (matches("songName", name)
        && matches("artist", artist)
        && matches("album", album)
        && row["md5"]
            .as_str()
            .is_none_or(|actual| actual.eq_ignore_ascii_case(md5)))
    .then_some(candidate)
}

pub fn own_playlists(session: &Session) -> Result<Vec<(String, u64)>> {
    let client = client(Some(session));
    let query = Query::new()
        .param("uid", &session.user_id.to_string())
        .param("limit", "1000");
    let value = body(execute(client.user_playlist(&query))?)?;
    Ok(value["playlist"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            if item["userId"].as_u64() != Some(session.user_id)
                || item["specialType"].as_u64() == Some(5)
            {
                return None;
            }
            Some((item["name"].as_str()?.to_owned(), item["id"].as_u64()?))
        })
        .collect())
}

pub struct ArtistAlbumPage {
    pub cards: Vec<covers::Tile>,
    pub next_offset: Option<usize>,
}

pub fn artist_album_page(
    id: u64,
    offset: usize,
    session: Option<&Session>,
) -> Result<ArtistAlbumPage> {
    const PAGE: usize = 40;
    let params = id_query(id)
        .param("limit", &PAGE.to_string())
        .param("offset", &offset.to_string());
    let response = body(execute(client(session).artist_album(&params))?)?;
    let albums = response["hotAlbums"]
        .as_array()
        .ok_or_else(|| "网易云没有返回专辑列表。".to_owned())?;
    let more = response["more"].as_bool().unwrap_or(albums.len() >= PAGE);
    let cards = albums
        .iter()
        .filter_map(|album| {
            let mut card = covers::album_card(album)?;
            if let Some(time) = album["publishTime"]
                .as_i64()
                .filter(|&time| time > 0)
                .and_then(chrono::DateTime::from_timestamp_millis)
            {
                card.caption = time.format("%Y").to_string();
            }
            Some(card)
        })
        .collect();
    Ok(ArtistAlbumPage {
        cards,
        next_offset: (more && !albums.is_empty()).then_some(offset + albums.len()),
    })
}

pub fn artist_catalog(
    id: u64,
    videos: bool,
    session: Option<&Session>,
) -> Result<(String, Vec<Track>)> {
    let client = client(session);
    let params = id_query(id).param("limit", "100");
    if videos {
        let value = body(execute(client.artist_mv(&params))?)?;
        Ok(("歌手 MV".into(), catalog(&value["mvs"], SearchType::Video)))
    } else {
        let value = body(execute(client.artist_album(&params))?)?;
        Ok((
            "歌手专辑".into(),
            catalog(&value["hotAlbums"], SearchType::Album),
        ))
    }
}

pub fn played(session: &Session, id: u64, source: u64, elapsed: u64) {
    // Match the playback-history request used by YesPlayMusic, sending only tracks
    // that actually played and using wall-clock listen time rather than seek position.
    let query = id_query(id)
        .param("sourceid", &source.to_string())
        .param("time", &elapsed.to_string());
    let _ = execute(client(Some(session)).scrobble(&query));
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HomeFeed {
    Recommended,
    Artists,
    Albums,
    Charts,
}

impl HomeFeed {
    pub fn section(self) -> usize {
        match self {
            Self::Recommended => 1,
            Self::Artists => 3,
            Self::Albums => 4,
            Self::Charts => 5,
        }
    }
}

pub fn home(feed: HomeFeed, session: Option<&Session>) -> Result<Section> {
    let client = client(session);
    let query = Query::new().param("limit", "10");
    let (title, columns, tiles) = match feed {
        HomeFeed::Recommended => {
            let value = if session.is_some() {
                body(execute(client.recommend_resource(&query))?)
                    .map(|value| value["recommend"].clone())
            } else {
                Err(String::new())
            };
            let items = match value {
                Ok(value) if value.as_array().is_some_and(|items| !items.is_empty()) => value,
                _ => body(execute(client.personalized(&query))?)?["result"].clone(),
            };
            (
                "推荐歌单",
                5,
                items
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(covers::playlist_card)
                    .take(10)
                    .collect(),
            )
        }
        HomeFeed::Charts => {
            let value = body(execute(client.toplist(&query))?)?;
            let ids = [19723756, 180106, 60198, 3812895, 60131];
            let all: Vec<_> = value["list"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(covers::playlist_card)
                .collect();
            (
                "排行榜",
                5,
                ids.iter()
                    .filter_map(|id| all.iter().find(|item| item.id == *id).cloned())
                    .collect(),
            )
        }
        HomeFeed::Artists => {
            let value = body(execute(client.toplist_artist(&query))?)?;
            (
                "推荐艺人",
                6,
                value["list"]["artists"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(covers::artist_card)
                    .take(6)
                    .collect(),
            )
        }
        HomeFeed::Albums => {
            let value = body(execute(client.album_new(&query))?)?;
            (
                "新专速递",
                5,
                value["albums"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(covers::album_card)
                    .take(10)
                    .collect(),
            )
        }
    };
    Ok(Section {
        title,
        columns,
        tiles,
    })
}
