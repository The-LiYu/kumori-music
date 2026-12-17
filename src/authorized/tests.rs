use super::*;
use serde_json::{Value, json};
use std::fs;

fn wave(milliseconds: u32) -> Vec<u8> {
    let samples = 8000 * milliseconds / 1000;
    let size = 2 * samples;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(8000u32.to_le_bytes());
    wav.extend(16000u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    for i in 0..samples {
        wav.extend(((i as i16 % 30) * 7).to_le_bytes());
    }
    wav
}

fn sha(bytes: &[u8]) -> String {
    file_sha256(bytes)
}

fn recording(bytes: &[u8]) -> Value {
    json!({
        "key": {"netease_id":123, "title":"测试录音", "artist":"Test Artist", "version":"original","duration_ms":1200},
        "track_id":"recording-1",
        "album":"Demo",
        "sha256":sha(bytes),
        "source":{"kind":"local","path":"audio/recording.flac"}
    })
}

fn fixture(dir: &Path, records: Vec<Value>) -> PathBuf {
    let path = dir.join("catalog.json");
    fs::write(
        &path,
        serde_json::to_vec(&json!({
            "schema":1, "provider":"my-studio", "allowed_https_hosts":["cdn.example.com"],
            "recordings":records
        }))
        .unwrap(),
    )
    .unwrap();
    path
}

#[test]
fn resolves_original_bytes_and_uses_detected_format() {
    let temp = tempfile::tempdir().unwrap();
    let bytes = wave(1200);
    fs::create_dir(temp.path().join("audio")).unwrap();
    fs::write(temp.path().join("audio/recording.flac"), &bytes).unwrap();
    let path = fixture(temp.path(), vec![recording(&bytes)]);
    let catalog = Catalog::load(&path).unwrap();
    assert_eq!(catalog.provider(), "my-studio");
    assert_eq!(catalog.len(), 1);
    assert!(catalog.search(" test ARTIST 测试", 1).len() == 1);
    let recording = catalog.for_netease(123).unwrap();
    assert!(!recording.allow_download && !recording.allow_cloud_upload);
    assert_eq!(
        catalog.match_netease(&recording.key).unwrap().wire_id,
        recording.wire_id
    );
    assert!((1 << 52..1 << 53).contains(&recording.wire_id));
    let resolved = catalog.resolve(recording.wire_id).unwrap();
    assert_eq!(resolved.bytes, bytes);
    assert_eq!(resolved.extension, "wav");
    assert_eq!(resolved.duration_ms, 1200);
    assert!(resolved.lossless);
}

#[test]
fn locally_available_without_netease_and_grants_are_independent() {
    let bytes = wave(1200);
    let temp = tempfile::tempdir().unwrap();
    let mut track = recording(&bytes);
    track["key"]["netease_id"] = Value::Null;
    track["allow_download"] = Value::Bool(true);
    let catalog = Catalog::load(&fixture(temp.path(), vec![track])).unwrap();
    assert!(catalog.for_netease(123).is_none());
    let track = catalog.search("Demo", 1)[0];
    assert!(track.allow_download);
    assert!(!track.allow_cloud_upload);
    assert!(matches!(
        catalog.match_netease(&track.key),
        Err(CatalogError::MissingRecording)
    ));
}

#[test]
fn rejects_duplicate_ids_and_requires_agreeing_recording_metadata() {
    let bytes = wave(1200);
    let temp = tempfile::tempdir().unwrap();
    let first = recording(&bytes);
    let mut second = first.clone();
    second["track_id"] = json!("another-id");
    assert!(matches!(
        Catalog::load(&fixture(temp.path(), vec![first.clone(), second])),
        Err(CatalogError::InvalidManifest(_))
    ));
    assert!(matches!(
        Catalog::load(&fixture(temp.path(), vec![first.clone(), first.clone()])),
        Err(CatalogError::InvalidManifest(_))
    ));
    let catalog = Catalog::load(&fixture(temp.path(), vec![first])).unwrap();
    let original = catalog.for_netease(123).unwrap();
    let mismatch = RecordingKey {
        version: "live".into(),
        ..original.key.clone()
    };
    assert!(matches!(
        catalog.match_netease(&mismatch),
        Err(CatalogError::MismatchedRecording)
    ));
    let mismatch = RecordingKey {
        duration_ms: 2400,
        ..original.key.clone()
    };
    assert!(matches!(
        catalog.match_netease(&mismatch),
        Err(CatalogError::MismatchedRecording)
    ));
}

#[test]
fn bad_checksum_non_audio_and_wrong_duration_are_distinct() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("audio")).unwrap();
    let audio_path = temp.path().join("audio/recording.flac");
    let expected = wave(1200);
    fs::write(&audio_path, wave(1100)).unwrap();
    let catalog = Catalog::load(&fixture(temp.path(), vec![recording(&expected)])).unwrap();
    let id = catalog.for_netease(123).unwrap().wire_id;
    assert!(matches!(catalog.resolve(id), Err(CatalogError::Integrity)));
    for (bytes, duration_err) in [(b"<html>Error</html>".to_vec(), false), (wave(200), true)] {
        fs::write(&audio_path, &bytes).unwrap();
        let catalog = Catalog::load(&fixture(temp.path(), vec![recording(&bytes)])).unwrap();
        let id = catalog.for_netease(123).unwrap().wire_id;
        match catalog.resolve(id) {
            Err(CatalogError::DurationMismatch) if duration_err => (),
            Err(CatalogError::UnsupportedAudio) if !duration_err => (),
            _ => panic!("file should be rejected with the precise error"),
        }
    }
}

