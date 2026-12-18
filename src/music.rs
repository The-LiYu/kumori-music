use lofty::{file::TaggedFileExt, prelude::*, probe::Probe};
use rodio::{Decoder, OutputStream, Sink, Source};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use url::Url;

pub mod equalizer;
mod progressive;
pub mod replay_gain;
pub use progressive::{CommitCache, Prepared};

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Origin {
    Local(PathBuf),
    /// Stable, non-URL identifier from a locally selected authorized catalog.
    Authorized(u64),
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
    // The stable release ignores this separate key. Its own playback queue
    // never contains variants it cannot deserialize.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_playback: Option<SavedPlayback>,
}

#[derive(Clone, Serialize, Deserialize)]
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

impl Appearance {
    pub(crate) fn background_slot(self, system_light: bool) -> crate::appearance::Slot {
        use crate::appearance::Slot;
        match self {
            Self::Auto if system_light => Slot::Light,
            Self::Light => Slot::Light,
            Self::Auto | Self::Dark => Slot::Dark,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Accent {
    #[default]
    #[serde(alias = "Rose")]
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationMode {
    #[default]
    System,
    Always,
    Off,
}

impl AnimationMode {
    pub const fn allows(self, system_animations: bool, high_contrast: bool) -> bool {
        !high_contrast
            && match self {
                Self::System => system_animations,
                Self::Always => true,
                Self::Off => false,
            }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub appearance: Appearance,
    pub(crate) themes: crate::appearance::Profiles,
    pub accent: Accent,
    pub quality: Quality,
    pub translation: bool,
    pub lyric_reading: LyricReading,
    pub other_lyric_reading: Option<bool>,
    pub global_shortcuts: bool,
    pub close_to_tray: bool,
    // Retain the v0.1.5 Boolean so downgrading doesn't reset saved data.
    animations: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    animation_mode: Option<AnimationMode>,
    pub local_keys: [Shortcut; 7],
    pub global_keys: [Shortcut; 7],
    pub cache_mib: u32,
    pub output_device: Option<String>,
    pub equalizer: equalizer::Equalizer,
    pub replay_gain: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_digest: Option<String>,
    pub lx_quality: Quality,
    pub lx_disabled: bool,
    pub solo_lx_first: bool,
    pub catalog_builtin: bool,
    #[cfg(windows)]
    #[serde(default)]
    pub lx_metadata: Vec<crate::lx_source::recognize::Details>,
    #[cfg(windows)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lx_source: Option<crate::lx_source::enabled::Selection>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            appearance: Appearance::default(),
            themes: Default::default(),
            accent: Accent::default(),
            quality: Quality::default(),
            translation: true,
            lyric_reading: LyricReading::default(),
            other_lyric_reading: None,
            global_shortcuts: false,
            close_to_tray: true,
            animations: true,
            animation_mode: None,
            local_keys: SHORTCUTS,
            global_keys: SHORTCUTS.map(|key| Shortcut {
                modifiers: key.modifiers | 1,
                ..key
            }),
            cache_mib: 512,
            output_device: None,
            equalizer: Default::default(),
            replay_gain: false,
            catalog_path: None,
            catalog_digest: None,
            lx_quality: Quality::Lossless,
            lx_disabled: false,
            solo_lx_first: false,
            catalog_builtin: false,
            #[cfg(windows)]
            lx_metadata: Vec::new(),
            #[cfg(windows)]
            lx_source: None,
        }
    }
}

impl Preferences {
    #[cfg(windows)]
    pub(crate) fn prefer_lx_for_solo(&self) -> bool {
        self.solo_lx_first && self.active_lx().is_some()
    }

    #[cfg(windows)]
    pub(crate) fn active_lx(&self) -> Option<&crate::lx_source::enabled::Selection> {
        if self.lx_disabled {
            return None;
        }
        let builtin = crate::lx_source::enabled::builtin();
        self.lx_source
            .as_ref()
            .filter(|selection| {
                !builtin.is_some_and(|source| source.details.sha256 == selection.details.sha256)
                    && selection.path.as_deref().is_some_and(Path::is_file)
            })
            .or(builtin)
    }

    pub fn animation_mode(&self) -> AnimationMode {
        self.animation_mode.unwrap_or(if self.animations {
            AnimationMode::System
        } else {
            AnimationMode::Off
        })
    }

    pub fn set_animation_mode(&mut self, mode: AnimationMode) {
        self.animation_mode = Some(mode);
        self.animations = mode != AnimationMode::Off;
    }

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
            catalog_playback: None,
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
    TimedOut,
    Other(String),
}

impl AudioError {
    pub(crate) fn message(self) -> String {
        match self {
            Self::Unavailable => "在线音频不可用。".into(),
            Self::TimedOut => "等待在线音频响应超时。".into(),
            Self::Other(message) => message,
        }
    }
}

pub(crate) struct AudioProgress(Mutex<Instant>);

impl AudioProgress {
    pub(crate) fn new() -> Self {
        Self(Mutex::new(Instant::now()))
    }

    pub(crate) fn mark(&self) {
        *self.0.lock().unwrap() = Instant::now();
    }

    pub(crate) fn idle_for(&self) -> Duration {
        self.0.lock().unwrap().elapsed()
    }
}

impl From<&str> for AudioError {
    fn from(message: &str) -> Self {
        Self::Other(message.into())
    }
}

pub fn open_local(path: &Path) -> std::result::Result<Prepared, AudioError> {
    let file = File::open(path).map_err(|_| "无法打开文件，文件可能已移动。")?;
    Ok(Prepared::File(file, replay_gain::track_gain(path)))
}

#[cfg(windows)]
pub(crate) fn open_lx_audio(
    cancelled: Arc<AtomicBool>,
    request: impl FnOnce() -> std::result::Result<ureq::Response, AudioError>,
) -> std::result::Result<Prepared, AudioError> {
    let connection = progressive::Connection::acquire(&cancelled)?;
    let response = request()?;
    if response.status() != 200
        || !crate::authorized::lx_audio_type(response.header("Content-Type"))
    {
        return Err("LX 音源没有返回可播放的音频。".into());
    }
    progressive::prepare(response, cancelled, true, None, connection, None)
}

pub(crate) const NETEASE_IDLE_TIMEOUT: Duration = Duration::from_secs(12);

pub(crate) fn open_online(
    id: u64,
    cancelled: Arc<AtomicBool>,
    stream: Option<&str>,
    allow_streaming: bool,
    cache: Option<CommitCache>,
    progress: Option<Arc<AudioProgress>>,
) -> std::result::Result<Prepared, AudioError> {
    let connection = progressive::Connection::acquire(&cancelled)?;
    // Slow but steadily arriving audio must not time out merely because the
    // whole song takes more than the metadata request deadline to transfer.
    static HTTP: OnceLock<ureq::Agent> = OnceLock::new();
    let http = HTTP.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(NETEASE_IDLE_TIMEOUT)
            .timeout_read(NETEASE_IDLE_TIMEOUT)
            .timeout_write(Duration::from_secs(8))
            .redirects(6)
            .build()
    });
    let request = if let Some(stream) = stream {
        http.get(stream)
    } else {
        http.get(&format!("{NETEASE}/song/media/outer/url"))
            .query("id", &format!("{id}.mp3"))
    };
    let response = match request.set("Accept-Encoding", "identity").call() {
        Ok(response) => response,
        Err(ureq::Error::Status(401 | 403 | 404 | 451, _)) => return Err(AudioError::Unavailable),
        Err(ureq::Error::Transport(error)) if is_io_timeout(&error) => {
            return Err(AudioError::TimedOut);
        }
        Err(_) => return Err("无法获取音频，请检查网络。".into()),
    };
    if cancelled.load(Ordering::Relaxed) {
        return Err("已取消播放。".into());
    }
    let media_type = response.content_type().to_ascii_lowercase();
    if !media_type.starts_with("audio/")
        && !matches!(
            media_type.as_str(),
            "application/octet-stream" | "video/mp4"
        )
    {
        return Err(AudioError::Unavailable);
    }
    if let Some(progress) = &progress {
        progress.mark();
    }
    progressive::prepare(
        response,
        cancelled,
        allow_streaming,
        cache,
        connection,
        progress,
    )
}

fn is_io_timeout(error: &dyn std::error::Error) -> bool {
    let mut cause = error.source();
    while let Some(error) = cause {
        if error.downcast_ref::<std::io::Error>().is_some_and(|error| {
            matches!(
                error.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            )
        }) {
            return true;
        }
        cause = error.source();
    }
    false
}
static CACHE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone)]
pub struct Cache {
    folder: PathBuf,
    limit: u64,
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
    stream: OutputStream,
    base: Duration,
    progressive: Option<progressive::Observer>,
}

