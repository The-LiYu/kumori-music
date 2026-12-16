use super::*;
use std::io::Cursor;

const COMMONS_JSON: &[u8] = include_bytes!("../../docs/examples/lx-commons-response.fixture.json");

fn isolated_fixture_call(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut frame = (input.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(input);
    let mut out = Vec::new();
    if !reply_worker(&mut Cursor::new(frame), &mut out) {
        return Err("worker rejected".into());
    }
    let hdr: [u8; 4] = out[..4].try_into().unwrap();
    assert_eq!(u32::from_le_bytes(hdr) as usize, out.len() - 4);
    Ok(out[4..].to_vec())
}

#[test]
fn actual_quickjs_executes_lx_registration_request_and_promise_for_cc0() {
    let mut launched = 0;
    let mut downloaded = false;
    let url = resolve_with(
        |bytes| {
            launched += 1;
            isolated_fixture_call(bytes)
        },
        || {
            downloaded = true;
            Ok(COMMONS_JSON.to_vec())
        },
    )
    .unwrap();
    assert_eq!(url, MEDIA);
    assert!(downloaded);
    assert_eq!(launched, 2);
}

#[test]
fn worker_admits_only_exact_reviewed_source_and_never_executes_arbitrary_import() {
    let lf = DEMO.replace("\r\n", "\n");
    assert!(verify_preview(DEMO.as_bytes()));
    assert!(verify_preview(lf.as_bytes()));
    assert!(verify_preview(lf.replace('\n', "\r\n").as_bytes()));
    assert!(!verify_preview(b"fetch('https://example.com')"));
    assert!(!verify_preview(format!("{DEMO}\n").as_bytes()));
    let malformed = Launch {
        source: "while (true) {}".into(),
        track: get_track(),
        replay: None,
        init_only: false,
    };
    assert!(isolated_fixture_call(&serde_json::to_vec(&malformed).unwrap()).is_err());
    let wrong_track = Launch {
        source: DEMO.into(),
        track: json!({"cookie":"never-send"}).to_string(),
        replay: None,
        init_only: false,
    };
    assert!(isolated_fixture_call(&serde_json::to_vec(&wrong_track).unwrap()).is_err());
    assert!(!reply_worker(
        &mut Cursor::new((800_000u32).to_le_bytes()),
        &mut Vec::new()
    ));
}

#[test]
fn parent_rejects_wrong_endpoint_and_metadata_before_playback() {
    let mut contacted = false;
    let denied = serde_json::to_vec(&Outcome::Need {
        url: "https://internal.example.com/token".into(),
    })
    .unwrap();
    assert!(
        resolve_with(
            |_| Ok(denied.clone()),
            || {
                contacted = true;
                Ok(COMMONS_JSON.to_vec())
            }
        )
        .is_err()
    );
    assert!(!contacted);
    let mut wrong: serde_json::Value = serde_json::from_slice(COMMONS_JSON).unwrap();
    wrong["original"]["url"] =
        json!("https://upload.wikimedia.org/wikipedia/commons/not-the-recording.wav");
    assert!(
        resolve_with(isolated_fixture_call, || Ok(
            serde_json::to_vec(&wrong).unwrap()
        ))
        .is_err()
    );
    wrong["original"]["url"] = json!(MEDIA);
    wrong["original"]["duration"] = json!(15);
    assert!(
        resolve_with(isolated_fixture_call, || Ok(
            serde_json::to_vec(&wrong).unwrap()
        ))
        .is_err()
    );
}

#[test]
fn real_quickjs_rejects_oversized_state_loops_and_raw_io_in_test_only_harness() {
    fn evaluate(source: String) -> Outcome {
        engine::evaluate(Launch {
            source,
            track: get_track(),
            replay: None,
            init_only: false,
        })
    }
    let start = std::time::Instant::now();
    for source in [
        "while (true) {}".to_owned(),
        "let arr = []; while(true) arr.push(new Array(1000).fill(1));".to_owned(),
        "function recur(){ recur(); } recur();".to_owned(),
        "fetch('https://example.com')".to_owned(),
        "require('node:fs')".to_owned(),
        "process.env.USER".to_owned(),
        "import('std');".to_owned(),
        DEMO.replace(
            "{ method: \"get\" }",
            "{ method: \"post\", headers: { Cookie: \"no\" } }",
        ),
    ] {
        assert_eq!(
            evaluate(source.clone()),
            Outcome::Rejected,
            "fixture: {source}"
        );
    }
    // This illegal call is inside the metadata callback, so exercise both phases.
    let replay = Replay {
        url: ENDPOINT.into(),
        body: String::from_utf8(COMMONS_JSON.to_vec()).unwrap(),
    };
    let source = DEMO.replace(
        "response.body.original",
        "require('fs').readFileSync('anything')",
    );
    let returned = engine::evaluate(Launch {
        source,
        track: get_track(),
        replay: Some(replay),
        init_only: false,
    });
    assert_eq!(returned, Outcome::Rejected);
    assert!(start.elapsed() < std::time::Duration::from_secs(4));
}

const ORIGINAL: &[u8] = include_bytes!("../../assets/cc0/emotional.wav");
fn companion(script: &[u8], metadata: Vec<&str>) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let hex = |b: &[u8]| {
        Sha256::digest(b)
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>()
    };
    serde_json::to_vec(&json!({
        "version":1,"source_sha256":hex(script),"publisher":"Kumori independent fixture",
        "source_review_url":"https://github.com/TheFlyFly/kumori-music",
        "metadata_urls":metadata, "catalog":[{
            "id":"cc0-emotional-piano", "title":"Emotional Piano","artist":"triangelx",
            "album":"","duration_ms":16000,"license":"CC0-1.0",
            "evidence":"https://freesound.org/people/triangelx/sounds/189175/",
            "sha256":hex(ORIGINAL),"url":MEDIA
        }]
    }))
    .unwrap()
}

