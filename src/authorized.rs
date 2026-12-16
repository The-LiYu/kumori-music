//! Source-qualified, locally opted-in catalog. Never accepts source locations from the room.
mod extras;
mod js_source;
mod js_source_stream;
pub use js_source::is_script_path;
mod local;
mod media;
mod remote;
pub use remote::PreparedCatalog;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    path::{Path, PathBuf},
};

const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_MEDIA_BYTES: u64 = 128 * 1024 * 1024;
const MAX_DURATION_MS: u64 = 30 * 60 * 1000;
const MAX_RECORDINGS: usize = 5000;

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RecordingKey {
    pub netease_id: Option<u64>,
    pub title: String,
    pub artist: String,
    pub version: String,
    pub duration_ms: u64,
}

#[derive(Clone, Debug)]
pub struct Recording {
    pub key: RecordingKey,
    pub wire_id: u64,
    pub track_id: String,
    pub album: String,
    pub allow_cloud_upload: bool,
    pub allow_download: bool,
    checksum: Option<[u8; 32]>,
    source: Source,
    artwork: Option<extras::Attachment>,
    lyrics: Option<extras::Attachment>,
}

impl Recording {
    pub fn display_title(&self) -> String {
        let version = normalized(&self.key.version);
        let title = normalized(&self.key.title);
        if matches!(
            version.as_str(),
            "original" | "local-file" | "custom-audio" | "commons-original"
        ) || [("(", ")"), ("（", "）"), ("[", "]")]
            .iter()
            .any(|(a, b)| title.ends_with(&format!("{a}{version}{b}")))
        {
            self.key.title.clone()
        } else {
            format!("{} ({})", self.key.title, self.key.version)
        }
    }
    /// True means the catalog pins the audio bytes; resolve will check that hash.
    pub fn has_pinned_checksum(&self) -> bool {
        self.checksum.is_some()
    }
}

pub struct VerifiedMedia {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
    pub key: RecordingKey,
    pub album: String,
    pub duration_ms: u64,
    pub lossless: bool,
}

#[derive(Clone)]
pub struct Catalog {
    root: PathBuf,
    provider: String,
    namespace: String,
    digest: String,
    recordings: Vec<Recording>,
    by_wire: HashMap<u64, usize>,
    by_netease: HashMap<u64, usize>,
    by_edition: HashMap<(String, String, String), Vec<usize>>,
}

// Never put local source paths or private media URLs into logs/debug UI.
impl fmt::Debug for Catalog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Catalog")
            .field("provider", &self.provider)
            .field("recording_count", &self.len())
            .finish()
    }
}

