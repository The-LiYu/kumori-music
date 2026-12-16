//! Account-scoped links from separately licensed catalog recordings to NetEase.
//! A link is a library-action target, never authority to play or redistribute audio.

use super::{Session, body, client, execute};
use crate::{
    authorized::{Catalog, Recording, RecordingKey},
    music::{self, Origin, Result, Track},
};
use ncm_api_rs::Query;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
enum LinkKind {
    Catalog,
    Cloud,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LinkTarget {
    account: u64,
    song: u64,
    kind: LinkKind,
}

impl LinkTarget {
    pub fn song_id(&self) -> u64 {
        self.song
    }

    pub fn is_cloud(&self) -> bool {
        self.kind == LinkKind::Cloud
    }

    fn check_account(&self, account: u64) -> Result<()> {
        if account == 0 || self.account != account || self.song == 0 {
            return Err("歌曲关联不属于当前网易云账号。".into());
        }
        Ok(())
    }
}

/// One-time confirmation for the current account and exact catalog recording.
/// Create this only in response to a successful user confirmation, never as a default.
#[derive(Debug)]
pub struct UploadApproval {
    account: u64,
    wire_id: u64,
}

impl UploadApproval {
    pub fn explicit(account: u64, wire_id: u64) -> Self {
        Self { account, wire_id }
    }
}

type AccountLinks = BTreeMap<u64, BTreeMap<u64, LinkTarget>>;
static SAVE_LINKS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Debug)]
pub struct LinkStore {
    path: PathBuf,
    links: AccountLinks,
}