fn unbundled_worker(input: &[u8]) -> Result<Vec<u8>, String> {
    if input.len() > engine::MAX_INPUT {
        return Err("oversize".into());
    }
    let data: Launch = serde_json::from_slice(input).map_err(|e| e.to_string())?;
    // This is the cloud fixture harness and never a shipping executable path.
    serde_json::to_vec(&engine::evaluate(data)).map_err(|e| e.to_string())
}

#[test]
fn reviewed_unbundled_lx_reaches_returned_media_and_real_decoder() {
    let script = format!(
        "{}\n// independent source accepted after review\n",
        DEMO.replace(
            "Kumori CC0 · Emotional Piano",
            "Original LX interoperability check"
        )
    );
    let review = companion(script.as_bytes(), vec![ENDPOINT]);
    let authored = ReviewedSource::authorize(
        script.as_bytes(),
        &review,
        NativeVerification::isolated_test_only(),
        true,
        &[ENDPOINT.into()],
        &[MEDIA.into()],
    )
    .unwrap();
    let mut order = String::new();
    let media = authored
        .resolve_audio_reviewed(
            "cc0-emotional-piano",
            unbundled_worker,
            |url| {
                assert_eq!(url.as_str(), ENDPOINT);
                order.push('M');
                Ok(COMMONS_JSON.to_vec())
            },
            |url| {
                assert_eq!(url.as_str(), MEDIA);
                Ok(ORIGINAL.to_vec())
            },
        )
        .unwrap();
    assert_eq!(order, "M");
    assert_eq!(media.bytes, ORIGINAL);
    assert_eq!(media.extension, "wav");
    assert_eq!(media.duration_ms, 16_000);
    assert!(media.lossless);
}

#[test]
fn reviewed_lx_separates_code_permission_endpoint_scope_and_media_licensing() {
    let review = companion(DEMO.as_bytes(), vec![ENDPOINT]);
    assert!(
        ReviewedSource::authorize(
            DEMO.as_bytes(),
            &review,
            NativeVerification { running: false },
            true,
            &[ENDPOINT.into()],
            &[MEDIA.into()]
        )
        .is_err()
    );
    assert!(
        ReviewedSource::authorize(
            DEMO.as_bytes(),
            &review,
            NativeVerification::isolated_test_only(),
            false,
            &[ENDPOINT.into()],
            &[MEDIA.into()]
        )
        .is_err()
    );
    assert!(
        ReviewedSource::authorize(
            DEMO.as_bytes(),
            &review,
            NativeVerification::isolated_test_only(),
            true,
            &[ENDPOINT.into()],
            &[]
        )
        .is_err()
    );
    assert!(
        ReviewedSource::authorize(
            format!("{DEMO}\n").as_bytes(),
            &review,
            NativeVerification::isolated_test_only(),
            true,
            &[ENDPOINT.into()],
            &[MEDIA.into()]
        )
        .is_err()
    );
    for url in [
        "https://127.0.0.1/a",
        "https://example.org/x?token=not-registered",
        "http://example.org/x",
        "https://user@example.org/x",
        "https://foo.internal/api",
        "https://example.org:8443/x",
    ] {
        let review = companion(DEMO.as_bytes(), vec![url]);
        assert!(
            ReviewedSource::authorize(
                DEMO.as_bytes(),
                &review,
                NativeVerification::isolated_test_only(),
                true,
                &[url.into()],
                &[MEDIA.into()]
            )
            .is_err()
        );
    }
    let source = ReviewedSource::authorize(
        DEMO.as_bytes(),
        &review,
        NativeVerification::isolated_test_only(),
        true,
        &[ENDPOINT.into()],
        &[MEDIA.into()],
    )
    .unwrap();
    let corrupted = source.resolve_audio_reviewed(
        "cc0-emotional-piano",
        unbundled_worker,
        |_| Ok(COMMONS_JSON.to_vec()),
        |_| Ok(b"new content".to_vec()),
    );
    assert!(corrupted.is_err());
    let denied = source.resolve_audio_reviewed(
        "unverified-track",
        |_| panic!("code shouldn't run"),
        |_| panic!("metadata shouldn't run"),
        |_| panic!("audio shouldn't run"),
    );
    assert!(denied.is_err());
}