#[derive(Debug)]
pub enum CatalogError {
    InvalidManifest(&'static str),
    MissingRecording,
    MismatchedRecording,
    Unavailable,
    NoLocalAudio,
    JsProfile,
    JsCancelled,
    JsComplexity(&'static str),
    RemoteNeedsApproval,
    RemoteHttp(u16),
    RemoteContent,
    UnsafeSource,
    TooLarge,
    Integrity,
    UnsupportedAudio,
    DurationMismatch,
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidManifest(reason) => return write!(f, "曲库清单无效：{reason}"),
            Self::MissingRecording => "本机授权曲库没有这条录音",
            Self::MismatchedRecording => "歌曲标题、歌手、版本或时长不符",
            Self::Unavailable => "授权音源不可用",
            Self::NoLocalAudio => "选定目录没有可读取且格式受支持的音频",
            Self::JsProfile => {
                "不是受限 Kumori JS 音源：仅支持注册目录和白名单筛选表达式，不兼容 LX/Fish 脚本"
            }
            Self::JsCancelled => "已取消读取音源；已保留原来的来源",
            Self::JsComplexity(limit) => return write!(f, "JS 音源复杂度超过上限：{limit}"),
            Self::RemoteNeedsApproval => "网络曲库须先确认连接域名，再加载曲目",
            Self::RemoteHttp(status) => {
                return write!(f, "网络曲库服务器未正常返回曲目（HTTP {status}）");
            }
            Self::RemoteContent => "网络曲库返回的内容不是有效的授权目录",
            Self::UnsafeSource => "音源路径或网络地址不符合安全限制",
            Self::TooLarge => "清单或音频超出大小限制",
            Self::Integrity => "音频的 SHA-256 与授权曲库清单不符",
            Self::UnsupportedAudio => "音频格式不支持或无法解码",
            Self::DurationMismatch => "实际音频时长与授权曲库声明不符",
        })
    }
}
impl std::error::Error for CatalogError {}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u8,
    provider: String,
    #[serde(default)]
    allowed_https_hosts: Vec<String>,
    recordings: Vec<ManifestRecording>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ManifestRecording {
    key: RecordingKey,
    track_id: String,
    sha256: String,
    #[serde(default)]
    album: String,
    #[serde(default)]
    allow_cloud_upload: bool,
    #[serde(default)]
    allow_download: bool,
    source: ManifestSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    artwork: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lyrics: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ManifestSource {
    Local { path: String },
    Https { url: String },
}

#[derive(Clone)]
enum Source {
    Local(PathBuf),
    // Only the compiled CC0 catalog can create this variant. It deliberately
    // cannot be constructed by a manifest, the API or a room participant.
    Embedded(&'static [u8]),
    Https {
        url: url::Url,
        strict_media_type: bool,
    },
}
impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Local(_) => "Local",
            Self::Embedded(_) => "Embedded",
            Self::Https { .. } => "Https",
        })
    }
}

fn good_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

fn good_id(value: &str) -> bool {
    value.len() <= 128
        && !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn normalized(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn file_sha256(bytes: &[u8]) -> String {
    hex_sha256(&Sha256::digest(bytes))
}

fn hex_sha256(digest: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(64);
    for &byte in digest {
        result.push(HEX[usize::from(byte >> 4)] as char);
        result.push(HEX[usize::from(byte & 15)] as char);
    }
    result
}

fn checksum(value: &str) -> Result<[u8; 32], CatalogError> {
    let mut result = [0; 32];
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(CatalogError::InvalidManifest(
            "SHA-256 必须为 64 位十六进制",
        ));
    }
    for (i, byte) in result.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[2 * i..2 * i + 2], 16)
            .map_err(|_| CatalogError::InvalidManifest("无效的 SHA-256"))?;
    }
    Ok(result)
}

fn wire_id(
    provider: &str,
    track: &str,
    checksum: Option<&[u8; 32]>,
    key: &RecordingKey,
    remote_endpoint: Option<&str>,
) -> u64 {
    fn field(hasher: &mut Sha256, bytes: &[u8]) {
        hasher.update((bytes.len() as u32).to_be_bytes());
        hasher.update(bytes);
    }

    let mut hash = Sha256::new();
    field(
        &mut hash,
        if checksum.is_some() {
            b"kumori-authorized-recording-v1"
        } else {
            b"kumori-authorized-unpinned-v1"
        },
    );
    field(&mut hash, provider.as_bytes());
    field(&mut hash, track.as_bytes());
    field(&mut hash, checksum.map_or(&[], |hash| hash.as_slice()));
    if checksum.is_none() {
        field(&mut hash, remote_endpoint.unwrap_or_default().as_bytes());
    }
    field(&mut hash, &key.netease_id.unwrap_or(0).to_be_bytes());
    field(&mut hash, normalized(&key.title).as_bytes());
    field(&mut hash, normalized(&key.artist).as_bytes());
    field(&mut hash, normalized(&key.version).as_bytes());
    field(&mut hash, &key.duration_ms.to_be_bytes());
    let hashes = hash.finalize();
    let mut low = [0; 8];
    low.copy_from_slice(&hashes[24..]);
    (u64::from_be_bytes(low) & ((1 << 52) - 1)) | (1 << 52)
}

