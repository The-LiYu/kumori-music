//! Strict screening and independent grant state for an LX custom source.
//! This module does not execute a script, open a socket, or read a user file.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fmt};
use url::{Host, Url};

pub(crate) const SCRIPT_LIMIT: usize = 256 * 1024;
const MAX_ROUTES: usize = 12;
const MAX_RECORDINGS: usize = 256;

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Source,
    Review,
    Route,
    Catalog,
    Denied,
    Changed,
    UnverifiedRuntime,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Source => "LX 脚本必须是可审查的 UTF-8 源码，不能是混淆、加密或字节码文件",
            Self::Review => "缺少独立公开音源及录音许可的核验记录",
            Self::Route => "LX 网络请求不符合已确认的匿名 HTTPS 地址",
            Self::Catalog => "LX 录音目录、时长或原文件校验无效",
            Self::Denied => "未单独授权 LX 脚本运行或此网络地址，未执行请求",
            Self::Changed => "LX 脚本或录音目录已经改变，需要重新核对",
            Self::UnverifiedRuntime => "尚未通过这台 Windows 的隔离验证；未运行 LX 脚本",
        };
        f.write_str(text)
    }
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Purpose {
    Catalog,
    Media,
}

#[derive(Debug, Clone, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Recording {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub license: String,
    // Independent recorded-media license evidence (not LX or player auth).
    pub evidence: String,
    pub sha256: String,
    pub url: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Review {
    pub version: u8,
    pub source_sha256: String,
    pub publisher: String,
    pub source_review_url: String,
    pub metadata_urls: Vec<String>,
    pub catalog: Vec<Recording>,
}

impl Review {
    pub(crate) fn read(raw: &[u8]) -> Result<Self> {
        if raw.len() > 256 * 1024 {
            return Err(Error::Review);
        }
        let val: Self = serde_json::from_slice(raw).map_err(|_| Error::Review)?;
        if val.version != 1
            || !display_text(&val.publisher, 128)
            || !sha(&val.source_sha256)
            || val.metadata_urls.len() > MAX_ROUTES
            || val.catalog.is_empty()
            || val.catalog.len() > MAX_RECORDINGS
        {
            return Err(Error::Review);
        }
        https(&val.source_review_url)?;
        let mut seen_meta = BTreeSet::new();
        for raw in &val.metadata_urls {
            if !seen_meta.insert(https(raw)?.to_string()) {
                return Err(Error::Route);
            }
        }
        let mut seen = BTreeSet::new();
        for recording in &val.catalog {
            if !display_text(&recording.title, 512)
                || !display_text(&recording.artist, 512)
                || (!recording.album.is_empty() && !display_text(&recording.album, 512))
                || recording.id.len() > 96
                || recording.id.is_empty()
                || !recording
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
                || !seen.insert(&recording.id)
                || !sha(&recording.sha256)
                || !matches!(recording.license.as_str(), "CC0-1.0" | "CC-BY-4.0")
                || !(1..=1_800_000).contains(&recording.duration_ms)
            {
                return Err(Error::Catalog);
            }
            https(&recording.evidence)?;
            https(&recording.url)?;
        }
        Ok(val)
    }
}

fn display_text(v: &str, limit: usize) -> bool {
    !v.trim().is_empty()
        && v.len() <= limit
        && !v.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}
fn sha(v: &str) -> bool {
    v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn https(input: &str) -> Result<Url> {
    if input.len() > 2048
        || !input.starts_with("https://")
        || input
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
        || input[8..]
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|a| a.contains('@'))
    {
        return Err(Error::Route);
    }
    let url = Url::parse(input).map_err(|_| Error::Route)?;
    let Some(Host::Domain(domain)) = url.host() else {
        return Err(Error::Route);
    };
    let terminal = domain.rsplit('.').next().unwrap_or_default();
    if !domain.contains('.')
        || !terminal.bytes().all(|b| b.is_ascii_alphabetic())
        || matches!(
            terminal,
            "local" | "localhost" | "internal" | "home" | "lan" | "corp" | "onion" | "invalid"
        )
        || url.port_or_known_default() != Some(443)
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(Error::Route);
    }
    Ok(url)
}

