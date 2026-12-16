use super::{CatalogError, media};
use image::{ImageFormat, ImageReader, Limits};
use std::{
    fmt,
    io::Cursor,
    path::{Path, PathBuf},
};

const MAX_ART_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LYRIC_BYTES: u64 = 512 * 1024;

#[derive(Clone)]
pub(super) struct Attachment {
    path: PathBuf,
    artwork_format: Option<ImageFormat>,
}

impl fmt::Debug for Attachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LocalAttachment")
    }
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Artwork,
    Lyrics,
}

pub(super) fn parse(value: Option<String>, kind: Kind) -> Result<Option<Attachment>, CatalogError> {
    value
        .map(|value| {
            let path = media::relative_path(&value)?;
            let ext = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let artwork_format = match (kind, ext.as_str()) {
                (Kind::Artwork, "png") => Some(ImageFormat::Png),
                (Kind::Artwork, "jpg" | "jpeg") => Some(ImageFormat::Jpeg),
                (Kind::Lyrics, "lrc") => None,
                _ => {
                    return Err(CatalogError::InvalidManifest(
                        "配图必须为 PNG/JPG，歌词必须为 LRC",
                    ));
                }
            };
            Ok(Attachment {
                path,
                artwork_format,
            })
        })
        .transpose()
}

fn read(root: &Path, attachment: &Attachment, limit: u64) -> Option<Vec<u8>> {
    let file = media::open_under(root, &root.join(&attachment.path)).ok()?;
    if file.metadata().ok()?.len() > limit {
        return None;
    }
    media::read_bounded(file, limit).ok()
}

pub(super) fn read_artwork(root: &Path, attachment: &Attachment) -> Option<Vec<u8>> {
    let bytes = read(root, attachment, MAX_ART_BYTES)?;
    let format = attachment.artwork_format?;
    if image::guess_format(&bytes).ok()? != format {
        return None;
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes.as_slice()), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()?;
    Some(bytes)
}

fn timestamp(line: &str) -> bool {
    let Some((stamp, _)) = line
        .trim_start()
        .strip_prefix('[')
        .and_then(|s| s.split_once(']'))
    else {
        return false;
    };
    let Some((min, seconds)) = stamp.split_once(':') else {
        return false;
    };
    if !(1..=4).contains(&min.len()) || !min.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let (sec, fraction) = seconds
        .split_once(['.', ':'])
        .map_or((seconds, None), |(sec, frac)| (sec, Some(frac)));
    (1..=2).contains(&sec.len())
        && sec.bytes().all(|b| b.is_ascii_digit())
        && sec.parse::<u8>().is_ok_and(|value| value < 60)
        && fraction.is_none_or(|frac| {
            (1..=3).contains(&frac.len()) && frac.bytes().all(|b| b.is_ascii_digit())
        })
}

pub(super) fn read_lyrics(root: &Path, attachment: &Attachment) -> Option<String> {
    let bytes = read(root, attachment, MAX_LYRIC_BYTES)?;
    let mut value = String::from_utf8(bytes).ok()?;
    if value.starts_with('\u{feff}') {
        value.drain(..3);
    }
    if value
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        || !value.lines().any(timestamp)
    {
        return None;
    }
    Some(value)
}

pub(super) fn find_neighbor(root: &Path, audio: &Path, kind: Kind) -> Option<String> {
    let extensions: &[&str] = match kind {
        Kind::Artwork => &["png", "jpg", "jpeg"],
        Kind::Lyrics => &["lrc"],
    };
    for ext in extensions {
        let neighbor = audio.with_extension(ext);
        let name = neighbor.file_name()?.to_str()?.to_owned();
        let Some(attachment) = parse(Some(name.clone()), kind).ok().flatten() else {
            continue;
        };
        let valid = match kind {
            Kind::Artwork => read_artwork(root, &attachment).is_some(),
            Kind::Lyrics => read_lyrics(root, &attachment).is_some(),
        };
        if valid {
            return Some(name);
        }
    }
    None
}