// The LX demo is intentionally separate from the ordinary JS/JSON import
// route and does not change default playback or room preferences.
#[cfg(windows)]
pub(crate) fn open_lx_source_file(path: &Path) -> Result<std::fs::File, CatalogError> {
    media::check_local(path)?;
    media::reject_links(path, None)?;
    let actual = path.canonicalize().map_err(|_| CatalogError::Unavailable)?;
    let root = actual.parent().ok_or(CatalogError::UnsafeSource)?;
    media::open_under(root, &actual)
}

#[cfg(windows)]
pub(crate) fn lx_https_agent(
    url: &url::Url,
    timeout: std::time::Duration,
) -> Result<ureq::Agent, CatalogError> {
    media::public_https_agent(url, timeout, true)
}

#[cfg(windows)]
pub(crate) fn lx_audio_type(content_type: Option<&str>) -> bool {
    media::allowed_audio_type(content_type)
}

#[cfg(windows)]
pub(crate) fn lx_public_fixture() -> Result<Vec<u8>, CatalogError> {
    let uri = url::Url::parse(
        "https://commons.wikimedia.org/w/rest.php/v1/file/File:Emotional_piano.wav",
    )
    .map_err(|_| CatalogError::UnsafeSource)?;
    media::get_lx_fixture(&uri)
}

#[cfg(windows)]
pub(crate) fn lx_demo_catalog(media_url: &str) -> Result<PreparedCatalog, CatalogError> {
    let builtin = Catalog::builtin()?;
    let Some(original) = builtin
        .recordings
        .iter()
        .find(|r| r.track_id == "emotional-piano")
    else {
        return Err(CatalogError::MissingRecording);
    };
    let key = original.key.clone();
    let checksum = original.checksum.ok_or(CatalogError::Integrity)?;
    let manifest = Manifest {
        schema: 1,
        provider: "kumori-lx-cc0-demo".into(),
        allowed_https_hosts: vec!["upload.wikimedia.org".into()],
        recordings: vec![ManifestRecording {
            key,
            track_id: original.track_id.clone(),
            sha256: hex_sha256(&checksum),
            album: original.album.clone(),
            allow_cloud_upload: false,
            allow_download: true,
            source: ManifestSource::Https {
                url: media_url.to_owned(),
            },
            artwork: None,
            lyrics: None,
        }],
    };
    let raw = serde_json::to_vec(&manifest).map_err(|_| CatalogError::UnsafeSource)?;
    PreparedCatalog::from_lx_manifest(&raw)
}

pub(crate) fn verify_lx_audio(
    title: &str,
    artist: &str,
    album: &str,
    duration_ms: u64,
    pin: &str,
    bytes: Vec<u8>,
) -> Result<VerifiedMedia, CatalogError> {
    if bytes.len() as u64 > MAX_MEDIA_BYTES || duration_ms == 0 || duration_ms > MAX_DURATION_MS {
        return Err(CatalogError::TooLarge);
    }
    let expected = checksum(pin)?;
    if Sha256::digest(&bytes)[..] != expected {
        return Err(CatalogError::Integrity);
    }
    let key = RecordingKey {
        netease_id: None,
        title: title.into(),
        artist: artist.into(),
        version: "original".into(),
        duration_ms,
    };
    let (bytes, audio) = media::inspect_audio(bytes, Some(&key))?;
    Ok(VerifiedMedia {
        bytes,
        extension: audio.extension,
        key,
        album: album.into(),
        duration_ms: audio.duration_ms,
        lossless: audio.lossless,
    })
}

