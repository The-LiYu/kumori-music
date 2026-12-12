use lofty::{file::TaggedFileExt, prelude::*, probe::Probe};
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{Decoder, OutputStream, OutputStreamBuilder, Sink, Source};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufReader, Read, Seek, SeekFrom, Write},
    os::windows::fs::FileExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use url::Url;

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Origin {
    Local(PathBuf),
    NetEase(u64),
    Playlist(u64),
    Album(u64),
    Artist(u64),
    Video(u64),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArtistCredit {
    pub name: String,
    pub id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Track {
    pub origin: Origin,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub milliseconds: u64,
    #[serde(default)]
    pub art: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artists: Vec<ArtistCredit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_id: Option<u64>,
}

pub struct Collection {
    pub title: String,
    pub creator: String,
    pub description: String,
    pub art: Option<String>,
    pub updated: String,
    pub tracks: Vec<Track>,
    pub total: usize,
    pub remaining_ids: Vec<u64>,
}

impl Collection {
    pub fn from_payload(detail: &serde_json::Value, name: &str, tracks: Vec<Track>) -> Self {
        let string = |value: &serde_json::Value| value.as_str().unwrap_or("").to_owned();
        let artist = detail["artists"].as_array().map(|artists| {
            artists
                .iter()
                .filter_map(|artist| artist["name"].as_str())
                .collect::<Vec<_>>()
                .join(", ")
        });
        Self {
            title: detail["name"].as_str().unwrap_or(name).to_owned(),
            creator: detail["creator"]["nickname"]
                .as_str()
                .map(|name| format!("Playlist by {name}"))
                .or(artist)
                .unwrap_or_else(|| string(&detail["artist"]["name"])),
            description: string(&detail["description"]),
            art: detail["coverImgUrl"]
                .as_str()
                .or_else(|| detail["picUrl"].as_str())
                .map(str::to_owned),
            updated: detail["updateTime"]
                .as_i64()
                .or_else(|| detail["publishTime"].as_i64())
                .and_then(chrono::DateTime::from_timestamp_millis)
                .map_or_else(String::new, |time| {
                    time.with_timezone(&chrono::Local)
                        .format("%Y年%m月%d日")
                        .to_string()
                }),
            total: tracks.len(),
            tracks,
            remaining_ids: Vec::new(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub local: Vec<Track>,
    pub favorites: Vec<Track>,
    pub volume: i32,
    pub preferences: Preferences,
    pub playback: Option<SavedPlayback>,
}

#[derive(Serialize, Deserialize)]
pub struct SavedPlayback {
    pub tracks: Vec<Track>,
    pub index: usize,
    pub source_id: u64,
    #[serde(default)]
    pub collection: Option<(Origin, String)>,
    pub position_ms: u64,
    pub shuffle: bool,
    pub mode: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Appearance {
    Auto,
    Light,
    #[default]
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Accent {
    #[default]
    Mint,
    Sunset,
    Ocean,
    Forest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Quality {
    Standard,
    #[default]
    High,
    Lossless,
}

impl Quality {
    pub fn network(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::High => "exhigh",
            Self::Lossless => "lossless",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shortcut {
    pub modifiers: u32,
    pub key: u32,
}

pub const SHORTCUTS: [Shortcut; 7] = [
    Shortcut {
        modifiers: 2,
        key: b'P' as u32,
    },
    Shortcut {
        modifiers: 2,
        key: 0x27,
    },
    Shortcut {
        modifiers: 2,
        key: 0x25,
    },
    Shortcut {
        modifiers: 2,
        key: 0x26,
    },
    Shortcut {
        modifiers: 2,
        key: 0x28,
    },
    Shortcut {
        modifiers: 2,
        key: b'L' as u32,
    },
    Shortcut {
        modifiers: 2,
        key: b'M' as u32,
    },
];

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub appearance: Appearance,
    pub accent: Accent,
    pub quality: Quality,
    pub translation: bool,
    pub lyric_reading: LyricReading,
    pub other_lyric_reading: Option<bool>,
    pub global_shortcuts: bool,
    pub close_to_tray: bool,
    pub local_keys: [Shortcut; 7],
    pub global_keys: [Shortcut; 7],
    pub cache_mib: u32,
    pub output_device: Option<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            appearance: Appearance::default(),
            accent: Accent::default(),
            quality: Quality::default(),
            translation: true,
            lyric_reading: LyricReading::default(),
            other_lyric_reading: None,
            global_shortcuts: false,
            close_to_tray: true,
            local_keys: SHORTCUTS,
            global_keys: SHORTCUTS.map(|key| Shortcut {
                modifiers: key.modifiers | 1,
                ..key
            }),
            cache_mib: 512,
            output_device: None,
        }
    }
}

impl Preferences {
    pub fn show_other_lyric_reading(&self) -> bool {
        self.other_lyric_reading
            .unwrap_or(self.lyric_reading != LyricReading::Off)
    }
}

impl Default for Library {
    fn default() -> Self {
        Self {
            local: Vec::new(),
            favorites: Vec::new(),
            volume: 75,
            preferences: Preferences::default(),
            playback: None,
        }
    }
}

pub fn data_path() -> PathBuf {
    let folder = std::env::var_os("QINGYIN_DATA_DIR").unwrap_or_else(|| {
        std::env::var_os("LOCALAPPDATA")
            .map_or_else(std::env::temp_dir, |root| {
                PathBuf::from(root).join("Qingyin")
            })
            .into_os_string()
    });
    PathBuf::from(folder).join("library.json")
}

pub fn save(path: &Path, library: &Library) -> std::io::Result<()> {
    let folder = path.parent().expect("library path has a parent");
    fs::create_dir_all(folder)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    serde_json::to_writer(file.as_file_mut(), library)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

const EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "m4a", "mp4", "aac", "ogg", "aif", "aiff",
];

pub fn import(inputs: Vec<PathBuf>) -> Vec<Track> {
    let mut pending = inputs;
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            if let Ok(folder) = fs::read_dir(path) {
                pending.extend(folder.flatten().filter_map(|entry| {
                    let kind = entry.file_type().ok()?;
                    use std::os::windows::fs::MetadataExt;
                    const REPARSE_POINT: u32 = 0x400;
                    let linked = entry.metadata().ok()?.file_attributes() & REPARSE_POINT != 0;
                    (!linked && (kind.is_dir() || kind.is_file())).then(|| entry.path())
                }));
            }
            continue;
        }
        let supported = path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|ext| {
                EXTENSIONS
                    .iter()
                    .any(|format| ext.eq_ignore_ascii_case(format))
            });
        if !supported || !path.is_file() {
            continue;
        }
        let path = path.canonicalize().unwrap_or(path);
        if seen.insert(path.clone()) {
            result.push(read_track(path));
        }
    }
    result.sort_by_cached_key(|track| track.name.to_lowercase());
    result
}

fn read_track(path: PathBuf) -> Track {
    let tagged = Probe::open(&path)
        .and_then(|p| {
            p.options(lofty::config::ParseOptions::new().read_cover_art(false))
                .read()
        })
        .ok();
    let tag = tagged
        .as_ref()
        .and_then(|file| file.primary_tag().or_else(|| file.first_tag()));
    Track {
        name: tag
            .and_then(|tag| tag.title())
            .filter(|s| !s.is_empty())
            .map(|s| s.into_owned())
            .unwrap_or_else(|| {
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            }),
        artist: tag
            .and_then(|tag| tag.artist())
            .map(|s| s.into_owned())
            .unwrap_or_default(),
        album: tag
            .and_then(|tag| tag.album())
            .map(|s| s.into_owned())
            .unwrap_or_default(),
        milliseconds: tagged
            .as_ref()
            .map_or(0, |f| f.properties().duration().as_millis() as u64),
        origin: Origin::Local(path),
        art: None,
        artists: Vec::new(),
        album_id: None,
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricReading {
    Off,
    #[default]
    #[serde(alias = "Original")]
    Romaji,
    Kana,
}

#[path = "music/lyric_reading.rs"]
mod lyric_reading;

#[derive(Clone)]
pub struct LyricReadingSpan {
    pub text: String,
    pub romaji: String,
    pub kana: String,
}

#[derive(Clone)]
pub struct LyricLine {
    pub milliseconds: u64,
    pub text: String,
    pub translation: String,
    pub reading: String,
    pub kana: String,
    pub japanese: bool,
    pub spans: Vec<LyricReadingSpan>,
}

pub fn local_lyrics(path: &Path) -> Vec<LyricLine> {
    let Ok(file) = File::open(path.with_extension("lrc")) else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    if file.take(512 * 1024).read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    if bytes.starts_with(&[0xff, 0xfe]) {
        let wide: Vec<_> = bytes[2..]
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        return parse_lyrics(&String::from_utf16_lossy(&wide), "", "");
    }
    parse_lyrics(&String::from_utf8_lossy(&bytes), "", "")
}

fn timed_lines(text: &str) -> Vec<(u64, String)> {
    let offset = text
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("[offset:")?
                .strip_suffix(']')?
                .trim()
                .parse::<i64>()
                .ok()
        })
        .unwrap_or(0);
    let mut output = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let mut times = Vec::new();
        let mut content = line.trim();
        while let Some((stamp, rest)) = content.strip_prefix('[').and_then(|s| s.split_once(']')) {
            let Some((minutes, seconds)) = stamp.split_once(':') else {
                break;
            };
            let Ok(minutes) = minutes.parse::<u32>() else {
                break;
            };
            let Ok(seconds) = seconds.parse::<f64>() else {
                break;
            };
            if !(0.0..60.0).contains(&seconds) {
                break;
            }
            let ms = (i64::from(minutes) * 60_000 + (seconds * 1000.0).round() as i64)
                .saturating_add(offset)
                .max(0) as u64;
            times.push(ms);
            content = rest;
        }
        output.extend(
            times
                .into_iter()
                .map(|time| (time, content.trim().to_owned())),
        );
    }
    output.sort_by_key(|line| line.0);
    output
}

fn kana_reading(text: &str, reading: &str) -> String {
    use wana_kana::ConvertJapanese;

    if reading.is_empty() {
        return String::new();
    }
    let original_words = text.split(|c: char| !c.is_ascii_alphabetic());
    let mut result = String::new();
    for word in reading.split_whitespace() {
        let hiragana = word.to_hiragana();
        if hiragana
            .chars()
            .all(|c| matches!(c, '\u{3041}'..='\u{3096}' | '\u{30fc}'))
            && !original_words
                .clone()
                .any(|original| original.eq_ignore_ascii_case(word))
        {
            if result
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphabetic)
            {
                result.push(' ');
            }
            result.push_str(&hiragana);
        } else {
            if !result.is_empty() {
                result.push(' ');
            }
            result.push_str(word);
        }
    }
    result
}

pub fn parse_lyrics(text: &str, translated: &str, readings: &str) -> Vec<LyricLine> {
    let read_at: std::collections::HashMap<_, _> = timed_lines(readings).into_iter().collect();
    let source = timed_lines(text);
    let japanese = source.iter().any(|(_, text)| {
        text.chars()
            .any(|c| matches!(c, '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30fa}'))
    });
    let translations: std::collections::HashMap<_, _> =
        timed_lines(translated).into_iter().collect();
    source
        .into_iter()
        .map(|(milliseconds, text)| {
            let reading = read_at
                .get(&milliseconds)
                .filter(|value| *value != &text)
                .cloned()
                .unwrap_or_default();
            let kana = if japanese {
                kana_reading(&text, &reading)
            } else {
                String::new()
            };
            let spans =
                if japanese && !kana.is_empty() && !text.contains(':') && !text.contains('：') {
                    lyric_reading::align(&text, &reading)
                } else {
                    Vec::new()
                };
            LyricLine {
                milliseconds,
                text,
                translation: translations.get(&milliseconds).cloned().unwrap_or_default(),
                reading,
                kana,
                japanese,
                spans,
            }
        })
        .collect()
}

const NETEASE: &str = "https://music.163.com";

fn agent() -> &'static ureq::Agent {
    static HTTP: OnceLock<ureq::Agent> = OnceLock::new();
    HTTP.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(22))
            .redirects(6)
            .build()
    })
}