#[test]
fn rejects_local_escape_and_windows_device_names() {
    for path in [
        "../audio.wav",
        "sub/../audio.wav",
        "C:/music.wav",
        "/music.wav",
        "\\\\server\\music.wav",
        "CON.mp3",
        "x/NUL .txt",
        "song.wav:stream",
        "sub/ /audio.wav",
    ] {
        assert!(
            matches!(media::relative_path(path), Err(CatalogError::UnsafeSource)),
            "{path}"
        );
    }
    assert!(media::relative_path("子目录/自有音频.wav").is_ok());
}

#[cfg(unix)]
#[test]
fn rejects_symlink_that_escapes_catalog_directory() {
    let local = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let audio = wave(1200);
    fs::write(outside.path().join("recording.flac"), &audio).unwrap();
    std::os::unix::fs::symlink(outside.path(), local.path().join("audio")).unwrap();
    let catalog = Catalog::load(&fixture(local.path(), vec![recording(&audio)])).unwrap();
    assert!(matches!(
        catalog.resolve(catalog.for_netease(123).unwrap().wire_id),
        Err(CatalogError::UnsafeSource)
    ));
}

#[test]
fn restricts_remote_to_exact_allowlisted_https_and_public_dns() {
    let allowed = HashSet::from(["cdn.example.com".to_owned()]);
    assert!(media::https_url("https://cdn.example.com/media.wav", &allowed).is_ok());
    for url in [
        "http://cdn.example.com/a.wav",
        "https://local.cdn.example.com/a.wav",
        "https://cdn.example.com.evil.org/a.wav",
        "https://cdn.example.com:444/a.wav",
        "https://user:pass@cdn.example.com/a.wav",
        "https://@cdn.example.com/a.wav",
        "https://cdn.example.com/a.wav#fragment",
        "https://127.0.0.1/a.wav",
    ] {
        assert!(media::https_url(url, &allowed).is_err(), "{url}");
    }
    for ip in [
        "127.0.0.1",
        "192.168.1.2",
        "169.254.169.254",
        "100.64.0.1",
        "::ffff:127.0.0.1",
        "::1",
        "fc00::1",
        "fe80::1",
        "2002::1",
    ] {
        assert!(!media::public_ip(ip.parse().unwrap()), "{ip}");
    }
    for ip in ["8.8.8.8", "2606:4700:4700::1111"] {
        assert!(media::public_ip(ip.parse().unwrap()), "{ip}");
    }
}

#[test]
fn wire_identity_ignores_locations_but_tracks_bytes_provider_and_version() {
    let original = wave(1200);
    let dir = tempfile::tempdir().unwrap();
    let first = recording(&original);
    let catalog = Catalog::load(&fixture(dir.path(), vec![first.clone()])).unwrap();
    let original_id = catalog.for_netease(123).unwrap().wire_id;
    let id_for = |item| {
        Catalog::load(&fixture(dir.path(), vec![item]))
            .unwrap()
            .for_netease(123)
            .unwrap()
            .wire_id
    };
    let mut local = first.clone();
    local["source"]["path"] = json!("second.xtn");
    assert_eq!(id_for(local), original_id);
    let mut remote = first.clone();
    remote["source"] = json!({"kind":"https","url":"https://cdn.example.com/stable.wav"});
    assert_eq!(id_for(remote), original_id);
    let mut changed = first.clone();
    changed["key"]["version"] = json!("live");
    assert_ne!(id_for(changed), original_id);
    let mut changed = first;
    changed["sha256"] = json!(sha(&wave(1100)));
    assert_ne!(id_for(changed), original_id);
}

#[test]
fn creates_local_catalog_without_overwrites_or_subdirectory_scan() {
    let folder = tempfile::tempdir().unwrap();
    let audio = wave(1200);
    let root = folder.path();
    fs::write(root.join("a.wav"), &audio).unwrap();
    fs::write(root.join("b.wav"), &audio).unwrap();
    fs::write(root.join("bad.wav"), b"not audio").unwrap();
    fs::write(root.join("kumori-catalog.json"), b"original contents").unwrap();
    fs::create_dir(root.join("nested")).unwrap();
    fs::write(root.join("nested/c.wav"), wave(1500)).unwrap();
    let (path, good, skipped) = Catalog::create_local(root).unwrap();
    assert_eq!((good, skipped), (1, 2));
    assert_eq!(path.file_name().unwrap(), "kumori-catalog-2.json");
    assert_eq!(
        fs::read(root.join("kumori-catalog.json")).unwrap(),
        b"original contents"
    );
    let catalog = Catalog::load(&path).unwrap();
    assert_eq!(catalog.provider(), "kumori-local-v1");
    let entries = catalog.search("a", 10);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].key.title, "a");
    assert_eq!(entries[0].key.artist, "未知歌手");
    assert_eq!(entries[0].key.netease_id, None);
    assert!(entries[0].allow_download);
    assert!(!entries[0].allow_cloud_upload);
    assert_eq!(catalog.resolve(entries[0].wire_id).unwrap().bytes, audio);
}

#[test]
fn digest_pins_original_manifest_and_domain_list_omits_unused_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let wave = wave(1200);
    let mut first = recording(&wave);
    first["source"] = json!({
        "kind": "https",
        "url": "https://cdn2.example.com/signed/private.wav?q=secret"
    });
    let mut second = first.clone();
    second["key"]["netease_id"] = json!(456);
    second["track_id"] = json!("other");
    let path = dir.path().join("catalog.json");
    let mut raw = serde_json::to_vec(&json!({
        "schema": 1,
        "provider": "studio",
        "recordings": [first, second],
        "allowed_https_hosts": ["unused.example.com", "cdn2.example.com"]
    }))
    .unwrap();
    fs::write(&path, &raw).unwrap();
    let catalog = Catalog::load(&path).unwrap();
    let digest = catalog.digest().to_owned();
    assert_eq!(digest, sha(&raw));
    assert_eq!(catalog.remote_hosts(), ["cdn2.example.com"]);
    assert!(!format!("{catalog:?}").contains("private.wav"));
    raw.push(b' ');
    fs::write(&path, &raw).unwrap();
    assert_eq!(catalog.digest(), digest);
    assert_ne!(Catalog::load(&path).unwrap().digest(), digest);
}

