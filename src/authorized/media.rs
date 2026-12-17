use super::{CatalogError as E, MAX_MEDIA_BYTES, RecordingKey, normalized};
use lofty::{
    file::{AudioFile, FileType, TaggedFileExt},
    mp4::{Mp4Codec, Mp4File},
    mpeg::{Layer, MpegFile},
    probe::Probe,
    tag::Accessor,
};
use rodio::{Decoder, Source};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Cursor, Read},
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use url::{Host, Url};

pub(super) fn relative_path(input: &str) -> Result<PathBuf, E> {
    let mut path = PathBuf::new();
    if input.len() > 1024 {
        return Err(E::UnsafeSource);
    }
    for part in input.split(['/', '\\']) {
        if part.is_empty()
            || part.starts_with(' ')
            || part.ends_with(['.', ' '])
            || part
                .chars()
                .any(|c| c.is_control() || ":*?\"<>|".contains(c))
        {
            return Err(E::UnsafeSource);
        }
        // First name before any extension may be a DOS device (also on a drive path).
        let stem = part
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        if matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        }) {
            return Err(E::UnsafeSource);
        }
        path.push(part);
    }
    Ok(path)
}

pub(super) fn check_local(path: &Path) -> Result<(), E> {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let path = if path.is_relative() {
            std::env::current_dir()
                .map_err(|_| E::Unavailable)?
                .join(path)
        } else {
            path.to_path_buf()
        };
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return Err(E::UnsafeSource);
        };
        let drive = match prefix.kind() {
            Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive,
            _ => return Err(E::UnsafeSource), // no UNC, namespaces, or named pipes
        };
        let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetDriveTypeW(root: *const u16) -> u32;
        }
        // DRIVE_REMOVABLE, DRIVE_FIXED, DRIVE_CDROM and DRIVE_RAMDISK only.
        if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 5 | 6) {
            return Err(E::UnsafeSource);
        }
    }
    #[cfg(not(windows))]
    let _ = path;
    Ok(())
}

fn final_path(file: &File) -> Result<PathBuf, E> {
    #[cfg(windows)]
    {
        use std::{
            ffi::OsString,
            os::windows::{ffi::OsStringExt, io::AsRawHandle},
        };
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetFinalPathNameByHandleW(
                handle: *mut core::ffi::c_void,
                path: *mut u16,
                capacity: u32,
                flags: u32,
            ) -> u32;
        }
        let mut wide = vec![0u16; 32768];
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                wide.as_mut_ptr(),
                wide.len() as u32,
                0,
            )
        } as usize;
        if length == 0 || length >= wide.len() {
            return Err(E::UnsafeSource);
        }
        Ok(PathBuf::from(OsString::from_wide(&wide[..length])))
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
            .map_err(|_| E::UnsafeSource)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = file;
        Err(E::UnsafeSource)
    }
}

pub(super) fn reject_links(path: &Path, root: Option<&Path>) -> Result<(), E> {
    // Read these in root-first order so an intermediate link is detected before its child.
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|_| E::Unavailable)?
            .join(path)
    };
    let entries: Vec<_> = path
        .ancestors()
        .take_while(|ancestor| root.is_none_or(|root| *ancestor != root))
        .filter(|ancestor| !ancestor.as_os_str().is_empty())
        .collect();
    for entry in entries.into_iter().rev() {
        let metadata = std::fs::symlink_metadata(entry).map_err(|_| E::Unavailable)?;
        if metadata.file_type().is_symlink() {
            return Err(E::UnsafeSource);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(E::UnsafeSource);
            }
        }
    }
    Ok(())
}

pub(super) fn open_under(root: &Path, path: &Path) -> Result<File, E> {
    check_local(path)?;
    reject_links(path, Some(root))?;
    let actual = path.canonicalize().map_err(|_| E::Unavailable)?;
    if !actual.starts_with(root) || actual == root {
        return Err(E::UnsafeSource);
    }
    check_local(&actual)?;
    if !std::fs::metadata(&actual)
        .map_err(|_| E::Unavailable)?
        .is_file()
    {
        return Err(E::UnsafeSource);
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NONBLOCK: i32 = 0o4000;
        options.custom_flags(O_NONBLOCK);
    }
    let file = options.open(&actual).map_err(|_| E::Unavailable)?;
    if !file.metadata().map_err(|_| E::Unavailable)?.is_file() || final_path(&file)? != actual {
        return Err(E::UnsafeSource);
    }
    Ok(file)
}