pub struct Player {
    input: Prepared,
    active: Option<Active>,
    pub duration: Duration,
    position: Duration,
    volume: i32,
    device: Option<String>,
    equalizer: equalizer::Control,
    gain: Arc<AtomicU32>,
}

mod output;
pub use output::output_devices;

impl Player {
    pub fn open(
        input: Prepared,
        duration_hint: u64,
        volume: i32,
        position: u64,
        device: Option<String>,
        equalizer: equalizer::Equalizer,
        replay_gain: bool,
    ) -> Result<Self> {
        Self::open_with_policy(
            input,
            duration_hint,
            volume,
            position,
            device,
            equalizer,
            replay_gain,
            true,
            false,
        )
    }

    pub fn open_with_state(
        input: Prepared,
        duration_hint: u64,
        volume: i32,
        position: u64,
        device: Option<String>,
        equalizer: equalizer::Equalizer,
        replay_gain: bool,
        playing: bool,
    ) -> Result<Self> {
        Self::open_with_policy(
            input,
            duration_hint,
            volume,
            position,
            device,
            equalizer,
            replay_gain,
            playing,
            true,
        )
    }

    fn open_with_policy(
        input: Prepared,
        duration_hint: u64,
        volume: i32,
        position: u64,
        device: Option<String>,
        equalizer: equalizer::Equalizer,
        replay_gain: bool,
        playing: bool,
        synchronize: bool,
    ) -> Result<Self> {
        let mut player = Self {
            input,
            active: None,
            duration: Duration::from_millis(duration_hint),
            position: Duration::from_millis(position),
            volume,
            device,
            equalizer: equalizer::Control::new(equalizer),
            gain: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
        };
        player.set_replay_gain(replay_gain);
        if playing {
            player.resume_with_policy(synchronize)?;
        }
        Ok(player)
    }

