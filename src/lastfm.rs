use crate::{
    music::{Result, Track},
    netease::dpapi,
};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, io::Write, path::Path, time::Duration};
use url::Url;

const API: &str = "https://ws.audioscrobbler.com/2.0/";

#[derive(Clone, Serialize, Deserialize)]
pub struct Credentials {
    api_key: String,
    secret: String,
}

#[derive(Clone)]
pub struct Pending {
    credentials: Credentials,
    token: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    credentials: Credentials,
    session: String,
    pub name: String,
}

fn call(
    credentials: &Credentials,
    method: &str,
    arguments: &[(&str, &str)],
    post: bool,
) -> Result<Value> {
    let mut params = BTreeMap::from([
        ("api_key", credentials.api_key.as_str()),
        ("method", method),
    ]);
    params.extend(arguments.iter().copied());
    let mut hash = Md5::new();
    for (key, value) in &params {
        hash.update(key);
        hash.update(value);
    }
    hash.update(&credentials.secret);
    let signature = format!("{:x}", hash.finalize());
    params.insert("api_sig", &signature);
    params.insert("format", "json");
    let network = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(12))
        .redirects(0)
        .build();
    let response = if post {
        network
            .post(API)
            .send_form(&params.into_iter().collect::<Vec<_>>())
    } else {
        params
            .into_iter()
            .fold(network.get(API), |request, (key, value)| {
                request.query(key, value)
            })
            .call()
    };
    let response = match response {
        Ok(response) | Err(ureq::Error::Status(_, response)) => response,
        Err(_) => return Err("无法连接 Last.fm。".into()),
    };
    let response: Value = response
        .into_json()
        .map_err(|_| "Last.fm 返回了无法读取的数据。".to_owned())?;
    if response["error"].is_number() {
        return Err(match response["error"].as_i64() {
            Some(14) => "请先在 Last.fm 的网页上同意授权。",
            Some(4 | 15) => "Last.fm 授权令牌无效或已过期。",
            Some(10 | 13 | 26) => "Last.fm API 密钥、签名或 API 账号无效。",
            _ => "Last.fm 请求未成功。",
        }
        .into());
    }
    Ok(response)
}

pub fn start(api_key: String, secret: String) -> Result<(Pending, Url)> {
    if ![&api_key, &secret]
        .iter()
        .all(|value| value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err("请输入有效的 Last.fm API Key 与 Shared Secret。".into());
    }
    let credentials = Credentials { api_key, secret };
    let response = call(&credentials, "auth.getToken", &[], false)?;
    let token = response["token"]
        .as_str()
        .ok_or_else(|| "Last.fm 没有返回授权令牌。".to_owned())?
        .to_owned();
    let mut address =
        Url::parse("https://www.last.fm/api/auth/").expect("Last.fm authorization URL");
    address
        .query_pairs_mut()
        .append_pair("api_key", &credentials.api_key)
        .append_pair("token", &token);
    Ok((Pending { credentials, token }, address))
}

impl Pending {
    pub fn finish(self) -> Result<Account> {
        let response = call(
            &self.credentials,
            "auth.getSession",
            &[("token", &self.token)],
            false,
        )?;
        let session = response["session"]["key"]
            .as_str()
            .ok_or_else(|| "Last.fm 未返回登录状态。".to_owned())?
            .to_owned();
        let name = response["session"]["name"]
            .as_str()
            .unwrap_or("Last.fm")
            .to_owned();
        Ok(Account {
            credentials: self.credentials,
            session,
            name,
        })
    }
}

impl Account {
    pub fn load(library: &Path) -> Option<Self> {
        let mut encrypted = std::fs::read(library.with_file_name("lastfm.dat")).ok()?;
        let mut clear = dpapi(&mut encrypted, false).ok()?;
        let decoded = serde_json::from_slice(&clear).ok();
        clear.fill(0);
        decoded
    }

    pub fn save(&self, library: &Path) -> std::io::Result<()> {
        let mut clear = serde_json::to_vec(self)?;
        let ciphertext = dpapi(&mut clear, true);
        clear.fill(0);
        let target = library.with_file_name("lastfm.dat");
        let folder = target.parent().expect("Last.fm state has a parent");
        std::fs::create_dir_all(folder)?;
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        file.write_all(&ciphertext?)?;
        file.as_file().sync_all()?;
        file.persist(target)?;
        Ok(())
    }

    pub fn now_playing(&self, track: &Track, duration: u64) {
        if track.artist.is_empty() {
            return;
        }
        let duration = duration.to_string();
        let _ = call(
            &self.credentials,
            "track.updateNowPlaying",
            &[
                ("sk", &self.session),
                ("artist", &track.artist),
                ("track", &track.name),
                ("album", &track.album),
                ("duration", &duration),
            ],
            true,
        );
    }

    pub fn scrobble(&self, track: &Track, duration: u64, elapsed: u64, start: u64) {
        if track.artist.is_empty() || duration <= 30 || elapsed < (duration / 2).min(240) {
            return;
        }
        let timestamp = start.to_string();
        let duration = duration.to_string();
        let _ = call(
            &self.credentials,
            "track.scrobble",
            &[
                ("sk", &self.session),
                ("artist", &track.artist),
                ("track", &track.name),
                ("album", &track.album),
                ("duration", &duration),
                ("timestamp", &timestamp),
            ],
            true,
        );
    }
}