pub(super) fn read_bounded(input: impl Read, max: u64) -> Result<Vec<u8>, E> {
    let mut output = Vec::new();
    input
        .take(max + 1)
        .read_to_end(&mut output)
        .map_err(|_| E::Unavailable)?;
    if output.len() as u64 > max {
        return Err(E::TooLarge);
    }
    Ok(output)
}

pub(super) fn valid_host(host: &str) -> bool {
    host.len() <= 253
        && host.contains('.')
        && host.rsplit('.').next().is_some_and(|last| {
            last.bytes().any(|b| b.is_ascii_alphabetic())
                && !matches!(
                    last,
                    "local" | "localhost" | "internal" | "home" | "lan" | "onion"
                )
        })
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

pub(super) fn https_url(input: &str, allowed: &HashSet<String>) -> Result<Url, E> {
    if input.len() > 4096
        || !input.starts_with("https://")
        || input
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
        || input[8..]
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|authority| authority.contains('@'))
    {
        return Err(E::UnsafeSource);
    }
    let url = Url::parse(input).map_err(|_| E::UnsafeSource)?;
    match url.host() {
        Some(Host::Domain(domain))
            if allowed.contains(domain)
                && url.port_or_known_default() == Some(443)
                && url.fragment().is_none()
                && url.username().is_empty()
                && url.password().is_none() =>
        {
            Ok(url)
        }
        _ => Err(E::UnsafeSource),
    }
}

pub(super) fn public_ip(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => match v4.octets() {
            [0 | 10 | 127 | 224..=255, ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 168, ..]
            | [192, 0, 0 | 2, _]
            | [192, 88, 99, _]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _] => false,
            _ => true,
        },
        IpAddr::V6(v6) => match v6.segments() {
            // Conservative: only direct global v6, no mapped, translated, tunnel, docs.
            [0x2001, 0x0000..=0x01ff | 0x0db8, ..] | [0x2002 | 0x3fff, ..] => false,
            [0x2000..=0x3ffe, ..] => true,
            _ => false,
        },
    }
}

pub(super) fn download(url: &Url, strict_media_type: bool) -> Result<Vec<u8>, E> {
    get_https(url, MAX_MEDIA_BYTES, false, strict_media_type)
}

pub(super) fn get_catalog(url: &Url) -> Result<Vec<u8>, E> {
    get_https(url, super::MAX_MANIFEST_BYTES, true, false)
}

#[cfg(windows)]
pub(super) fn get_lx_fixture(url: &Url) -> Result<Vec<u8>, E> {
    if url.as_str() != "https://commons.wikimedia.org/w/rest.php/v1/file/File:Emotional_piano.wav" {
        return Err(E::UnsafeSource);
    }
    get_https(url, 256 * 1024, true, false)
}

pub(super) fn public_https_agent(
    url: &Url,
    timeout: Duration,
    allow_proxy_dns: bool,
) -> Result<ureq::Agent, E> {
    let expected = format!("{}:443", url.host_str().ok_or(E::UnsafeSource)?);
    let resolver = move |host: &str| -> io::Result<Vec<SocketAddr>> {
        if !host.eq_ignore_ascii_case(&expected) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "host not allowed",
            ));
        }
        let addrs: Vec<_> = host.to_socket_addrs()?.take(64).collect();
        let allowed = |addr: &SocketAddr| {
            // Some system proxies route public HTTPS names via fake DNS
            // addresses in 198.18.0.0/15. Keep the URL hostname for TLS.
            public_ip(addr.ip())
                || (allow_proxy_dns
                    && matches!(addr.ip(), IpAddr::V4(ip) if matches!(ip.octets(), [198, 18 | 19, ..])))
        };
        if addrs.is_empty() || !addrs.iter().all(allowed) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "non-public origin",
            ));
        }
        Ok(addrs)
    };
    Ok(ureq::AgentBuilder::new()
        .resolver(resolver)
        .redirects(0)
        .try_proxy_from_env(false)
        .timeout_connect(Duration::from_secs(6))
        .timeout_read(Duration::from_secs(10))
        .timeout(timeout)
        .build())
}

