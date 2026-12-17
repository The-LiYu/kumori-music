use super::*;
use url::{Host, Url};

const CONFIG_SCHEMA: &str = "kumori-https-catalog-v1";
const RESULT_SCHEMA: &str = "kumori-https-catalog-response-v1";

pub(super) fn allowed_domains(domains: Vec<String>) -> Result<HashSet<String>, CatalogError> {
    if domains.len() > 32 {
        return Err(CatalogError::InvalidManifest(
            "HTTPS 白名单域名不能超过 32 个",
        ));
    }
    let mut allowed = HashSet::new();
    for host in domains {
        let host = host.to_ascii_lowercase();
        if !media::valid_host(&host) || !allowed.insert(host) {
            return Err(CatalogError::InvalidManifest(
                "HTTPS 白名单含无效或重复域名",
            ));
        }
    }
    Ok(allowed)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Input {
    Local(Manifest),
    Https(RemoteConfig),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteConfig {
    schema: String,
    provider: String,
    endpoint: String,
    allowed_hosts: Vec<String>,
    #[serde(default)]
    allow_download: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteResponse {
    schema: String,
    provider: String,
    recordings: Vec<RemoteTrack>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ResultInput {
    Pinned(RemoteResponse),
    Portable(PortableResponse),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PortableResponse {
    tracks: Vec<PortableTrack>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PortableTrack {
    id: u64,
    title: String,
    artist: String,
    #[serde(default)]
    album: String,
    #[serde(rename = "durationMS")]
    duration_ms: u64,
    media: String,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    allow_download: bool,
    #[serde(default, rename = "artwork")]
    _ignored_artwork: Option<String>,
    #[serde(default, rename = "allowCloudUpload")]
    _ignored_cloud_upload: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteTrack {
    key: RecordingKey,
    track_id: String,
    sha256: String,
    #[serde(default)]
    album: String,
    url: String,
    #[serde(default)]
    allow_download: bool,
}

enum Staged {
    Local(Catalog),
    Https(Remote),
}

struct Remote {
    root: PathBuf,
    digest: String,
    provider: String,
    endpoint: Url,
    allowed: HashSet<String>,
    allow_download: bool,
}

/// A prepared selection has not connected to anything. Only `load` may make a request.
pub struct PreparedCatalog(Staged);

impl fmt::Debug for PreparedCatalog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedCatalog")
            .field("provider", &self.provider())
            .field("endpoint_host", &self.endpoint_host())
            .field("allowed_hosts", &self.allowed_hosts())
            .finish()
    }
}

impl PreparedCatalog {
    #[cfg(windows)]
    pub(super) fn from_lx_manifest(raw: &[u8]) -> Result<Self, CatalogError> {
        let mut cat = Self::from_bytes(PathBuf::new(), raw)?.into_manifest()?;
        for r in &mut cat.recordings {
            let Source::Https {
                strict_media_type, ..
            } = &mut r.source
            else {
                return Err(CatalogError::UnsafeSource);
            };
            *strict_media_type = true;
        }
        Ok(Self(Staged::Local(cat)))
    }

    pub(super) fn from_script(
        root: PathBuf,
        normalized: &str,
        digest: String,
    ) -> Result<Self, CatalogError> {
        let manifest = js_source::parse_core(normalized)?;
        let mut catalog = Catalog::build_manifest(root, digest, manifest, None)?;
        for item in &mut catalog.recordings {
            let Source::Https {
                strict_media_type, ..
            } = &mut item.source
            else {
                return Err(CatalogError::UnsafeSource);
            };
            *strict_media_type = true;
        }
        Ok(Self(Staged::Local(catalog)))
    }

    pub(super) fn from_bytes(root: PathBuf, bytes: &[u8]) -> Result<Self, CatalogError> {
        let input: Input = serde_json::from_slice(bytes)
            .map_err(|_| CatalogError::InvalidManifest("JSON 格式错误或包含不支持的字段"))?;
        let digest = file_sha256(bytes);
        match input {
            Input::Local(manifest) => Ok(Self(Staged::Local(Catalog::build_manifest(
                root, digest, manifest, None,
            )?))),
            Input::Https(config) => {
                if config.schema != CONFIG_SCHEMA
                    || !good_id(&config.provider)
                    || config.allowed_hosts.is_empty()
                {
                    return Err(CatalogError::InvalidManifest(
                        "网络曲库需要正确的 schema、稳定 provider 和播放域名",
                    ));
                }
                let parsed =
                    Url::parse(&config.endpoint).map_err(|_| CatalogError::UnsafeSource)?;
                let Some(Host::Domain(domain)) = parsed.host() else {
                    return Err(CatalogError::UnsafeSource);
                };
                let endpoint_host = allowed_domains(vec![domain.to_owned()])?;
                let endpoint = endpoint_or_media(&config.endpoint, &endpoint_host)?;
                let allowed = allowed_domains(config.allowed_hosts)?;
                Ok(Self(Staged::Https(Remote {
                    root,
                    digest,
                    provider: config.provider,
                    endpoint,
                    allowed,
                    allow_download: config.allow_download,
                })))
            }
        }
    }

    pub fn provider(&self) -> &str {
        match &self.0 {
            Staged::Local(catalog) => catalog.provider(),
            Staged::Https(remote) => &remote.provider,
        }
    }

    /// The exact selected file's bytes, not the result of a later re-open or network response.
    pub fn digest(&self) -> &str {
        match &self.0 {
            Staged::Local(catalog) => catalog.digest(),
            Staged::Https(remote) => &remote.digest,
        }
    }

    pub fn endpoint_host(&self) -> Option<&str> {
        match &self.0 {
            Staged::Local(_) => None,
            Staged::Https(remote) => remote.endpoint.host_str(),
        }
    }

    /// For remote configurations these are proposed playback domains, not yet contacted.
    pub fn allowed_hosts(&self) -> Vec<String> {
        match &self.0 {
            Staged::Local(catalog) => catalog.remote_hosts(),
            Staged::Https(remote) => {
                let mut listed: Vec<_> = remote.allowed.iter().cloned().collect();
                listed.sort_unstable();
                listed
            }
        }
    }

    pub(super) fn into_manifest(self) -> Result<Catalog, CatalogError> {
        match self.0 {
            Staged::Local(catalog) => Ok(catalog),
            Staged::Https(_) => Err(CatalogError::RemoteNeedsApproval),
        }
    }

    /// Blocking, call only after approving all displayed domains or verifying stored approval
    /// for this exact config digest. For a manifest this returns the already parsed catalog.
    pub fn load(self) -> Result<Catalog, CatalogError> {
        self.load_with(media::get_catalog)
    }

    fn load_with(
        self,
        fetch: impl FnOnce(&Url) -> Result<Vec<u8>, CatalogError>,
    ) -> Result<Catalog, CatalogError> {
        let Staged::Https(source) = self.0 else {
            return self.into_manifest();
        };
        let bytes = fetch(&source.endpoint)?;
        source.parse_result(&bytes)
    }

    #[cfg(test)]
    pub(super) fn load_fixture(
        self,
        fetch: impl FnOnce(&Url) -> Result<Vec<u8>, CatalogError>,
    ) -> Result<Catalog, CatalogError> {
        self.load_with(fetch)
    }
}

fn endpoint_or_media(input: &str, allowed: &HashSet<String>) -> Result<Url, CatalogError> {
    let url = media::https_url(input, allowed)?;
    // New API configs do not accept embedded credentials, fragments, or query tokens.
    if url.query().is_some() {
        return Err(CatalogError::UnsafeSource);
    }
    Ok(url)
}

impl Remote {
    fn parse_result(self, bytes: &[u8]) -> Result<Catalog, CatalogError> {
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(CatalogError::TooLarge);
        }
        let result: ResultInput =
            serde_json::from_slice(bytes).map_err(|_| CatalogError::RemoteContent)?;
        let tracks = match result {
            ResultInput::Pinned(result) => {
                if result.schema != RESULT_SCHEMA || result.provider != self.provider {
                    return Err(CatalogError::RemoteContent);
                }
                for track in &result.recordings {
                    checksum(&track.sha256)?;
                }
                result.recordings
            }
            ResultInput::Portable(result) => {
                let mut tracks = Vec::with_capacity(result.tracks.len());
                for track in result.tracks {
                    if track.id == 0 || track.id >= (1u64 << 53) {
                        return Err(CatalogError::RemoteContent);
                    }
                    if let Some(value) = &track.sha256 {
                        checksum(value)?;
                    }
                    tracks.push(RemoteTrack {
                        key: RecordingKey {
                            netease_id: None,
                            title: track.title,
                            artist: track.artist,
                            version: "custom-audio".into(),
                            duration_ms: track.duration_ms,
                        },
                        track_id: track.id.to_string(),
                        album: track.album,
                        sha256: track.sha256.unwrap_or_default(),
                        url: track.media,
                        allow_download: track.allow_download,
                    });
                }
                tracks
            }
        };
        if tracks.is_empty() {
            return Err(CatalogError::InvalidManifest("网络曲库当前没有可用录音"));
        }
        if tracks.len() > MAX_RECORDINGS {
            return Err(CatalogError::InvalidManifest("网络曲库录音超过 5,000 项"));
        }
        let mut recordings = Vec::with_capacity(tracks.len());
        for track in tracks {
            let url = endpoint_or_media(&track.url, &self.allowed)?;
            recordings.push(ManifestRecording {
                key: track.key,
                track_id: track.track_id,
                sha256: track.sha256,
                album: track.album,
                source: ManifestSource::Https { url: url.into() },
                allow_cloud_upload: false,
                allow_download: self.allow_download && track.allow_download,
                artwork: None,
                lyrics: None,
            });
        }
        Catalog::build_manifest(
            self.root,
            self.digest,
            Manifest {
                schema: 1,
                provider: self.provider,
                allowed_https_hosts: self.allowed.into_iter().collect(),
                recordings,
            },
            Some(self.endpoint.as_str()),
        )
    }
}