impl Catalog {
    /// This method does not read user files or use the network. Only the longer
    /// performance uses HTTPS, and only when specifically played or saved.
    pub fn builtin() -> Result<Self, CatalogError> {
        let raw = include_bytes!("../docs/examples/commons-cc0-demo.json");
        let mut cat = PreparedCatalog::from_bytes(PathBuf::new(), raw)?.into_manifest()?;
        if cat.provider() != "kumori-wikimedia-cc0"
            || cat.len() != 3
            || cat.remote_hosts() != ["upload.wikimedia.org"]
        {
            return Err(CatalogError::UnsafeSource);
        }
        for item in &mut cat.recordings {
            if item.allow_cloud_upload
                || item.lyrics.is_some()
                || item.artwork.is_some()
                || !item.has_pinned_checksum()
                || !matches!(item.source, Source::Https { .. })
            {
                return Err(CatalogError::UnsafeSource);
            }
            match item.track_id.as_str() {
                "emotional-piano" => {
                    item.source = Source::Embedded(include_bytes!("../assets/cc0/emotional.wav"))
                }
                "mandolinen-demo" => {
                    item.source = Source::Embedded(include_bytes!("../assets/cc0/mandolin.ogg"))
                }
                "rondena-from-iberia" => {}
                _ => return Err(CatalogError::UnsafeSource),
            }
        }
        Ok(cat)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    /// Backward-compatible loader for local manifests. Does not make network connections.
    pub fn load(path: &Path) -> Result<Self, CatalogError> {
        Self::prepare(path)?.into_manifest()
    }

    /// Reads and checks the exact selected file, but never connects to any network service.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn prepare(path: &Path) -> Result<PreparedCatalog, CatalogError> {
        Self::prepare_with_cancel(path, || false)
    }

    pub fn prepare_with_cancel(
        path: &Path,
        cancel: impl FnMut() -> bool,
    ) -> Result<PreparedCatalog, CatalogError> {
        media::check_local(path)?;
        media::reject_links(path, None)?;
        let canonical = path.canonicalize().map_err(|_| CatalogError::Unavailable)?;
        let root = canonical
            .parent()
            .ok_or(CatalogError::UnsafeSource)?
            .to_path_buf();
        let file = media::open_under(&root, &canonical)?;
        if is_script_path(path) {
            let (normalized, digest) = js_source_stream::read(file, cancel)?;
            PreparedCatalog::from_script(root, &normalized, digest)
        } else {
            let json = media::read_bounded(file, MAX_MANIFEST_BYTES)?;
            PreparedCatalog::from_bytes(root, &json)
        }
    }

