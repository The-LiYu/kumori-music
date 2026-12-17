//! Lex JavaScript, then parse a deliberately tiny, pure source profile into
//! a typed predicate. No dynamic property lookup, JS runtime or host hooks.
use super::*;
use ress::{Scanner, tokens::Token};

pub(super) const MAX_TOKENS: usize = 32_768;
const MAX_TRACKS: usize = 1_000;
// Expressions are a non-recursive list of conjunctions joined by OR.
const MAX_TERMS: usize = 32;

pub fn is_script_path(path: &Path) -> bool {
    path.extension()
        .and_then(|part| part.to_str())
        .is_some_and(|part| part.eq_ignore_ascii_case("js"))
}

type E = CatalogError;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    api: u8,
    provider: String,
    hosts: Vec<String>,
    tracks: Vec<Track>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Track {
    track_id: String,
    title: String,
    artist: String,
    version: String,
    duration_ms: u64,
    #[serde(default)]
    album: String,
    netease_id: Option<u64>,
    sha256: String,
    url: String,
    #[serde(default)]
    allow_download: bool,
}

#[derive(Clone, Copy)]
enum TextField {
    Title,
    Artist,
    Album,
    Version,
    TrackId,
}

#[derive(Clone, Copy)]
enum Relation {
    Ge,
    Gt,
    Le,
    Lt,
    Eq,
    Ne,
}

enum Term {
    Text(TextField, bool, String),
    Number(Relation, u64),
}

impl Term {
    fn test(&self, track: &Track) -> bool {
        match self {
            Self::Text(field, equals, target) => {
                let actual = match field {
                    TextField::Title => &track.title,
                    TextField::Artist => &track.artist,
                    TextField::Album => &track.album,
                    TextField::Version => &track.version,
                    TextField::TrackId => &track.track_id,
                };
                (*equals) == (actual == target)
            }
            Self::Number(op, n) => match op {
                Relation::Ge => track.duration_ms >= *n,
                Relation::Gt => track.duration_ms > *n,
                Relation::Le => track.duration_ms <= *n,
                Relation::Lt => track.duration_ms < *n,
                Relation::Eq => track.duration_ms == *n,
                Relation::Ne => track.duration_ms != *n,
            },
        }
    }
}

type Predicate = Vec<Vec<Term>>;

struct Lexeme<'a> {
    text: &'a str,
    start: usize,
    end: usize,
}
struct Input<'a> {
    src: &'a str,
    tokens: Vec<Lexeme<'a>>,
    at: usize,
}

impl<'a> Input<'a> {
    fn lex(src: &'a str) -> Result<Self, E> {
        let mut tokens = Vec::new();
        let mut scanned = 0;
        for res in Scanner::new(src) {
            scanned += 1;
            if scanned > MAX_TOKENS {
                return Err(E::JsComplexity("最多 32,768 个语法标记"));
            }
            let item = res.map_err(|_| E::JsProfile)?;
            let start = item.span.start;
            let end = item.span.end;
            let text = src.get(start..end).ok_or(E::JsProfile)?;
            match item.token {
                Token::Comment(_) if text.starts_with("//") => continue,
                Token::Comment(_) | Token::RegEx(_) | Token::Template(_) => {
                    return Err(E::JsProfile);
                }
                Token::EoF => break,
                _ => tokens.push(Lexeme { text, start, end }),
            }
        }
        Ok(Self { src, tokens, at: 0 })
    }