fn image_fixture(format: image::ImageFormat) -> Vec<u8> {
    let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        2,
        2,
        image::Rgb([20, 70, 100]),
    ));
    let mut cursor = std::io::Cursor::new(Vec::new());
    image.write_to(&mut cursor, format).unwrap();
    cursor.into_inner()
}

#[test]
fn artwork_and_lyrics_are_local_validated_and_dont_change_recording_identity() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let mut entry = recording(&wave(1200));
    let no_assets = Catalog::load(&fixture(root, vec![entry.clone()])).unwrap();
    let id = no_assets.for_netease(123).unwrap().wire_id;
    assert!(no_assets.lyrics(id).is_none() && no_assets.artwork(id).is_none());

    let png = image_fixture(image::ImageFormat::Png);
    fs::create_dir(root.join("assets")).unwrap();
    fs::write(root.join("assets/cover.png"), &png).unwrap();
    fs::write(
        root.join("assets/song.lrc"),
        "\u{feff}[ar:Artist]\n[00:01.05]第一句\n",
    )
    .unwrap();
    entry["artwork"] = json!("assets/cover.png");
    entry["lyrics"] = json!("assets/song.lrc");
    let catalog = Catalog::load(&fixture(root, vec![entry])).unwrap();
    assert_eq!(catalog.for_netease(123).unwrap().wire_id, id);
    assert_eq!(catalog.artwork(id).unwrap(), png);
    assert_eq!(
        catalog.lyrics(id).unwrap(),
        "[ar:Artist]\n[00:01.05]第一句\n"
    );
    assert!(catalog.artwork(id + 1).is_none() && catalog.lyrics(id + 1).is_none());
}

#[test]
fn rejects_nonlocal_unknown_and_oversized_attachments() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let mut entry = recording(&wave(1200));
    for name in [
        "https://cdn.example.com/cover.png",
        "../cover.png",
        "C:/cover.png",
        "name.webp",
    ] {
        entry["artwork"] = json!(name);
        assert!(
            Catalog::load(&fixture(root, vec![entry.clone()])).is_err(),
            "{name}"
        );
    }
    entry["artwork"] = json!("cover.png");
    entry["lyrics"] = json!("song.lrc");
    let catalog = Catalog::load(&fixture(root, vec![entry])).unwrap();
    let id = catalog.for_netease(123).unwrap().wire_id;
    fs::write(
        root.join("cover.png"),
        image_fixture(image::ImageFormat::Jpeg),
    )
    .unwrap();
    fs::write(root.join("song.lrc"), [0xff, 0xfe]).unwrap();
    assert!(catalog.artwork(id).is_none() && catalog.lyrics(id).is_none());
    fs::write(root.join("cover.png"), vec![0; 4 * 1024 * 1024 + 1]).unwrap();
    let mut too_large_lyrics = b"[00:01.00]".to_vec();
    too_large_lyrics.resize(512 * 1024 + 1, b'x');
    fs::write(root.join("song.lrc"), too_large_lyrics).unwrap();
    assert!(catalog.artwork(id).is_none() && catalog.lyrics(id).is_none());
    fs::write(root.join("song.lrc"), "[00:81.50]Not timed\n[ar:artist]").unwrap();
    assert!(catalog.lyrics(id).is_none());
}

#[test]
fn create_local_finds_neighbor_assets_and_does_not_attach_invalid_png() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    fs::write(root.join("demo.wav"), wave(1200)).unwrap();
    fs::write(root.join("demo.png"), b"not a picture").unwrap();
    let jpeg = image_fixture(image::ImageFormat::Jpeg);
    fs::write(root.join("demo.jpg"), &jpeg).unwrap();
    fs::write(root.join("demo.lrc"), "[00:01.00]test").unwrap();
    let (path, count, skipped) = Catalog::create_local(root).unwrap();
    assert_eq!((count, skipped), (1, 0));
    let catalog = Catalog::load(&path).unwrap();
    let id = catalog.search("demo", 1)[0].wire_id;
    assert_eq!(catalog.artwork(id).unwrap(), jpeg);
    assert_eq!(catalog.lyrics(id).unwrap(), "[00:01.00]test");
}

#[cfg(unix)]
#[test]
fn local_assets_reject_links_even_if_an_inside_file_is_the_target() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let mut entry = recording(&wave(1200));
    let png = image_fixture(image::ImageFormat::Png);
    fs::write(root.join("cover-real.png"), &png).unwrap();
    fs::write(root.join("song-real.lrc"), "[00:01.00]test").unwrap();
    std::os::unix::fs::symlink("cover-real.png", root.join("cover.png")).unwrap();
    std::os::unix::fs::symlink("song-real.lrc", root.join("song.lrc")).unwrap();
    entry["artwork"] = json!("cover.png");
    entry["lyrics"] = json!("song.lrc");
    let catalog = Catalog::load(&fixture(root, vec![entry])).unwrap();
    let id = catalog.for_netease(123).unwrap().wire_id;
    assert!(catalog.artwork(id).is_none() && catalog.lyrics(id).is_none());
}

fn api_config(dir: &Path, allow: bool) -> PathBuf {
    let path = dir.join("network.json");
    fs::write(
        &path,
        serde_json::to_vec(&json!({
            "schema":"kumori-https-catalog-v1",
            "endpoint":"https://index.example.com/catalog.json",
            "provider":"my-studio",
            "allowed_hosts":["media.example.com", "backups.example.com"],
            "allow_download":allow
        }))
        .unwrap(),
    )
    .unwrap();
    path
}

