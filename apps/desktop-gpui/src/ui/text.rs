//! Text as the web's `String.prototype.normalize` leaves it (ICU's normalizer, which `idna`
//! already builds), the pull request completions' search fold, and `projectMonogram`
//! (`packages/shared/src/projectMonogram.ts`).

use icu_normalizer::ComposingNormalizerBorrowed;
use std::borrow::Cow;
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};
use unicode_script::{Script, UnicodeScript};

/// `normalize("NFC")`.
pub fn nfc(text: &str) -> Cow<'_, str> {
    ComposingNormalizerBorrowed::new_nfc().normalize(text)
}

/// `normalize("NFKC")`.
pub fn nfkc(text: &str) -> Cow<'_, str> {
    ComposingNormalizerBorrowed::new_nfkc().normalize(text)
}

/// `foldPullRequestCompletionSearch`: case-folded into NFC so decomposed accents match
/// precomposed ones; final sigma lowercases apart from σ, so it is merged.
pub fn fold_completion_search(text: &str) -> String {
    nfc(&text.to_lowercase()).replace('ς', "σ")
}

fn group(c: char) -> GeneralCategoryGroup {
    c.general_category_group()
}

fn is_mark(c: char) -> bool {
    group(c) == GeneralCategoryGroup::Mark
}

/// `CONJUNCT` at `at`: a Brahmic virama (optionally before a zero-width joiner) or a Khmer coeng
/// and the consonant of its own script it joins; how many chars that is.
fn conjunct(chars: &[char], at: usize) -> Option<usize> {
    let in_ranges = |c: char, ranges: &[(u32, u32)]| ranges.iter().any(|(a, b)| (*a..=*b).contains(&(c as u32)));
    let (joiner, consonants): (bool, &[(u32, u32)]) = match *chars.get(at)? {
        '\u{094D}' => (true, &[(0x0915, 0x0939), (0x0958, 0x095F), (0x0978, 0x097F)]),
        '\u{09CD}' => (true, &[(0x0995, 0x09B9), (0x09DC, 0x09DF), (0x09F0, 0x09F1)]),
        '\u{0A4D}' => (true, &[(0x0A15, 0x0A39), (0x0A59, 0x0A5E)]),
        '\u{0ACD}' => (true, &[(0x0A95, 0x0AB9), (0x0AF9, 0x0AF9)]),
        '\u{0B4D}' => (true, &[(0x0B15, 0x0B39), (0x0B5C, 0x0B5F), (0x0B71, 0x0B71)]),
        '\u{0C4D}' => (true, &[(0x0C15, 0x0C39), (0x0C58, 0x0C5A), (0x0C5D, 0x0C5D)]),
        '\u{0CCD}' => (true, &[(0x0C95, 0x0CB9), (0x0CDD, 0x0CDE)]),
        '\u{17D2}' => (false, &[(0x1780, 0x17A2)]),
        _ => return None,
    };
    let mut next = at + 1;
    if joiner && chars.get(next) == Some(&'\u{200D}') {
        next += 1;
    }
    chars.get(next).filter(|c| in_ranges(**c, consonants)).map(|_| next + 1 - at)
}

/// `WORD`: a letter or number, then letters, numbers and marks, keeping a joiner after a
/// virama that starts a conjunct.
fn words(text: &str) -> Vec<Vec<char>> {
    let chars: Vec<char> = text.chars().collect();
    let word_char = |c: char| matches!(group(c), GeneralCategoryGroup::Letter | GeneralCategoryGroup::Number);
    let (mut out, mut at) = (Vec::new(), 0);
    while at < chars.len() {
        if !word_char(chars[at]) {
            at += 1;
            continue;
        }
        let start = at;
        at += 1;
        while at < chars.len() {
            if conjunct(&chars, at).is_some() && is_mark(chars[at]) && chars.get(at + 1) == Some(&'\u{200D}') {
                at += 2;
            } else if word_char(chars[at]) || is_mark(chars[at]) {
                at += 1;
            } else {
                break;
            }
        }
        out.push(chars[start..at].to_vec());
    }
    out
}

/// `GLYPH`: a non-mark, then the conjuncts and marks that join it.
fn glyphs(chars: &[char]) -> Vec<String> {
    let (mut out, mut at) = (Vec::new(), 0);
    while at < chars.len() {
        if is_mark(chars[at]) {
            at += 1;
            continue;
        }
        let start = at;
        at += 1;
        loop {
            if let Some(length) = conjunct(chars, at) {
                at += length;
            } else if at < chars.len() && is_mark(chars[at]) {
                at += 1;
            } else {
                break;
            }
        }
        out.push(chars[start..at].iter().collect());
    }
    out
}

