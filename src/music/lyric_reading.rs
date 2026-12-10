use super::LyricReadingSpan;
use wana_kana::ConvertJapanese;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Kanji,
    Kana,
    Latin,
    Other,
}

fn script(c: char) -> Script {
    match c {
        '\u{3400}'..='\u{9fff}' | '々' => Script::Kanji,
        '\u{3041}'..='\u{309f}' | '\u{30a1}'..='\u{30fa}' | 'ー' => Script::Kana,
        c if c.is_ascii_alphanumeric() || c == '\'' => Script::Latin,
        _ => Script::Other,
    }
}

struct Run<'a> {
    text: &'a str,
    script: Script,
    kana: String,
}

pub(super) fn align(text: &str, reading: &str) -> Vec<LyricReadingSpan> {
    let mut runs = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        let kind = script(c);
        while chars.peek().is_some_and(|(_, c)| script(*c) == kind) {
            chars.next();
        }
        let end = chars.peek().map_or(text.len(), |&(i, _)| i);
        let text = &text[start..end];
        runs.push(Run {
            text,
            script: kind,
            kana: if kind == Script::Kana {
                text.to_hiragana()
            } else {
                String::new()
            },
        });
    }

    let syllables = reading.split_whitespace().collect::<Vec<_>>();
    if runs.is_empty() || runs.len() > 96 || syllables.is_empty() || syllables.len() > 160 {
        return Vec::new();
    }
    let kana = syllables
        .iter()
        .map(|word| word.to_hiragana())
        .collect::<Vec<_>>();
    let width = syllables.len() + 1;
    // Work backwards, keeping only unique complete alignments. Kana and literal
    // English anchor the reading between neighboring runs of kanji.
    let mut paths = vec![(0_u8, 0_usize); (runs.len() + 1) * width];
    paths[runs.len() * width + syllables.len()].0 = 1;
    for (row, run) in runs.iter().enumerate().rev() {
        let next = (row + 1) * width;
        for start in 0..width {
            let candidates = match run.script {
                Script::Kanji => start + 1..width,
                Script::Kana => kana_end(run, &kana, start).map_or(0..0, |end| end..end + 1),
                Script::Latin => {
                    if syllables
                        .get(start)
                        .is_some_and(|word| word.eq_ignore_ascii_case(run.text))
                    {
                        start + 1..start + 2
                    } else {
                        0..0
                    }
                }
                Script::Other => start..start + 1,
            };
            let mut choice = (0_u8, 0);
            for end in candidates {
                if run.script == Script::Kanji && !is_kana(&kana[end - 1]) {
                    break;
                }
                let count = paths[next + end].0;
                if count > 0 {
                    choice.0 += count;
                    choice.1 = end;
                    if choice.0 >= 2 {
                        choice.0 = 2;
                        break;
                    }
                }
            }
            paths[row * width + start] = choice;
        }
    }
    if paths[0].0 != 1 {
        return Vec::new();
    }
    let mut start = 0;
    runs.into_iter()
        .enumerate()
        .map(|(index, run)| {
            let end = paths[index * width + start].1;
            let annotated = matches!(run.script, Script::Kana | Script::Kanji);
            let span = LyricReadingSpan {
                text: run.text.to_owned(),
                romaji: if annotated {
                    syllables[start..end].join(" ")
                } else {
                    String::new()
                },
                kana: if annotated {
                    kana[start..end].concat()
                } else {
                    String::new()
                },
            };
            start = end;
            span
        })
        .collect()
}

fn is_kana(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| matches!(c, '\u{3041}'..='\u{309f}' | 'ー'))
}

fn kana_end(run: &Run<'_>, syllables: &[String], start: usize) -> Option<usize> {
    let mut remaining = run.kana.as_str();
    for (index, syllable) in syllables.iter().enumerate().skip(start) {
        // Romanized lyrics usually spell particles as they sound.
        if let Some(rest) = remaining.strip_prefix(syllable.as_str()) {
            remaining = rest;
        } else {
            remaining = match (syllable.as_str(), remaining.chars().next()) {
                ("わ", Some('は')) | ("え", Some('へ')) | ("お", Some('を')) => {
                    &remaining[3..]
                }
                _ => return None,
            };
        }
        if remaining.is_empty() {
            return Some(index + 1);
        }
    }
    None
}