fn json(request: ureq::Request) -> Result<serde_json::Value> {
    let response = request
        .set("Accept", "application/json")
        .call()
        .map_err(|_| "无法连接网易云，请稍后重试。".to_owned())?;
    let payload: serde_json::Value =
        serde_json::from_reader(response.into_reader().take(6 * 1024 * 1024))
            .map_err(|_| "网易云返回了无法读取的数据。".to_owned())?;
    if payload["code"].as_i64() != Some(200) {
        return Err("网易云暂时无法提供此内容。".into());
    }
    Ok(payload)
}

fn opt_str(value: &serde_json::Value) -> &str {
    value.as_str().unwrap_or_default()
}

pub fn track_list(items: &serde_json::Value) -> Vec<Track> {
    items
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let id = item["id"].as_u64()?;
            let name = item["name"].as_str()?.to_owned();
            let artists = item["ar"]
                .as_array()
                .or_else(|| item["artists"].as_array())
                .into_iter()
                .flatten()
                .filter_map(|artist| {
                    Some(ArtistCredit {
                        name: artist["name"].as_str()?.into(),
                        id: artist["id"].as_u64().filter(|&id| id != 0),
                    })
                })
                .collect::<Vec<_>>();
            let artist = artists
                .iter()
                .map(|artist| artist.name.as_str())
                .collect::<Vec<_>>()
                .join(" / ");
            let album_id = item["al"]["id"]
                .as_u64()
                .or_else(|| item["album"]["id"].as_u64())
                .filter(|&id| id != 0);
            Some(Track {
                origin: Origin::NetEase(id),
                name,
                artist,
                artists,
                album_id,
                album: item["album"]["name"]
                    .as_str()
                    .or_else(|| item["al"]["name"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                milliseconds: item["duration"]
                    .as_u64()
                    .or_else(|| item["dt"].as_u64())
                    .unwrap_or_default(),
                art: item["al"]["picUrl"]
                    .as_str()
                    .or_else(|| item["album"]["picUrl"].as_str())
                    .map(str::to_owned),
            })
        })
        .collect()
}