fn api_track() -> Value {
    json!({
        "key": {"title":"Test", "artist":"My Studio", "version":"original", "duration_ms":1200},
        "track_id":"official-audio",
        "album":"Demo",
        "sha256":sha(&wave(1200)),
        "url":"https://media.example.com/test.wav",
        "allow_download":true
    })
}

fn api_response(tracks: Vec<Value>) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "schema":"kumori-https-catalog-response-v1",
        "provider":"my-studio",
        "recordings":tracks
    }))
    .unwrap()
}

#[test]
fn prepared_network_config_is_offline_then_fetches_original_endpoint_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = api_config(dir.path(), false);
    let original_digest = sha(&fs::read(&path).unwrap());
    let prepared = Catalog::prepare(&path).unwrap();
    assert_eq!(prepared.endpoint_host(), Some("index.example.com"));
    assert_eq!(
        prepared.allowed_hosts(),
        ["backups.example.com", "media.example.com"]
    );
    assert_eq!(prepared.digest(), original_digest);
    assert_eq!(prepared.provider(), "my-studio");
    assert!(matches!(
        Catalog::load(&path),
        Err(CatalogError::RemoteNeedsApproval)
    ));
    fs::write(&path, b"changed after consent").unwrap();

    let counter = std::cell::Cell::new(0);
    let catalog = prepared
        .load_fixture(|url| {
            counter.set(counter.get() + 1);
            assert_eq!(url.as_str(), "https://index.example.com/catalog.json");
            Ok(api_response(vec![api_track()]))
        })
        .unwrap();
    assert_eq!(counter.get(), 1);
    assert_eq!(catalog.digest(), original_digest);
    assert_eq!(catalog.remote_hosts(), ["media.example.com"]);
    let fetched_track = catalog.search("Test", 1)[0];
    assert!(!fetched_track.allow_download);
    assert!(!fetched_track.allow_cloud_upload);
    assert!(fetched_track.has_pinned_checksum());

    let local = fixture(dir.path(), vec![recording(&wave(1200))]);
    let local = Catalog::prepare(&local).unwrap();
    assert_eq!(local.endpoint_host(), None);
    assert!(
        local
            .load_fixture(|_| panic!("ordinary manifest must never fetch"))
            .is_ok()
    );
}

#[test]
fn policy_ceiling_requires_both_download_grants_and_blocks_remote_cloud_upload() {
    let dir = tempfile::tempdir().unwrap();
    let path = api_config(dir.path(), true);
    let resolve = |entry| {
        Catalog::prepare(&path)
            .unwrap()
            .load_fixture(|_| Ok(api_response(vec![entry])))
    };
    let permitted = resolve(api_track()).unwrap();
    assert!(permitted.search("Test", 1)[0].allow_download);
    let mut requested = api_track();
    requested["allow_download"] = json!(false);
    assert!(!resolve(requested).unwrap().search("Test", 1)[0].allow_download);
    let mut invalid = api_track();
    invalid["allow_cloud_upload"] = json!(true);
    assert!(matches!(resolve(invalid), Err(CatalogError::RemoteContent)));

    let mut old = recording(&wave(1200));
    old["allow_cloud_upload"] = json!(true);
    old["source"] = json!({"kind":"https","url":"https://cdn.example.com/a.wav"});
    let classic = Catalog::load(&fixture(dir.path(), vec![old])).unwrap();
    assert!(!classic.for_netease(123).unwrap().allow_cloud_upload);
}

#[test]
fn portable_track_response_uses_stable_id_without_claiming_hash_or_netease_id() {
    let dir = tempfile::tempdir().unwrap();
    let path = api_config(dir.path(), true);
    let mut entry = json!({
        "id":101,"title":"曲名","artist":"歌手","album":"专辑","durationMS":1200,
        "media":"https://media.example.com/test.flac",
        "artwork":"https://untrusted.example.org/image.jpg","allowCloudUpload":true,
        "allowDownload":true
    });
    let resolve = |entry| {
        Catalog::prepare(&path)
            .unwrap()
            .load_fixture(|_| Ok(serde_json::to_vec(&json!({"tracks":[entry]})).unwrap()))
    };
    let catalog = resolve(entry.clone()).unwrap();
    let track = catalog.search("曲名", 1)[0];
    let id = track.wire_id;
    assert_eq!(track.track_id, "101");
    assert_eq!(track.key.netease_id, None);
    assert!(!track.has_pinned_checksum());
    assert!(!track.allow_cloud_upload);
    assert!(track.allow_download);
    assert_eq!(catalog.remote_hosts(), ["media.example.com"]);
    assert!(catalog.artwork(id).is_none());

    entry["media"] = json!("https://backups.example.com/test.flac");
    assert_eq!(
        resolve(entry.clone()).unwrap().search("曲名", 1)[0].wire_id,
        id
    );
    entry["sha256"] = json!(sha(&wave(1200)));
    let catalog = resolve(entry.clone()).unwrap();
    assert!(catalog.search("曲名", 1)[0].has_pinned_checksum());
    assert_ne!(catalog.search("曲名", 1)[0].wire_id, id);
    entry["sha256"] = json!("");
    assert!(resolve(entry).is_err());
}

