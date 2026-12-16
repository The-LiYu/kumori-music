use super::*;
use std::{
    fs::{self, Metadata},
    io::Write,
};

const LOCAL_PROVIDER: &str = "kumori-local-v1";

fn plain(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Do not import Windows symlinks, junctions or placeholders.
        if metadata.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}

fn audio_suffix(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "wav" | "wave" | "flac" | "mp3" | "m4a" | "mp4" | "ogg" | "oga" | "aac"
            )
        })
}

fn from_file(root: &Path, path: &Path) -> Result<ManifestRecording, CatalogError> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(CatalogError::UnsafeSource)?;
    // On Unix backslash is legal in a filename but would become a separator in portable JSON.
    if name.contains('\\') || media::relative_path(name)?.components().count() != 1 {
        return Err(CatalogError::UnsafeSource);
    }
    let meta = fs::symlink_metadata(path).map_err(|_| CatalogError::Unavailable)?;
    if !plain(&meta) || !meta.is_file() {
        return Err(CatalogError::UnsafeSource);
    }
    if meta.len() > MAX_MEDIA_BYTES {
        return Err(CatalogError::TooLarge);
    }
    let bytes = media::read_bounded(media::open_under(root, path)?, MAX_MEDIA_BYTES)?;
    let sha256 = file_sha256(&bytes);
    let (_, audio) = media::inspect_audio(bytes, None)?;
    let title = audio.title.or_else(|| {
        path.file_stem()
            .and_then(|name| name.to_str())
            .filter(|name| good_text(name, 512))
            .map(str::to_owned)
    });
    Ok(ManifestRecording {
        key: RecordingKey {
            netease_id: None,
            title: title.unwrap_or_else(|| "未命名录音".into()),
            artist: audio.artist.unwrap_or_else(|| "未知歌手".into()),
            version: "local-file".into(),
            duration_ms: audio.duration_ms,
        },
        track_id: sha256.clone(),
        sha256,
        album: audio.album.unwrap_or_default(),
        source: ManifestSource::Local {
            path: name.to_owned(),
        },
        allow_cloud_upload: false,
        allow_download: true,
        artwork: extras::find_neighbor(root, path, extras::Kind::Artwork),
        lyrics: extras::find_neighbor(root, path, extras::Kind::Lyrics),
    })
}

impl Catalog {
    /// Create a new manifest in the explicitly selected local folder.
    /// Call off the UI thread. Scans the first level only and never replaces a file.
    pub fn create_local(folder: &Path) -> Result<(PathBuf, usize, usize), CatalogError> {
        media::check_local(folder)?;
        media::reject_links(folder, None)?;
        let input_metadata = fs::symlink_metadata(folder).map_err(|_| CatalogError::Unavailable)?;
        if !plain(&input_metadata) || !input_metadata.is_dir() {
            return Err(CatalogError::UnsafeSource);
        }
        let root = folder
            .canonicalize()
            .map_err(|_| CatalogError::Unavailable)?;
        media::check_local(&root)?;
        let mut files = fs::read_dir(&root)
            .map_err(|_| CatalogError::Unavailable)?
            .map(|entry| entry.map(|item| item.path()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| CatalogError::Unavailable)?;
        files.sort_unstable();

        let mut recordings = Vec::new();
        let mut digests = HashSet::new();
        let mut skipped = 0;
        let mut json_bytes = 128;
        for file in files.into_iter().filter(|path| audio_suffix(path)) {
            if fs::symlink_metadata(&file).is_ok_and(|metadata| metadata.is_dir()) {
                continue;
            }
            match from_file(&root, &file) {
                Ok(track) if recordings.len() < MAX_RECORDINGS => {
                    let entry_bytes = serde_json::to_vec_pretty(&track)
                        .map_err(|_| CatalogError::InvalidManifest("无法序列化本机曲目"))?
                        .len()
                        + 128;
                    if json_bytes + entry_bytes as u64 > MAX_MANIFEST_BYTES
                        || !digests.insert(track.sha256.clone())
                    {
                        skipped += 1;
                        continue;
                    }
                    json_bytes += entry_bytes as u64;
                    recordings.push(track);
                }
                _ => skipped += 1,
            }
        }
        if recordings.is_empty() {
            return Err(CatalogError::NoLocalAudio);
        }
        let manifest = Manifest {
            schema: 1,
            provider: LOCAL_PROVIDER.into(),
            allowed_https_hosts: vec![],
            recordings,
        };
        let payload = serde_json::to_vec_pretty(&manifest)
            .map_err(|_| CatalogError::InvalidManifest("无法生成本机曲库 JSON"))?;
        if payload.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(CatalogError::TooLarge);
        }
        let mut temporary =
            tempfile::NamedTempFile::new_in(&root).map_err(|_| CatalogError::Unavailable)?;
        temporary
            .write_all(&payload)
            .map_err(|_| CatalogError::Unavailable)?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|_| CatalogError::Unavailable)?;
        for attempt in 1..=1000 {
            let name = if attempt == 1 {
                "kumori-catalog.json".to_owned()
            } else {
                format!("kumori-catalog-{attempt}.json")
            };
            let path = root.join(name);
            match temporary.persist_noclobber(&path) {
                Ok(_) => return Ok((path, manifest.recordings.len(), skipped)),
                Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    temporary = err.file
                }
                Err(_) => return Err(CatalogError::Unavailable),
            }
        }
        Err(CatalogError::InvalidManifest("本机曲库文件名均已占用"))
    }
}
