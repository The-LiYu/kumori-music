//! Catalog ↔ player boundary. The IDs and file contents are independent of
//! NetEase account state; no media location may become a player Track.
use crate::{
    authorized::{Catalog, Recording, RecordingKey, VerifiedMedia},
    music::{Origin, Result, Track},
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Seek, Write},
    path::{Path, PathBuf},
};

/// Rapid changes can have at most two decoders/HTTP requests in flight. Only
/// the latest queued song survives; cancelled requests never enter the player.
pub struct Latest<T> {
    active: u8,
    pending: Option<T>,
}
impl<T> Default for Latest<T> {
    fn default() -> Self {
        Self {
            active: 0,
            pending: None,
        }
    }
}
impl<T> Latest<T> {
    pub fn enqueue(&mut self, item: T) -> Option<T> {
        if self.active < 2 {
            self.active += 1;
            Some(item)
        } else {
            self.pending = Some(item);
            None
        }
    }
    pub fn finish(&mut self) -> Option<T> {
        if self.pending.is_none() {
            self.active = self.active.saturating_sub(1)
        }
        self.pending.take()
    }
}

pub fn provider_pin(catalog: &Catalog) -> u128 {
    let mut h = Sha256::new();
    h.update(b"Kumori:source:v1\0");
    h.update(catalog.namespace().as_bytes());
    let hash = h.finalize();
    u128::from_be_bytes(hash[..16].try_into().expect("128-bit prefix"))
}

pub fn track(r: &Recording) -> Track {
    let name = r.display_title();
    Track {
        origin: Origin::Authorized(r.wire_id),
        name,
        artist: r.key.artist.clone(),
        album: r.album.clone(),
        milliseconds: r.key.duration_ms,
        art: None,
        artists: vec![],
        album_id: None,
    }
}

pub fn placeholder(id: u64) -> Track {
    Track {
        origin: Origin::Authorized(id),
        name: "本机缺少这条授权录音".to_owned(),
        artist: String::new(),
        album: String::new(),
        milliseconds: 0,
        art: None,
        artists: vec![],
        album_id: None,
    }
}