fn get_https(url: &Url, cap: u64, is_catalog: bool, strict_media_type: bool) -> Result<Vec<u8>, E> {
    let agent = public_https_agent(
        url,
        Duration::from_secs(if is_catalog { 20 } else { 35 }),
        false,
    )?;
    let request = agent
        .get(url.as_str())
        .set("Accept-Encoding", "identity")
        .set(
            "User-Agent",
            concat!(
                "Kumori-Music/",
                env!("CARGO_PKG_VERSION"),
                " (+https://github.com/TheFlyFly/kumori-music)"
            ),
        );
    let request = if is_catalog {
        request.set("Accept", "application/json")
    } else {
        request
    };
    let response = request.call().map_err(|error| match error {
        ureq::Error::Status(status, _) if is_catalog => E::RemoteHttp(status),
        _ => E::Unavailable,
    })?;
    let encoding = response.header("Content-Encoding");
    let content_type = response.header("Content-Type");
    let length = response
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok());
    if is_catalog {
        check_catalog_response(response.status(), encoding, content_type, length)?;
    } else {
        if response.status() != 200
            || encoding.is_some_and(|value| !value.eq_ignore_ascii_case("identity"))
        {
            return Err(E::Unavailable);
        }
        if strict_media_type && !allowed_audio_type(content_type) {
            return Err(E::UnsupportedAudio);
        }
        if length.is_some_and(|length| length > cap) {
            return Err(E::TooLarge);
        }
    }
    read_bounded(response.into_reader(), cap)
}

pub(super) fn allowed_audio_type(content_type: Option<&str>) -> bool {
    content_type.is_some_and(|content| {
        let kind = content
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        kind.strip_prefix("audio/")
            .is_some_and(|subtype| !subtype.is_empty())
            || matches!(
                kind.as_str(),
                "application/octet-stream" | "application/ogg" | "application/mp4"
            )
    })
}

pub(super) fn check_catalog_response(
    status: u16,
    encoding: Option<&str>,
    content_type: Option<&str>,
    length: Option<u64>,
) -> Result<(), E> {
    if status != 200 {
        return Err(E::RemoteHttp(status));
    }
    if encoding.is_some_and(|value| !value.eq_ignore_ascii_case("identity"))
        || !content_type.is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|format| format.trim().eq_ignore_ascii_case("application/json"))
        })
    {
        return Err(E::RemoteContent);
    }
    if length.is_some_and(|length| length > super::MAX_MANIFEST_BYTES) {
        return Err(E::TooLarge);
    }
    Ok(())
}

pub(super) fn same_duration(actual: u64, expected: u64) -> bool {
    actual > 0 && expected > 0 && actual.abs_diff(expected) <= (expected / 100).clamp(50, 1000)
}

pub(super) struct Audio {
    pub extension: &'static str,
    pub duration_ms: u64,
    pub lossless: bool,
    pub album: Option<String>,
    pub title: Option<String>,
    pub artist: Option<String>,
}

fn pcm_wav(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return false;
    }
    let mut offset = 12;
    while let Some(header) = bytes.get(offset..offset + 8) {
        let size = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        offset += 8;
        if &header[..4] == b"fmt " {
            if size < 16 {
                return false;
            }
            return matches!(bytes.get(offset..offset + 2), Some([1 | 3, 0]));
        }
        let Some(next) = offset
            .checked_add(size)
            .and_then(|n| n.checked_add(size & 1))
        else {
            return false;
        };
        offset = next;
    }
    false
}