#[test]
fn remote_config_and_results_fail_closed_for_urls_media_and_body_limits() {
    let dir = tempfile::tempdir().unwrap();
    let path = api_config(dir.path(), false);
    let payload = fs::read(&path).unwrap();
    let input: Value = serde_json::from_slice(&payload).unwrap();
    for endpoint in [
        "http://index.example.com/catalog.json",
        "https://127.0.0.1/catalog.json",
        "https://localhost/catalog.json",
        "https://index.example.com:404/catalog.json",
        "https://user:pw@index.example.com/catalog.json",
        "https://index.example.com/catalog.json?token=secret",
    ] {
        let mut variant = input.clone();
        variant["endpoint"] = json!(endpoint);
        fs::write(&path, variant.to_string()).unwrap();
        assert!(Catalog::prepare(&path).is_err(), "{endpoint}");
    }
    let mut secret_config = input;
    secret_config["api_key"] = json!("hidden");
    fs::write(&path, secret_config.to_string()).unwrap();
    assert!(Catalog::prepare(&path).is_err());
    fs::write(&path, payload).unwrap();
    for url in [
        "https://untrusted.example.org/a.wav",
        "https://127.0.0.1/a.wav",
        "../../a.wav",
        "https://media.example.com/a.wav?signature=not-permitted",
    ] {
        let mut invalid = api_track();
        invalid["url"] = json!(url);
        assert!(
            matches!(
                Catalog::prepare(&path)
                    .unwrap()
                    .load_fixture(|_| Ok(api_response(vec![invalid]))),
                Err(CatalogError::UnsafeSource)
            ),
            "{url}"
        );
    }
    assert!(matches!(
        Catalog::prepare(&path)
            .unwrap()
            .load_fixture(|_| Ok(vec![0; MAX_MANIFEST_BYTES as usize + 1])),
        Err(CatalogError::TooLarge)
    ));
    assert!(matches!(
        media::check_catalog_response(302, None, Some("application/json"), None),
        Err(CatalogError::RemoteHttp(302))
    ));
    assert!(matches!(
        media::check_catalog_response(200, None, Some("text/html"), None),
        Err(CatalogError::RemoteContent)
    ));
    assert!(
        media::check_catalog_response(200, None, Some("application/json; charset=utf-8"), None)
            .is_ok()
    );
    assert!(media::allowed_audio_type(Some("audio/wav")));
    assert!(!media::allowed_audio_type(Some("text/html")));
}

#[test]
fn room_namespace_and_unpinned_ids_bind_the_approved_remote_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let path = api_config(dir.path(), false);
    let prepare = || {
        Catalog::prepare(&path).unwrap().load_fixture(|_| {
        Ok(br#"{"tracks":[{"id":101,"title":"Test","artist":"Studio","durationMS":1200,"media":"https://media.example.com/test.wav"}]}"#.to_vec())
    }).unwrap()
    };
    let first = prepare();
    assert!(first.namespace().starts_with("kumori-https-"));
    assert!(!first.namespace().contains("index.example.com"));
    let original_wire = first.search("Test", 1)[0].wire_id;
    let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    config["endpoint"] = json!("https://INDEX.example.com:443/parent/../catalog.json");
    fs::write(&path, config.to_string()).unwrap();
    let same = prepare();
    assert_eq!(same.namespace(), first.namespace());
    assert_eq!(same.search("Test", 1)[0].wire_id, original_wire);
    config["endpoint"] = json!("https://index.example.com/different/catalog.json");
    fs::write(&path, config.to_string()).unwrap();
    let other = prepare();
    assert_ne!(other.namespace(), first.namespace());
    assert_ne!(other.search("Test", 1)[0].wire_id, original_wire);
    let local = Catalog::load(&fixture(dir.path(), vec![recording(&wave(1200))])).unwrap();
    assert_eq!(local.namespace(), local.provider());
}