    fn build_manifest(
        root: PathBuf,
        digest: String,
        manifest: Manifest,
        remote_endpoint: Option<&str>,
    ) -> Result<Self, CatalogError> {
        if manifest.schema != 1 || !good_id(&manifest.provider) {
            return Err(CatalogError::InvalidManifest(
                "schema 必须为 1，provider 必须为稳定 ID",
            ));
        }
        if manifest.recordings.is_empty()
            || manifest.recordings.len() > MAX_RECORDINGS
            || manifest.allowed_https_hosts.len() > 32
        {
            return Err(CatalogError::InvalidManifest("曲目数或域名数不符合限制"));
        }
        let allowed = remote::allowed_domains(manifest.allowed_https_hosts)?;

        let namespace = remote_endpoint.map_or_else(
            || manifest.provider.clone(),
            |endpoint| {
                let descriptor =
                    format!("kumori-https-catalog-v1\0{}\0{endpoint}", manifest.provider);
                format!("kumori-https-{}", file_sha256(descriptor.as_bytes()))
            },
        );
        let mut catalog = Self {
            root,
            namespace,
            provider: manifest.provider,
            digest,
            recordings: Vec::new(),
            by_wire: HashMap::new(),
            by_netease: HashMap::new(),
            by_edition: HashMap::new(),
        };
        let mut tracks = HashSet::new();
        for entry in manifest.recordings {
            if !good_id(&entry.track_id)
                || !good_text(&entry.key.title, 512)
                || !good_text(&entry.key.artist, 512)
                || !good_text(&entry.key.version, 128)
                || (!entry.album.is_empty() && !good_text(&entry.album, 512))
                || !(1..=MAX_DURATION_MS).contains(&entry.key.duration_ms)
                || entry
                    .key
                    .netease_id
                    .is_some_and(|id| id == 0 || id >= (1u64 << 52))
            {
                return Err(CatalogError::InvalidManifest("曲目 ID 或录音元数据无效"));
            }
            if !tracks.insert(entry.track_id.clone()) {
                return Err(CatalogError::InvalidManifest("曲目 ID 重复"));
            }
            let source = match entry.source {
                ManifestSource::Local { path } => Source::Local(media::relative_path(&path)?),
                ManifestSource::Https { url } => Source::Https {
                    url: media::https_url(&url, &allowed)?,
                    strict_media_type: remote_endpoint.is_some(),
                },
            };
            let checksum = if remote_endpoint.is_some() && entry.sha256.is_empty() {
                None
            } else {
                Some(checksum(&entry.sha256)?)
            };
            let wire_id = wire_id(
                &catalog.provider,
                &entry.track_id,
                checksum.as_ref(),
                &entry.key,
                remote_endpoint,
            );
            let index = catalog.recordings.len();
            if catalog.by_wire.insert(wire_id, index).is_some() {
                return Err(CatalogError::InvalidManifest("曲库录音标识冲突"));
            }
            if let Some(id) = entry.key.netease_id
                && catalog.by_netease.insert(id, index).is_some()
            {
                return Err(CatalogError::InvalidManifest(
                    "网易云录音 ID 重复，无法唯一匹配",
                ));
            }
            catalog.recordings.push(Recording {
                key: entry.key,
                wire_id,
                track_id: entry.track_id,
                album: entry.album,
                allow_cloud_upload: entry.allow_cloud_upload && matches!(&source, Source::Local(_)),
                allow_download: entry.allow_download,
                source,
                checksum,
                artwork: extras::parse(entry.artwork, extras::Kind::Artwork)?,
                lyrics: extras::parse(entry.lyrics, extras::Kind::Lyrics)?,
            });
        }
        // Complete, edition-specific metadata only. A weak title-only lookup
        // must not substitute an unrelated recording for a playlist row.
        for (index, item) in catalog.recordings.iter().enumerate() {
            if !item.album.trim().is_empty() {
                let k = (
                    normalized(&item.display_title()),
                    normalized(&item.key.artist),
                    normalized(&item.album),
                );
                catalog.by_edition.entry(k).or_default().push(index);
            }
        }
        Ok(catalog)
    }

    /// Match an account playlist row without fetching any audio from it. If
    /// metadata is incomplete, another account ID claims the recording, or two
    /// recordings fit, require an explicit source choice instead of guessing.
    pub fn unique_edition(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: u64,
    ) -> Option<&Recording> {
        if duration_ms == 0
            || title.trim().is_empty()
            || artist.trim().is_empty()
            || album.trim().is_empty()
        {
            return None;
        }
        let name = normalized(artist);
        if matches!(
            name.as_str(),
            "未知" | "未知歌手" | "unknown" | "unknown artist"
        ) {
            return None;
        }
        let indexes = self
            .by_edition
            .get(&(normalized(title), name, normalized(album)))?;
        let mut candidates = indexes
            .iter()
            .map(|i| &self.recordings[*i])
            .filter(|r| media::same_duration(duration_ms, r.key.duration_ms));
        let first = candidates.next()?;
        if first.key.netease_id.is_some() || candidates.next().is_some() {
            return None;
        }
        Some(first)
    }