    fn next(&mut self) -> Result<&'a str, E> {
        let token = self.tokens.get(self.at).ok_or(E::JsProfile)?;
        self.at += 1;
        Ok(token.text)
    }

    fn has(&mut self, text: &str) -> bool {
        if self
            .tokens
            .get(self.at)
            .is_some_and(|token| token.text == text)
        {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, text: &str) -> Result<(), E> {
        self.has(text).then_some(()).ok_or(E::JsProfile)
    }

    fn object(&mut self) -> Result<Registration, E> {
        let start = self.tokens.get(self.at).ok_or(E::JsProfile)?.start;
        self.expect("{")?;
        let mut pending = vec!["}"];
        let mut end = start;
        while let Some(expected) = pending.last() {
            let token = self.tokens.get(self.at).ok_or(E::JsProfile)?;
            self.at += 1;
            end = token.end;
            match token.text {
                "[" => pending.push("]"),
                "{" => pending.push("}"),
                "}" | "]" if &token.text == expected => {
                    pending.pop();
                }
                "}" | "]" => return Err(E::JsProfile),
                _ => {}
            }
            if pending.len() > 8 {
                return Err(E::JsComplexity("目录数组与对象最多嵌套 8 层"));
            }
        }
        serde_json::from_str(self.src.get(start..end).ok_or(E::JsProfile)?).map_err(|_| {
            E::InvalidManifest(
                "JS 注册对象必须使用双引号和严格 JSON 字面量，且不得含未知或重复字段",
            )
        })
    }

    fn predicate(&mut self) -> Result<Predicate, E> {
        let parens = self.has("(");
        self.expect("track")?;
        if parens {
            self.expect(")")?;
        }
        self.expect("=>")?;
        let mut branches = Vec::new();
        let mut terms = Vec::new();
        let mut count = 0;
        loop {
            count += 1;
            if count > MAX_TERMS {
                return Err(E::JsComplexity("筛选函数最多 32 项比较"));
            }
            self.expect("track")?;
            self.expect(".")?;
            let field = self.next()?;
            let op = self.next()?;
            let value = self.next()?;
            let term = if field == "duration_ms" {
                if value.is_empty()
                    || value.len() > 7
                    || !value.bytes().all(|b| b.is_ascii_digit())
                    || (value.len() > 1 && value.starts_with('0'))
                {
                    return Err(E::JsProfile);
                }
                let number: u64 = value.parse().map_err(|_| E::JsProfile)?;
                if number > MAX_DURATION_MS {
                    return Err(E::JsProfile);
                }
                let op = match op {
                    ">=" => Relation::Ge,
                    ">" => Relation::Gt,
                    "<=" => Relation::Le,
                    "<" => Relation::Lt,
                    "===" => Relation::Eq,
                    "!==" => Relation::Ne,
                    _ => return Err(E::JsProfile),
                };
                Term::Number(op, number)
            } else {
                let field = match field {
                    "title" => TextField::Title,
                    "artist" => TextField::Artist,
                    "album" => TextField::Album,
                    "version" => TextField::Version,
                    "track_id" => TextField::TrackId,
                    _ => return Err(E::JsProfile),
                };
                let equals = match op {
                    "===" => true,
                    "!==" => false,
                    _ => return Err(E::JsProfile),
                };
                let target: String = serde_json::from_str(value).map_err(|_| E::JsProfile)?;
                if target.len() > 512 || target.chars().any(char::is_control) {
                    return Err(E::JsProfile);
                }
                Term::Text(field, equals, target)
            };
            terms.push(term);
            if self.has("&&") {
                continue;
            }
            branches.push(std::mem::take(&mut terms));
            if !self.has("||") {
                break;
            }
        }
        Ok(branches)
    }
}

#[cfg(test)]
pub(super) fn parse(bytes: &[u8]) -> Result<Manifest, E> {
    let (normalized, _) = super::js_source_stream::read(bytes, || false)?;
    parse_core(&normalized)
}

pub(super) fn parse_core(src: &str) -> Result<Manifest, E> {
    let mut input = Input::lex(src)?;
    for word in ["KumoriSource", ".", "register", "("] {
        input.expect(word)?;
    }
    let reg = input.object()?;
    input.expect(",")?;
    let predicate = input.predicate()?;
    input.expect(")")?;
    input.expect(";")?;
    if input.at != input.tokens.len() {
        return Err(E::JsProfile);
    }
    if reg.api != 1 || !good_id(&reg.provider) || reg.tracks.is_empty() || reg.hosts.is_empty() {
        return Err(E::InvalidManifest(
            "JS 音源需要 api: 1、来源 ID、明确域名及曲目",
        ));
    }
    if reg.tracks.len() > MAX_TRACKS {
        return Err(E::JsComplexity("目录最多 1,000 首录音"));
    }
    let hosts = remote::allowed_domains(reg.hosts)?;
    let mut ids = HashSet::new();
    let mut netease_ids = HashSet::new();
    let mut selected = Vec::new();
    for track in reg.tracks {
        // Validate *all* input, even a row the pure predicate would suppress.
        if !good_id(&track.track_id)
            || !good_text(&track.title, 512)
            || !good_text(&track.artist, 512)
            || !good_text(&track.version, 128)
            || (!track.album.is_empty() && !good_text(&track.album, 512))
            || !(1..=MAX_DURATION_MS).contains(&track.duration_ms)
            || !ids.insert(track.track_id.clone())
            || track
                .netease_id
                .is_some_and(|id| id == 0 || id >= 1u64 << 52 || !netease_ids.insert(id))
        {
            return Err(E::InvalidManifest(
                "JS 音源有无效或重复的曲目标识、时长或录音信息",
            ));
        }
        checksum(&track.sha256)?;
        let url = media::https_url(&track.url, &hosts)?;
        if url.query().is_some() {
            return Err(E::UnsafeSource);
        }
        if predicate
            .iter()
            .any(|branch| branch.iter().all(|term| term.test(&track)))
        {
            selected.push(ManifestRecording {
                key: RecordingKey {
                    netease_id: track.netease_id,
                    title: track.title,
                    artist: track.artist,
                    version: track.version,
                    duration_ms: track.duration_ms,
                },
                track_id: track.track_id,
                sha256: track.sha256,
                album: track.album,
                source: ManifestSource::Https { url: url.into() },
                allow_cloud_upload: false,
                allow_download: track.allow_download,
                artwork: None,
                lyrics: None,
            });
        }
    }
    if selected.is_empty() {
        return Err(E::InvalidManifest("JS 筛选后没有可用录音，未启用此源"));
    }
    let mut allowed_https_hosts: Vec<_> = hosts.into_iter().collect();
    allowed_https_hosts.sort_unstable();
    Ok(Manifest {
        schema: 1,
        provider: reg.provider,
        allowed_https_hosts,
        recordings: selected,
    })
}
