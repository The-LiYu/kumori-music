//! LX custom-source evaluation.
mod engine;
#[cfg(any(windows, test))]
mod external;
mod grant;
#[cfg(windows)]
mod process;
pub(crate) mod recognize;
#[cfg(windows)]
pub(crate) use external::windows as enabled;

use engine::{Launch, Outcome, Replay};
use serde_json::json;
use std::io::{Read, Write};

const DEMO: &str = include_str!("../docs/examples/kumori-lx-cc0.js");
const ENDPOINT: &str = "https://commons.wikimedia.org/w/rest.php/v1/file/File:Emotional_piano.wav";
const MEDIA: &str = "https://upload.wikimedia.org/wikipedia/commons/7/70/Emotional_piano.wav";

#[cfg(test)]
fn verify_preview(bytes: &[u8]) -> bool {
    let Ok(s) = std::str::from_utf8(bytes) else {
        return false;
    };
    s.strip_prefix('\u{feff}')
        .unwrap_or(s)
        .replace("\r\n", "\n")
        == DEMO.replace("\r\n", "\n")
}

pub(crate) struct ReviewedSource {
    bound: grant::Bound,
}

impl ReviewedSource {
    pub(crate) fn authorize(
        script: &[u8],
        review: &[u8],
        verifier: NativeVerification,
        prior_user_enable: bool,
        exact_metadata: &[String],
        exact_recordings: &[String],
    ) -> Result<Self, String> {
        if !verifier.checked() {
            return Err(grant::Error::UnverifiedRuntime.to_string());
        }
        let draft = grant::Draft::stage(script, review).map_err(|e| e.to_string())?;
        let bound = draft
            .checked(true, prior_user_enable, exact_metadata, exact_recordings)
            .map_err(|e| e.to_string())?;
        Ok(Self { bound })
    }

    fn ask(
        run: &mut impl FnMut(&[u8]) -> Result<Vec<u8>, String>,
        cfg: &Launch,
    ) -> Result<Outcome, String> {
        let input = serde_json::to_vec(cfg).map_err(|_| "LX 请求格式无效")?;
        let message = run(&input)?;
        if message.len() > engine::MAX_OUTPUT {
            return Err("LX 子进程响应超限".into());
        }
        serde_json::from_slice(&message).map_err(|_| "LX 子进程响应无效".into())
    }

    // Injected runners/HTTP are for offline and explicitly authorized fixture
    // testing. The shipped Windows UI does not call this while gate is closed.
    fn resolve_reviewed(
        &self,
        id: &str,
        mut worker: impl FnMut(&[u8]) -> Result<Vec<u8>, String>,
        fetch_metadata: impl FnOnce(&url::Url) -> Result<Vec<u8>, String>,
    ) -> Result<(grant::Recording, url::Url), String> {
        let r = self
            .bound
            .recording(id)
            .ok_or("曲目没有独立核验，未运行插件。")?;
        let stem = Launch {
            source: self.bound.source().to_owned(),
            track: json!({
                "source":"local","action":"musicUrl","info":{
                    "type":null,"musicInfo":{
                        "songmid":r.id,"name":r.title,
                        "singer":r.artist,"albumName":r.album
                    }
                }
            })
            .to_string(),
            replay: None,
            init_only: true,
        };
        if Self::ask(&mut worker, &stem)? != Outcome::Registered {
            return Err("LX 插件未注册受支持的 local/musicUrl。".into());
        }
        let mut stem = Launch {
            init_only: false,
            ..stem
        };
        let selected = match Self::ask(&mut worker, &stem)? {
            Outcome::Need { url } => {
                let approved = self
                    .bound
                    .rule(grant::Purpose::Catalog, &url, None)
                    .map_err(|e| e.to_string())?;
                let data = fetch_metadata(&approved)?;
                if data.len() > 64 * 1024 {
                    return Err("LX 元数据响应超过 64 KiB".into());
                }
                let public: serde_json::Value = serde_json::from_slice(&data)
                    .map_err(|_| "LX 元数据响应不是受支持的公共 JSON")?;
                // The parser passes only the declared public contract fields,
                // not arbitrary server output or any raw headers/cookies.
                let original = public.get("original").ok_or("LX 元数据未声明原录音")?;
                let address = original
                    .get("url")
                    .and_then(|v| v.as_str())
                    .ok_or("缺少原录音地址")?;
                let (normalized, _) = address.split_once('?').unwrap_or((address, ""));
                let expected = self
                    .bound
                    .rule(grant::Purpose::Media, normalized, Some(r))
                    .map_err(|e| e.to_string())?;
                if address.len() > 2048
                    || expected.as_str() != r.url
                    || original.get("mediatype").and_then(|v| v.as_str()) != Some("AUDIO")
                {
                    return Err("元数据与核验录音不符。".into());
                }
                let parsed = json!({"original":{
                    "url": expected.as_str(), "mediatype":"AUDIO",
                    "size":original.get("size").and_then(|v|v.as_u64()),
                    "duration":original.get("duration").and_then(|v|v.as_u64())
                }});
                stem.replay = Some(Replay {
                    url: approved.to_string(),
                    body: parsed.to_string(),
                });
                match Self::ask(&mut worker, &stem)? {
                    Outcome::Media { url } => url,
                    _ => return Err("LX 插件没有返回此录音的播放地址。".into()),
                }
            }
            Outcome::Media { url } => url,
            _ => return Err("LX 插件没有返回播放地址。".into()),
        };
        let media = self
            .bound
            .rule(grant::Purpose::Media, &selected, Some(r))
            .map_err(|e| e.to_string())?;
        Ok((r.clone(), media))
    }

