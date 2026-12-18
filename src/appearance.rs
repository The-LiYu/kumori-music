//! Local appearance settings and bounded background-image import.
//! The persisted profile never contains the original file name or path.
use crate::covers::Cover;
use image::{DynamicImage, GenericImageView, ImageFormat, ImageReader};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{Cursor, Read},
    path::{Path, PathBuf},
};

const MAX_INPUT: u64 = 24 * 1024 * 1024;
const MAX_DIM: u32 = 4096;
const MAX_PIXELS: u64 = 12_000_000;
const OUTPUT: u32 = 1440;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Slot {
    #[default]
    Light,
    Dark,
}

impl Slot {
    pub(crate) fn dark(self) -> bool {
        self == Self::Dark
    }

    pub(crate) fn index(self) -> usize {
        usize::from(self.dark())
    }

    fn name(self) -> &'static str {
        if self.dark() { "dark.png" } else { "light.png" }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Mist {
    Light,
    #[default]
    Medium,
    Heavy,
}

impl Mist {
    pub(crate) fn radius(self) -> f32 {
        match self {
            Self::Light => 0.0,
            Self::Medium => 0.85,
            Self::Heavy => 2.2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Profile {
    pub image: bool,
    pub visibility: u8,
    pub mist: Mist,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            image: false,
            visibility: 75,
            mist: Mist::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Profiles {
    light: Profile,
    dark: Profile,
}

impl Profiles {
    pub(crate) fn get(self, slot: Slot) -> Profile {
        if slot.dark() { self.dark } else { self.light }
    }

    pub(crate) fn edit(&mut self, slot: Slot) -> &mut Profile {
        if slot.dark() {
            &mut self.dark
        } else {
            &mut self.light
        }
    }
}

fn image_path(state_file: &Path, slot: Slot) -> Option<PathBuf> {
    Some(state_file.parent()?.join("appearance").join(slot.name()))
}

fn invalid_image() -> String {
    "无法读取背景图。请选择 PNG、JPEG 或静态 WebP，最大 24 MiB、最长边 4096、最多 1200 万像素。"
        .into()
}

fn read_limited(path: &Path) -> Result<Vec<u8>, String> {
    let f = File::open(path).map_err(|_| invalid_image())?;
    let mut bytes = Vec::new();
    f.take(MAX_INPUT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid_image())?;
    if bytes.len() as u64 > MAX_INPUT {
        return Err(invalid_image());
    }
    Ok(bytes)
}

/// Treat extension and metadata as untrusted. Validate the actual format
/// and decoded dimensions before allocating the full raster.
fn decode(bytes: &[u8]) -> Result<DynamicImage, String> {
    let io = || {
        ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|_| invalid_image())
    };
    let reader = io()?;
    if !matches!(
        reader.format(),
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
    ) {
        return Err(invalid_image());
    }
    let (w, h) = reader.into_dimensions().map_err(|_| invalid_image())?;
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(invalid_image());
    }
    let mut reader = io()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIM);
    limits.max_image_height = Some(MAX_DIM);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|_| invalid_image())
}

fn as_cover(raster: DynamicImage) -> Cover {
    let rgba = raster.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut bgra = rgba.into_raw();
    for p in bgra.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    Cover {
        width: width as i32,
        height: height as i32,
        bgra: bgra.into(),
    }
}

#[cfg(windows)]
fn local_windows_path(path: &Path, require_file: bool) -> bool {
    use std::{
        os::windows::fs::MetadataExt,
        path::{Component, Prefix},
    };
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return false;
    };
    let drive = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
        _ => return false, // No UNC addresses, Windows devices or shell paths.
    };
    if parts.next() != Some(Component::RootDir) {
        return false;
    }
    let root = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
    // Only a local disk, removable drive, CD or RAM disk. In particular, a
    // mapped remote drive is rejected without opening the selected file.
    if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 5 | 6) {
        return false;
    }
    let mut current = PathBuf::from(format!("{}:\\", char::from(drive)));
    for part in parts {
        let Component::Normal(name) = part else {
            return false;
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_attributes() & 0x400 == 0 => {}
            Err(e) if !require_file && e.kind() == std::io::ErrorKind::NotFound => return true,
            _ => return false, // Do not follow redirects, mounts or placeholders.
        }
    }
    if require_file {
        current.is_file()
    } else {
        current.is_dir()
    }
}

#[cfg(windows)]
fn local_plain_file(path: &Path) -> bool {
    local_windows_path(path, true)
}

#[cfg(windows)]
fn local_storage(directory: &Path) -> bool {
    local_windows_path(directory, false)
}

#[cfg(not(windows))]
fn local_storage(directory: &Path) -> bool {
    directory.is_absolute()
}

