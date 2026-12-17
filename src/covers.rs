use crate::music::{Origin, Track};
use lofty::{file::TaggedFileExt, probe::Probe};
use md5::Digest;
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, SystemTime},
};

#[derive(Clone)]
pub struct Cover {
    pub width: i32,
    pub height: i32,
    pub bgra: Arc<[u8]>,
}

#[derive(Clone)]
pub struct Tile {
    pub id: u64,
    pub title: String,
    pub caption: String,
    pub art: Option<String>,
    pub target: TileTarget,
}

#[derive(Clone, Copy)]
pub enum TileTarget {
    Playlist(u64),
    Album(u64),
    Artist(u64),
    Daily,
    Radio,
}

impl TileTarget {
    pub fn origin(self) -> Option<Origin> {
        match self {
            Self::Playlist(id) => Some(Origin::Playlist(id)),
            Self::Album(id) => Some(Origin::Album(id)),
            Self::Artist(id) => Some(Origin::Artist(id)),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct Section {
    pub title: &'static str,
    pub columns: usize,
    pub tiles: Vec<Tile>,
}

pub fn apple_music() -> Section {
    // The same curated lists as YesPlayMusic v0.4.11. Covers load from the provider.
    let tiles = [
        (
            5278068783,
            "Happy Hits",
            "p2",
            "GvYQoflE99eoeGi9jG4Bsw==/109951165375336156.jpg",
        ),
        (
            5277771961,
            "中嘻合璧",
            "p2",
            "5CJeYN35LnzRDsv5Lcs0-Q==/109951165374966765.jpg",
        ),
        (
            5277965913,
            "Heartbreak Pop",
            "p1",
            "cPaBXr1wZSg86ddl47AK7Q==/109951165375130918.jpg",
        ),
        (
            5277969451,
            "Festival Bangers",
            "p2",
            "FDtX55P2NjccDna-LBj9PA==/109951165375065973.jpg",
        ),
        (
            5277778542,
            "Bedtime Beats",
            "p2",
            "hC0q2dGbOWHVfg4nkhIXPg==/109951165374881177.jpg",
        ),
    ]
    .into_iter()
    .map(|(id, title, domain, path)| Tile {
        id,
        title: title.into(),
        caption: "by Apple Music".into(),
        art: Some(format!("https://{domain}.music.126.net/{path}")),
        target: TileTarget::Playlist(id),
    })
    .collect();
    Section {
        title: "by Apple Music",
        columns: 5,
        tiles,
    }
}

pub fn for_you() -> Section {
    Section {
        title: "For You",
        columns: 2,
        tiles: vec![
            Tile {
                id: 1,
                title: "每日歌曲推荐".into(),
                caption: String::new(),
                art: None,
                target: TileTarget::Daily,
            },
            Tile {
                id: 2,
                title: "私人 FM".into(),
                caption: String::new(),
                art: None,
                target: TileTarget::Radio,
            },
        ],
    }
}

pub fn fetch(raw: &str, size: u32) -> Option<Cover> {
    let mut url = url::Url::parse(raw).ok()?;
    let host = url.host_str()?;
    if !matches!(url.scheme(), "https" | "http") || !host.ends_with(".music.126.net") {
        return None;
    }
    url.set_scheme("https").ok()?;
    url.set_query(Some(&format!("param={size}y{size}")));
    let key = url.as_str();
    if let Some(path) = cache_path(key)
        && let Ok(bytes) = fs::read(&path)
        && let Some(cover) = decode(&bytes, size)
    {
        touch(&path);
        return Some(cover);
    }
    static HTTP: OnceLock<ureq::Agent> = OnceLock::new();
    let http = HTTP.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(6))
            .redirects(0)
            .build()
    });
    let response = http.get(key).call().ok()?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(1_500_001)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 1_500_000 {
        return None;
    }
    let cover = decode(&bytes, size)?;
    if let Some(path) = cache_path(key) {
        store(&path, &bytes);
    }
    Some(cover)
}

const CACHE_LIMIT: u64 = 128 * 1024 * 1024;
const CACHE_KEEP: u64 = 96 * 1024 * 1024;

static CACHE: OnceLock<PathBuf> = OnceLock::new();
static CACHE_WRITE: Mutex<()> = Mutex::new(());

pub fn init(folder: PathBuf) {
    if CACHE.set(folder).is_ok() {
        thread::spawn(|| {
            let _write = CACHE_WRITE
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(root) = CACHE.get() {
                trim(root);
            }
        });
    }
}

fn cache_path(key: &str) -> Option<PathBuf> {
    let root = CACHE.get()?;
    let digest = format!("{:x}", md5::Md5::digest(key.as_bytes()));
    Some(root.join(format!("{digest}.img")))
}

fn touch(path: &Path) {
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_times(fs::FileTimes::new().set_modified(SystemTime::now()));
    }
}