#[test]
fn lx_static_recognition_distinguishes_headers_evidence_and_script_compatibility() {
    let data = recognize::inspect(DEMO.as_bytes(), "unused.js", || false).unwrap();
    assert_eq!(data.name, "Kumori CC0 · Emotional Piano");
    assert_eq!(data.version, "1.0.0");
    assert_eq!(data.evidence, recognize::Evidence::StandardMarkers);
    let x = recognize::inspect(
        &b"/** @name Example */\n\"lx.on lx.send request inited musicUrl\";"[..],
        "unused.js",
        || false,
    )
    .unwrap();
    assert_eq!(x.evidence, recognize::Evidence::HeaderOnly);
    let corrupt = recognize::inspect(&b"// no first header\n{};"[..], "last.js", || false);
    assert!(corrupt.is_err());
    let file = recognize::inspect(
        &b"/** @author Someone */\n\"header only\";"[..],
        "Test LX",
        || false,
    )
    .unwrap();
    assert_eq!(file.name, "Test LX");
    let mut list = vec![data.clone()];
    recognize::upsert(&mut list, data);
    assert_eq!(list.len(), 1);
}

#[test]
#[ignore = "explicitly fetches one documented CC0 metadata/recording pair from Wikimedia"]
fn live_public_lx_media_return_sha_and_decode() {
    // No real user audio, private network targets, or third-party script files.
    // This original variant intentionally does not equal the bundled .js.
    let script = format!(
        "{}\n// observed transport run v0.1.21\n",
        DEMO.replace("Kumori Music contributors", "Open CC0 test")
    );
    fn public_get(url: &url::Url, max: usize, mime: &str) -> Result<Vec<u8>, String> {
        let allowed = [ENDPOINT, MEDIA];
        assert!(allowed.contains(&url.as_str()));
        use std::{
            io::Read,
            process::{Command, Stdio},
        };
        // Cloud HTTPS egress is available to its native curl only. This
        // diagnostic invokes a fixed command with one of two exact public
        // fixture URLs, never plugin arguments; no shell or user data.
        let mut proc = Command::new("curl")
            .args([
                "--proto",
                "=https",
                "--silent",
                "--show-error",
                "--fail",
                "--max-time",
                "18",
                "--retry",
                "2",
                "--max-filesize",
            ])
            .arg(max.to_string())
            .args([
                "--header",
                "Accept-Encoding: identity",
                "--user-agent",
                "Kumori CC0 integration checker (+https://github.com/TheFlyFly/kumori-music)",
                "--write-out",
                "%{stderr}%{http_code}\t%{content_type}\n",
                url.as_str(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| "Cloud HTTPS diagnostic tool unavailable")?;
        let mut data = Vec::new();
        proc.stdout
            .take()
            .ok_or("Missing result stream")?
            .take(max as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        if data.len() > max {
            let _ = proc.kill();
            let _ = proc.wait();
            return Err("Public fixture exceeded bound".into());
        }
        let result = proc
            .wait_with_output()
            .map_err(|_| "Public fixture request failed")?;
        let info = std::str::from_utf8(&result.stderr)
            .unwrap_or("")
            .lines()
            .last()
            .unwrap_or("");
        if !result.status.success()
            || !info
                .strip_prefix("200\t")
                .is_some_and(|s| s.starts_with(mime))
        {
            return Err(format!(
                "Unexpected public fixture response: {}",
                url.host_str().unwrap_or_default()
            ));
        }
        eprintln!(
            "HTTPS {} HTTP 200; {} bytes",
            url.host_str().unwrap_or_default(),
            data.len()
        );
        Ok(data)
    }
    let review = companion(script.as_bytes(), vec![ENDPOINT]);
    let reviewed = ReviewedSource::authorize(
        script.as_bytes(),
        &review,
        NativeVerification::isolated_test_only(),
        true,
        &[ENDPOINT.into()],
        &[MEDIA.into()],
    )
    .unwrap();
    let media = reviewed
        .resolve_audio_reviewed(
            "cc0-emotional-piano",
            unbundled_worker,
            |url| public_get(url, 64 * 1024, "application/json"),
            |url| public_get(url, 3 * 1024 * 1024, "audio/"),
        )
        .unwrap();
    assert_eq!(media.bytes, ORIGINAL);
    assert_eq!(media.duration_ms, 16000);
    eprintln!(
        "LX registration + Promise selected the approved original; SHA matched; decoded {} for {} ms",
        media.extension, media.duration_ms
    );
}