#[cfg(not(windows))]
fn local_plain_file(path: &Path) -> bool {
    path.is_absolute() && fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

pub(crate) struct PendingImage {
    staged: tempfile::NamedTempFile,
    pub cover: Cover,
}

pub(crate) fn import(path: &Path, state_file: &Path, slot: Slot) -> Result<PendingImage, String> {
    if !local_plain_file(path) {
        return Err("请选择本地磁盘上的普通文件，不支持网络盘和链接。".into());
    }
    let raw = read_limited(path)?;
    let original = decode(&raw)?;
    let (w, h) = original.dimensions();
    let raster = if w.max(h) > OUTPUT {
        original.resize(OUTPUT, OUTPUT, image::imageops::FilterType::Triangle)
    } else {
        original
    };
    let target = image_path(state_file, slot).ok_or_else(invalid_image)?;
    let directory = target.parent().ok_or_else(invalid_image)?;
    if !local_storage(directory) {
        return Err("主题必须保存在本地普通目录。".into());
    }
    fs::create_dir_all(directory).map_err(|_| "无法创建本地主题目录。".to_owned())?;
    let mut staged = tempfile::NamedTempFile::new_in(directory)
        .map_err(|_| "无法创建本地主题文件。".to_owned())?;
    // Encode pixels only. Do not copy filenames, camera metadata or any
    // trailing bytes/other chunks supplied by the input.
    raster
        .write_to(staged.as_file_mut(), ImageFormat::Png)
        .map_err(|_| "无法保存本地背景图。".to_owned())?;
    staged
        .as_file()
        .sync_all()
        .map_err(|_| "无法保存本地背景图。".to_owned())?;
    Ok(PendingImage {
        staged,
        cover: as_cover(raster),
    })
}

pub(crate) fn apply_import(
    state_file: &Path,
    slot: Slot,
    image: PendingImage,
) -> Result<Cover, String> {
    let target = image_path(state_file, slot).ok_or_else(invalid_image)?;
    if !target.parent().is_some_and(local_storage) {
        return Err("主题必须保存在本地普通目录。".into());
    }
    image
        .staged
        .persist(target)
        .map_err(|_| "无法替换该主题的本地背景图。".to_owned())?;
    Ok(image.cover)
}

pub(crate) fn stored(state_file: &Path, slot: Slot) -> Option<Cover> {
    let path = image_path(state_file, slot)?;
    if !local_plain_file(&path) {
        return None;
    }
    let data = read_limited(&path).ok()?;
    let image = decode(&data).ok()?;
    let raster = image.thumbnail(OUTPUT, OUTPUT);
    Some(as_cover(raster))
}

pub(crate) fn remove(state_file: &Path, slot: Slot) -> std::io::Result<()> {
    let Some(path) = image_path(state_file, slot) else {
        return Ok(());
    };
    if !path.parent().is_some_and(local_storage) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a local theme directory",
        ));
    }
    match fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_profiles_default_and_round_trip_without_file_names() {
        let mut profiles: Profiles = serde_json::from_str("{}").unwrap();
        *profiles.edit(Slot::Light) = Profile {
            image: true,
            visibility: 85,
            mist: Mist::Light,
        };
        *profiles.edit(Slot::Dark) = Profile {
            image: false,
            visibility: 40,
            mist: Mist::Heavy,
        };
        let encoded = serde_json::to_string(&profiles).unwrap();
        assert_eq!(
            serde_json::from_str::<Profiles>(&encoded).unwrap(),
            profiles
        );
        assert!(!encoded.contains("png") && !encoded.contains("path"));
        assert_ne!(profiles.get(Slot::Light), profiles.get(Slot::Dark));
    }

    #[test]
    fn former_tint_keys_migrate_without_losing_the_background() {
        let profiles: Profiles = serde_json::from_str(r#"{"light":{"tint":[2,4,6],"image":true,"mist":"Heavy","visibility":90},"dark":{"tint":[32,34,36],"image":false}}"#).unwrap();
        assert!(profiles.get(Slot::Light).image);
        assert_eq!(profiles.get(Slot::Light).mist, Mist::Heavy);
        assert_eq!(profiles.get(Slot::Light).visibility, 90);
        assert!(!profiles.get(Slot::Dark).image);
        assert_eq!(
            profiles.get(Slot::Dark).visibility,
            Profile::default().visibility
        );
        assert!(!serde_json::to_string(&profiles).unwrap().contains("tint"));
    }

    #[test]
    fn normalized_backgrounds_belong_only_to_the_selected_profile() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("sample-original.png");
        let library = dir.path().join("library.json");
        let pixels = image::ImageBuffer::from_pixel(96, 64, image::Rgba([84u8, 151, 169, 255]));
        pixels.save(&source).unwrap();
        let staged = import(&source, &library, Slot::Light).unwrap();
        assert!(stored(&library, Slot::Light).is_none());
        let light = apply_import(&library, Slot::Light, staged).unwrap();
        assert_eq!(light.width, 96);
        assert_eq!(
            stored(&library, Slot::Light).unwrap().bgra[..4],
            [169, 151, 84, 255]
        );
        assert!(stored(&library, Slot::Dark).is_none());
        let dark = import(&source, &library, Slot::Dark).unwrap();
        apply_import(&library, Slot::Dark, dark).unwrap();
        remove(&library, Slot::Light).unwrap();
        assert!(stored(&library, Slot::Light).is_none());
        assert!(stored(&library, Slot::Dark).is_some());
        assert!(source.is_file());
    }

    #[test]
    fn malformed_oversized_and_non_image_data_are_rejected() {
        assert!(decode(b"file://sample.png").is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.png");
        let f = File::create(&path).unwrap();
        f.set_len(MAX_INPUT + 1).unwrap();
        assert!(read_limited(&path).is_err());
        let p = image::ImageBuffer::from_pixel(MAX_DIM + 1, 2, image::Rgba([0u8, 0, 0, 255]));
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(p)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        assert!(decode(bytes.get_ref()).is_err());
    }
}