pub fn public_playlist(id: u64) -> Result<Collection> {
    let payload = json(
        agent()
            .get(&format!("{NETEASE}/api/playlist/detail"))
            .query("id", &id.to_string()),
    )?;
    let detail = &payload["result"];
    if detail.is_null() {
        return Err("网易云未返回歌单详情。".into());
    }
    Ok(Collection::from_payload(
        detail,
        "公开歌单",
        track_list(&detail["tracks"]),
    ))
}

pub fn search(query: &str) -> Result<(String, Vec<Track>)> {
    let http = agent();
    let payload = json(
        http.get(&format!("{NETEASE}/api/search/get/web"))
            .query("type", "1")
            .query("limit", "60")
            .query("s", query),
    )?;
    Ok(("搜索结果".into(), track_list(&payload["result"]["songs"])))
}

pub fn playlist_id(value: &str) -> Option<u64> {
    let url = Url::parse(value).ok()?;
    if !matches!(url.host_str(), Some("music.163.com" | "y.music.163.com")) {
        return None;
    }
    let path_and_query = url
        .fragment()
        .unwrap_or_else(|| &url[url::Position::BeforePath..]);
    let path = path_and_query.split_once('?')?.0;
    if !path.trim_end_matches('/').ends_with("/playlist") {
        return None;
    }
    url::form_urlencoded::parse(path_and_query.split_once('?')?.1.as_bytes())
        .find_map(|(key, id)| (key == "id").then(|| id.parse().ok()).flatten())
}

