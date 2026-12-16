//! Static import and local metadata registration for the LX custom-source
//! convention. This module never invokes JavaScript or touches the network.
use ress::{Scanner, tokens::Token};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    io::{ErrorKind, Read},
};

const HEADER_CAP: usize = 16 * 1024;
const ANALYSIS_CAP: usize = 2 * 1024 * 1024;
const SCAN_CAP: usize = 120_000;
const MAX_ITEMS: usize = 64;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Details {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) author: String,
    pub(crate) description: String,
    pub(crate) homepage: String,
    pub(crate) sha256: String,
    pub(crate) bytes: u64,
    pub(crate) evidence: Evidence,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Evidence {
    StandardMarkers,
    HeaderOnly,
    #[default]
    ScanLimit,
}

fn field(text: &str, limit: usize) -> String {
    text.trim()
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .take(limit)
        .collect()
}

fn header(raw: &str, fall_back: &str) -> Result<Details, &'static str> {
    let input = raw.strip_prefix('\u{feff}').unwrap_or(raw).trim_start();
    let start = input
        .strip_prefix("/*")
        .ok_or("不是 LX 自定义源：文件开头没有官方格式的说明注释。")?;
    let (comment, _) = start
        .split_once("*/")
        .ok_or("LX 脚本的头部注释不完整或超过 16 KiB。")?;
    let mut result = Details::default();
    // LX puts each tag on a new line in the leading block comment. All tags
    // are metadata, supplied by the file author, not identity/authorization.
    for line in comment.lines() {
        let line = line.trim().trim_start_matches('*').trim_start();
        let Some(line) = line.strip_prefix('@') else {
            continue;
        };
        let Some(i) = line.find(char::is_whitespace) else {
            continue;
        };
        let (tag, value) = line.split_at(i);
        match tag {
            "name" => result.name = field(value, 64),
            "version" => result.version = field(value, 36),
            "author" => result.author = field(value, 56),
            "description" => result.description = field(value, 128),
            // Homepage text is at most a display label. It is not linked or requested.
            "homepage" => result.homepage = field(value, 256),
            _ => {}
        }
    }
    if result.name.is_empty() {
        result.name = field(fall_back, 64);
        if result.name.is_empty() {
            result.name = "未命名 LX 音源".into();
        }
    }
    Ok(result)
}

fn detect(raw: &str) -> Evidence {
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut prev: VecDeque<&str> = VecDeque::with_capacity(4);
    let mut api = false;
    let mut on = false;
    let mut send = false;
    let mut event_request = false;
    let mut event_inited = false;
    let mut music_url = false;
    for (i, token) in Scanner::new(raw).enumerate() {
        if i >= SCAN_CAP {
            return Evidence::ScanLimit;
        }
        let Ok(token) = token else {
            return Evidence::HeaderOnly;
        };
        let Some(s) = raw.get(token.span.start..token.span.end) else {
            return Evidence::HeaderOnly;
        };
        if matches!(token.token, Token::Comment(_)) {
            continue;
        }
        if token.is_eof() {
            break;
        }
        // Strings containing whole snippets and comments do not count as code.
        // Known keyword/identifier tokens or exact event literals do qualify.
        let atom = s.trim_matches(['"', '\'']);
        let recognized = match token.token {
            Token::Ident(_) | Token::Keyword(_) | Token::Punct(_) => true,
            Token::String(_) => matches!(atom, "lx" | "request" | "inited" | "musicUrl"),
            _ => false,
        };
        let p = prev.back().copied();
        let pp = prev.iter().rev().nth(1).copied();
        if recognized {
            if atom == "lx" && matches!((pp, p), (Some("globalThis" | "window"), Some("."))) {
                api = true;
            }
            on |= p == Some("on") && atom == "(";
            send |= p == Some("send") && atom == "(";
            event_request |= atom == "request";
            event_inited |= atom == "inited";
            music_url |= atom == "musicUrl";
        }
        if prev.len() == 4 {
            prev.pop_front();
        }
        prev.push_back(if recognized { atom } else { "" });
    }
    if api && on && send && event_request && event_inited && music_url {
        Evidence::StandardMarkers
    } else {
        Evidence::HeaderOnly
    }
}

pub(crate) fn inspect(
    mut read: impl Read,
    fall_back: &str,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Details, &'static str> {
    let mut sha = Sha256::new();
    let mut bytes = 0u64;
    let mut prefix = Vec::new();
    let mut encoding_tail = Vec::with_capacity(4);
    let mut buf = vec![0u8; 64 * 1024 + 4];
    loop {
        if cancelled() {
            return Err("已取消识别 LX 音源，未登记。");
        }
        let old = encoding_tail.len();
        buf[..old].copy_from_slice(&encoding_tail);
        let n = match read.read(&mut buf[old..old + 64 * 1024]) {
            Ok(n) if n <= 64 * 1024 => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            _ => return Err("无法读取 LX 源码。"),
        };
        if n == 0 {
            if !encoding_tail.is_empty() {
                return Err("LX 源码含有不完整的 UTF-8 字符。");
            }
            break;
        }
        let chunk = &buf[old..old + n];
        if chunk.contains(&0) {
            return Err("LX 源码不是有效的 UTF-8 文本。");
        }
        bytes = bytes.checked_add(n as u64).ok_or("LX 文件长度溢出。")?;
        sha.update(chunk);
        let take = ANALYSIS_CAP.saturating_sub(prefix.len()).min(n);
        prefix.extend_from_slice(&chunk[..take]);
        encoding_tail.clear();
        if let Err(e) = std::str::from_utf8(&buf[..old + n]) {
            if e.error_len().is_some() {
                return Err("LX 源码不是有效的 UTF-8 文本。");
            }
            encoding_tail.extend_from_slice(&buf[e.valid_up_to()..old + n]);
        }
        // Reject non-LX after one block rather than scanning an irrelevant long file.
        if prefix.len() >= HEADER_CAP {
            let head = &prefix[..HEADER_CAP];
            let end = std::str::from_utf8(head).map_or_else(|e| e.valid_up_to(), |_| head.len());
            header(
                std::str::from_utf8(&head[..end]).map_err(|_| "LX 源码不是 UTF-8。")?,
                fall_back,
            )?;
        }
    }
    let header_bytes = &prefix[..prefix.len().min(HEADER_CAP)];
    let end =
        std::str::from_utf8(header_bytes).map_or_else(|e| e.valid_up_to(), |_| header_bytes.len());
    let mut result = header(
        std::str::from_utf8(&header_bytes[..end]).map_err(|_| "LX 源码不是 UTF-8。")?,
        fall_back,
    )?;
    result.bytes = bytes;
    result.sha256 = sha.finalize().iter().map(|b| format!("{b:02x}")).collect();
    result.evidence = if bytes <= ANALYSIS_CAP as u64 {
        detect(std::str::from_utf8(&prefix).map_err(|_| "LX 源码不是 UTF-8。")?)
    } else {
        Evidence::ScanLimit
    };
    Ok(result)
}

pub(crate) fn upsert(list: &mut Vec<Details>, entry: Details) {
    list.retain(|existing| existing.sha256 != entry.sha256);
    list.insert(0, entry);
    list.truncate(MAX_ITEMS);
}