pub(crate) struct Draft {
    script: String,
    script_hash: String,
    review_hash: String,
    review: Review,
}

impl Draft {
    pub(crate) fn stage(script: &[u8], review: &[u8]) -> Result<Self> {
        use sha2::{Digest, Sha256};
        fn hex(bytes: &[u8]) -> String {
            bytes.iter().map(|b| format!("{b:02x}")).collect()
        }
        if script.is_empty() || script.len() > SCRIPT_LIMIT || script.contains(&0) {
            return Err(Error::Source);
        }
        let s = std::str::from_utf8(script).map_err(|_| Error::Source)?;
        let s = s.strip_prefix('\u{feff}').unwrap_or(s);
        // Require a recognizable LX shape and open source review at a separately
        // recorded revision. This is *not* a security or license verdict based
        // on text alone and never substitutes for isolation or actual review.
        let header = s.get(..s.len().min(1024)).unwrap_or(s);
        if !header.contains("@name")
            || !s.contains("EVENT_NAMES")
            || s.contains("eval(")
            || s.contains("new Function(")
        {
            return Err(Error::Source);
        }
        let verified = Review::read(review)?;
        let script_hash = hex(&Sha256::digest(script));
        if verified.source_sha256.to_ascii_lowercase() != script_hash {
            return Err(Error::Changed);
        }
        Ok(Self {
            script: s.to_owned(),
            script_hash,
            review_hash: hex(&Sha256::digest(review)),
            review: verified,
        })
    }

    pub(crate) fn checked(
        self,
        native_selftest_passed: bool,
        allow_script: bool,
        approved_metadata: &[String],
        approved_media: &[String],
    ) -> Result<Bound> {
        if !native_selftest_passed {
            return Err(Error::UnverifiedRuntime);
        }
        if !allow_script {
            return Err(Error::Denied);
        }
        let metadata: BTreeSet<_> = approved_metadata
            .iter()
            .map(|url| https(url).map(|url| url.to_string()))
            .collect::<Result<_>>()?;
        let media: BTreeSet<_> = approved_media
            .iter()
            .map(|url| https(url).map(|url| url.to_string()))
            .collect::<Result<_>>()?;
        let expected_meta: BTreeSet<_> = self
            .review
            .metadata_urls
            .iter()
            .map(|url| https(url).map(|url| url.to_string()))
            .collect::<Result<_>>()?;
        let expected_media: BTreeSet<_> = self
            .review
            .catalog
            .iter()
            .map(|r| https(&r.url).map(|url| url.to_string()))
            .collect::<Result<_>>()?;
        if metadata != expected_meta || media != expected_media {
            return Err(Error::Denied);
        }
        Ok(Bound {
            draft: self,
            metadata,
            media,
        })
    }

    pub(crate) fn audit_ref(&self) -> (&str, &str, &Review) {
        (&self.script_hash, &self.review_hash, &self.review)
    }
}

pub(crate) struct Bound {
    draft: Draft,
    metadata: BTreeSet<String>,
    media: BTreeSet<String>,
}

impl Bound {
    pub(crate) fn source(&self) -> &str {
        &self.draft.script
    }

    pub(crate) fn rule(
        &self,
        action: Purpose,
        requested: &str,
        selected: Option<&Recording>,
    ) -> Result<Url> {
        let url = https(requested)?;
        let key = url.as_str();
        match action {
            Purpose::Catalog if self.metadata.contains(key) => Ok(url),
            Purpose::Media
                if self.media.contains(key)
                    && selected.is_some_and(|r| {
                        self.draft.review.catalog.iter().any(|owned| {
                            owned == r && https(&owned.url).ok().as_ref() == Some(&url)
                        })
                    }) =>
            {
                Ok(url)
            }
            _ => Err(Error::Denied),
        }
    }

    pub(crate) fn recording(&self, id: &str) -> Option<&Recording> {
        self.draft.review.catalog.iter().find(|r| r.id == id)
    }
}