fn store(path: &Path, bytes: &[u8]) {
    let Some(folder) = path.parent() else {
        return;
    };
    if fs::create_dir_all(folder).is_err() {
        return;
    }
    let Ok(mut file) = tempfile::NamedTempFile::new_in(folder) else {
        return;
    };
    if file.write_all(bytes).is_err() {
        return;
    }
    let _write = CACHE_WRITE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if file.persist(path).is_ok() {
        trim(folder);
    }
}

fn trim(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name();
            let hash = name.to_str()?.strip_suffix(".img")?;
            if hash.len() != 32 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            Some((modified, meta.len(), entry.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    if total <= CACHE_LIMIT {
        return;
    }
    files.sort_by_key(|(modified, _, _)| *modified);
    for (_, len, path) in files {
        if total <= CACHE_KEEP {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

pub(crate) fn decode(bytes: &[u8], size: u32) -> Option<Cover> {
    let mut image = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2400);
    limits.max_image_height = Some(2400);
    limits.max_alloc = Some(24 * 1024 * 1024);
    image.limits(limits);
    let image = image.decode().ok()?.thumbnail(size, size).to_rgba8();
    let (width, height) = image.dimensions();
    let mut bgra = image.into_raw();
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Some(Cover {
        width: width as i32,
        height: height as i32,
        bgra: bgra.into(),
    })
}

pub fn playlist_card(item: &serde_json::Value) -> Option<Tile> {
    let id = item["id"].as_u64()?;
    Some(Tile {
        id,
        title: item["name"].as_str()?.into(),
        caption: item["copywriter"]
            .as_str()
            .or_else(|| item["updateFrequency"].as_str())
            .unwrap_or_default()
            .into(),
        art: item["picUrl"]
            .as_str()
            .or_else(|| item["coverImgUrl"].as_str())
            .map(str::to_owned),
        target: TileTarget::Playlist(id),
    })
}

pub fn album_card(item: &serde_json::Value) -> Option<Tile> {
    let id = item["id"].as_u64()?;
    Some(Tile {
        id,
        title: item["name"].as_str()?.into(),
        caption: item["artist"]["name"].as_str().unwrap_or_default().into(),
        art: item["picUrl"].as_str().map(str::to_owned),
        target: TileTarget::Album(id),
    })
}

pub fn artist_card(item: &serde_json::Value) -> Option<Tile> {
    let id = item["id"].as_u64()?;
    Some(Tile {
        id,
        title: item["name"].as_str()?.into(),
        caption: String::new(),
        art: item["picUrl"]
            .as_str()
            .or_else(|| item["img1v1Url"].as_str())
            .map(str::to_owned),
        target: TileTarget::Artist(id),
    })
}

pub fn track_artwork(track: &Track, size: u32) -> Option<Cover> {
    if let Origin::Local(path) = &track.origin {
        let file = Probe::open(path).ok()?.read().ok()?;
        let picture = file
            .primary_tag()
            .or_else(|| file.first_tag())?
            .pictures()
            .first()?;
        return decode(picture.data(), size);
    }
    if let Some(url) = &track.art {
        return fetch(url, size);
    }
    let Origin::NetEase(id) = track.origin else {
        return None;
    };
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .build();
    let response = agent
        .get("https://music.163.com/api/song/detail/")
        .query("id", &id.to_string())
        .query("ids", &format!("[{id}]"))
        .call()
        .ok()?;
    let result: serde_json::Value =
        serde_json::from_reader(response.into_reader().take(512 * 1024)).ok()?;
    fetch(result["songs"][0]["album"]["picUrl"].as_str()?, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_cache_round_trips_bytes_and_keys_by_url() {
        let folder = tempfile::tempdir().unwrap();
        init(folder.path().to_path_buf());
        let key = "https://p1.music.126.net/demo.jpg?param=192y192";
        let path = cache_path(key).expect("cache path");
        store(&path, b"jpeg-bytes");
        assert_eq!(fs::read(&path).unwrap(), b"jpeg-bytes");
        assert_eq!(cache_path(key).unwrap(), path);
        assert_ne!(
            cache_path("https://p1.music.126.net/demo.jpg?param=512y512").unwrap(),
            path
        );
    }

    #[test]
    fn new_cover_trims_cache_when_it_crosses_the_limit() {
        let folder = tempfile::tempdir().unwrap();
        let original = folder.path().join("00000000000000000000000000000001.img");
        let existing = fs::File::create(&original).unwrap();
        existing.set_len(CACHE_LIMIT).unwrap();
        existing
            .set_times(fs::FileTimes::new().set_modified(SystemTime::UNIX_EPOCH))
            .unwrap();
        drop(existing);
        let unrelated = folder.path().join("notes.txt");
        fs::write(&unrelated, b"keep").unwrap();
        let incoming = folder.path().join("00000000000000000000000000000002.img");

        store(&incoming, b"new");

        assert!(!original.exists());
        assert_eq!(fs::read(incoming).unwrap(), b"new");
        assert_eq!(fs::read(unrelated).unwrap(), b"keep");
    }
}