    fn decoder(file: &mut File) -> Result<Decoder<BufReader<File>>> {
        file.seek(SeekFrom::Start(0))
            .and_then(|_| file.try_clone())
            .map_err(|_| "无法读取音频文件。".to_owned())
            .and_then(|file| {
                Decoder::try_from(file).map_err(|error| format!("无法解码此文件（{error}）。"))
            })
    }

    pub fn resume(&mut self) -> Result<()> {
        self.resume_with_policy(false)
    }

    pub fn resume_synchronized(&mut self) -> Result<()> {
        self.resume_with_policy(true)
    }

    fn resume_with_policy(&mut self, synchronize: bool) -> Result<()> {
        if self.active.is_some() {
            return Ok(());
        }
        if !self.duration.is_zero() && self.position >= self.duration {
            if synchronize {
                return Err("该曲目在本机版本的时长短于房间进度。".into());
            }
            self.position = Duration::ZERO;
        }
        let mut stream = output::open(self.device.as_deref())?;
        stream.log_on_drop(false);
        let sink = Sink::connect_new(stream.mixer());
        sink.set_volume(self.volume as f32 / 100.0);
        let progressive = match &mut self.input {
            Prepared::File(file, _) => {
                let mut decoder = Self::decoder(file)?;
                self.duration = decoder
                    .total_duration()
                    .filter(|time| !time.is_zero())
                    .unwrap_or(self.duration);
                if !self.duration.is_zero() && self.position >= self.duration {
                    if synchronize {
                        return Err("该曲目在本机版本的时长短于房间进度。".into());
                    }
                    self.position = Duration::ZERO;
                }
                if !self.position.is_zero() && decoder.try_seek(self.position).is_err() {
                    if synchronize {
                        return Err("该音源不支持跳到房间进度，无法跟播。".into());
                    }
                    decoder = Self::decoder(file)?;
                    self.position = Duration::ZERO;
                }
                let source = replay_gain::Gain::new(decoder, self.gain.clone());
                sink.append(equalizer::Filtered::new(source, self.equalizer.clone()));
                None
            }
            Prepared::Progressive(input) => {
                let source = input
                    .source(self.position)
                    .map_err(|error| error.message())?;
                let observer = source.observer();
                sink.append(equalizer::Filtered::new(source, self.equalizer.clone()));
                Some(observer)
            }
        };
        self.active = Some(Active {
            sink,
            stream,
            base: self.position,
            progressive,
        });
        Ok(())
    }

    pub fn position(&self) -> Duration {
        let position = self.active.as_ref().map_or(self.position, |active| {
            active.base
                + active
                    .progressive
                    .as_ref()
                    .map_or_else(|| active.sink.get_pos(), progressive::Observer::position)
        });
        if self.duration.is_zero() {
            position
        } else {
            position.min(self.duration)
        }
    }

    pub fn pause(&mut self) {
        self.position = self.position();
        self.active = None;
    }

    pub fn playing(&self) -> bool {
        self.active.is_some()
    }