pub(super) fn inspect_audio(
    bytes: Vec<u8>,
    key: Option<&RecordingKey>,
) -> Result<(Vec<u8>, Audio), E> {
    let probe = Probe::new(Cursor::new(bytes.as_slice()))
        .guess_file_type()
        .map_err(|_| E::UnsupportedAudio)?;
    let (extension, lossless) = match probe.file_type().ok_or(E::UnsupportedAudio)? {
        FileType::Flac => ("flac", true),
        FileType::Wav => ("wav", pcm_wav(&bytes)),
        FileType::Mpeg => {
            let mpeg = MpegFile::read_from(&mut Cursor::new(bytes.as_slice()), Default::default())
                .map_err(|_| E::UnsupportedAudio)?;
            if mpeg.properties().layer() != &Layer::Layer3 {
                return Err(E::UnsupportedAudio);
            }
            ("mp3", false)
        }
        FileType::Mp4 => {
            let mp4 = Mp4File::read_from(&mut Cursor::new(bytes.as_slice()), Default::default())
                .map_err(|_| E::UnsupportedAudio)?;
            let lossless = match mp4.properties().codec() {
                Mp4Codec::ALAC | Mp4Codec::FLAC => true,
                Mp4Codec::AAC | Mp4Codec::MP3 => false,
                _ => return Err(E::UnsupportedAudio),
            };
            ("m4a", lossless)
        }
        FileType::Vorbis => ("ogg", false),
        FileType::Aac => ("aac", false),
        _ => return Err(E::UnsupportedAudio),
    };
    let tagged = probe.read().map_err(|_| E::UnsupportedAudio)?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
    if let (Some(tag), Some(key)) = (tag, key) {
        if tag
            .title()
            .is_some_and(|v| !v.trim().is_empty() && normalized(&v) != normalized(&key.title))
            || tag
                .artist()
                .is_some_and(|v| !v.trim().is_empty() && normalized(&v) != normalized(&key.artist))
        {
            return Err(E::MismatchedRecording);
        }
    }
    let album = tag
        .and_then(|tag| tag.album())
        .filter(|value| super::good_text(value, 512))
        .map(|value| value.into_owned());
    let title = tag
        .and_then(|tag| tag.title())
        .filter(|value| super::good_text(value, 512))
        .map(|value| value.into_owned());
    let artist = tag
        .and_then(|tag| tag.artist())
        .filter(|value| super::good_text(value, 512))
        .map(|value| value.into_owned());
    // Rodio requires a 'static reader; Arc over the original Vec avoids a second audio copy.
    struct Buffer(Arc<Vec<u8>>);
    impl AsRef<[u8]> for Buffer {
        fn as_ref(&self) -> &[u8] {
            self.0.as_slice()
        }
    }
    let bytes = Arc::new(bytes);
    let mut decoder = Decoder::builder()
        .with_data(Cursor::new(Buffer(Arc::clone(&bytes))))
        .with_byte_len(bytes.len() as u64)
        .with_hint(extension)
        .build()
        .map_err(|_| E::UnsupportedAudio)?;
    let channels = u64::from(decoder.channels());
    let rate = u64::from(decoder.sample_rate());
    if !(1..=16).contains(&channels) || !(1000..=384000).contains(&rate) {
        return Err(E::UnsupportedAudio);
    }
    let samples_per_sec = channels * rate;
    let maximum = key.map_or(super::MAX_DURATION_MS, |key| key.duration_ms + 1100);
    let max_samples = maximum * samples_per_sec / 1000;
    // Actual decoded frames, not duration metadata, response headers or the pathname suffix.
    let mut samples = 0u64;
    while decoder.next().is_some() {
        samples += 1;
        if samples > max_samples {
            return Err(E::DurationMismatch);
        }
        if u64::from(decoder.channels()) != channels || u64::from(decoder.sample_rate()) != rate {
            return Err(E::UnsupportedAudio);
        }
    }
    let duration_ms = (samples * 1000 + samples_per_sec / 2) / samples_per_sec;
    if samples % channels != 0
        || duration_ms == 0
        || key.is_some_and(|key| !same_duration(duration_ms, key.duration_ms))
    {
        return Err(E::DurationMismatch);
    }
    drop(decoder);
    let bytes = Arc::try_unwrap(bytes).map_err(|_| E::UnsupportedAudio)?;
    Ok((
        bytes,
        Audio {
            extension,
            duration_ms,
            lossless,
            album,
            title,
            artist,
        },
    ))
}