    pub fn len(&self) -> usize {
        self.recordings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.recordings.is_empty()
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    /// Local provider or an opaque fingerprint of the configured remote endpoint and provider.
    /// Intended as the input to room invitation pinning, never the actual source URL.
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// SHA-256 of the exact bytes parsed from the selected file, not a second read.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Sorted unique remote hostnames in real entries; unused allowlist entries are omitted.
    pub fn remote_hosts(&self) -> Vec<String> {
        let mut hosts: Vec<_> = self
            .recordings
            .iter()
            .filter_map(|recording| match &recording.source {
                Source::Local(_) | Source::Embedded(_) => None,
                Source::Https { url, .. } => url.host_str().map(str::to_owned),
            })
            .collect();
        hosts.sort_unstable();
        hosts.dedup();
        hosts
    }

    pub fn get(&self, wire_id: u64) -> Option<&Recording> {
        self.by_wire
            .get(&wire_id)
            .and_then(|&i| self.recordings.get(i))
    }

    /// The ID alone is an index, not proof of the identity of an externally selected track.
    pub fn for_netease(&self, id: u64) -> Option<&Recording> {
        self.by_netease
            .get(&id)
            .and_then(|&i| self.recordings.get(i))
    }

    pub fn match_netease(&self, key: &RecordingKey) -> Result<&Recording, CatalogError> {
        let candidate = key
            .netease_id
            .and_then(|id| self.for_netease(id))
            .ok_or(CatalogError::MissingRecording)?;
        let expected = &candidate.key;
        if normalized(&key.title) != normalized(&expected.title)
            || normalized(&key.artist) != normalized(&expected.artist)
            || normalized(&key.version) != normalized(&expected.version)
            || !media::same_duration(key.duration_ms, expected.duration_ms)
        {
            return Err(CatalogError::MismatchedRecording);
        }
        Ok(candidate)
    }

    pub fn entries(&self) -> impl Iterator<Item = &Recording> {
        self.recordings.iter()
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<&Recording> {
        if query.trim().is_empty() {
            return self.entries().take(limit).collect();
        }
        let query = normalized(query);
        let tokens: Vec<_> = query.split_whitespace().collect();
        self.recordings
            .iter()
            .filter(|recording| {
                let haystack = normalized(&format!(
                    "{} {} {} {} {} {}",
                    recording.key.title,
                    recording.key.artist,
                    recording.key.version,
                    recording.album,
                    recording.track_id,
                    recording
                        .key
                        .netease_id
                        .map(|id| id.to_string())
                        .unwrap_or_default()
                ));
                tokens.iter().all(|token| haystack.contains(token))
            })
            .take(limit)
            .collect()
    }

    /// Blocking. Returns locally validated PNG/JPEG bytes. Never resolves a room-provided path.
    pub fn artwork(&self, wire_id: u64) -> Option<Vec<u8>> {
        let attachment = self.get(wire_id)?.artwork.as_ref()?;
        extras::read_artwork(&self.root, attachment)
    }

    /// Blocking. Returns locally validated UTF-8 LRC lyrics with an optional BOM removed.
    pub fn lyrics(&self, wire_id: u64) -> Option<String> {
        let attachment = self.get(wire_id)?.lyrics.as_ref()?;
        extras::read_lyrics(&self.root, attachment)
    }

    /// Blocking. Call off the UI thread. Both origin types return the untouched bytes.
    pub fn resolve(&self, wire_id: u64) -> Result<VerifiedMedia, CatalogError> {
        self.resolve_with(wire_id, media::download)
    }

    // Inject the downloader only inside this module's tests so the production
    // path can never skip host validation or use another service.
    fn resolve_with(
        &self,
        wire_id: u64,
        fetch: impl FnOnce(&url::Url, bool) -> Result<Vec<u8>, CatalogError>,
    ) -> Result<VerifiedMedia, CatalogError> {
        let recording = self.get(wire_id).ok_or(CatalogError::MissingRecording)?;
        let bytes = match &recording.source {
            Source::Embedded(bytes) => bytes.to_vec(),
            Source::Local(path) => media::read_bounded(
                media::open_under(&self.root, &self.root.join(path))?,
                MAX_MEDIA_BYTES,
            )?,
            Source::Https {
                url,
                strict_media_type,
            } => fetch(url, *strict_media_type)?,
        };

        if recording
            .checksum
            .is_some_and(|expected| Sha256::digest(&bytes)[..] != expected)
        {
            return Err(CatalogError::Integrity);
        }
        let (bytes, audio) = media::inspect_audio(bytes, Some(&recording.key))?;
        Ok(VerifiedMedia {
            bytes,
            extension: audio.extension,
            key: recording.key.clone(),
            album: if recording.album.is_empty() {
                audio.album.unwrap_or_default()
            } else {
                recording.album.clone()
            },
            duration_ms: audio.duration_ms,
            lossless: audio.lossless,
        })
    }
}