fn key(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn conflicts(a: &str, b: &str) -> bool {
    !a.trim().is_empty() && !b.trim().is_empty() && key(a) != key(b)
}

/// Only an explicit ID may fill missing fields. A partial match is never in
/// itself authority to play, like, upload or add to someone else's playlist.
pub fn enrich(catalog: Option<&Catalog>, tracks: &mut [Track]) {
    let Some(catalog) = catalog else { return };
    for item in tracks {
        let Origin::NetEase(id) = item.origin else {
            continue;
        };
        let Some(r) = catalog.for_netease(id) else {
            continue;
        };
        let display = track(r);
        let missing_name = item.name.trim().is_empty() || item.name == format!("网易云歌曲 {id}");
        if (!missing_name && conflicts(&item.name, &display.name))
            || conflicts(&item.artist, &display.artist)
            || conflicts(&item.album, &display.album)
            || (item.milliseconds != 0 && item.milliseconds.abs_diff(display.milliseconds) > 1000)
        {
            continue;
        }
        if missing_name {
            item.name = display.name;
        }
        if item.artist.trim().is_empty() {
            item.artist = display.artist;
        }
        if item.album.trim().is_empty() {
            item.album = display.album;
        }
        if item.milliseconds == 0 {
            item.milliseconds = display.milliseconds;
        }
    }
}

pub fn wire_for(catalog: &Catalog, item: &Track) -> Option<u64> {
    match item.origin {
        Origin::Authorized(id) => catalog.get(id).map(|r| r.wire_id),
        Origin::NetEase(id) => {
            if id == 0 || id >= (1u64 << 52) {
                return None;
            }
            let Some(r) = catalog.for_netease(id) else {
                return catalog
                    .unique_edition(&item.name, &item.artist, &item.album, item.milliseconds)
                    .map(|r| r.wire_id);
            };
            // Use an exact edition as printed by the catalog, not fuzzy text
            // matching. An ID with conflicting tags must not play another mix.
            if conflicts(&item.album, &r.album) || key(&r.display_title()) != key(&item.name) {
                return None;
            }
            catalog
                .match_netease(&RecordingKey {
                    netease_id: Some(id),
                    title: r.key.title.clone(),
                    artist: item.artist.clone(),
                    version: r.key.version.clone(),
                    duration_ms: item.milliseconds,
                })
                .ok()
                .map(|entry| entry.wire_id)
        }
        _ => None,
    }
}

pub fn search(catalog: Option<&Catalog>, query: &str, limit: usize) -> Vec<Track> {
    catalog
        .map(|cat| cat.search(query, limit).into_iter().map(track).collect())
        .unwrap_or_default()
}

pub fn merge_search(
    catalog: Option<&Catalog>,
    term: &str,
    online: Result<Vec<Track>>,
) -> Result<Vec<Track>> {
    let mut tracks = search(catalog, term, 150);
    match online {
        Ok(mut other) => {
            enrich(catalog, &mut other);
            // Preserve the positions of already-visible catalog entries while
            // the online request was in flight. The rows have distinct actions.
            tracks.append(&mut other);
            Ok(tracks)
        }
        Err(_) if !tracks.is_empty() => Ok(tracks),
        Err(e) => Err(e),
    }
}

pub fn saved_queue(tracks: &[Track], index: Option<usize>) -> Option<(Vec<Track>, usize)> {
    let index = index?;
    if matches!(tracks.get(index)?.origin, Origin::Authorized(_)) {
        return None;
    }
    let keep = |t: &&Track| !matches!(t.origin, Origin::Authorized(_));
    let before = tracks[..index].iter().filter(keep).count();
    Some((tracks.iter().filter(keep).cloned().collect(), before))
}

/// Unnamed temporary file; Rodio can seek without receiving a user path or URL.
/// The backing object is automatically closed on cancellation or decoder drop.
pub fn as_file(media: &VerifiedMedia) -> Result<File> {
    let mut file = tempfile::tempfile().map_err(|_| "无法创建临时音频文件。")?;
    file.write_all(&media.bytes)
        .and_then(|_| file.rewind())
        .map_err(|_| "音频暂存失败，请检查可用空间。")?;
    Ok(file)
}

pub fn audio_label(media: &VerifiedMedia) -> String {
    let format = media.extension.to_ascii_uppercase();
    if media.lossless {
        format!("授权曲库 · {format} 无损编码")
    } else {
        format!("授权曲库 · {format} 原始编码")
    }
}

fn destination_name(media: &VerifiedMedia) -> String {
    let mut text = format!("{} - {}", media.key.artist, media.key.title)
        .chars()
        .take(80)
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect::<String>();
    if text.trim_matches([' ', '.']).is_empty() {
        text = "Kumori".into();
    }
    format!("{}.{}", text.trim_matches([' ', '.']), media.extension)
}

pub fn save_original(catalog: &Catalog, id: u64, dir: &Path) -> Result<PathBuf> {
    let r = catalog.get(id).ok_or("本机没有这条录音。")?;
    if !r.allow_download {
        return Err("该来源没有允许保存原始文件。".into());
    }
    let media = catalog.resolve(id).map_err(|e| e.to_string())?;
    let out = dir.join(destination_name(&media));
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| "无法在所选目录创建文件。")?;
    tmp.write_all(&media.bytes)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|_| "写入失败，未保存残缺音频。")?;
    tmp.persist_noclobber(&out)
        .map_err(|e| match e.error.kind() {
            std::io::ErrorKind::AlreadyExists => "已存在同名文件，没有覆盖。",
            _ => "保存失败，请检查文件夹权限。",
        })?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    #[test]
    fn rapid_switches_bound_readers_and_keep_latest_request() {
        let mut queue = Latest::default();
        assert_eq!(queue.enqueue(1), Some(1));
        assert_eq!(queue.enqueue(2), Some(2));
        for i in 3..=99 {
            assert_eq!(queue.enqueue(i), None);
        }
        assert_eq!(queue.finish(), Some(99));
        assert_eq!(queue.finish(), None);
        assert_eq!(queue.finish(), None);
        assert_eq!(queue.enqueue(100), Some(100));
    }

    fn fixture() -> (tempfile::TempDir, Catalog) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("library.json");
        fs::write(root.path().join("fake.wav"), b"unreadable").unwrap();
        fs::write(&path,json!({"schema":1,"provider":"studio-a","recordings":[{
            "track_id":"r-1","key":{"title":"Prism","artist":"Luna","version":"original","duration_ms":5000,"netease_id":10},
            "album":"Stars","source":{"kind":"local","path":"fake.wav"},"sha256":"1".repeat(64)
        }]}).to_string()).unwrap();
        let catalog = Catalog::load(&path).unwrap();
        (root, catalog)
    }
    #[test]
    fn offline_search_keeps_ready_rows_when_online_fails() {
        let (_r, c) = fixture();
        let found = merge_search(Some(&c), "Luna", Err("disconnected".into())).unwrap();
        assert_eq!(found.len(), 1);
        assert!(matches!(found[0].origin, Origin::Authorized(_)));
        assert!(merge_search(Some(&c), "unrelated", Err("offline".into())).is_err());
        let wire = serde_json::to_string(&found).unwrap();
        assert!(!wire.contains("fake.wav") && !wire.contains("https://"));
    }
    #[test]
    fn metadata_and_matching_are_not_fuzzy() {
        let (_r, c) = fixture();
        let mut t = track(c.for_netease(10).unwrap());
        let id = wire_for(&c, &t);
        t.origin = Origin::NetEase(10);
        t.album.clear();
        enrich(Some(&c), std::slice::from_mut(&mut t));
        assert_eq!(t.album, "Stars");
        assert_eq!(wire_for(&c, &t), id);
        t.name = "Prism (Live)".into();
        t.album.clear();
        enrich(Some(&c), std::slice::from_mut(&mut t));
        assert!(t.album.is_empty());
        assert_eq!(wire_for(&c, &t), None);
        assert_eq!(wire_for(&c, &placeholder(100)), None);
    }
    #[test]
    fn unauthorized_download_is_denied_before_io_and_legacy_queue_survives() {
        let (r, c) = fixture();
        let t = track(c.for_netease(10).unwrap());
        let id = wire_for(&c, &t).unwrap();
        assert!(
            save_original(&c, id, r.path())
                .unwrap_err()
                .contains("没有允许")
        );
        let mut n = t.clone();
        n.origin = Origin::NetEase(4);
        let list = [t.clone(), n, t];
        let (saved, at) = saved_queue(&list, Some(1)).unwrap();
        assert_eq!((saved.len(), at), (1, 0));
        assert!(saved_queue(&list, Some(0)).is_none());
    }
    #[test]
    fn account_queue_resolves_a_unique_independent_recording_without_an_account_mapping() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("source.json");
        let song = json!({"track_id":"r1","key":{"title":"After Rain","artist":"Ari","version":"custom-audio","duration_ms":180000},"album":"Blue",
            "source":{"kind":"https","url":"https://music.example.org/album/song.ogg"},"sha256":"1".repeat(64)});
        let load = |songs: Vec<serde_json::Value>| {
            fs::write(&path,json!({"schema":1,"provider":"owned","allowed_https_hosts":["music.example.org"],"recordings":songs}).to_string()).unwrap();
            Catalog::load(&path).unwrap()
        };
        let cat = load(vec![song.clone()]);
        let rec = cat.entries().next().unwrap();
        let mut row = track(rec);
        row.origin = Origin::NetEase(87431);
        row.milliseconds += 90;
        assert_eq!(wire_for(&cat, &row), Some(rec.wire_id));
        let guest = placeholder(87431);
        assert_eq!(wire_for(&cat, &guest), None);
        for (field, value) in [
            ("name", "After Rain (Live)"),
            ("artist", "Another Singer"),
            ("album", "Deluxe"),
            ("album", ""),
        ] {
            let mut conflict = row.clone();
            match field {
                "name" => conflict.name = value.into(),
                "artist" => conflict.artist = value.into(),
                _ => conflict.album = value.into(),
            }
            assert_eq!(wire_for(&cat, &conflict), None);
        }
        let mut other = row.clone();
        other.milliseconds = 35000;
        assert_eq!(wire_for(&cat, &other), None);
        let mut duplicate = song.clone();
        duplicate["track_id"] = json!("r2");
        duplicate["sha256"] = json!("2".repeat(64));
        assert_eq!(
            wire_for(&load(vec![song.clone(), duplicate.clone()]), &row),
            None
        );
        duplicate["key"]["version"] = json!("Live");
        assert_eq!(wire_for(&load(vec![duplicate.clone()]), &row), None);
        duplicate["key"]["version"] = json!("original");
        duplicate["key"]["netease_id"] = json!(29);
        assert_eq!(wire_for(&load(vec![duplicate]), &row), None);
        let list = crate::lan_adapters::RoomList::project_by(&[guest, row], Some(1), |t| {
            wire_for(&cat, t)
        });
        assert_eq!(list.ids, vec![rec.wire_id]);
        assert_eq!(list.selected, Some(0));
    }
}