pub fn online_lyrics(id: u64) -> Vec<LyricLine> {
    const KEEP: usize = 256;
    static CACHE: OnceLock<Mutex<HashMap<u64, Vec<LyricLine>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(cache) = cache.lock()
        && let Some(lines) = cache.get(&id)
    {
        return lines.clone();
    }
    let lines = json(
        agent()
            .get(&format!("{NETEASE}/api/song/lyric"))
            .query("id", &id.to_string())
            .query("lv", "1")
            .query("tv", "1")
            .query("rv", "1"),
    )
    .map(|payload| {
        parse_lyrics(
            opt_str(&payload["lrc"]["lyric"]),
            opt_str(&payload["tlyric"]["lyric"]),
            opt_str(&payload["romalrc"]["lyric"]),
        )
    })
    .unwrap_or_default();
    if !lines.is_empty()
        && let Ok(mut cache) = cache.lock()
    {
        if cache.len() >= KEEP {
            cache.clear();
        }
        cache.insert(id, lines.clone());
    }
    lines
}

#[derive(Debug)]
pub enum AudioError {
    Unavailable,
    Other(String),
}

impl From<&str> for AudioError {
    fn from(message: &str) -> Self {
        Self::Other(message.into())
    }
}

const AUDIO_LIMIT: u64 = 96 * 1024 * 1024;
const STREAM_HEAD: u64 = 192 * 1024;

pub enum Audio {
    Ready(File),
    Live(Live),
}

impl Audio {
    pub fn ready(file: File) -> Self {
        Self::Ready(file)
    }

    fn fresh(&self) -> std::io::Result<Self> {
        Ok(match self {
            Self::Ready(file) => {
                let mut handle = file.try_clone()?;
                handle.seek(SeekFrom::Start(0))?;
                Self::Ready(handle)
            }
            Self::Live(live) => Self::Live(live.fresh()),
        })
    }

    fn buffering(&self) -> bool {
        matches!(self, Self::Live(live) if !live.complete())
    }

    pub fn remember(&mut self, keep: &Keep) {
        if let Self::Ready(file) = self {
            if file.rewind().is_ok() {
                let _ = keep.cache.put(file, keep.user, keep.song, keep.quality);
            }
        }
    }
}

impl Read for Audio {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Ready(file) => file.read(buffer),
            Self::Live(live) => live.read(buffer),
        }
    }
}

impl Seek for Audio {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        match self {
            Self::Ready(file) => file.seek(from),
            Self::Live(live) => live.seek(from),
        }
    }
}

struct LiveInner {
    len: u64,
    done: bool,
    failed: bool,
}

struct LiveState {
    inner: Mutex<LiveInner>,
    ready: Condvar,
}

impl LiveState {
    fn lock(&self) -> std::sync::MutexGuard<'_, LiveInner> {
        self.inner.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn snapshot(&self) -> (u64, bool, bool) {
        let inner = self.lock();
        (inner.len, inner.done, inner.failed)
    }

    fn grow(&self, len: u64) {
        self.lock().len = len;
        self.ready.notify_all();
    }

    fn finish(&self) {
        self.lock().done = true;
        self.ready.notify_all();
    }

    fn fail(&self) {
        self.lock().failed = true;
        self.ready.notify_all();
    }
}

pub struct Live {
    file: Arc<File>,
    state: Arc<LiveState>,
    pos: u64,
    total: Option<u64>,
}

impl Live {
    fn fresh(&self) -> Self {
        Self {
            file: Arc::clone(&self.file),
            state: Arc::clone(&self.state),
            pos: 0,
            total: self.total,
        }
    }

    fn complete(&self) -> bool {
        let (_, done, failed) = self.state.snapshot();
        done || failed
    }

    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        loop {
            let (len, done, failed) = self.state.snapshot();
            if self.pos < len {
                let want = (len - self.pos).min(buffer.len() as u64) as usize;
                let count = self.file.seek_read(&mut buffer[..want], self.pos)?;
                if count == 0 {
                    return Ok(0);
                }
                self.pos += count as u64;
                return Ok(count);
            }
            if failed {
                return Err(std::io::Error::other("音频下载中断。"));
            }
            if done {
                return Ok(0);
            }
            let guard = self.state.lock();
            let _ = self
                .state
                .ready
                .wait_timeout(guard, Duration::from_millis(200));
        }
    }

    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        let target = match from {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::Current(offset) => self.pos as i64 + offset,
            SeekFrom::End(offset) => match self.total {
                Some(total) => total as i64 + offset,
                None => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "音频长度未知。",
                    ));
                }
            },
        };
        self.pos = target.max(0) as u64;
        Ok(self.pos)
    }
}