#[test]
fn selected_https_source_flows_through_two_real_room_peers_without_sharing_media() {
    use crate::{
        catalog_tracks as boundary,
        lan_adapters::RoomList,
        lan_room::{LanAction, LanSession, RoomSource, invitation_source},
    };
    use std::{
        net::Ipv4Addr,
        thread,
        time::{Duration, Instant},
    };
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let payload = wave(3200);
    let open = |root: &Path, endpoint: &str, file: &str| {
        let path = root.join("source.json");
        let config = json!({
           "schema":"kumori-https-catalog-v1", "provider":"public-radio",
           "endpoint":endpoint,"allowed_hosts":["media.example.org"]
        });
        fs::write(&path, config.to_string()).unwrap();
        let staged = Catalog::prepare(&path).unwrap();
        assert_eq!(staged.endpoint_host(), Some("catalog.example.org"));
        staged.load_fixture(|url|{
            assert_eq!(url.as_str(),endpoint);
            Ok(json!({"tracks":[{"id":17,"title":"Voyage","artist":"Studio","album":"Spring","durationMS":3200,
                "media":format!("https://media.example.org/{file}"),"allowCloudUpload":true}]}).to_string().into_bytes())
        }).unwrap()
    };
    let first = open(
        a.path(),
        "https://catalog.example.org/music.json",
        "cdna.wav",
    );
    let other = open(
        b.path(),
        "https://catalog.example.org/music.json",
        "cdnb.wav",
    );
    let impostor = open(
        a.path(),
        "https://catalog.example.org/not-music.json",
        "cdna.wav",
    );
    let pin = Some(boundary::provider_pin(&first));
    assert_eq!(pin, Some(boundary::provider_pin(&other)));
    assert_ne!(pin, Some(boundary::provider_pin(&impostor)));
    let selection = boundary::search(Some(&first), "voyage", 2);
    assert_eq!(selection[0].name, "Voyage");
    let list = RoomList::project_by(&selection, Some(0), |t| boundary::wire_for(&first, t));
    let id = list.ids[0];
    assert!(impostor.get(id).is_none());
    assert!(!other.get(id).unwrap().allow_cloud_upload);
    assert!(!other.get(id).unwrap().has_pinned_checksum());
    let host = LanSession::host_for_source(
        RoomSource::Catalog(pin.unwrap()),
        Ipv4Addr::LOCALHOST,
        0,
        "Host",
    )
    .unwrap();
    let invite = host.invitation_text().unwrap();
    assert_eq!(
        invitation_source(&invite).unwrap(),
        RoomSource::Catalog(boundary::provider_pin(&other))
    );
    assert!(!invite.contains("example.org") && !invite.contains("public-radio"));
    let member = LanSession::join_invitation(&invite, "Listener").unwrap();
    let wait = |condition: &dyn Fn() -> bool| {
        let limit = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < limit);
            thread::sleep(Duration::from_millis(10));
        }
    };
    wait(&|| member.view().connected);
    host.send(LanAction::Playlist {
        song_ids: list.ids,
        index: list.selected,
    })
    .unwrap();
    host.send(LanAction::Publish {
        song_id: Some(id),
        position_ms: 210,
        playing: true,
        discontinuity: true,
        audio: None,
    })
    .unwrap();
    wait(&|| {
        member
            .view()
            .playback
            .is_some_and(|p| p.song_id == Some(id) && p.playing)
    });
    let ticket = member.view().playlist[0];
    for (cat, file) in [(&first, "/cdna.wav"), (&other, "/cdnb.wav")] {
        let resolved = cat
            .resolve_with(ticket, |url, strict| {
                assert_eq!(url.path(), file);
                assert!(strict);
                Ok(payload.clone())
            })
            .unwrap();
        assert_eq!(resolved.bytes, payload);
        assert_eq!(resolved.duration_ms, 3200);
        let audio = boundary::as_file(&resolved).unwrap();
        assert_eq!(audio.metadata().unwrap().len() as usize, payload.len());
    }
    assert!(matches!(
        other.resolve_with(ticket, |_, _| Err(CatalogError::Unavailable)),
        Err(CatalogError::Unavailable)
    ));
    assert!(other.resolve_with(ticket, |_, _| Ok(wave(1000))).is_err());
    host.send(LanAction::Publish {
        song_id: Some(id),
        position_ms: 820,
        playing: false,
        discontinuity: true,
        audio: None,
    })
    .unwrap();
    wait(&|| {
        member
            .view()
            .playback
            .is_some_and(|p| !p.playing && p.position_ms == 820)
    });
}

#[test]
fn self_owned_audio_export_preserves_verified_bytes_and_previous_files() {
    use crate::catalog_tracks::save_original;
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("owned.wav");
    let bytes = wave(1400);
    fs::write(&file, &bytes).unwrap();
    let (path, _, _) = Catalog::create_local(temp.path()).unwrap();
    let catalog = Catalog::load(&path).unwrap();
    let song = catalog.entries().next().unwrap();
    assert!(song.has_pinned_checksum());
    assert!(!song.allow_cloud_upload);
    let out = save_original(&catalog, song.wire_id, temp.path()).unwrap();
    assert_eq!(fs::read(&out).unwrap(), bytes);
    fs::write(&out, b"older file").unwrap();
    assert!(save_original(&catalog, song.wire_id, temp.path()).is_err());
    assert_eq!(fs::read(&out).unwrap(), b"older file");
    fs::write(&file, wave(1410)).unwrap();
    assert!(matches!(
        catalog.resolve(song.wire_id),
        Err(CatalogError::Integrity)
    ));
}

#[test]
fn builtin_has_two_offline_originals_one_pinned_https_track_and_no_uploads() {
    let cat = Catalog::builtin().unwrap();
    assert_eq!(cat.len(), 3);
    assert_eq!(cat.remote_hosts(), ["upload.wikimedia.org"]);
    for r in cat.entries() {
        assert!(!r.allow_cloud_upload && r.allow_download && r.has_pinned_checksum());
        match r.track_id.as_str() {
            "emotional-piano" | "mandolinen-demo" => {
                let media = cat
                    .resolve_with(r.wire_id, |_, _| {
                        panic!("offline recording must not connect")
                    })
                    .unwrap();
                assert!(media.duration_ms.abs_diff(r.key.duration_ms) < 80);
                assert_eq!(media.lossless, r.track_id == "emotional-piano");
            }
            "rondena-from-iberia" => assert!(matches!(
                cat.resolve_with(r.wire_id, |url, _| {
                    assert_eq!(url.host_str(), Some("upload.wikimedia.org"));
                    Ok(wave(1000))
                }),
                Err(CatalogError::Integrity)
            )),
            _ => panic!("unexpected built-in track"),
        }
    }
}

#[test]
fn script_entry_point_lists_and_resolves_real_cc0_recording_after_opt_in() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.JS");
    let sample = include_bytes!("../../docs/examples/kumori-cc0-sample.js");
    fs::write(&path, sample).unwrap();
    let original = include_bytes!("../../assets/cc0/emotional.wav");
    let pending = Catalog::prepare(&path).unwrap();
    assert_eq!(pending.digest(), sha(sample));
    assert_eq!(pending.provider(), "kumori-js-cc0-demo");
    assert_eq!(pending.endpoint_host(), None);
    assert_eq!(pending.allowed_hosts(), ["upload.wikimedia.org"]);
    drop(pending);
    let cat = Catalog::prepare(&path)
        .unwrap()
        .load_fixture(|_| panic!("importing a JS source must not contact any server"))
        .unwrap();
    let matches = cat.search("Emotional Piano", 8);
    assert_eq!(matches.len(), 1);
    assert!(!matches[0].allow_cloud_upload);
    assert!(matches[0].has_pinned_checksum());
    assert!(matches[0].allow_download);
    let wire_id = matches[0].wire_id;
    assert!(matches!(
        cat.resolve_with(wire_id, |_, _| Ok(b"tampered".to_vec())),
        Err(CatalogError::Integrity)
    ));
    let audio = cat
        .resolve_with(wire_id, |url, strict| {
            assert_eq!(url.scheme(), "https");
            assert_eq!(url.host_str(), Some("upload.wikimedia.org"));
            assert!(strict);
            Ok(original.to_vec())
        })
        .unwrap();
    assert_eq!(audio.bytes, original);
    assert_eq!(audio.extension, "wav");
    assert_eq!(audio.duration_ms, 16_000);
    assert!(audio.lossless);
    fs::write(&path, [sample.as_slice(), b"\n// revision\n"].concat()).unwrap();
    assert_ne!(Catalog::prepare(&path).unwrap().digest(), cat.digest());
}

