//! Combines a Cyrillic and a Latin reading of the same image.
//!
//! A Cyrillic model reads Latin capitals as identical-looking Cyrillic letters
//! (`COPE` → `СОРЕ`), and a Latin model does the reverse. Letters that look the
//! same in both scripts therefore prove nothing; only the others do. Each line
//! is classified by those, and Latin lines and words are taken from the Latin
//! reading. Text made solely of look-alikes follows its surroundings.

use vs_core::geometry::{PhysicalPoint, PhysicalRect};
use vs_core::platform::{OcrLine, OcrResult, OcrWord};

/// Letters of one script needed to trust a word; one may be a misread.
const STRONG: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Script {
    Cyrillic,
    Latin,
    Unclear,
}

/// Unmistakable `(cyrillic, latin)` letters in `text`.
fn evidence(text: &str) -> (usize, usize) {
    let cyrillic = |c: char| {
        matches!(c, '\u{0400}'..='\u{052F}') && !"АВЕЗКМНОРСТУХІЈЅаеорстухіјѕ".contains(c)
    };
    let latin = |c: char| c.is_ascii_alphabetic() && !"ABCEHIKMOPSTXYaceijlopsxy".contains(c);
    (
        text.chars().filter(|c| cyrillic(*c)).count(),
        text.chars().filter(|c| latin(*c)).count(),
    )
}

fn word_script(text: &str) -> Script {
    let (cyr, lat) = evidence(text);
    if cyr >= STRONG && cyr > lat {
        Script::Cyrillic
    } else if lat >= STRONG && lat > cyr {
        Script::Latin
    } else {
        Script::Unclear
    }
}

fn line_script(line: &OcrLine) -> Script {
    let has = |s| line.text.split_whitespace().any(|w| word_script(w) == s);
    if has(Script::Cyrillic) {
        Script::Cyrillic
    } else if has(Script::Latin) {
        Script::Latin
    } else if evidence(&line.text).0 >= STRONG {
        // Short words such as «Да, нет»: evidence is spread over the line.
        Script::Cyrillic
    } else {
        Script::Unclear
    }
}

fn center(r: &PhysicalRect) -> PhysicalPoint {
    PhysicalPoint {
        x: r.x + (r.width / 2) as i32,
        y: r.y + (r.height / 2) as i32,
    }
}

/// Latin words lying inside `area`, left to right.
fn words_in(latin: &OcrResult, area: &PhysicalRect) -> Vec<OcrWord> {
    let mut found: Vec<OcrWord> = latin
        .lines
        .iter()
        .flat_map(|l| &l.words)
        .filter(|w| area.contains(center(&w.bbox)))
        .cloned()
        .collect();
    found.sort_by_key(|w| w.bbox.x);
    found
}

fn line_from(words: Vec<OcrWord>, fallback: &OcrLine) -> OcrLine {
    OcrLine {
        text: words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" "),
        bbox: words
            .iter()
            .map(|w| w.bbox)
            .reduce(|a, b| a.union(&b))
            .unwrap_or(fallback.bbox),
        words,
    }
}

/// `latin_first`: the user listed the Latin language before the Cyrillic one;
/// decides text that consists of look-alikes only.
pub(crate) fn merge(cyrillic: OcrResult, latin: OcrResult, latin_first: bool) -> OcrResult {
    let scripts: Vec<Script> = cyrillic.lines.iter().map(line_script).collect();
    let count = |s| scripts.iter().filter(|x| **x == s).count();
    let (cyr_lines, lat_lines) = (count(Script::Cyrillic), count(Script::Latin));
    if cyr_lines == 0 {
        let use_latin = !latin.lines.is_empty() && (lat_lines > 0 || latin_first);
        return if use_latin { latin } else { cyrillic };
    }

    let mut used_latin = false;
    let mut lines = Vec::with_capacity(cyrillic.lines.len());
    for (line, script) in cyrillic.lines.into_iter().zip(scripts) {
        let latin_line =
            script == Script::Latin || (script == Script::Unclear && lat_lines > cyr_lines);
        if latin_line {
            let words = words_in(&latin, &line.bbox);
            if words.is_empty() {
                lines.push(line);
            } else {
                used_latin = true;
                lines.push(line_from(words, &line));
            }
            continue;
        }
        let mut replaced = false;
        let mut words = Vec::with_capacity(line.words.len());
        for word in &line.words {
            let better = if word_script(&word.text) == Script::Latin {
                words_in(&latin, &word.bbox)
            } else {
                Vec::new()
            };
            if better.is_empty() {
                words.push(word.clone());
            } else {
                replaced = true;
                words.extend(better);
            }
        }
        if replaced {
            used_latin = true;
            lines.push(line_from(words, &line));
        } else {
            lines.push(line);
        }
    }
    let mut languages = cyrillic.languages;
    if used_latin {
        languages.extend(latin.languages);
    }
    OcrResult { lines, languages }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vs_core::platform::LanguageTag;

    /// Words are laid out on a 10 px per character grid, lines 20 px apart.
    fn read(tag: &str, lines: &[&str]) -> OcrResult {
        let lines = lines
            .iter()
            .enumerate()
            .map(|(row, text)| {
                let mut x = 0;
                let words: Vec<OcrWord> = text
                    .split(' ')
                    .map(|w| {
                        let width = w.chars().count() as u32 * 10;
                        let bbox = PhysicalRect::new(x, row as i32 * 20, width, 16);
                        x += width as i32 + 10;
                        OcrWord {
                            text: w.into(),
                            bbox,
                        }
                    })
                    .collect();
                let bbox = words
                    .iter()
                    .map(|w| w.bbox)
                    .reduce(|a, b| a.union(&b))
                    .unwrap();
                OcrLine {
                    text: (*text).into(),
                    bbox,
                    words,
                }
            })
            .collect();
        OcrResult {
            lines,
            languages: vec![LanguageTag(tag.into())],
        }
    }

    #[test]
    fn english_text_is_not_turned_into_cyrillic_lookalikes() {
        let ru = read(
            "ru",
            &["Invoice Но. 48213", "СОРЕ МАР САТСН", "security Сатега"],
        );
        let en = read(
            "en",
            &["Invoice No. 48213", "COPE MAP CATCH", "security Camera"],
        );
        let merged = merge(ru, en.clone(), false);
        assert_eq!(merged, en);
    }

    #[test]
    fn russian_text_keeps_the_cyrillic_reading() {
        let ru = read("ru", &["Привет мир", "СОН НОС", "Да нет"]);
        let en = read("en", &["Npnbet mnp", "COH HOC", "Aa HeT"]);
        assert_eq!(merge(ru.clone(), en, false), ru);
    }

    #[test]
    fn mixed_text_takes_each_word_and_line_from_its_own_model() {
        let ru = read("ru", &["Файл confg.json не найден", "Windcws Update"]);
        let en = read("en", &["dann config.jso He HaMAeH", "Windows Update"]);
        let merged = merge(ru, en, false);
        assert_eq!(merged.text(), "Файл config.jso не найден\nWindows Update");
        assert_eq!(merged.languages.len(), 2);
    }

    #[test]
    fn lookalikes_alone_follow_language_order() {
        let ru = read("ru", &["СОРЕ 2026"]);
        let en = read("en", &["COPE 2026"]);
        assert_eq!(merge(ru.clone(), en.clone(), false), ru);
        assert_eq!(merge(ru, en.clone(), true), en);
    }
}