fn request_audio(
    track: &Track,
    direct: Option<&str>,
) -> std::result::Result<ureq::Response, AudioError> {
    let id = match &track.origin {
        Origin::NetEase(id) => id,
        _ => return Err("请选择可播放的歌曲。".into()),
    };
    let http = agent();
    let request = if let Some(direct) = direct {
        http.get(direct)
    } else {
        http.get(&format!("{NETEASE}/song/media/outer/url"))
            .query("id", &format!("{id}.mp3"))
    };
    let response = match request.call() {
        Ok(response) => response,
        Err(ureq::Error::Status(401 | 403 | 404 | 451, _)) => return Err(AudioError::Unavailable),
        Err(_) => return Err("无法获取音频，请检查网络。".into()),
    };
    let media_type = response.content_type().to_ascii_lowercase();
    if !media_type.starts_with("audio/")
        && !matches!(
            media_type.as_str(),
            "application/octet-stream" | "video/mp4"
        )
    {
        return Err(AudioError::Unavailable);
    }
    Ok(response)
}

pub fn open_track(
    track: &Track,
    cancelled: &AtomicBool,
    direct: Option<&str>,
) -> std::result::Result<Audio, AudioError> {
    if let Origin::Local(path) = &track.origin {
        return File::open(path)
            .map(Audio::ready)
            .map_err(|_| "无法打开文件，文件可能已移动。".into());
    }
    if cancelled.load(Ordering::Relaxed) {
        return Err("已取消播放。".into());
    }
    let response = request_audio(track, direct)?;
    let mut received = 0;
    let mut reader = response.into_reader();
    let mut file = tempfile::tempfile().map_err(|_| "无法创建临时音频文件。")?;
    let mut chunk = [0; 32 * 1024];
    while !cancelled.load(Ordering::Relaxed) {
        let count = reader.read(&mut chunk).map_err(|_| "音频下载中断。")?;
        if count == 0 {
            if received == 0 {
                return Err(AudioError::Unavailable);
            }
            file.rewind().map_err(|_| "无法读取临时音频。")?;
            return Ok(Audio::ready(file));
        }
        received += count as u64;
        if received > AUDIO_LIMIT {
            return Err("在线音频超过了 96 MB 的单曲缓存上限。".into());
        }
        file.write_all(&chunk[..count])
            .map_err(|_| "无法写入临时音频。")?;
    }
    Err("已取消播放。".into())
}

#[derive(Clone)]
pub struct Keep {
    pub cache: Cache,
    pub user: u64,
    pub song: u64,
    pub quality: Quality,
}