fn js_input(tracks: &[Value], filter: &str) -> String {
    let conf = json!({
        "api":1, "provider":"test-js", "hosts":["cdn.example.com"], "tracks":tracks,
    });
    format!("KumoriSource.register({conf}, {filter});")
}

fn sample_script_row(id: &str, artist: &str, duration: u64) -> Value {
    json!({"track_id":id,"title":"Track","artist":artist,"version":"original",
        "duration_ms":duration,"sha256":"5".repeat(64),"url":"https://cdn.example.com/piano.flac"})
}

#[test]
fn js_pure_predicate_filters_tracks_with_exact_and_or_precedence() {
    let tracks = [
        sample_script_row("short-a", "X", 400),
        sample_script_row("short-b", "Y", 400),
        sample_script_row("medium-a", "X", 1700),
        sample_script_row("long-b", "Y", 15000),
        sample_script_row("extra-a", "X", 15000),
    ];
    let src = js_input(
        &tracks,
        r#"(track) => track.artist === "X" && track.duration_ms >= 1000 && track.duration_ms <= 3000 || track.track_id === "long-b""#,
    );
    let parsed = js_source::parse(src.as_bytes()).unwrap();
    let got: Vec<_> = parsed
        .recordings
        .iter()
        .map(|r| r.track_id.as_str())
        .collect();
    assert_eq!(got, ["medium-a", "long-b"]);
    let src = js_input(
        &tracks,
        r#"track => track.artist !== "Y" && track.duration_ms > 3000"#,
    );
    assert_eq!(
        js_source::parse(src.as_bytes()).unwrap().recordings[0].track_id,
        "extra-a"
    );
    let src = js_input(&tracks, r#"track => track.artist === "none""#);
    assert!(js_source::parse(src.as_bytes()).is_err());
}

#[test]
fn script_rejects_unreviewable_javascript_and_extra_code() {
    let tracks = [sample_script_row("x", "X", 1400)];
    let valid = js_input(&tracks, r#"track => track.artist === "X""#);
    let srcs = [
        js_input(&tracks, r#"track => fetch(track.url)"#),
        js_input(&tracks, r#"track => track.constructor === "X""#),
        js_input(&tracks, r#"track => track["artist"] === "X""#),
        js_input(&tracks, r#"track => track.artist == "X""#),
        js_input(&tracks, "track => track.duration_ms >= 0x10"),
        js_input(&tracks, "track => { while (true) {}; }"),
        js_input(&tracks, "track => new Function('return true')()"),
        js_input(&tracks, r#"track => track.artist === "X" || eval("1")"#),
        format!("{valid}console.log('after');"),
        format!("#!/usr/bin/env node\n{valid}"),
        format!("{valid}\0"),
        valid.replace("register(", "regist\\u0065r("),
        valid.replace("KumoriSource", "\"KumoriSource\""),
        valid.replace("register", "'register'"),
        valid.replace("\"api\":1", "\"api\":1,\"api\":1"),
        valid.replace("\"api\":1", "\"api\":1,\"unknown\":1"),
    ];
    for script in srcs {
        assert!(
            js_source::parse(script.as_bytes()).is_err(),
            "accepted an unsupported script: {script}"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let raw = valid
        .strip_prefix("KumoriSource.register(")
        .unwrap()
        .split(", track =>")
        .next()
        .unwrap();
    fs::write(dir.path().join("renamed.js"), raw).unwrap();
    assert!(matches!(
        Catalog::prepare(&dir.path().join("renamed.js")),
        Err(CatalogError::JsProfile)
    ));
    fs::write(dir.path().join("renamed.json"), valid).unwrap();
    assert!(Catalog::prepare(&dir.path().join("renamed.json")).is_err());
}

#[test]
fn script_rejects_disallowed_sources_even_on_rows_filtered_out() {
    let good = sample_script_row("keep", "Y", 1400);
    let filter = r#"track => track.artist === "Y""#;
    for url in [
        "http://cdn.example.com/a.flac",
        "https://private.example.com/a.flac",
        "https://127.0.0.1/a.flac",
        "https://cdn.example.com:8443/a.flac",
        "https://cdn.example.com/a.flac?token=not-approved",
        "https://name@cdn.example.com/a.flac",
        "https://cdn.example.com/a.flac#fragment",
        "file:///tmp/a.wav",
    ] {
        let mut bad = sample_script_row("bad", "X", 1400);
        bad["url"] = json!(url);
        assert!(matches!(
            js_source::parse(js_input(&[good.clone(), bad], filter).as_bytes()),
            Err(CatalogError::UnsafeSource)
        ));
    }
    for key in [
        "allow_cloud_upload",
        "lyrics",
        "artwork",
        "path",
        "headers",
        "cookie",
    ] {
        let mut bad = sample_script_row("bad", "X", 1400);
        bad[key] = json!("unexpected");
        assert!(js_source::parse(js_input(&[good.clone(), bad], filter).as_bytes()).is_err());
    }
    let mut bad = sample_script_row("bad", "X", 1400);
    bad["sha256"] = json!("");
    assert!(js_source::parse(js_input(&[good, bad], filter).as_bytes()).is_err());
}

#[test]
fn js_input_has_hard_file_token_depth_and_predicate_budgets() {
    let tracks = [sample_script_row("x", "X", 1400)];
    let valid = js_input(&tracks, r#"track => track.artist === "X""#);
    let many_comments = format!("{}{valid}", "//\n".repeat(50_000));
    assert!(js_source::parse(many_comments.as_bytes()).is_ok());
    let punctuation = format!("{}{}", "[".repeat(32_769), "]".repeat(32_769));
    assert!(matches!(
        js_source::parse(punctuation.as_bytes()),
        Err(CatalogError::JsComplexity(_))
    ));
    let long_string = valid.replace(r#""X""#, &format!("\"{}\"", "x".repeat(32 * 1024)));
    assert!(matches!(
        js_source::parse(long_string.as_bytes()),
        Err(CatalogError::JsComplexity("单个字符串超出 32 KiB"))
    ));
    let nested = format!(
        "KumoriSource.register({{\"unexpected\":{}}}, track => track.duration_ms > 0);",
        "[".repeat(100) + "0" + &"]".repeat(100)
    );
    assert!(matches!(
        js_source::parse(nested.as_bytes()),
        Err(CatalogError::JsComplexity("目录数组与对象最多嵌套 8 层"))
    ));
    let many = std::iter::repeat_n("track.duration_ms > 0", 33)
        .collect::<Vec<_>>()
        .join(" && ");
    let src = js_input(&tracks, &format!("track => {many}"));
    assert!(matches!(
        js_source::parse(src.as_bytes()),
        Err(CatalogError::JsComplexity("筛选函数最多 32 项比较"))
    ));
}

#[test]
fn larger_js_files_use_the_real_loader_without_extending_script_capabilities() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let sample = include_bytes!("../../docs/examples/kumori-cc0-sample.js");
    let path = dir.path().join("larger-source.js");
    let f = std::fs::File::create(&path).unwrap();
    let mut out = std::io::BufWriter::new(f);
    let mut expected = Sha256::new();
    let mut write = |data: &[u8]| {
        out.write_all(data).unwrap();
        expected.update(data);
    };
    let comment = format!("// {}\r\n", "音源资料 CC0 ".repeat(48));
    let block = comment.repeat(64);
    for _ in 0..600 {
        write(block.as_bytes());
    }
    // A single very long comment is also skipped incrementally, not held as a line.
    write(b"// very long ");
    let block = [b'x'; 4096];
    for _ in 0..2000 {
        write(&block);
    }
    write(b"\n");
    write(sample);
    drop(out.into_inner().unwrap());
    assert!(fs::metadata(&path).unwrap().len() > 32 * 1024 * 1024);
    let prepared = Catalog::prepare(&path).unwrap();
    assert_eq!(prepared.digest(), hex_sha256(&expected.finalize()));
    assert_eq!(prepared.allowed_hosts(), ["upload.wikimedia.org"]);
    let catalog = prepared
        .load_fixture(|_| panic!("import must be offline"))
        .unwrap();
    assert_eq!(catalog.search("Emotional Piano", 8).len(), 1);
    let mut calls = 0;
    assert!(matches!(
        Catalog::prepare_with_cancel(&path, || {
            calls += 1;
            calls > 4
        }),
        Err(CatalogError::JsCancelled)
    ));
    let mut blocked = vec![b' '; 7 * 1024 * 1024];
    blocked.extend_from_slice(b"globalThis.fetch('https://cdn.example.com/index');");
    fs::write(&path, &blocked).unwrap();
    assert!(matches!(
        Catalog::prepare(&path),
        Err(CatalogError::JsProfile)
    ));
}

#[test]
fn streamed_js_preserves_string_comment_and_token_boundaries() {
    use std::io::{self, Read};
    struct OneAtATime<'a>(&'a [u8]);
    impl Read for OneAtATime<'_> {
        fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
            let Some((&first, rest)) = self.0.split_first() else {
                return Ok(0);
            };
            to[0] = first;
            self.0 = rest;
            Ok(1)
        }
    }
    let row = sample_script_row("t", r#"雪 // \"  "夜"#, 1400);
    let valid = js_input(&[row], r#"track => track.duration_ms > 0"#);
    let content = format!("\u{feff}// 一行注释\r\n{valid}// 末尾注释 🌧");
    let (normalized, digest) =
        js_source_stream::read(OneAtATime(content.as_bytes()), || false).unwrap();
    assert_eq!(digest, sha(content.as_bytes()));
    assert_eq!(
        js_source::parse_core(&normalized).unwrap().recordings[0]
            .key
            .artist,
        r#"雪 // \"  "夜"#
    );
    let invalid = [
        valid.replace("register", "regis// split identifier\nter"),
        valid.replace("=>", "=// split operator\n>"),
        valid.replace("> 0", "> 1 0"),
        valid.replace("register", "regis\u{2028}ter"),
        format!("{valid}// line terminator\u{2028}KumoriSource;"),
        format!("{valid}/* no block comments */"),
    ];
    for script in invalid {
        assert!(js_source::parse(script.as_bytes()).is_err());
    }
    for bytes in [
        &b"// invalid \xf0\xa4\x80"[..],
        &b"// invalid \xc0\x80"[..],
        &b"// invalid \0"[..],
    ] {
        let mut buf = valid.as_bytes().to_vec();
        buf.extend_from_slice(bytes);
        assert!(
            js_source::parse(&buf).is_err(),
            "invalid UTF-8 in ignored content"
        );
    }
}