    fn resolve_audio_reviewed(
        &self,
        id: &str,
        worker: impl FnMut(&[u8]) -> Result<Vec<u8>, String>,
        fetch_metadata: impl FnOnce(&url::Url) -> Result<Vec<u8>, String>,
        fetch_audio: impl FnOnce(&url::Url) -> Result<Vec<u8>, String>,
    ) -> Result<crate::authorized::VerifiedMedia, String> {
        let (r, url) = self.resolve_reviewed(id, worker, fetch_metadata)?;
        let bytes = fetch_audio(&url)?;
        crate::authorized::verify_lx_audio(
            &r.title,
            &r.artist,
            &r.album,
            r.duration_ms,
            &r.sha256,
            bytes,
        )
        .map_err(|e| e.to_string())
    }
}

// Cannot be constructed from the user's environment, registry or a bool flag.
// The Windows UI is fail-closed pending a real verified sandbox. Test evidence
// proves the integration without granting rights to the Windows process.
pub(crate) struct NativeVerification {
    running: bool,
}
impl NativeVerification {
    fn checked(&self) -> bool {
        self.running
    }
    #[cfg(test)]
    fn isolated_test_only() -> Self {
        Self { running: true }
    }
}

fn get_track() -> String {
    json!({
        "source":"local", "action":"musicUrl", "info":{
            "type":null, "musicInfo":{
                "songmid":"cc0-emotional-piano", "name":"Emotional Piano",
                "singer":"triangelx", "albumId":null,
                "albumName":"", "interval":"00:16"
            }
        }
    })
    .to_string()
}

// Only this fixed public demo is permitted even if the child output were broken.
fn resolve_with(
    mut run: impl FnMut(&[u8]) -> Result<Vec<u8>, String>,
    fetch: impl FnOnce() -> Result<Vec<u8>, String>,
) -> Result<String, String> {
    let mut cfg = Launch {
        source: DEMO.to_owned(),
        track: get_track(),
        replay: None,
        init_only: false,
    };
    fn ask(
        run: &mut impl FnMut(&[u8]) -> Result<Vec<u8>, String>,
        cfg: &Launch,
    ) -> Result<Outcome, String> {
        let input = serde_json::to_vec(cfg).map_err(|_| "LX 请求格式无效")?;
        let message = run(&input)?;
        if message.len() > engine::MAX_OUTPUT {
            return Err("LX 子进程响应超限".into());
        }
        serde_json::from_slice(&message).map_err(|_| "LX 子进程响应无效".into())
    }
    match ask(&mut run, &cfg)? {
        Outcome::Need { url } if url == ENDPOINT => {}
        _ => return Err("LX 插件未请求已确认的 Commons 试听端点。没有联网。".into()),
    };
    let body = fetch()?;
    if body.len() > engine::MAX_INPUT {
        return Err("Commons 元数据超过预览上限".into());
    }
    let safe_value: serde_json::Value =
        serde_json::from_slice(&body).map_err(|_| "Commons 未返回有效文件信息")?;
    // Strip all remotely controlled unrelated material before sandbox transfer.
    let original = safe_value.get("original").ok_or("Commons 没有返回原录音")?;
    let url = original
        .get("url")
        .and_then(|s| s.as_str())
        .ok_or("Commons 没有返回播放地址")?;
    if url.len() > 2048
        || url.split_once('?').map_or(url, |v| v.0) != MEDIA
        || original.get("mediatype").and_then(|v| v.as_str()) != Some("AUDIO")
        || original.get("size").and_then(|v| v.as_u64()) != Some(2_822_444)
        || original.get("duration").and_then(|v| v.as_u64()) != Some(16)
    {
        return Err("Commons 返回的地址或录音信息与授权小样不一致，已停止。".into());
    }
    let clean = json!({"original": {
        "url":url, "mediatype":"AUDIO", "size": 2_822_444, "duration":16
    }});
    cfg.replay = Some(Replay {
        url: ENDPOINT.to_owned(),
        body: clean.to_string(),
    });
    match ask(&mut run, &cfg)? {
        Outcome::Media { url } if url == MEDIA => Ok(url),
        _ => Err("LX 没有返回原定试听录音，已停止。".into()),
    }
}

fn read_worker(input: &mut impl Read) -> Option<Launch> {
    serde_json::from_slice(&read_frame(input, engine::MAX_INPUT)?).ok()
}

fn read_frame(input: &mut impl Read, limit: usize) -> Option<Vec<u8>> {
    let mut bytes = [0u8; 4];
    input.read_exact(&mut bytes).ok()?;
    let len = u32::from_le_bytes(bytes) as usize;
    if len == 0 || len > limit {
        return None;
    }
    let mut body = vec![0; len];
    input.read_exact(&mut body).ok()?;
    Some(body)
}

fn reply_worker(input: &mut impl Read, output: &mut impl Write) -> bool {
    let Some(data) = read_worker(input).filter(|p| p.source == DEMO && p.track == get_track())
    else {
        return false;
    };
    // This second admission check runs inside the sandbox, before compilation.
    if data.replay.as_ref().is_some_and(|r| r.url != ENDPOINT) {
        return false;
    }
    let Ok(out) = serde_json::to_vec(&engine::evaluate(data)) else {
        return false;
    };
    out.len() <= engine::MAX_OUTPUT
        && output.write_all(&(out.len() as u32).to_le_bytes()).is_ok()
        && output.write_all(&out).is_ok()
        && output.flush().is_ok()
}

#[cfg(windows)]
pub(super) fn worker_main() -> bool {
    if !process::verify_worker() {
        return false;
    }
    // Win32 (GUI-subsystem) binary has no console; these streams are only the
    // stdin/stdout pipes explicitly inherited from the verified parent job.
    reply_worker(&mut std::io::stdin().lock(), &mut std::io::stdout().lock())
}

#[cfg(test)]
mod tests;