pub fn stream_track(
    track: &Track,
    cancelled: &Arc<AtomicBool>,
    direct: Option<&str>,
    keep: Option<Keep>,
) -> std::result::Result<Audio, AudioError> {
    if cancelled.load(Ordering::Relaxed) {
        return Err("已取消播放。".into());
    }
    let response = request_audio(track, direct)?;
    let total = response
        .header("Content-Length")
        .and_then(|value| value.trim().parse::<u64>().ok());
    if total.is_some_and(|len| len > AUDIO_LIMIT) {
        return Err("在线音频超过了 96 MB 的单曲缓存上限。".into());
    }
    let write = tempfile::tempfile().map_err(|_| "无法创建临时音频文件。")?;
    let read = Arc::new(write.try_clone().map_err(|_| "无法创建临时音频文件。")?);
    let state = Arc::new(LiveState {
        inner: Mutex::new(LiveInner {
            len: 0,
            done: false,
            failed: false,
        }),
        ready: Condvar::new(),
    });
    {
        let state = Arc::clone(&state);
        let cancelled = Arc::clone(cancelled);
        thread::spawn(move || {
            let mut reader = response.into_reader();
            let mut chunk = vec![0; 32 * 1024];
            let mut offset = 0;
            loop {
                if cancelled.load(Ordering::Relaxed) {
                    state.fail();
                    return;
                }
                match reader.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(count) => {
                        if offset + count as u64 > AUDIO_LIMIT
                            || write.seek_write(&chunk[..count], offset).is_err()
                        {
                            state.fail();
                            return;
                        }
                        offset += count as u64;
                        state.grow(offset);
                    }
                    Err(_) => {
                        state.fail();
                        return;
                    }
                }
            }
            if offset == 0 {
                state.fail();
                return;
            }
            state.finish();
            if let Some(keep) = keep {
                let mut handle = write;
                if handle.rewind().is_ok() {
                    let _ = keep.cache.put(&mut handle, keep.user, keep.song, keep.quality);
                }
            }
        });
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (len, done, failed) = state.snapshot();
        if failed {
            return Err("音频下载中断。".into());
        }
        if len >= total.unwrap_or(STREAM_HEAD).min(STREAM_HEAD) || done {
            break;
        }
        if cancelled.load(Ordering::Relaxed) {
            return Err("已取消播放。".into());
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    if state.snapshot().0 == 0 {
        return Err(AudioError::Unavailable);
    }
    Ok(Audio::Live(Live {
        file: read,
        state,
        pos: 0,
        total,
    }))
}

static CACHE_LOCK: Mutex<()> = Mutex::new(());

pub struct Cache {
    folder: PathBuf,
    limit: u64,
}

impl Clone for Cache {
    fn clone(&self) -> Self {
        Self {
            folder: self.folder.clone(),
            limit: self.limit,
        }
    }
}

impl Cache {
    pub fn new(library: &Path, mib: u32) -> Self {
        Self {
            folder: library.with_file_name("audio-cache"),
            limit: u64::from(mib.min(8192)) * 1_048_576,
        }
    }

    fn filename(&self, user: u64, song: u64, quality: Quality) -> PathBuf {
        self.folder
            .join(format!("{user}-{song}-{}.audio", quality.network()))
    }

    pub fn open(&self, user: u64, song: u64, quality: Quality) -> Option<File> {
        if self.limit == 0 {
            return None;
        }
        let _lock = CACHE_LOCK.lock().ok()?;
        let file = File::open(self.filename(user, song, quality)).ok()?;
        let _ = file.set_times(fs::FileTimes::new().set_modified(std::time::SystemTime::now()));
        Some(file)
    }

    pub fn put(
        &self,
        input: &mut File,
        user: u64,
        song: u64,
        quality: Quality,
    ) -> std::io::Result<()> {
        let length = input.metadata()?.len();
        if self.limit == 0 || length > self.limit {
            return Ok(());
        }
        let _lock = CACHE_LOCK.lock().expect("cache lock");
        fs::create_dir_all(&self.folder)?;
        let mut output = tempfile::NamedTempFile::new_in(&self.folder)?;
        let copied = std::io::copy(input, &mut output);
        input.rewind()?;
        copied?;
        output.persist(self.filename(user, song, quality))?;
        self.trim_locked(self.limit)?;
        Ok(())
    }

    pub fn trim(&self, clear: bool) -> std::io::Result<()> {
        let _lock = CACHE_LOCK.lock().expect("cache lock");
        self.trim_locked(if clear { 0 } else { self.limit })
    }

    fn trim_locked(&self, limit: u64) -> std::io::Result<()> {
        let folders = match fs::read_dir(&self.folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut assets: Vec<_> = folders
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                let metadata = entry.metadata().ok()?;
                let kind = entry.file_type().ok()?;
                if !kind.is_file()
                    || path.extension().and_then(|extension| extension.to_str()) != Some("audio")
                {
                    return None;
                }
                Some((metadata.modified().ok(), metadata.len(), path))
            })
            .collect();
        assets.sort_by_key(|(modified, _, _)| *modified);
        let mut bytes: u64 = assets.iter().map(|(_, length, _)| *length).sum();
        for (_, length, path) in assets {
            if bytes <= limit {
                break;
            }
            fs::remove_file(path)?;
            bytes -= length;
        }
        Ok(())
    }
}

struct Active {
    sink: Sink,
    _stream: OutputStream,
    base: Duration,
    paused: bool,
}

pub struct Player {
    audio: Audio,
    active: Option<Active>,
    pub duration: Duration,
    position: Duration,
    volume: i32,
    device: Option<String>,
}

pub fn output_devices() -> Vec<String> {
    rodio::cpal::default_host()
        .output_devices()
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|device| device.name().ok())
        .collect()
}

impl Player {
    pub fn open(
        audio: Audio,
        duration_hint: u64,
        volume: i32,
        position: u64,
        device: Option<String>,
    ) -> Result<Self> {
        let mut player = Self {
            audio,
            active: None,
            duration: Duration::from_millis(duration_hint),
            position: Duration::from_millis(position),
            volume,
            device,
        };
        player.resume()?;
        Ok(player)
    }

    fn decoder(&mut self) -> Result<Decoder<BufReader<Audio>>> {
        self.audio
            .fresh()
            .map(BufReader::new)
            .map_err(|_| "无法读取音频文件。".to_owned())
            .and_then(|audio| {
                Decoder::try_from(audio).map_err(|error| format!("无法解码此文件（{error}）。"))
            })
    }