/// One ideograph or syllable block already reads as a compact mark (`SINGLE_GLYPH_SCRIPT`).
fn single_glyph_script(glyph: &str) -> bool {
    glyph.chars().next().is_some_and(|c| {
        let scripts = c.script_extension();
        [Script::Han, Script::Hiragana, Script::Katakana, Script::Hangul]
            .into_iter()
            .any(|script| scripts.contains_script(script))
    })
}

/// `upperInitial`: some letters uppercase to several (ß → SS); one per slot.
fn upper_initial(glyph: &str) -> String {
    let upper: Vec<char> = glyph.to_uppercase().chars().collect();
    glyphs(&upper).into_iter().next().unwrap_or_else(|| glyph.to_owned())
}

/// `projectMonogram`.
pub fn project_monogram(name: &str) -> String {
    let normalized = nfkc(name);
    let words = words(normalized.trim());
    let Some(first_word) = words.first() else {
        return "PR".into();
    };
    let shapes = glyphs(first_word);
    let first = shapes.first().cloned().unwrap_or_else(|| "P".into());
    if single_glyph_script(&first) {
        return first;
    }
    // A lone Khmer stacked cluster already holds two consonants; repeating it would double it.
    if words.len() == 1 && shapes.len() == 1 && first.contains('\u{17D2}') {
        return first;
    }
    let numbered = |glyph: &&String| glyph.chars().any(|c| group(c) == GeneralCategoryGroup::Number);
    let second = shapes[1..]
        .iter()
        .find(numbered)
        .cloned()
        .or_else(|| {
            if words.len() > 1 {
                words.last().and_then(|w| glyphs(w).into_iter().next())
            } else {
                shapes.last().cloned()
            }
        })
        .unwrap_or_else(|| first.clone());
    format!("{}{}", upper_initial(&first), upper_initial(&second))
}

#[cfg(test)]
mod tests {
    use super::{fold_completion_search, nfc, project_monogram};

    #[test]
    fn monograms_use_two_letters_for_latin_names() {
        assert_eq!(project_monogram("Paseo"), "PO");
        assert_eq!(project_monogram("OpenLess"), "OS");
        assert_eq!(project_monogram("Auto Monogram"), "AM");
        assert_eq!(project_monogram("web2 app"), "W2");
        assert_eq!(project_monogram("Café Ünïcode"), "CÜ");
        assert_eq!(project_monogram("ß2"), "S2");
        assert_eq!(project_monogram("  "), "PR");
    }

    #[test]
    fn monograms_use_one_character_for_cjk_names() {
        for (name, mark) in [
            ("健康顾问", "健"),
            ("定时任务与编排", "定"),
            ("ひらがな", "ひ"),
            ("カタカナ", "カ"),
            ("건강 상담", "건"),
            ("〆切管理", "〆"),
            ("ー長", "ー"),
            ("か\u{309A}な", "か\u{309A}"),
        ] {
            assert_eq!(project_monogram(name), mark, "{name}");
        }
    }

    #[test]
    fn monograms_keep_marks_and_conjuncts_with_their_letters() {
        for (name, mark) in [
            ("v\u{0301}elo", "V\u{0301}O"),
            ("สวัสดี", "สดี"),
            ("ǰava", "J\u{030C}A"),
            ("क्षेत्र योजना", "क्षेयो"),
            ("क्\u{200D}षेत्र योजना", "क्\u{200D}षेयो"),
            ("वाक्X", "वाX"),
            ("वाक्\u{200D}API2", "वाA"),
            ("ক্ষমা", "ক্ষমা"),
            ("ਪ੍ਰੀਤ", "ਪ੍ਰੀਤ"),
            ("ક્ષમા", "ક્ષમા"),
            ("କ୍ଷମା", "କ୍ଷମା"),
            ("క్షమ", "క్షమ"),
            ("ಕ್ಷಮೆ", "ಕ್ಷಮೆ"),
            ("ক্\u{200D}ষমা দল", "ক্\u{200D}ষদ"),
            ("क्\u{200D}বাংলা দল", "क्দ"),
            ("ഓര്\u{200D}മ", "ഓമ"),
            ("ខ្មែរ", "ខ្មែរ"),
            ("ថ្មី", "ថ្មី"),
            ("ថ្មី ខ្មែរ", "ថ្មីខ្មែ"),
        ] {
            assert_eq!(project_monogram(name), mark, "{name}");
        }
    }

    #[test]
    fn monograms_normalize_width_and_keep_supplementary_ideographs() {
        assert_eq!(project_monogram("ｶﾞﾅ"), "ガ");
        assert_eq!(project_monogram("𠮷野家"), "𠮷");
    }

    #[test]
    fn completion_search_folds_case_composition_and_final_sigma() {
        assert_eq!(fold_completion_search("Cafe\u{0301}"), "café");
        assert_eq!(fold_completion_search("ΟΔΟΣ"), "οδοσ");
        assert_eq!(nfc("e\u{0301}"), "é");
    }
}