    pub fn finished(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.sink.empty())
    }

    pub fn buffering(&self) -> bool {
        self.active
            .as_ref()
            .and_then(|a| a.progressive.as_ref())
            .is_some_and(|p| p.progress.buffering.load(Ordering::Relaxed))
    }

    pub fn stream_error(&self) -> Option<String> {
        self.active
            .as_ref()
            .and_then(|a| a.progressive.as_ref())
            .and_then(|p| p.progress.error())
    }

    pub fn seek(&mut self, position: Duration) -> Result<()> {
        if let Some(active) = &mut self.active {
            if let Prepared::Progressive(input) = &mut self.input {
                let source = input.source(position).map_err(|err| err.message())?;
                let observer = source.observer();
                let replacement = Sink::connect_new(active.stream.mixer());
                replacement.set_volume(self.volume as f32 / 100.0);
                active.sink.stop();
                active.sink = replacement;
                active
                    .sink
                    .append(equalizer::Filtered::new(source, self.equalizer.clone()));
                active.base = position;
                active.progressive = Some(observer);
                self.position = position;
                return Ok(());
            }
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

    pub fn set_replay_gain(&self, enabled: bool) {
        let factor = match self.input {
            Prepared::File(_, gain) if enabled => gain,
            _ => 1.0,
        };
        self.gain.store(factor.to_bits(), Ordering::Relaxed);
    }

    pub fn set_equalizer(&self, eq: equalizer::Equalizer) {
        self.equalizer.set(eq);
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
        if !self.playing() {
            self.device = device;
            return Ok(());
        }
        // ASIO can hold only one driver at a time. Drop the old stream first,
        // then restore its device and position if the new stream fails to open.
        self.pause();
        let previous = std::mem::replace(&mut self.device, device);
        let position = self.position;
        if let Err(error) = self.resume() {
            self.device = previous;
            self.position = position;
            return match self.resume() {
                Ok(()) => Err(error),
                Err(restore) => Err(format!("{error} 原输出也无法恢复：{restore}")),
            };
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

    #[cfg(windows)]
    #[test]
    fn solo_lx_priority_is_opt_in_and_requires_an_active_source() {
        let legacy: Preferences = serde_json::from_str(r#"{"lx_disabled":false}"#).unwrap();
        assert!(!legacy.prefer_lx_for_solo());
        let preferences = Preferences {
            solo_lx_first: true,
            ..legacy
        };
        let json = serde_json::to_vec(&preferences).unwrap();
        let mut restored: Preferences = serde_json::from_slice(&json).unwrap();
        assert!(restored.solo_lx_first);
        assert_eq!(
            restored.prefer_lx_for_solo(),
            restored.active_lx().is_some()
        );
        restored.lx_disabled = true;
        assert!(!restored.prefer_lx_for_solo());
    }

    #[test]
    fn interface_motion_migrates_legacy_boolean_and_persists_three_choices() {
        for (json, expected) in [
            (r#"{}"#, AnimationMode::System),
            (r#"{"animations":true}"#, AnimationMode::System),
            (r#"{"animations":false}"#, AnimationMode::Off),
        ] {
            let p: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(p.animation_mode(), expected);
        }

        let mut library = Library::default();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("library.json");
        for mode in [
            AnimationMode::System,
            AnimationMode::Always,
            AnimationMode::Off,
        ] {
            library.preferences.set_animation_mode(mode);
            save(&path, &library).unwrap();
            let restored: Library = serde_json::from_reader(File::open(&path).unwrap()).unwrap();
            assert_eq!(restored.preferences.animation_mode(), mode);
            let legacy: serde_json::Value =
                serde_json::from_reader(File::open(&path).unwrap()).unwrap();
            assert_eq!(
                legacy["preferences"]["animations"],
                mode != AnimationMode::Off
            );
        }
    }

    #[test]
    fn motion_policy_is_independent_of_system_only_when_explicitly_enabled() {
        use AnimationMode::{Always, Off, System};
        for system in [true, false] {
            assert_eq!(System.allows(system, false), system);
            assert!(Always.allows(system, false));
            assert!(!Off.allows(system, false));
            for mode in [System, Always, Off] {
                assert!(!mode.allows(system, true));
            }
        }
    }

    #[test]
    fn visual_rollback_reads_the_previous_rose_palette_without_resetting_library() {
        let library: Library = serde_json::from_str(
            r#"{"volume":37,"preferences":{"accent":"Rose","animations":false,"cache_mib":128,"output_device":"USB DAC"}}"#,
        )
        .unwrap();
        assert_eq!(library.preferences.accent, Accent::Mint);
        assert_eq!(library.volume, 37);
        assert_eq!(library.preferences.animation_mode(), AnimationMode::Off);
        assert_eq!(library.preferences.cache_mib, 128);
        assert_eq!(
            library.preferences.output_device.as_deref(),
            Some("USB DAC")
        );
        assert_eq!(
            serde_json::to_string(&library.preferences.accent).unwrap(),
            r#""Mint""#
        );
    }

    #[test]
    fn existing_preferences_keep_their_device_and_bypass_eq() {
        let prefs: Preferences =
            serde_json::from_str(r#"{"output_device":"Headphones","cache_mib":128}"#).unwrap();
        assert_eq!(prefs.output_device.as_deref(), Some("Headphones"));
        assert_eq!(prefs.cache_mib, 128);
        assert_eq!(prefs.equalizer, equalizer::Equalizer::default());
    }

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
}