    pub fn resume(&mut self) -> Result<()> {
        if let Some(active) = self.active.as_mut() {
            if active.paused {
                active.sink.play();
                active.paused = false;
            }
            return Ok(());
        }
        let mut decoder = self.decoder()?;
        self.duration = decoder
            .total_duration()
            .filter(|time| !time.is_zero())
            .unwrap_or(self.duration);
        if !self.duration.is_zero() && self.position >= self.duration {
            self.position = Duration::ZERO;
        }
        if !self.position.is_zero() && decoder.try_seek(self.position).is_err() {
            decoder = self.decoder()?;
            self.position = Duration::ZERO;
        }
        let selected = self.device.as_ref().and_then(|name| {
            rodio::cpal::default_host()
                .output_devices()
                .ok()?
                .find(|device| device.name().ok().as_ref() == Some(name))
        });
        let mut stream = if let Some(device) = selected {
            OutputStreamBuilder::from_device(device)
                .and_then(|builder| builder.open_stream_or_fallback())
        } else {
            OutputStreamBuilder::open_default_stream()
        }
        .map_err(|_| "找不到可用的音频输出设备。".to_owned())?;
        stream.log_on_drop(false);
        let sink = Sink::connect_new(stream.mixer());
        sink.set_volume(self.volume as f32 / 100.0);
        sink.append(decoder);
        self.active = Some(Active {
            sink,
            _stream: stream,
            base: self.position,
            paused: false,
        });
        Ok(())
    }

    pub fn position(&self) -> Duration {
        let position = self
            .active
            .as_ref()
            .map_or(self.position, |active| active.base + active.sink.get_pos());
        if self.duration.is_zero() {
            position
        } else {
            position.min(self.duration)
        }
    }

    pub fn pause(&mut self) {
        if self.audio.buffering()
            && let Some(active) = self.active.as_mut()
        {
            active.sink.pause();
            active.paused = true;
            return;
        }
        self.position = self.position();
        self.active = None;
    }

    pub fn playing(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| !active.paused)
    }

    pub fn finished(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| !active.paused && active.sink.empty())
    }

    pub fn seek(&mut self, position: Duration) -> Result<()> {
        if self.audio.buffering() {
            return Err("音频仍在缓冲，稍后再定位。".to_owned());
        }
        if let Some(active) = &mut self.active {
            // Sink remembers the underlying source position after a seek.
            active
                .sink
                .try_seek(position)
                .map_err(|_| "此音频不支持定位。".to_owned())?;
            active.base = Duration::ZERO;
        }
        self.position = position;
        Ok(())
    }

    pub fn set_volume(&mut self, volume: i32) {
        self.volume = volume;
        if let Some(active) = &self.active {
            active.sink.set_volume(volume as f32 / 100.0);
        }
    }

    pub fn set_device(&mut self, device: Option<String>) -> Result<()> {
        if self.device == device {
            return Ok(());
        }
        if self.audio.buffering() && self.playing() {
            return Err("音频仍在缓冲，请稍后再切换输出设备。".to_owned());
        }
        let playing = self.playing();
        if playing {
            self.pause();
        }
        self.device = device;
        if playing {
            self.resume()?;
        }
        Ok(())
    }
}

