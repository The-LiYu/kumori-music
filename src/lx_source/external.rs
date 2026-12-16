use super::engine;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_RESPONSE: usize = 64 * 1024;
const MAX_REQUESTS: usize = 4;

pub(super) struct Launch {
    source: String,
    metadata: serde_json::Value,
    track: Option<String>,
    quality: Option<Quality>,
    responses: Vec<Reply>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Request {
    url: String,
    method: String,
    body: Option<String>,
    headers: BTreeMap<String, String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    request: String,
    status: u16,
    text: String,
    content_type: String,
    error: Option<String>,
}

enum Outcome {
    Registered,
    Need { request: String },
    Media { url: String },
    Unsupported,
    Rejected,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
enum Quality {
    Standard,
    High,
    #[default]
    Lossless,
}

fn preferred_quality(quality: Quality, options: &str) -> Option<&'static str> {
    use Quality::*;
    let order = match quality {
        Standard => ["128k", "320k", "flac", "flac24bit"],
        High => ["320k", "128k", "flac", "flac24bit"],
        Lossless => ["flac", "flac24bit", "320k", "128k"],
    };
    let supported: Vec<String> = serde_json::from_str(options).ok()?;
    order
        .into_iter()
        .find(|&candidate| supported.iter().any(|q| q == candidate))
}

fn evaluate(input: &Launch) -> Outcome {
    use rquickjs::{Function, Object, Promise};
    use std::time::{Duration, Instant};
    if input.source.len() as u64 > engine::MAX_SCRIPT || input.responses.len() > MAX_REQUESTS {
        return Outcome::Rejected;
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    let result = (|| -> rquickjs::Result<Outcome> {
        let (_runtime, context) = engine::source_context(deadline)?;
        context.with(|ctx| {
            let bridge: Object = ctx.eval(include_str!("external.js"))?;
            let install: Function = bridge.get("install")?;
            let registration: Function = bridge.get("registration")?;
            let invoke: Function = bridge.get("invoke")?;
            let advance: Function = bridge.get("advance")?;
            let encode =
                |result: serde_json::Result<String>| result.map_err(|_| rquickjs::Error::Unknown);
            install.call::<_, ()>((
                encode(serde_json::to_string(&input.metadata))?,
                encode(serde_json::to_string(&input.responses))?,
                input.source.as_str(),
            ))?;
            let _: rquickjs::Value = ctx.eval(input.source.as_str())?;
            let mut pending: Option<Promise> = None;
            for _ in 0..256 {
                if Instant::now() >= deadline {
                    break;
                }
                if let Some(promise) = pending.as_ref() {
                    if let Some(url) = promise.result::<String>() {
                        return Ok(Outcome::Media { url: url? });
                    }
                } else {
                    let available: String = registration.call(())?;
                    if !available.is_empty() {
                        let quality =
                            preferred_quality(input.quality.unwrap_or_default(), &available);
                        let Some(quality) = quality else {
                            return Ok(Outcome::Unsupported);
                        };
                        let Some(track) = input.track.as_ref() else {
                            return Ok(Outcome::Registered);
                        };
                        pending = Some(invoke.call((track.as_str(), quality))?);
                        continue;
                    }
                }
                if ctx.execute_pending_job() {
                    continue;
                }
                let next: String = advance.call(())?;
                if next.len() > engine::MAX_OUTPUT {
                    return Ok(Outcome::Rejected);
                }
                match next.as_str() {
                    "step" => continue,
                    "" => break,
                    _ => return Ok(Outcome::Need { request: next }),
                }
            }
            Ok(Outcome::Rejected)
        })
    })();
    result.unwrap_or(Outcome::Rejected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn execute(launch: Launch) -> Outcome {
        evaluate(&launch)
    }

    #[test]
    fn lx_quality_defaults_to_lossless_and_falls_back_to_supported_quality() {
        let preferences: crate::music::Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(preferences.lx_quality, crate::music::Quality::Lossless);
        assert_eq!(
            preferred_quality(Quality::default(), r#"["128k","flac","320k"]"#),
            Some("flac")
        );
        assert_eq!(
            preferred_quality(Quality::default(), r#"["128k","320k"]"#),
            Some("320k")
        );
    }

    #[test]
    fn registers_netease_and_resolves_audio_using_the_selected_quality() {
        let source = r#"
            const { EVENT_NAMES, on, send, request } = lx;
            on(EVENT_NAMES.request, ({ source, action, info }) => new Promise(resolve => {
                if (source !== "wy" || action !== "musicUrl") throw Error("wrong source");
                request("https://api.example.com/" + info.musicInfo.songmid + "/" + info.type,
                    (err, response) => resolve(response.body.media));
            }));
            send(EVENT_NAMES.inited, { sources: { wy: {
                type: "music", actions: ["musicUrl"], qualitys: ["128k", "320k"]
            } } });
        "#;
        let launch = |track, responses| Launch {
            source: source.into(),
            metadata: json!({}),
            track,
            quality: Some(Quality::High),
            responses,
        };
        assert!(matches!(execute(launch(None, vec![])), Outcome::Registered));
        let track = json!({ "songmid": "42" }).to_string();
        let Outcome::Need { request } = execute(launch(Some(track.clone()), vec![])) else {
            panic!("expected a request");
        };
        let decoded: Request = serde_json::from_str(&request).unwrap();
        assert_eq!(decoded.url, "https://api.example.com/42/320k");
        let media = "https://audio.example.com/clip.mp3";
        let replay = Reply {
            request,
            status: 200,
            text: json!({ "media": media }).to_string(),
            content_type: "application/json".into(),
            error: None,
        };
        assert!(matches!(execute(launch(Some(track), vec![replay])),
            Outcome::Media { url } if url == media));
    }
}

#[cfg(windows)]
pub(crate) mod windows {
    use super::*;
    use crate::{
        lx_source::recognize::Details,
        music::{self, AudioError, Prepared, Track},
    };
    use std::{
        io::Read,
        path::{Path, PathBuf},
        sync::{
            Arc, OnceLock,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };
    use url::{Host, Url};

    const BUILTIN: &str = include_str!(concat!(env!("OUT_DIR"), "/builtin-lx.js"));

    #[derive(Clone, Deserialize, Serialize)]
    pub(crate) struct Selection {
        pub(crate) path: Option<PathBuf>,
        pub(crate) details: Details,
    }

    pub(crate) fn builtin() -> Option<&'static Selection> {
        if BUILTIN.is_empty() {
            return None;
        }
        static SOURCE: OnceLock<Option<Selection>> = OnceLock::new();
        SOURCE
            .get_or_init(|| {
                let details =
                    super::super::recognize::inspect(BUILTIN.as_bytes(), "内置 LX 音源", || false)
                        .ok()?;
                Some(Selection {
                    path: None,
                    details,
                })
            })
            .as_ref()
    }

    fn read(path: &Path, cancel: &AtomicBool) -> Result<(Details, String), String> {
        check_cancel(cancel)?;
        let file = crate::authorized::open_lx_source_file(path).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        file.take(engine::MAX_SCRIPT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "无法读取 LX 源码。")?;
        if bytes.len() as u64 > engine::MAX_SCRIPT {
            return Err("LX 源码超过 2 MiB。".into());
        }
        let name = path
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("LX 音源");
        let details = super::super::recognize::inspect(bytes.as_slice(), name, || {
            cancel.load(Ordering::Acquire)
        })?;
        let source = String::from_utf8(bytes).map_err(|_| "LX 源码不是 UTF-8。")?;
        Ok((details, source))
    }

    fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
        if cancel.load(Ordering::Acquire) {
            Err("已取消 LX 音源请求。".into())
        } else {
            Ok(())
        }
    }

    fn address(raw: &str) -> Result<Url, String> {
        let invalid = "LX 音源只能访问公网 HTTPS 域名。";
        if raw.len() > 2048 || raw.chars().any(char::is_control) {
            return Err(invalid.into());
        }
        let url = Url::parse(raw).map_err(|_| invalid)?;
        if url.scheme() == "https"
            && url.port_or_known_default() == Some(443)
            && matches!(url.host(), Some(Host::Domain(host)) if host.contains('.') && !host.ends_with('.'))
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
        {
            Ok(url)
        } else {
            Err(invalid.into())
        }
    }

    fn call(
        mut url: Url,
        method: &str,
        headers: &BTreeMap<String, String>,
        body: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<ureq::Response, String> {
        for _ in 0..5 {
            check_cancel(cancel)?;
            let http = crate::authorized::lx_https_agent(&url, Duration::from_secs(12))
                .map_err(|e| e.to_string())?;
            let mut request = http
                .request(method, url.as_str())
                .set("Accept-Encoding", "identity");
            for (key, value) in headers {
                request = request.set(key, value);
            }
            let result = match body {
                Some(body) => request.send_string(body),
                None => request.call(),
            };
            let response = match result {
                Ok(response) | Err(ureq::Error::Status(_, response)) => response,
                Err(ureq::Error::Transport(error)) => {
                    #[cfg(test)]
                    eprintln!(
                        "LX {} {}: {:?}",
                        method,
                        url.host_str().unwrap_or(""),
                        error.kind()
                    );
                    let message = match error.kind() {
                        ureq::ErrorKind::Dns => "无法解析 LX 音源域名。",
                        ureq::ErrorKind::ConnectionFailed => "无法连接 LX 音源服务器。",
                        _ => "LX 音源的网络请求失败。",
                    };
                    return Err(message.into());
                }
            };
            if !matches!(response.status(), 301 | 302 | 303 | 307 | 308) {
                return Ok(response);
            }
            if method != "GET" {
                return Err("LX POST 请求不能跟随重定向。".into());
            }
            let location = response.header("Location").ok_or("LX 重定向缺少地址。")?;
            let redirected = url.join(location).map_err(|_| "LX 重定向地址无效。")?;
            url = address(redirected.as_str())?;
        }
        Err("LX 音源重定向次数过多。".into())
    }

    fn fetch(raw: &str, cancel: &AtomicBool) -> Result<Reply, String> {
        let request: Request = serde_json::from_str(raw).map_err(|_| "LX HTTP 请求格式无效。")?;
        if !matches!(request.method.as_str(), "GET" | "POST")
            || request
                .body
                .as_ref()
                .is_some_and(|body| body.len() > 8 * 1024 || request.method == "GET")
            || request.headers.iter().any(|(key, value)| {
                !matches!(key.as_str(), "accept" | "content-type" | "user-agent")
                    || value.len() > 1024
                    || value.chars().any(char::is_control)
            })
        {
            return Err("LX HTTP 请求超出支持范围。".into());
        }
        let url = address(&request.url)?;
        let response = call(
            url,
            &request.method,
            &request.headers,
            request.body.as_deref(),
            cancel,
        )?;
        let status = response.status();
        let content_type = response.content_type().to_owned();
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take((MAX_RESPONSE + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| "无法读取 LX 音源响应。")?;
        check_cancel(cancel)?;
        if bytes.len() > MAX_RESPONSE || content_type.len() > 1024 {
            return Err("LX 音源响应过大。".into());
        }
        let text = String::from_utf8(bytes).map_err(|_| "LX 音源响应不是 UTF-8。")?;
        Ok(Reply {
            request: raw.to_owned(),
            status,
            text,
            content_type,
            error: None,
        })
    }

    fn resolve(mut launch: Launch, cancel: &AtomicBool) -> Result<Outcome, String> {
        loop {
            check_cancel(cancel)?;
            let outcome = evaluate(&launch);
            check_cancel(cancel)?;
            match outcome {
                Outcome::Need { request } if launch.responses.len() < MAX_REQUESTS => {
                    let reply = match fetch(&request, cancel) {
                        Ok(reply) => reply,
                        Err(error) => {
                            check_cancel(cancel)?;
                            Reply {
                                request,
                                status: 0,
                                text: String::new(),
                                content_type: String::new(),
                                error: Some(error),
                            }
                        }
                    };
                    #[cfg(test)]
                    eprintln!(
                        "LX metadata: HTTP {}, {} bytes",
                        reply.status,
                        reply.text.len()
                    );
                    launch.responses.push(reply);
                }
                Outcome::Need { .. } => return Err("LX 音源请求次数过多。".into()),
                Outcome::Unsupported => {
                    return Err("此 LX 脚本没有注册网易云歌曲地址（wy/musicUrl）。".into());
                }
                Outcome::Rejected => {
                    return Err(launch
                        .responses
                        .iter()
                        .rev()
                        .find_map(|r| r.error.clone())
                        .unwrap_or_else(|| {
                            "LX 脚本初始化或取音失败，可能使用了当前版本不支持的接口。".into()
                        }));
                }
                other => return Ok(other),
            }
        }
    }

    pub(crate) fn enable(path: PathBuf, cancel: &AtomicBool) -> Result<Selection, String> {
        let (details, source) = read(&path, cancel)?;
        let launch = Launch {
            source,
            metadata: serde_json::to_value(&details).map_err(|_| "无法编码 LX 信息。")?,
            track: None,
            quality: None,
            responses: Vec::new(),
        };
        if matches!(resolve(launch, cancel)?, Outcome::Registered) {
            Ok(Selection {
                path: Some(path),
                details,
            })
        } else {
            Err("LX 脚本没有完成注册。".into())
        }
    }

    pub(crate) fn play(
        selection: Selection,
        track: &Track,
        id: u64,
        quality: music::Quality,
        cancel: Arc<AtomicBool>,
    ) -> Result<(Prepared, String), AudioError> {
        let resolve_media = || -> Result<Url, String> {
            check_cancel(&cancel)?;
            let source = match selection.path.as_deref() {
                Some(path) => {
                    let (metadata, source) = read(path, &cancel)?;
                    if metadata.sha256 != selection.details.sha256 {
                        return Err("LX 源码已变化，请重新导入并启用。".into());
                    }
                    source
                }
                None => BUILTIN.to_owned(),
            };
            let seconds = track.milliseconds / 1000;
            let info = serde_json::json!({
                "songmid": id,
                "id": id,
                "name": track.name,
                "singer": track.artist,
                "albumName": track.album,
                "albumId": track.album_id,
                "interval": format!("{:02}:{:02}", seconds / 60, seconds % 60),
                "source": "wy",
                "duration": track.milliseconds,
            });
            let launch = Launch {
                source,
                metadata: serde_json::to_value(&selection.details)
                    .map_err(|_| "无法编码 LX 信息。")?,
                track: Some(info.to_string()),
                quality: Some(match quality {
                    music::Quality::Standard => Quality::Standard,
                    music::Quality::High => Quality::High,
                    music::Quality::Lossless => Quality::Lossless,
                }),
                responses: Vec::new(),
            };
            match resolve(launch, &cancel)? {
                Outcome::Media { url } => address(&url),
                _ => Err("LX 脚本没有返回播放地址。".into()),
            }
        };
        let url = resolve_media().map_err(AudioError::Other)?;
        let audio = open_shared(url.as_str(), cancel)?;
        Ok((audio, url.into()))
    }

    pub(crate) fn open_shared(raw: &str, cancel: Arc<AtomicBool>) -> Result<Prepared, AudioError> {
        let url = address(raw).map_err(AudioError::Other)?;
        music::open_lx_audio(cancel.clone(), || {
            call(url, "GET", &BTreeMap::new(), None, &cancel).map_err(AudioError::Other)
        })
    }

    #[cfg(test)]
    #[test]
    fn builtin_lx_is_enabled_even_with_older_room_preferences() {
        let mut preferences: music::Preferences =
            serde_json::from_str(r#"{"lx_rooms":false,"catalog_solo":true,"lx_source":null}"#)
                .unwrap();
        let Some(selection) = preferences.active_lx() else {
            assert!(BUILTIN.is_empty());
            return;
        };
        assert!(selection.path.is_none());
        assert!(matches!(
            evaluate(&Launch {
                source: BUILTIN.to_owned(),
                metadata: serde_json::to_value(&selection.details).unwrap(),
                track: None,
                quality: None,
                responses: Vec::new(),
            }),
            Outcome::Registered
        ));
        preferences.lx_disabled = true;
        assert!(preferences.active_lx().is_none());
    }

    #[cfg(test)]
    #[test]
    #[ignore = "requires the user's LX script and an online source"]
    fn live_lx_source() {
        use crate::lan_room::{LanAction, LanSession, RoomAudio, RoomSource};
        use std::{net::Ipv4Addr, thread, time::Instant};

        let path = PathBuf::from(std::env::var_os("KUMORI_LX_TEST_FILE").unwrap());
        let cancel = Arc::new(AtomicBool::new(false));
        let enabled = enable(path, &cancel).expect("source registration");
        println!(
            "LX source registered: {} {}",
            enabled.details.name, enabled.details.version
        );
        let id = std::env::var("KUMORI_LX_TEST_SONG")
            .unwrap()
            .parse()
            .unwrap();
        let track = Track {
            origin: music::Origin::NetEase(id),
            name: String::new(),
            artist: String::new(),
            album: String::new(),
            milliseconds: 0,
            art: None,
            artists: Vec::new(),
            album_id: None,
        };
        for quality in [
            music::Quality::Standard,
            music::Quality::High,
            music::Quality::Lossless,
        ] {
            let selection = if quality == music::Quality::Lossless {
                builtin().cloned().unwrap_or_else(|| enabled.clone())
            } else {
                enabled.clone()
            };
            let (audio, url) = play(selection, &track, id, quality, cancel.clone())
                .expect("LX audio fetch and preparation");
            if let Prepared::File(file, _) = audio {
                let mut decoder = rodio::Decoder::try_from(file).expect("LX audio decoding");
                assert!(decoder.next().is_some(), "LX audio has no samples");
            }
            println!("LX audio decoded successfully at {quality:?}");
            if quality == music::Quality::Lossless {
                let host =
                    LanSession::host_for_source(RoomSource::Lx, Ipv4Addr::LOCALHOST, 0, "Host")
                        .unwrap();
                let guest = LanSession::join_invitation(
                    &host.invitation_text().unwrap(),
                    "Guest without LX",
                )
                .unwrap();
                host.send(LanAction::Publish {
                    song_id: Some(id),
                    position_ms: 0,
                    playing: true,
                    discontinuity: true,
                    audio: Some(RoomAudio::Lx(url)),
                })
                .unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                let shared_url = loop {
                    if let Some(RoomAudio::Lx(url)) = guest.view().playback.and_then(|p| p.audio) {
                        break url;
                    }
                    assert!(Instant::now() < deadline, "guest did not receive LX audio");
                    thread::sleep(Duration::from_millis(10));
                };
                let audio = open_shared(&shared_url, cancel.clone()).expect("guest opens host LX");
                if let Prepared::File(file, _) = audio {
                    let mut decoder =
                        rodio::Decoder::try_from(file).expect("guest LX audio decoding");
                    assert!(decoder.next().is_some(), "guest LX audio has no samples");
                }
                println!("Guest downloaded and decoded host LX audio without a script");
            }
        }
    }
}
