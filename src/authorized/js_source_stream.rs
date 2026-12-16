//! Stream normalization for the restricted JS Source Profile. The source may
//! contain arbitrary amounts of insignificant material; the parser never retains it.
use super::{CatalogError as E, Sha256, hex_sha256, js_source::MAX_TOKENS};
use sha2::Digest;
use std::io::{ErrorKind, Read};

const BUFFER: usize = 64 * 1024;
const MAX_CORE_BYTES: usize = 4 * 1024 * 1024;
// Long encoded strings are still bounded before JSON decoding. A 4096-byte
// URL made entirely from JSON Unicode escapes is at most 24,578 bytes.
const MAX_TOKEN_BYTES: usize = 32 * 1024;

struct Bytes<R, F> {
    r: R,
    cancel: F,
    buf: Box<[u8; BUFFER]>,
    at: usize,
    end: usize,
    digest: Sha256,
}

impl<R: Read, F: FnMut() -> bool> Bytes<R, F> {
    fn new(r: R, cancel: F) -> Self {
        Self {
            r,
            cancel,
            buf: Box::new([0; BUFFER]),
            at: 0,
            end: 0,
            digest: Sha256::new(),
        }
    }
    fn next_byte(&mut self) -> Result<Option<u8>, E> {
        if self.at == self.end {
            if (self.cancel)() {
                return Err(E::JsCancelled);
            }
            loop {
                match self.r.read(&mut *self.buf) {
                    Ok(n) if n <= BUFFER => {
                        self.at = 0;
                        self.end = n;
                        if n == 0 {
                            return Ok(None);
                        }
                        self.digest.update(&self.buf[..n]);
                        break;
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {
                        if (self.cancel)() {
                            return Err(E::JsCancelled);
                        }
                    }
                    _ => return Err(E::Unavailable),
                }
            }
        }
        let b = self.buf[self.at];
        self.at += 1;
        Ok(Some(b))
    }

    fn next_char(&mut self) -> Result<Option<char>, E> {
        let Some(first) = self.next_byte()? else {
            return Ok(None);
        };
        if first == 0 {
            return Err(E::JsProfile);
        }
        if first.is_ascii() {
            return Ok(Some(first as char));
        }
        let len = match first {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Err(E::JsProfile),
        };
        let mut buf = [0u8; 4];
        buf[0] = first;
        for b in &mut buf[1..len] {
            *b = self.next_byte()?.ok_or(E::JsProfile)?;
        }
        let text = std::str::from_utf8(&buf[..len]).map_err(|_| E::JsProfile)?;
        Ok(text.chars().next())
    }
}

#[derive(Default)]
struct Core {
    text: String,
    gap: bool,
    tokens_seen: usize,
    previous_is_word: bool,
}
impl Core {
    fn push(&mut self, ch: char, in_string: bool) -> Result<(), E> {
        if self.text.len() + ch.len_utf8() + usize::from(self.gap) > MAX_CORE_BYTES {
            return Err(E::JsComplexity("有效声明和规则超过 4 MiB，不含注释或空白"));
        }
        let word = !in_string && (ch.is_ascii_alphanumeric() || ch == '_');
        if self.gap {
            // Keep a boundary: whitespace cannot turn an invalid pair such as
            // foo bar or = = into a new identifier or operator.
            self.text.push(' ');
            self.gap = false;
            self.previous_is_word = false;
        }
        if !in_string && !(word && self.previous_is_word) {
            self.tokens_seen += 1;
            // RESS later counts the exact tokens. Here, a multi-character
            // operator is counted by its characters, so allow bounded slack.
            if self.tokens_seen > 3 * MAX_TOKENS {
                return Err(E::JsComplexity("语法标记数量超限"));
            }
        }
        self.previous_is_word = word;
        self.text.push(ch);
        Ok(())
    }

    fn gap(&mut self) {
        self.gap = !self.text.is_empty();
        self.previous_is_word = false;
    }
}

fn newline(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn whitespace(ch: char) -> bool {
    ch.is_ascii_whitespace()
        || matches!(
            ch,
            '\u{000b}' | '\u{000c}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200a}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202f}'
                    | '\u{205f}'
                    | '\u{3000}'
                    | '\u{feff}'
        )
}

pub(super) fn read<R: Read>(input: R, cancel: impl FnMut() -> bool) -> Result<(String, String), E> {
    let mut bytes = Bytes::new(input, cancel);
    let mut core = Core::default();
    let mut comment = false;
    let mut quoted = false;
    let mut escaped = false;
    let mut string_len = 0usize;
    let mut word_len = 0usize;
    while let Some(ch) = bytes.next_char()? {
        if comment {
            if newline(ch) {
                comment = false;
                core.gap();
            }
            continue;
        }
        if quoted {
            // JSON use of CR/LF, escapes and unicode will also be verified by serde.
            if ch.is_control() || newline(ch) {
                return Err(E::JsProfile);
            }
            string_len += ch.len_utf8();
            if string_len > MAX_TOKEN_BYTES {
                return Err(E::JsComplexity("单个字符串超出 32 KiB"));
            }
            core.push(ch, true)?;
            if escaped {
                escaped = false;
            } else {
                escaped = ch == '\\';
                quoted = ch != '"';
            }
            continue;
        }
        if whitespace(ch) {
            core.gap();
            word_len = 0;
            continue;
        }
        match ch {
            '/' => {
                if bytes.next_char()? != Some('/') {
                    return Err(E::JsProfile);
                }
                comment = true;
                core.gap();
                word_len = 0;
            }
            '"' => {
                quoted = true;
                string_len = 1;
                word_len = 0;
                core.push(ch, false)?;
            }
            c if c.is_ascii_alphanumeric() || c == '_' => {
                word_len += 1;
                if word_len > 128 {
                    return Err(E::JsComplexity("单个未引号标记超出 128 字节"));
                }
                core.push(c, false)?;
            }
            '(' | ')' | '[' | ']' | '{' | '}' | '.' | ',' | ':' | ';' | '=' | '!' | '>' | '<'
            | '&' | '|' => {
                word_len = 0;
                core.push(ch, false)?;
            }
            _ => return Err(E::JsProfile),
        }
    }
    if quoted || (bytes.cancel)() {
        return Err(if quoted { E::JsProfile } else { E::JsCancelled });
    }
    let digest = hex_sha256(&bytes.digest.finalize());
    Ok((core.text, digest))
}