pub fn time(milliseconds: u64) -> String {
    let seconds = milliseconds / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shared_playlist_links() {
        assert_eq!(
            playlist_id("https://music.163.com/#/playlist?id=3778678&userid=1"),
            Some(3778678)
        );
        assert_eq!(
            playlist_id("https://music.163.com/playlist?id=3778678"),
            Some(3778678)
        );
        assert_eq!(playlist_id("https://example.com/playlist?id=3778678"), None);
        assert_eq!(playlist_id("https://music.163.com/#/song?id=3778678"), None);
    }

    #[test]
    fn reads_repeated_stamps_offsets_and_translations() {
        let lines = parse_lyrics(
            "[offset:-100]\n[00:02.50][00:05.00]你好\n[ar:歌手]\n[00:03.010]下行",
            "[00:02.400]Hello",
            "",
        );
        assert_eq!(
            lines.iter().map(|l| l.milliseconds).collect::<Vec<_>>(),
            [2400, 2910, 4900]
        );
        assert_eq!(lines[0].translation, "Hello");
        assert_eq!(lines[2].text, "你好");
    }

    #[test]
    fn aligns_readings_and_only_converts_japanese_to_kana() {
        let japanese = parse_lyrics(
            "[00:25.680]夏の雨上りの街に\n[00:37]Baby love again 二人",
            "[00:25.680]在夏雨之后的街道上",
            "[00:25.680]na tsu no a me a ga ri no ma chi ni\n[00:37]Baby love again fu ta ri",
        );
        assert_eq!(japanese[0].kana, "なつのあめあがりのまちに");
        assert_eq!(japanese[1].kana, "Baby love again ふたり");
        assert_eq!(japanese[0].translation, "在夏雨之后的街道上");
        let cantonese = parse_lyrics(
            "[00:16.610]無言來奉獻",
            "",
            "[00:16.610]mou yin loi fong hin",
        );
        assert_eq!(cantonese[0].reading, "mou yin loi fong hin");
        assert!(cantonese[0].kana.is_empty());
        let missing = parse_lyrics("[00:01]海", "", "[00:02]u mi");
        assert!(missing[0].reading.is_empty());
    }

    #[test]
    fn aligns_japanese_reading_spans_and_preserves_mixed_script() {
        let lines = parse_lyrics(
            "[00:18.62]月日が流れて 溢れ出す思い出\n[00:29.72]少年は今日 ネクタイして\n[00:37]Baby love again 二人",
            "",
            "[00:18.62]tsu ki hi ga na ga re te a fu re da su o mo i de\n[00:29.72]sho u ne n wa kyo u ne ku ta i shi te\n[00:37]Baby love again fu ta ri",
        );
        assert_eq!(
            lines[0]
                .spans
                .iter()
                .map(|span| span.text.as_str())
                .collect::<String>(),
            lines[0].text
        );
        assert_eq!(lines[0].spans[0].romaji, "tsu ki hi");
        assert_eq!(lines[0].spans[2].kana, "なが");
        assert_eq!(lines[1].spans[1].romaji, "wa");
        assert_eq!(lines[2].spans[0].romaji, "");
        assert_eq!(lines[2].spans.last().unwrap().kana, "ふたり");
    }

    #[test]
    fn streams_growing_audio_and_reports_the_end() {
        let file = tempfile::tempfile().expect("temp file");
        let writer = file.try_clone().expect("clone");
        let state = Arc::new(LiveState {
            inner: Mutex::new(LiveInner {
                len: 0,
                done: false,
                failed: false,
            }),
            ready: Condvar::new(),
        });
        let mut audio = Audio::Live(Live {
            file: Arc::new(file),
            state: Arc::clone(&state),
            pos: 0,
            total: Some(8),
        });
        let worker = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            writer.seek_write(b"abcd", 0).expect("write head");
            state.grow(4);
            thread::sleep(Duration::from_millis(50));
            writer.seek_write(b"efgh", 4).expect("write tail");
            state.grow(8);
            state.finish();
        });
        let mut whole = Vec::new();
        audio.read_to_end(&mut whole).expect("read stream");
        worker.join().expect("writer");
        assert_eq!(whole, b"abcdefgh");
        assert_eq!(audio.seek(SeekFrom::Start(2)).expect("rewind"), 2);
        let mut part = [0; 2];
        audio.read_exact(&mut part).expect("read tail");
        assert_eq!(&part, b"cd");
        assert_eq!(audio.seek(SeekFrom::End(0)).expect("end"), 8);
        let mut rest = [0; 4];
        assert_eq!(audio.read(&mut rest).expect("eof"), 0);
    }

    #[test]
    #[ignore = "touches the network"]
    fn streams_a_real_song_over_the_network() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut started = None;
        for id in [347230u64, 1901371647, 1330348068, 186016] {
            let track = Track {
                origin: Origin::NetEase(id),
                name: String::new(),
                artist: String::new(),
                album: String::new(),
                milliseconds: 240_000,
                art: None,
                artists: Vec::new(),
                album_id: None,
            };
            let watch = Instant::now();
            match stream_track(&track, &cancelled, None, None) {
                Ok(audio) => {
                    eprintln!("id {id}: first bytes after {:?}", watch.elapsed());
                    started = Some((id, audio));
                    break;
                }
                Err(error) => eprintln!("id {id}: {error:?}"),
            }
        }
        let Some((id, audio)) = started else {
            panic!("no playable track");
        };
        let mut decoder = Decoder::try_from(BufReader::new(audio)).expect("decoder");
        let mut samples = 0;
        let watch = Instant::now();
        while samples < 44_100 * 2 * 3 {
            match decoder.next() {
                Some(_) => samples += 1,
                None => break,
            }
        }
        eprintln!(
            "id {id}: {samples} samples in {:?}, duration {:?}",
            watch.elapsed(),
            decoder.total_duration()
        );
        assert!(samples > 44_100 * 2);
    }

    #[test]
    fn decodes_wav_from_a_growing_file() {
        const RATE: u32 = 8_000;
        const SAMPLES: u32 = 8_000;
        let mut wav = Vec::new();
        let data = SAMPLES * 2;
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&RATE.to_le_bytes());
        wav.extend_from_slice(&(RATE * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data.to_le_bytes());
        for index in 0..SAMPLES {
            let value = (index as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin();
            wav.extend_from_slice(&((value * 8000.0) as i16).to_le_bytes());
        }
        let file = tempfile::tempfile().expect("temp file");
        let writer = file.try_clone().expect("clone");
        let state = Arc::new(LiveState {
            inner: Mutex::new(LiveInner {
                len: 0,
                done: false,
                failed: false,
            }),
            ready: Condvar::new(),
        });
        let audio = Audio::Live(Live {
            file: Arc::new(file),
            state: Arc::clone(&state),
            pos: 0,
            total: Some(wav.len() as u64),
        });
        let voice = wav.clone();
        let worker = thread::spawn(move || {
            let mut offset = 0;
            for chunk in voice.chunks(1024) {
                writer
                    .seek_write(chunk, offset as u64)
                    .expect("write chunk");
                offset += chunk.len();
                state.grow(offset as u64);
                thread::sleep(Duration::from_millis(2));
            }
            state.finish();
        });
        let decoded: usize = Decoder::try_from(BufReader::new(audio))
            .expect("decoder")
            .count();
        worker.join().expect("writer");
        assert_eq!(decoded, SAMPLES as usize);
    }
}