impl LinkStore {
    pub fn read(library_path: &Path) -> Result<Self> {
        let path = library_path.with_file_name("catalog-links.dat");
        let links = match fs::read(&path) {
            Ok(mut encrypted) => {
                let mut bytes = super::dpapi(&mut encrypted, false)
                    .map_err(|_| "无法解锁歌曲关联。".to_string())?;
                let parsed = serde_json::from_slice(&bytes);
                bytes.fill(0);
                parsed.map_err(|_| "歌曲关联记录损坏。".to_string())?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(_) => return Err("无法读取歌曲关联。".into()),
        };
        Ok(Self { path, links })
    }

    pub fn cached(&self, account: u64, recording: &Recording) -> Option<LinkTarget> {
        let target = self.links.get(&account)?.get(&recording.wire_id)?;
        target.check_account(account).ok()?;
        Some(target.clone())
    }

    fn remember(&mut self, wire_id: u64, target: &LinkTarget) -> Result<()> {
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        // A cancelled worker may still finish a catalog read after an account
        // switch. Merge with the latest file so it cannot discard other links.
        let _guard = SAVE_LINKS
            .lock()
            .map_err(|_| "无法保存歌曲关联。".to_string())?;
        let mut updated = Self::read(&self.path)?.links;
        updated
            .entry(target.account)
            .or_default()
            .insert(wire_id, target.clone());
        let mut bytes =
            serde_json::to_vec(&updated).map_err(|_| "无法保存歌曲关联。".to_string())?;
        let encrypted = super::dpapi(&mut bytes, true);
        bytes.fill(0);
        fs::create_dir_all(parent).map_err(|_| "无法创建歌曲关联目录。".to_string())?;
        let mut file = tempfile::NamedTempFile::new_in(parent)
            .map_err(|_| "无法保存歌曲关联。".to_string())?;
        file.write_all(&encrypted.map_err(|_| "无法保护歌曲关联。".to_string())?)
            .and_then(|_| file.as_file().sync_all())
            .map_err(|_| "无法保存歌曲关联。".to_string())?;
        file.persist(&self.path)
            .map_err(|_| "无法保存歌曲关联。".to_string())?;
        self.links = updated;
        Ok(())
    }

    /// An asserted ID is verified against the recording, not used blindly.
    /// For an unlinked recording, only a unique strict catalog match is sufficient.
    pub fn resolve(
        &mut self,
        session: &Session,
        recording: &Recording,
    ) -> Result<Option<LinkTarget>> {
        let account = session.id();
        if account == 0 {
            return Err("请先登录网易云。".into());
        }
        if let Some(target) = self.cached(account, recording) {
            return Ok(Some(target));
        }
        let id = match recording.key.netease_id {
            Some(id) => verify_claim(
                id,
                &recording.key,
                &recording.album,
                &super::collection_tracks(&[id], Some(session))?,
            )?,
            None => {
                let candidates = search_candidates(session, &recording.key)?;
                let Some(id) = strict_pick(&recording.key, &recording.album, &candidates)? else {
                    return Ok(None);
                };
                // Confirm the finalized target against the full song detail response.
                verify_claim(
                    id,
                    &recording.key,
                    &recording.album,
                    &super::collection_tracks(&[id], Some(session))?,
                )?
            }
        };
        let target = LinkTarget {
            account,
            song: id,
            kind: LinkKind::Catalog,
        };
        self.remember(recording.wire_id, &target)?;
        Ok(Some(target))
    }

    /// Only called after a distinct UI confirmation to import on this account.
    /// Does not grant media access or share cloud IDs/audio with other room members.
    pub fn import_guarded(
        &mut self,
        session: &Session,
        catalog: &Catalog,
        recording: &Recording,
        approval: UploadApproval,
        still_current: impl Fn() -> bool,
    ) -> Result<LinkTarget> {
        let account = session.id();
        let canonical = catalog
            .get(recording.wire_id)
            .ok_or_else(|| "该歌曲不在当前授权目录。".to_string())?;
        check_import(
            account,
            canonical.wire_id,
            canonical.allow_cloud_upload,
            &approval,
        )?;
        if !still_current() {
            return Err("当前账号或授权目录已改变，未上传音频。".into());
        }
        // Re-check before any transfer. In particular, do not upload to work
        // around an ambiguous match or a failed NetEase catalog request.
        if let Some(target) = self.resolve(session, canonical)? {
            return Ok(target);
        }
        if !still_current() {
            return Err("当前账号或授权目录已改变，未上传音频。".into());
        }
        let media = catalog
            .resolve(canonical.wire_id)
            .map_err(|error| error.to_string())?;
        if !matches!(
            media.extension,
            "mp3" | "flac" | "m4a" | "wav" | "aac" | "ogg" | "aif" | "aiff"
        ) {
            return Err("此授权音频格式无法上传至云盘。".into());
        }
        let suffix = format!(".{}", media.extension);
        let mut staged = tempfile::Builder::new()
            .prefix("Kumori-")
            .suffix(&suffix)
            .tempfile()
            .map_err(|_| "无法临时准备授权音频。".to_string())?;
        staged
            .write_all(&media.bytes)
            .and_then(|_| staged.as_file().sync_all())
            .map_err(|_| "无法临时准备授权音频。".to_string())?;
        let title = cloud_title(&media.key);
        let metadata = super::CloudMetadata {
            title: &title,
            artist: &media.key.artist,
            album: if media.album.is_empty() {
                "未知专辑"
            } else {
                &media.album
            },
        };
        let song =
            super::upload_cloud(session, staged.path(), Some(metadata))?.ok_or_else(|| {
                "云盘可能已上传，但未返回可确认的歌曲 ID，请先检查云盘，不要重复上传。".to_string()
            })?;
        let target = LinkTarget {
            account,
            song,
            kind: LinkKind::Cloud,
        };
        self.remember(canonical.wire_id, &target)
            .map_err(|_| "云盘已上传，但关联未保存，请先检查云盘，不要重复上传。".to_string())?;
        Ok(target)
    }
}

fn check_import(
    account: u64,
    wire_id: u64,
    allowed: bool,
    approval: &UploadApproval,
) -> Result<()> {
    if !allowed {
        return Err("此来源未授权将音频上传到云盘。".into());
    }
    if account == 0 || wire_id == 0 || approval.account != account || approval.wire_id != wire_id {
        return Err("请为当前账号和这首歌单独确认上传。".into());
    }
    Ok(())
}

fn search_candidates(session: &Session, key: &RecordingKey) -> Result<Vec<Track>> {
    let keywords = format!("{} {}", key.title, key.artist);
    let mut tracks = Vec::new();
    const LIMIT: u64 = 60;
    const MAX_PAGES: u64 = 5;
    for page in 0..MAX_PAGES {
        let query = Query::new()
            .param("keywords", &keywords)
            .param("type", "1")
            .param("limit", &LIMIT.to_string())
            .param("offset", &(LIMIT * page).to_string());
        let payload = body(execute(client(Some(session)).cloudsearch(&query))?)?;
        let result = &payload["result"];
        let total = result["songCount"]
            .as_u64()
            .ok_or_else(|| "网易云未返回完整的目录匹配结果。".to_string())?;
        if total == 0 && page == 0 {
            return Ok(tracks);
        }
        let songs = result["songs"]
            .as_array()
            .ok_or_else(|| "网易云未返回完整的目录匹配结果。".to_string())?;
        if songs.is_empty() {
            break;
        }
        let parsed = music::track_list(&result["songs"]);
        if parsed.len() != songs.len() {
            break;
        }
        tracks.extend(parsed);
        if u64::try_from(tracks.len()).ok() == Some(total) {
            let mut ids = std::collections::HashSet::new();
            if tracks.iter().all(
                |track| matches!(track.origin, Origin::NetEase(id) if id != 0 && ids.insert(id)),
            ) {
                return Ok(tracks);
            }
            break;
        }
        if songs.len() != LIMIT as usize {
            break;
        }
    }
    Err("无法完整核对目录，未关联歌曲，也不会自动上传。".into())
}

fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn provenance_version(version: &str) -> bool {
    matches!(version, "" | "original" | "local-file" | "custom-audio")
}

fn cloud_title(key: &RecordingKey) -> String {
    let title = normalized(&key.title);
    let version = normalized(&key.version);
    if provenance_version(&version) || tagged_title(&title, &version, &title) {
        key.title.clone()
    } else {
        format!("{} ({})", key.title, key.version)
    }
}

fn tagged_title(title: &str, version: &str, candidate: &str) -> bool {
    if provenance_version(version) {
        return title == candidate;
    }
    // Some catalog providers store editions separately whereas NetEase often
    // appends them to the display name. Never discard live/remix/version suffixes.
    [
        (" (", ")"),
        ("(", ")"),
        (" （", "）"),
        ("（", "）"),
        (" [", "]"),
        ("[", "]"),
        (" - ", ""),
    ]
    .into_iter()
    .any(|(open, close)| {
        let suffix = format!("{open}{version}{close}");
        candidate == format!("{title}{suffix}") || title == candidate && title.ends_with(&suffix)
    })
}

fn same_recording(key: &RecordingKey, album: &str, track: &Track) -> bool {
    let title = normalized(&key.title);
    let artist = normalized(&key.artist);
    let album = normalized(album);
    !title.is_empty()
        && !artist.is_empty()
        && key.duration_ms > 0
        && track.milliseconds > 0
        && key.duration_ms.abs_diff(track.milliseconds) <= 1_000
        && artist == normalized(&track.artist)
        && (if album.is_empty() {
            key.netease_id.is_some()
        } else {
            album == normalized(&track.album)
        })
        && tagged_title(&title, &normalized(&key.version), &normalized(&track.name))
}

fn strict_pick(key: &RecordingKey, album: &str, candidates: &[Track]) -> Result<Option<u64>> {
    let mut found = None;
    for track in candidates
        .iter()
        .filter(|track| same_recording(key, album, track))
    {
        if let Origin::NetEase(id) = track.origin {
            if id == 0 {
                continue;
            }
            if found.is_some_and(|previous| previous != id) {
                return Err("目录里有多条可能是同一录音的歌曲，未自动关联或上传。".into());
            }
            found = Some(id);
        }
    }
    Ok(found)
}

fn verify_claim(id: u64, key: &RecordingKey, album: &str, candidates: &[Track]) -> Result<u64> {
    match strict_pick(key, album, candidates)? {
        Some(actual) if actual == id => Ok(id),
        _ => Err("网易云 ID 对应的录音与授权目录不一致，未关联歌曲。".into()),
    }
}

pub fn like(session: &Session, target: &LinkTarget, enabled: bool) -> Result<()> {
    target.check_account(session.id())?;
    super::like(session, target.song, enabled)
}

pub fn add_to_playlist(session: &Session, target: &LinkTarget, playlist: u64) -> Result<()> {
    target.check_account(session.id())?;
    if playlist == 0 {
        return Err("请先选择歌单。".into());
    }
    super::edit(
        session,
        super::Edit::Tracks {
            playlist,
            song: target.song,
            add: true,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> RecordingKey {
        RecordingKey {
            netease_id: None,
            title: "Night Flight".into(),
            artist: "Demo Artist".into(),
            version: String::new(),
            duration_ms: 160_000,
        }
    }

    fn track(id: u64, name: &str, duration: u64) -> Track {
        Track {
            origin: Origin::NetEase(id),
            name: name.into(),
            artist: "Demo Artist".into(),
            album: "Demo Album".into(),
            milliseconds: duration,
            art: None,
            artists: Vec::new(),
            album_id: None,
        }
    }

    #[test]
    fn selects_only_unique_full_recording_match() {
        assert_eq!(
            strict_pick(
                &key(),
                "Demo Album",
                &[
                    track(50, "Night Flight (Live)", 160_000),
                    track(70, "Night Flight", 161_000)
                ],
            ),
            Ok(Some(70)),
        );
        assert_eq!(
            strict_pick(
                &key(),
                "Different album",
                &[track(70, "Night Flight", 160_000)]
            ),
            Ok(None)
        );
        assert_eq!(
            strict_pick(&key(), "Demo Album", &[track(70, "Night Flight", 0)]),
            Ok(None)
        );
        assert!(
            strict_pick(
                &key(),
                "Demo Album",
                &[
                    track(70, "Night Flight", 161_000),
                    track(80, "Night Flight", 160_000)
                ],
            )
            .is_err()
        );
    }

    #[test]
    fn claimed_id_is_never_used_without_matching_recording() {
        let mut claimed = key();
        claimed.netease_id = Some(23);
        claimed.version = "Live".into();
        assert!(
            verify_claim(
                23,
                &claimed,
                "Demo Album",
                &[track(23, "Night Flight", 160_000)]
            )
            .is_err()
        );
        assert!(
            verify_claim(
                23,
                &claimed,
                "Demo Album",
                &[track(24, "Night Flight (Live)", 160_000)]
            )
            .is_err()
        );
        assert_eq!(
            verify_claim(
                23,
                &claimed,
                "Demo Album",
                &[track(23, "Night Flight (Live)", 160_000)]
            ),
            Ok(23),
        );
    }

    #[test]
    fn provenance_labels_keep_the_full_title_and_only_claimed_ids_can_omit_album() {
        let mut recording = key();
        for tag in ["original", "LOCAL-FILE", "custom-audio"] {
            recording.version = tag.into();
            assert_eq!(cloud_title(&recording), "Night Flight");
            assert_eq!(
                strict_pick(&recording, "", &[track(23, "Night Flight", 160_000)]),
                Ok(None)
            );
            assert_eq!(
                strict_pick(
                    &recording,
                    "Demo Album",
                    &[track(23, "Night Flight", 160_000)]
                ),
                Ok(Some(23))
            );
            assert_eq!(
                strict_pick(
                    &recording,
                    "Demo Album",
                    &[track(23, "Night Flight [Live]", 160_000)]
                ),
                Ok(None)
            );
            let mut claimed = recording.clone();
            claimed.netease_id = Some(23);
            assert_eq!(
                verify_claim(23, &claimed, "", &[track(23, "Night Flight", 160_000)]),
                Ok(23)
            );
        }
    }

    #[test]
    fn import_updates_metadata_without_losing_recording_version() {
        let mut recording = key();
        recording.version = "Live".into();
        assert_eq!(cloud_title(&recording), "Night Flight (Live)");
        recording.title = "Night Flight (Live)".into();
        assert_eq!(cloud_title(&recording), "Night Flight (Live)");
    }

    #[test]
    fn import_requires_both_entitlement_and_exact_consent() {
        let approval = UploadApproval::explicit(17, 23);
        assert!(check_import(17, 23, false, &approval).is_err());
        assert!(check_import(18, 23, true, &approval).is_err());
        assert!(check_import(17, 24, true, &approval).is_err());
        assert_eq!(check_import(17, 23, true, &approval), Ok(()));
    }

    #[test]
    fn linked_target_is_not_reusable_across_accounts() {
        let target = LinkTarget {
            account: 10,
            song: 100,
            kind: LinkKind::Cloud,
        };
        assert_eq!(target.check_account(10), Ok(()));
        assert!(target.check_account(11).is_err());
        assert!(target.check_account(0).is_err());
    }

    #[test]
    fn cloud_confirm_uses_private_song_id_not_catalog_or_upload_ids() {
        let cloud_song = serde_json::json!({
            "songId":"23", "songName":"Night Flight", "artist":"Demo Artist", "album":"Demo Album",
            "simpleSong":{"id":999}, "resourceId":40, "md5":"abc"
        });
        let payload = serde_json::json!({"data":[cloud_song.clone()]});
        let check = |data: &serde_json::Value, id, hash: &str| {
            super::super::verified_cloud_id(
                data,
                id,
                "Night Flight",
                "Demo Artist",
                "Demo Album",
                hash,
            )
        };
        assert_eq!(check(&payload, 23, "ABC"), Some(23));
        assert_eq!(check(&payload, 999, "abc"), None);
        assert_eq!(check(&payload, 40, "abc"), None);
        assert_eq!(check(&payload, 23, "wrong"), None);
        let mut wrong_song = cloud_song.clone();
        wrong_song["songName"] = "A different recording".into();
        assert_eq!(
            check(&serde_json::json!({"data":[wrong_song]}), 23, "abc"),
            None
        );
        assert_eq!(
            check(
                &serde_json::json!({"data":[cloud_song.clone(), cloud_song]}),
                23,
                "abc"
            ),
            None
        );
    }

    #[test]
    fn cloud_publish_does_not_bind_resource_or_conflicting_ids() {
        let published = super::super::published_cloud_id;
        assert_eq!(
            published(&serde_json::json!({"privateCloud":{"songId":"50"}}), "42"),
            Some(50)
        );
        assert_eq!(
            published(
                &serde_json::json!({"resourceId":40, "simpleSong":{"id":999}}),
                "42"
            ),
            Some(42)
        );
        assert_eq!(
            published(
                &serde_json::json!({"songId":43,"privateCloud":{"songId":"50"}}),
                "42"
            ),
            None
        );
        assert_eq!(published(&serde_json::json!({"resourceId":40}), "0"), None);
    }
}
