//! Palette ranking from `packages/shared/src/paletteSearch.ts`, so the native palette orders
//! results as the web does. Text is folded one char per char, so ranges index `chars()`.
//! Accent folding covers Latin and Greek letters; the web's full NFKD fold has no std
//! equivalent.

use std::ops::Range;

const WHOLE_WORD: f64 = 1.;
const WHOLE_NAME: f64 = 1.5;
const MID_WORD: f64 = 0.3;
const TYPO: f64 = 0.45;
const JOINED_WORDS: f64 = 0.6;
const KEYWORD_QUALITY: f64 = 0.65;
const KEYWORD_QUERY_MIN_LENGTH: usize = 4;
const PICK_PREFIX_MIN_LENGTH: usize = 3;
const PICK_MAX_LENGTH: usize = 32;
const REFERENCE_PREFIX_MIN: usize = 8;
const USE_BOOST_LIMIT: f64 = 2.5;
const DAY_MS: f64 = 24. * 60. * 60. * 1000.;
const HALF_LIFE_MS: f64 = 14. * DAY_MS;
const PICK_WINDOW_MS: f64 = 21. * DAY_MS;
const FILLER_WORDS: [&str; 10] = [
    "a", "an", "and", "for", "in", "of", "on", "the", "to", "with",
];

/// `PALETTE_THREAD_LIMIT` and `PALETTE_SECONDARY_LIMIT`.
pub const THREAD_LIMIT: usize = 20;
pub const SECONDARY_LIMIT: usize = 3;

fn is_alnum(c: char) -> bool {
    c.is_alphanumeric()
}

/// `\p{So}`: emoji and other symbols start words too.
fn is_symbol(c: char) -> bool {
    !c.is_alphanumeric()
        && matches!(c as u32, 0xA9 | 0xAE | 0x2122 | 0x2190..=0x2BFF | 0x3030 | 0x303D | 0x1F000..=0x1FAFF)
}

fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

fn is_spaceless(c: char) -> bool {
    matches!(c as u32, 0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF)
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

fn is_apostrophe(c: char) -> bool {
    c == '\'' || c == '’'
}

fn continues_word(previous: char, c: char) -> bool {
    is_alnum(previous) || (is_mark(previous) && is_alnum(c) && !is_spaceless(c))
}

/// `isWordStart`: after a non-letter, at a camelCase or digit boundary, or at any CJK character.
fn is_word_start(
    before: Option<char>,
    previous: Option<char>,
    c: char,
    next: Option<char>,
) -> bool {
    let after_apostrophe = previous.is_some_and(is_apostrophe) && before.is_some_and(is_alnum);
    if !(is_alnum(c) || is_symbol(c)) || after_apostrophe {
        return false;
    }
    let Some(previous) = previous else {
        return true;
    };
    !continues_word(previous, c)
        || (previous.is_lowercase() && c.is_uppercase())
        || (previous.is_uppercase() && c.is_uppercase() && next.is_some_and(char::is_lowercase))
        || previous.is_numeric() != c.is_numeric()
        || is_cjk(c)
}

const ACCENTED: &str = "ÀÁÂÃÄÅàáâãäåÇçÈÉÊËèéêëÌÍÎÏìíîïÑñÒÓÔÕÖòóôõöÙÚÛÜùúûüÝýÿĀāĂăĄąĆćĈĉĊċČčĎďĒēĔĕĖėĘęĚěĜĝĞğĠġĢģĤĥĨĩĪīĬĭĮįİĴĵĶķĹĺĻļĽľŃńŅņŇňŌōŎŏŐőŔŕŖŗŘřŚśŜŝŞşŠšŢţŤťŨũŪūŬŭŮůŰűŲųŴŵŶŷŸŹźŻżŽžǍǎǏǐǑǒǓǔȘșȚțΆΈΉΊΌΎΏάέήίόύώϊϋΐΰ";
const UNACCENTED: &str = "AAAAAAaaaaaaCcEEEEeeeeIIIIiiiiNnOOOOOoooooUUUUuuuuYyyAaAaAaCcCcCcCcDdEeEeEeEeEeGgGgGgGgHhIiIiIiIiIJjKkLlLlLlNnNnNnOoOoOoRrRrRrSsSsSsSsTtTtUuUuUuUuUuUuWwYyYZzZzZzAaIiOoUuSsTtΑΕΗΙΟΥΩαεηιουωιυιυ";

fn strip_accent(c: char) -> char {
    ACCENTED
        .chars()
        .position(|a| a == c)
        .and_then(|i| UNACCENTED.chars().nth(i))
        .unwrap_or(c)
}

/// `foldCharacter`: one char for one char; a letter that folds to more stays as it is.
fn fold_char(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    match c {
        '‘' | '’' => return '\'',
        'ς' => return 'σ',
        _ => {}
    }
    let base = strip_accent(c);
    let mut lower = base.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(folded), None) => folded,
        _ => base,
    }
}

/// A text with its folded chars and where its words start.
#[derive(Clone, Debug, Default)]
pub struct Field {
    text: Vec<char>,
    starts: Vec<bool>,
}

impl Field {
    pub fn new(source: &str) -> Self {
        let chars: Vec<char> = source.chars().collect();
        let starts = (0..chars.len())
            .map(|i| {
                is_word_start(
                    i.checked_sub(2).map(|j| chars[j]),
                    i.checked_sub(1).map(|j| chars[j]),
                    chars[i],
                    chars.get(i + 1).copied(),
                )
            })
            .collect();
        Self {
            text: chars.into_iter().map(fold_char).collect(),
            starts,
        }
    }

    fn len(&self) -> usize {
        self.text.len()
    }

    fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    fn word_end(&self, index: usize) -> usize {
        let mut end = index + 1;
        while end < self.len() && !self.starts[end] && is_alnum(self.text[end]) {
            end += 1;
        }
        end
    }

    fn run_end(&self, from: usize) -> usize {
        let mut end = from;
        while end < self.len() && is_alnum(self.text[end]) {
            end += 1;
        }
        end
    }

    fn ends_word(&self, end: usize) -> bool {
        end >= self.len() || self.starts[end] || !is_alnum(self.text[end])
    }

    fn find(&self, needle: &[char], from: usize) -> Option<usize> {
        if needle.is_empty() || needle.len() > self.len() {
            return None;
        }
        (from..=self.len() - needle.len()).find(|&i| self.text[i..].starts_with(needle))
    }

    fn contains(&self, needle: &[char]) -> bool {
        self.find(needle, 0).is_some()
    }
}

fn is_quote_or_space(c: char) -> bool {
    matches!(c, '"' | '\'' | '`' | '“' | '”' | '‘' | '’') || c.is_whitespace()
}

fn is_double_quote(c: char) -> bool {
    matches!(c, '"' | '“' | '”')
}

fn unwrap_query(query: &str) -> &str {
    query.trim_matches(is_quote_or_space)
}

fn is_exact_query(query: &str) -> bool {
    let trimmed = query.trim();
    trimmed.chars().count() > 2
        && trimmed.starts_with(is_double_quote)
        && trimmed.ends_with(is_double_quote)
}

fn fold_words(text: &str) -> String {
    let folded: String = text
        .chars()
        .filter(|c| !is_mark(*c))
        .map(fold_char)
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `foldSearchQuery`: folded and whitespace-collapsed; an exact query keeps its quotes.
pub fn fold_query(query: &str) -> String {
    let words = fold_words(unwrap_query(query));
    if !words.is_empty() && is_exact_query(query) {
        format!("\"{words}\"")
    } else {
        words
    }
}

fn exact_phrase(normalized: &str) -> Option<&str> {
    (normalized.chars().count() > 2 && normalized.starts_with('"') && normalized.ends_with('"'))
        .then(|| &normalized[1..normalized.len() - 1])
}

/// `pickedQuery`: how a pick is stored and compared.
pub fn picked_query(query: &str) -> String {
    let words = fold_words(unwrap_query(query));
    words
        .chars()
        .take(PICK_MAX_LENGTH)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn chars(text: &str) -> Vec<char> {
    text.chars().collect()
}

fn within_one_edit(left: &[char], right: &[char], swap_only: bool) -> bool {
    if left.len().abs_diff(right.len()) > if swap_only { 0 } else { 1 } {
        return false;
    }
    let same = left.iter().zip(right).take_while(|(a, b)| a == b).count();
    let (rest_left, rest_right) = (&left[same..], &right[same..]);
    let swapped = rest_left.len() > 1
        && rest_right.len() > 1
        && rest_left[0] == rest_right[1]
        && rest_left[1] == rest_right[0]
        && rest_left[2..] == rest_right[2..];
    if swap_only {
        return swapped;
    }
    let tail = |s: &[char]| s.get(1..).unwrap_or(&[]).to_vec();
    swapped
        || rest_left == rest_right
        || tail(rest_left) == tail(rest_right)
        || tail(rest_left) == rest_right
        || rest_left == tail(rest_right)
}

#[derive(Clone, Debug)]
struct TokenMatch {
    score: f64,
    range: Range<usize>,
    letters: Option<Vec<Range<usize>>>,
}

/// `matchToken`: mid-word hits need four or more characters and `mid_word`; typos keep the
/// first letter (unless swapped) and never touch numbers.
fn match_token(
    field: &Field,
    token: &[char],
    typos: bool,
    primary: bool,
    mid_word: bool,
) -> Option<TokenMatch> {
    let first = *token.first()?;
    let own_boundary = !is_alnum(first) && !is_symbol(first);
    let mut best: Option<TokenMatch> = None;
    let mut at = field.find(token, 0);
    while let Some(index) = at {
        if field.starts[index] || own_boundary {
            let end = index + token.len();
            let score = if field.ends_word(end) {
                WHOLE_WORD
            } else {
                0.7 + 0.2 * token.len() as f64 / (field.run_end(end) - index) as f64
            };
            if best.as_ref().is_none_or(|b| score > b.score) {
                best = Some(TokenMatch {
                    score,
                    range: index..end,
                    letters: None,
                });
            }
            if score == WHOLE_WORD {
                return best;
            }
        } else if mid_word && token.len() >= 4 && best.is_none() {
            best = Some(TokenMatch {
                score: MID_WORD,
                range: index..index + token.len(),
                letters: None,
            });
        }
        at = field.find(token, index + 1);
    }
    if best.as_ref().is_none_or(|b| b.score <= MID_WORD)
        && primary
        && let Some(joined) = match_joined_words(field, token)
    {
        return Some(joined);
    }
    if best.as_ref().is_some_and(|b| b.score > MID_WORD) || !typos || token.len() < 3 {
        return best;
    }
    if token.iter().any(|c| c.is_alphabetic()) {
        for index in 0..field.len() {
            if !field.starts[index] {
                continue;
            }
            let first = field.text[index];
            let kept = first == token[0]
                || (token.len() > 3
                    && first == token[1]
                    && field.text.get(index + 1) == Some(&token[0]));
            if !kept {
                continue;
            }
            let word = &field.text[index..field.run_end(index + 1)];
            let short = token.len() <= 4;
            let lengths = if short {
                vec![token.len(), token.len() + 1]
            } else {
                vec![token.len(), token.len() - 1, token.len() + 1]
            };
            for length in lengths {
                if length <= word.len()
                    && within_one_edit(token, &word[..length], short && length == token.len())
                {
                    return Some(TokenMatch {
                        score: TYPO,
                        range: index..index + length,
                        letters: None,
                    });
                }
            }
        }
    }
    best
}

/// `matchJoinedWords`: whole words typed together ("vscode" for "VS Code").
fn match_joined_words(field: &Field, token: &[char]) -> Option<TokenMatch> {
    let first_start = field.starts.iter().position(|s| *s);
    for start in 0..field.len() {
        if field.text[start] != token[0] || !field.starts[start] {
            continue;
        }
        let mut runs: Vec<Range<usize>> = Vec::new();
        let mut at = start;
        let mut rest = token;
        while !rest.is_empty() && at < field.len() {
            let end = field.word_end(at);
            if rest.len() <= end - at && field.text[at..].starts_with(rest) {
                runs.push(at..at + rest.len());
                rest = &[];
            } else if rest.starts_with(&field.text[at..end]) {
                runs.push(at..end);
                rest = &rest[end - at..];
                at = end;
                while at < field.len() && !field.starts[at] {
                    at += 1;
                }
            } else {
                break;
            }
        }
        let Some(last) = runs.last().cloned() else {
            continue;
        };
        if !rest.is_empty() || runs.len() < 2 {
            continue;
        }
        if last.end == field.word_end(last.start)
            || last.len() >= 3
            || Some(start) == first_start
            || runs[..runs.len() - 1].iter().all(|r| r.len() >= 3)
        {
            return Some(TokenMatch {
                score: JOINED_WORDS,
                range: start..last.end,
                letters: Some(runs),
            });
        }
    }
    None
}

#[derive(Clone, Copy, Default)]
struct Weighted<'a> {
    field: Option<&'a Field>,
    weight: f64,
    whole_words: bool,
    keyword: bool,
    context: bool,
    mid_word: bool,
}

fn weighted(field: &Field, weight: f64) -> Weighted<'_> {
    Weighted {
        field: Some(field),
        weight,
        ..Default::default()
    }
}

#[derive(Clone, Debug)]
struct FieldsMatch {
    quality: f64,
    whole_words: bool,
    strong: bool,
    primary_ranges: Vec<Range<usize>>,
}

fn merge_ranges(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

fn find_whole_phrase(field: &Field, words: &[Vec<char>]) -> Option<Range<usize>> {
    let first = words.first()?;
    let own_boundary = !is_alnum(first[0]) && !is_symbol(first[0]);
    let mut at = field.find(first, 0);
    while let Some(start) = at {
        at = field.find(first, start + 1);
        if !field.starts[start] && !own_boundary {
            continue;
        }
        let mut end = Some(start + first.len());
        for word in &words[1..] {
            end = end.and_then(|end| {
                let mut next = end;
                while next < field.len() && field.text[next].is_whitespace() {
                    next += 1;
                }
                (next > end && field.text[next..].starts_with(word)).then(|| next + word.len())
            });
        }
        if let Some(end) = end.filter(|end| field.ends_word(*end)) {
            return Some(start..end);
        }
    }
    None
}

fn match_exact_phrase(phrase: &str, fields: &[Weighted]) -> Option<FieldsMatch> {
    let words: Vec<Vec<char>> = phrase
        .split(' ')
        .filter(|w| !w.is_empty())
        .map(chars)
        .collect();
    if words.is_empty() {
        return None;
    }
    let mut best: f64 = 0.;
    let mut primary_range = None;
    for (position, weighted) in fields.iter().enumerate() {
        let Some(field) = weighted.field.filter(|f| !f.is_empty()) else {
            continue;
        };
        let Some(range) = find_whole_phrase(field, &words) else {
            continue;
        };
        best = best.max(weighted.weight);
        if position == 0 {
            primary_range = Some(range);
        }
    }
    if best == 0. {
        return None;
    }
    let primary_len = fields[0].field.map_or(0, Field::len);
    let whole_name = primary_range
        .as_ref()
        .is_some_and(|r| r.start == 0 && r.end == primary_len);
    let bonus = if whole_name {
        WHOLE_NAME - WHOLE_WORD
    } else if primary_range.is_some() && words.len() > 1 {
        0.25
    } else {
        0.
    };
    Some(FieldsMatch {
        quality: best + bonus,
        whole_words: best >= WHOLE_WORD,
        strong: true,
        primary_ranges: primary_range.into_iter().collect(),
    })
}

/// `matchSearchFields`: every token must match some field; quality is the mean of each
/// token's best weighted match, plus a bonus when the first field holds the whole query.
fn match_search_fields(normalized: &str, fields: &[Weighted], typos: bool) -> Option<FieldsMatch> {
    if normalized.is_empty() {
        return None;
    }
    if let Some(phrase) = exact_phrase(normalized) {
        return match_exact_phrase(phrase, fields);
    }
    let primary = fields
        .first()
        .and_then(|f| f.field)
        .filter(|f| !f.is_empty());
    let tokens: Vec<&str> = normalized.split(' ').filter(|t| !t.is_empty()).collect();
    if tokens.is_empty() {
        return None;
    }
    let filler_optional = tokens.iter().any(|t| !FILLER_WORDS.contains(t));
    let mut ranges = Vec::new();
    let mut total = 0.;
    let mut counted = 0;
    let mut not_whole = false;
    let mut strong = true;
    for token in &tokens {
        let token_chars = chars(token);
        let mut best: f64 = 0.;
        let mut best_primary: Option<TokenMatch> = None;
        let mut at_word_start = false;
        for (index, weighted) in fields.iter().enumerate() {
            let Some(field) = weighted.field.filter(|f| !f.is_empty()) else {
                continue;
            };
            let is_primary = index == 0 && primary.is_some();
            if best >= weighted.weight && !is_primary && at_word_start {
                continue;
            }
            let Some(found) = match_token(
                field,
                &token_chars,
                typos && !weighted.keyword,
                is_primary,
                weighted.mid_word,
            ) else {
                continue;
            };
            let minimum = if weighted.whole_words {
                WHOLE_WORD
            } else if weighted.keyword {
                0.7
            } else {
                0.
            };
            if found.score < minimum {
                continue;
            }
            if found.score >= 0.7 && !weighted.context {
                at_word_start = true;
            }
            if found.score * weighted.weight > best {
                best = found.score * weighted.weight;
            }
            if is_primary {
                best_primary = Some(found);
            }
        }
        let filler = FILLER_WORDS.contains(token);
        if best == 0. {
            if filler_optional && filler {
                continue;
            }
            return None;
        }
        strong &= at_word_start;
        if let Some(found) = best_primary {
            match found.letters {
                Some(letters) => ranges.extend(letters),
                None => ranges.push(found.range),
            }
        }
        total += best;
        counted += 1;
        if filler {
            not_whole |= !filler_optional;
        } else {
            not_whole |= token_chars.len() < PICK_PREFIX_MIN_LENGTH || best < WHOLE_WORD;
        }
    }
    let mut quality = total / counted as f64;
    if let Some(primary) = primary {
        let query = chars(normalized);
        if primary.text == query {
            quality += WHOLE_NAME - WHOLE_WORD;
        } else if tokens.len() > 1 && primary.contains(&query) {
            quality += 0.25;
        }
    }
    Some(FieldsMatch {
        quality,
        whole_words: !not_whole,
        strong,
        primary_ranges: merge_ranges(ranges),
    })
}

/// What a result ranks by; `rankSearchGroups` reads these.
#[derive(Clone, Debug, Default)]
pub struct Match {
    pub score: f64,
    pub quality: f64,
    pub group_quality: Option<f64>,
    pub strong: bool,
    pub whole_words: Option<bool>,
    pub picked_at: Option<f64>,
    pub picked_exactly: bool,
    /// The title shows the match, so the row needs no hint.
    pub title_matched: bool,
}

/// `scoreSearchTerms`: the first term names the item; the rest are keywords that count less
/// and, for a short query, only as whole words.
pub fn score_terms(normalized: &str, terms: &[Field], typos: bool) -> Option<Match> {
    let words = exact_phrase(normalized).unwrap_or(normalized);
    let meaningful: Vec<&str> = words
        .split(' ')
        .filter(|t| !FILLER_WORDS.contains(t))
        .collect();
    let meaningful = meaningful.join(" ");
    let short = if meaningful.is_empty() {
        words
    } else {
        &meaningful
    }
    .chars()
    .count()
        < KEYWORD_QUERY_MIN_LENGTH;
    let fields: Vec<Weighted> = terms
        .iter()
        .enumerate()
        .map(|(index, field)| {
            if index == 0 {
                weighted(field, 1.)
            } else {
                Weighted {
                    field: Some(field),
                    weight: if short { 0.8 } else { 0.6 },
                    whole_words: short,
                    keyword: true,
                    ..Default::default()
                }
            }
        })
        .collect();
    let found = match_search_fields(normalized, &fields, typos)?;
    let title_matched = !found.primary_ranges.is_empty();
    Some(Match {
        score: found.quality,
        quality: found.quality,
        group_quality: (!title_matched).then(|| found.quality.min(KEYWORD_QUALITY)),
        strong: found.strong,
        whole_words: None,
        picked_at: None,
        picked_exactly: false,
        title_matched,
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pick {
    pub query: String,
    pub at: f64,
}

/// `OrchestrationV2ThreadOpens`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Opens {
    pub opened_at: f64,
    pub score: f64,
    pub picks: Vec<Pick>,
}

#[derive(Clone, Debug, Default)]
pub struct PullRequest {
    pub number: u64,
    pub title: Option<String>,
    pub references: Vec<String>,
}

/// `ThreadSearchSubject` with its fields folded once, so a keystroke only scans.
#[derive(Clone, Debug, Default)]
pub struct Subject {
    pub id: String,
    pub branch: Option<String>,
    pub project_title: Option<String>,
    pub environment_label: Option<String>,
    pub pull_requests: Vec<PullRequest>,
    pub activity_at: Option<f64>,
    pub opens: Option<Opens>,
    fields: Vec<(Field, f64, bool, bool)>,
}

/// The branch without the app's worktree prefix (`t3/`, `t3code/`, `t3-<hex8>`), which
/// nearly every thread shares.
fn searchable_branch(branch: &str) -> String {
    for prefix in ["t3/", "t3code/"] {
        if let Some(rest) = branch.strip_prefix(prefix)
            && rest.starts_with(|c: char| !c.is_whitespace())
        {
            return rest.to_owned();
        }
    }
    if let Some(rest) = branch.strip_prefix("t3-")
        && rest.len() == 8
        && rest
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return rest.to_owned();
    }
    branch.to_owned()
}

impl Subject {
    /// A thread of the one environment this client serves, so no environment label.
    pub fn new(
        id: &str,
        title: &str,
        branch: Option<&str>,
        project_title: Option<&str>,
        pull_requests: Vec<PullRequest>,
    ) -> Self {
        let branch = branch.filter(|b| !b.is_empty()).map(searchable_branch);
        let mut fields = vec![(Field::new(title), 1., false, true)];
        for pull_request in &pull_requests {
            fields.push((
                Field::new(&format!("#{}", pull_request.number)),
                1.,
                false,
                false,
            ));
            if let Some(title) = &pull_request.title {
                fields.push((Field::new(title), 0.5, false, false));
            }
        }
        if let Some(branch) = &branch {
            fields.push((Field::new(branch), 0.6, false, false));
        }
        if let Some(project) = project_title {
            fields.push((Field::new(project), 0.25, true, false));
        }
        Self {
            id: id.to_owned(),
            branch,
            project_title: project_title.map(str::to_owned),
            environment_label: None,
            pull_requests,
            activity_at: None,
            opens: None,
            fields,
        }
    }

    fn weighted(&self) -> Vec<Weighted<'_>> {
        self.fields
            .iter()
            .map(|(field, weight, context, mid_word)| Weighted {
                field: Some(field),
                weight: *weight,
                context: *context,
                mid_word: *mid_word,
                ..Default::default()
            })
            .collect()
    }

    /// `threadRecentUse`: the later of the last message and the last open.
    pub fn recent_use(&self) -> f64 {
        self.activity_at
            .unwrap_or(0.)
            .max(self.opens.as_ref().map_or(0., |o| o.opened_at))
    }
}

fn decay(age_ms: f64) -> f64 {
    2f64.powf(-age_ms.max(0.) / HALF_LIFE_MS)
}

/// `threadUsageBoost`: 1 for a stale, never-opened thread, up to 2.5 for one in daily use.
pub fn usage_boost(subject: &Subject, now: f64) -> f64 {
    let recency = subject.activity_at.map_or(0., |at| decay(now - at));
    let opens = subject
        .opens
        .as_ref()
        .map_or(0., |o| o.score * decay(now - o.opened_at));
    (1. + recency + 0.5 * (1. + opens).log2()).min(USE_BOOST_LIMIT)
}

fn active_pick<'a>(subject: &'a Subject, normalized: &str, now: f64) -> Option<&'a Pick> {
    let query = picked_query(normalized);
    let prefix = query.chars().count() >= PICK_PREFIX_MIN_LENGTH;
    let mut exact: Option<&Pick> = None;
    let mut latest: Option<&Pick> = None;
    for pick in subject.opens.iter().flat_map(|o| &o.picks) {
        if now - pick.at > PICK_WINDOW_MS {
            continue;
        }
        if pick.query == query && exact.is_none_or(|e| pick.at > e.at) {
            exact = Some(pick);
        }
        let matches = pick.query == query || (prefix && pick.query.starts_with(&query));
        if matches && latest.is_none_or(|l| pick.at > l.at) {
            latest = Some(pick);
        }
    }
    exact.or(latest)
}

/// `threadFieldQuery`: without a pull request prefix or the app's worktree prefix.
fn thread_field_query(normalized: &str) -> String {
    let phrase = exact_phrase(normalized);
    let mut stripped = phrase.unwrap_or(normalized).to_owned();
    for prefix in ["pull request", "pr", "pull"] {
        if let Some(rest) = stripped.strip_prefix(prefix) {
            let rest = rest.trim_start();
            if rest
                .trim_start_matches('#')
                .starts_with(|c: char| c.is_ascii_digit())
            {
                stripped = rest.to_owned();
                break;
            }
        }
    }
    if let Some(rest) = stripped.strip_prefix('#') {
        stripped = rest.trim_start().to_owned();
    }
    stripped = searchable_branch(&stripped)
        .split(' ')
        .map(|word| match word.strip_prefix("t3-") {
            Some(hex)
                if (1..=8).contains(&hex.len())
                    && hex
                        .chars()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) =>
            {
                hex
            }
            _ => word,
        })
        .collect::<Vec<_>>()
        .join(" ");
    if phrase.is_some() && !stripped.is_empty() {
        format!("\"{stripped}\"")
    } else {
        stripped
    }
}

fn match_reference(normalized: &str, subject: &Subject) -> bool {
    if normalized.chars().count() < REFERENCE_PREFIX_MIN {
        return false;
    }
    let anywhere = normalized.chars().any(|c| c.is_numeric());
    let not_cut = |text: &str, end: usize| !text[end..].starts_with(|c: char| c.is_ascii_digit());
    let matches = |reference: &str| {
        let folded = reference.to_lowercase();
        if !anywhere {
            return folded.starts_with(normalized);
        }
        folded
            .match_indices(normalized)
            .any(|(at, _)| not_cut(&folded, at + normalized.len()))
            || (normalized.starts_with(&folded) && not_cut(normalized, folded.len()))
    };
    matches(&subject.id)
        || subject
            .pull_requests
            .iter()
            .any(|pr| pr.references.iter().any(|r| matches(r)))
}

/// Why a thread matched when its title shows no match.
#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub label: &'static str,
    pub text: String,
    pub ranges: Vec<Range<usize>>,
}

fn holds(text: &str, query: &str, typos: bool) -> Option<Vec<Range<usize>>> {
    let field = Field::new(text);
    match_search_fields(query, &[weighted(&field, 1.)], typos).map(|m| m.primary_ranges)
}

/// `matchHint`: the first field that holds the whole query, else, past the words the project
/// or environment holds, the first that holds the rest.
fn match_hint(query: &str, subject: &Subject, typos: bool) -> Option<Hint> {
    let mut candidates: Vec<(&'static str, String)> = subject
        .pull_requests
        .iter()
        .map(|pr| {
            let text = match &pr.title {
                Some(title) => format!("#{} {title}", pr.number),
                None => format!("#{}", pr.number),
            };
            ("PR", text)
        })
        .collect();
    candidates.extend(subject.branch.clone().map(|b| ("Branch", b)));
    candidates.extend(subject.project_title.clone().map(|p| ("Project", p)));
    candidates.extend(
        subject
            .environment_label
            .clone()
            .map(|e| ("Environment", e)),
    );
    let hint_for = |query: &str| {
        candidates.iter().find_map(|(label, text)| {
            holds(text, query, typos).map(|ranges| Hint {
                label,
                text: text.clone(),
                ranges,
            })
        })
    };
    if let Some(whole) = hint_for(query) {
        return Some(whole);
    }
    let contexts: Vec<&String> = [&subject.project_title, &subject.environment_label]
        .into_iter()
        .flatten()
        .collect();
    let rest: Vec<&str> = query
        .split(' ')
        .filter(|token| {
            !contexts
                .iter()
                .any(|text| holds(text, token, typos).is_some())
        })
        .collect();
    let rest = rest.join(" ");
    if !rest.is_empty() && rest != query {
        hint_for(&rest)
    } else {
        None
    }
}

/// `scoreThreadSearch`: titles and pull request numbers count fully, pull request titles and
/// branches less, project and environment names least.
pub fn score_thread(normalized: &str, subject: &Subject, now: f64, typos: bool) -> Option<Match> {
    let field_query = thread_field_query(normalized);
    let fields = subject.weighted();
    let field_match = match_search_fields(&field_query, &fields, typos);
    let reference = field_match.is_none()
        && match_reference(exact_phrase(normalized).unwrap_or(normalized), subject);
    let found = field_match.or_else(|| {
        reference.then(|| FieldsMatch {
            quality: 0.6,
            whole_words: false,
            strong: true,
            primary_ranges: Vec::new(),
        })
    })?;
    let title_matched = !found.primary_ranges.is_empty();
    if !title_matched
        && !reference
        && field_query.contains(' ')
        && match_hint(&field_query, subject, typos).is_none()
    {
        return None;
    }
    let pick = active_pick(subject, normalized, now);
    Some(Match {
        score: found.quality * usage_boost(subject, now),
        quality: found.quality,
        group_quality: Some(found.quality.min(WHOLE_NAME - 0.01)),
        strong: found.strong,
        whole_words: Some(found.whole_words),
        picked_at: pick.map(|p| p.at),
        picked_exactly: pick.is_some_and(|p| p.query == picked_query(normalized)),
        title_matched,
    })
}

/// The hint a shown thread row carries when its title does not show the match.
pub fn thread_hint(normalized: &str, subject: &Subject, typos: bool) -> Option<Hint> {
    let field_query = thread_field_query(normalized);
    let fields = subject.weighted();
    if match_search_fields(&field_query, &fields, typos).is_none() {
        return match_reference(exact_phrase(normalized).unwrap_or(normalized), subject).then(
            || Hint {
                label: "ID or link",
                text: normalized.to_owned(),
                ranges: Vec::new(),
            },
        );
    }
    match_hint(&field_query, subject, typos)
}

fn match_class(quality: f64) -> u8 {
    if quality >= WHOLE_NAME {
        3
    } else if quality >= 0.7 {
        2
    } else if quality >= 0.4 {
        1
    } else {
        0
    }
}

/// A group's best match class, its given place, and its matched items.
type Ranked<G, T> = (u8, usize, G, Vec<(T, Match)>);

/// `rankSearchGroups`: groups by their best match class, keeping the given order on ties.
/// Typos are tried only when nothing matches at a word start.
pub fn rank_groups<G, T>(
    groups: Vec<(G, Vec<T>)>,
    score: impl Fn(&T, bool) -> Option<Match>,
) -> Vec<(G, Vec<(T, Match)>)> {
    let rank = |typos: bool| -> Vec<Vec<Option<Match>>> {
        groups
            .iter()
            .map(|(_, items)| items.iter().map(|item| score(item, typos)).collect())
            .collect()
    };
    let mut scores = rank(false);
    if !scores.iter().flatten().flatten().any(|m| m.strong) {
        scores = rank(true);
    }
    let word_match = |m: &Match| match_class(m.quality).min(2);
    let exact_pick = |m: &Match| {
        if m.picked_exactly {
            m.picked_at.unwrap_or(0.)
        } else {
            0.
        }
    };
    let whole = |m: &Match| u8::from(m.whole_words.unwrap_or(m.quality >= WHOLE_WORD));
    let mut ranked: Vec<Ranked<G, T>> = groups
        .into_iter()
        .zip(scores)
        .enumerate()
        .filter_map(|(order, ((group, items), scores))| {
            let mut matched: Vec<(T, Match)> = items
                .into_iter()
                .zip(scores)
                .filter_map(|(item, m)| m.map(|m| (item, m)))
                .collect();
            if matched.is_empty() {
                return None;
            }
            matched.sort_by(|(_, l), (_, r)| {
                word_match(r)
                    .cmp(&word_match(l))
                    .then(exact_pick(r).total_cmp(&exact_pick(l)))
                    .then(match_class(r.quality).cmp(&match_class(l.quality)))
                    .then(
                        r.picked_at
                            .unwrap_or(0.)
                            .total_cmp(&l.picked_at.unwrap_or(0.)),
                    )
                    .then(whole(r).cmp(&whole(l)))
                    .then(r.score.total_cmp(&l.score))
            });
            let best = matched
                .iter()
                .map(|(_, m)| match_class(m.group_quality.unwrap_or(m.quality)))
                .max()
                .unwrap_or(0);
            Some((best, order, group, matched))
        })
        .collect();
    ranked.sort_by(|l, r| r.0.cmp(&l.0).then(l.1.cmp(&r.1)));
    ranked
        .into_iter()
        .map(|(_, _, g, items)| (g, items))
        .collect()
}

/// Ranges of `text` holding a message search word of three or more letters, for snippets.
pub fn token_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let field = Field::new(text);
    let mut ranges = Vec::new();
    for token in fold_words(unwrap_query(query)).split(' ') {
        let token = chars(token);
        if token.len() < 3 {
            continue;
        }
        let needs_start = token.len() < 4 && is_alnum(token[0]);
        let mut at = field.find(&token, 0);
        while let Some(index) = at {
            if needs_start && !field.starts[index] {
                at = field.find(&token, index + 1);
                continue;
            }
            ranges.push(index..index + token.len());
            at = field.find(&token, index + token.len());
        }
    }
    merge_ranges(ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_792_713_600_000.;

    fn thread(title: &str) -> Subject {
        Subject {
            activity_at: Some(NOW - 30. * DAY_MS),
            ..Subject::new("id", title, None, None, Vec::new())
        }
    }

    fn with_activity(mut subject: Subject, at: f64, opens: f64) -> Subject {
        subject.activity_at = Some(at);
        if opens > 0. {
            subject.opens = Some(Opens {
                opened_at: at,
                score: opens,
                picks: Vec::new(),
            });
        }
        subject
    }

    fn titles(query: &str, threads: Vec<(&str, Subject)>) -> Vec<String> {
        let normalized = fold_query(query);
        rank_groups(vec![((), threads)], |(_, s), typos| {
            score_thread(&normalized, s, NOW, typos)
        })
        .into_iter()
        .flat_map(|(_, items)| items.into_iter().map(|((t, _), _)| t.to_owned()))
        .collect()
    }

    fn rank(query: &str, names: &[&str]) -> Vec<String> {
        titles(query, names.iter().map(|n| (*n, thread(n))).collect())
    }

    fn ranges(title: &str, query: &str) -> Vec<(usize, usize)> {
        let field = Field::new(title);
        match_search_fields(&fold_query(query), &[weighted(&field, 1.)], false)
            .map(|m| m.primary_ranges.iter().map(|r| (r.start, r.end)).collect())
            .unwrap_or_default()
    }

    fn spans(ranges: Vec<Range<usize>>) -> Vec<(usize, usize)> {
        ranges.into_iter().map(|r| (r.start, r.end)).collect()
    }

    #[test]
    fn whole_words_beat_prefixes_beat_mid_word() {
        assert_eq!(
            titles(
                "auth",
                vec![
                    (
                        "Fix oauth redirect",
                        with_activity(thread("Fix oauth redirect"), NOW, 0.)
                    ),
                    ("Authentication cleanup", thread("Authentication cleanup")),
                    (
                        "Share auth across worktrees",
                        thread("Share auth across worktrees")
                    ),
                ]
            ),
            [
                "Share auth across worktrees",
                "Authentication cleanup",
                "Fix oauth redirect"
            ]
        );
        assert_eq!(
            titles(
                "and",
                vec![
                    (
                        "Fix auth and sync",
                        with_activity(thread("Fix auth and sync"), NOW - 200. * DAY_MS, 0.)
                    ),
                    (
                        "Android build",
                        with_activity(thread("Android build"), NOW, 12.)
                    ),
                ]
            ),
            ["Android build", "Fix auth and sync"]
        );
    }

    #[test]
    fn word_starts_follow_case_kebab_and_digit_boundaries() {
        assert_eq!(ranges("useThreadSearch hook", "search"), [(9, 15)]);
        assert_eq!(ranges("fix/sidebar-perf", "perf"), [(12, 16)]);
        assert_eq!(ranges("Upgrade to pnpm12", "12"), [(15, 17)]);
        assert_eq!(ranges("Fix JSONSchema parsing", "sch"), [(8, 11)]);
        assert_eq!(ranges("Fix HTTPServer crash", "ser"), [(8, 11)]);
        assert_eq!(ranges("Rename index.ts", ".ts"), [(12, 15)]);
        assert!(score_thread("ci", &thread("Decision log"), NOW, false).is_none());
        assert_eq!(
            rank(".ts", &["Fix parser.tsx", "Rename index.ts"]),
            ["Rename index.ts", "Fix parser.tsx"]
        );
    }

    #[test]
    fn typos_are_forgiven_only_without_exact_matches() {
        let threads = ["Hosting alternatives to Railway", "Trim MCP model lists"];
        assert_eq!(
            rank("railwya", &threads),
            ["Hosting alternatives to Railway"]
        );
        assert_eq!(rank("trim mpc", &threads), ["Trim MCP model lists"]);
        assert_eq!(rank("ing", &["Nightly build fix"]), Vec::<String>::new());
        assert_eq!(
            rank("srv", &["Server restart", "Other"]),
            ["Server restart"]
        );
        assert_eq!(rank("cron", &["Config cleanup"]), Vec::<String>::new());
        assert_eq!(
            rank("fix the sidebar", &["Fix Sidebar Lag"]),
            ["Fix Sidebar Lag"]
        );
        assert_eq!(rank("the", &["Fix sidebar lag"]), Vec::<String>::new());
        assert_eq!(rank("don't", &["Don’t merge yet"]), ["Don’t merge yet"]);
        assert_eq!(
            rank("githbu", &["GitHub API usage", "Other"]),
            ["GitHub API usage"]
        );
        assert_eq!(
            rank("cmd enter", &["Fix Cmd+Enter", "Open links external"]),
            ["Fix Cmd+Enter"]
        );
    }

    #[test]
    fn joined_words_and_exact_phrases() {
        let threads = ["VS Code extension settings", "Fix UI bug in sidebar"];
        assert_eq!(rank("vscode", &threads), ["VS Code extension settings"]);
        assert_eq!(rank("fixuibug", &threads), ["Fix UI bug in sidebar"]);
        assert_eq!(
            rank("inth", &["Show skill names in thread overview"]),
            Vec::<String>::new()
        );
        assert_eq!(rank("t3co", &["T3 Code vs Gemini"]), ["T3 Code vs Gemini"]);
        assert_eq!(
            rank("\"sidebar lag\"", &["Fix sidebar lag"]),
            ["Fix sidebar lag"]
        );
        assert_eq!(
            rank("\"lag sidebar\"", &["Fix sidebar lag"]),
            Vec::<String>::new()
        );
        assert_eq!(rank("cafe\u{301}", &["Café menu"]), ["Café menu"]);
        assert_eq!(
            rank("pnpm12", &["Upgrade to pnpm 12", "Other"]),
            ["Upgrade to pnpm 12"]
        );
    }

    #[test]
    fn branches_projects_and_pull_requests_match_with_hints() {
        let subject = Subject::new(
            "thread-1",
            "Trim model lists",
            Some("t3/trim-mcp-models"),
            Some("t3code"),
            vec![PullRequest {
                number: 22889,
                title: Some("Smaller MCP payloads".into()),
                references: vec!["pingdotgg/t3code#22889".into()],
            }],
        );
        for query in [
            "#22889",
            "22889",
            "trim mcp",
            "payloads t3code",
            "models trim",
            "pr 22889",
        ] {
            assert!(
                score_thread(&fold_query(query), &subject, NOW, false).is_some(),
                "{query}"
            );
        }
        assert!(score_thread("trim lakebed", &subject, NOW, false).is_none());
        let hint = thread_hint(&fold_query("payloads"), &subject, false).unwrap();
        assert_eq!(hint.label, "PR");
        assert_eq!(hint.text, "#22889 Smaller MCP payloads");
    }

    #[test]
    fn picks_lift_a_thread_for_its_query() {
        let mut picked = thread("Goldbug notes");
        picked.opens = Some(Opens {
            opened_at: NOW - DAY_MS,
            score: 1.,
            picks: vec![Pick {
                query: "gold".into(),
                at: NOW - DAY_MS,
            }],
        });
        let other = with_activity(thread("Goldbug processes"), NOW, 0.);
        assert_eq!(
            titles(
                "gold",
                vec![("Goldbug processes", other), ("Goldbug notes", picked)]
            ),
            ["Goldbug notes", "Goldbug processes"]
        );
    }

    #[test]
    fn groups_rank_by_their_best_match_then_their_order() {
        let groups = vec![
            ("actions", vec!["Open settings", "New thread"]),
            ("threads", vec!["Settings sync rewrite", "Thread settings"]),
            ("projects", vec!["Settings app"]),
        ];
        let ranked = rank_groups(groups, |item, typos| {
            score_terms("settings", &[Field::new(item)], typos)
        });
        let names: Vec<(&str, Vec<&str>)> = ranked
            .into_iter()
            .map(|(g, items)| (g, items.into_iter().map(|(i, _)| i).collect()))
            .collect();
        assert_eq!(
            names,
            [
                ("actions", vec!["Open settings"]),
                ("threads", vec!["Settings sync rewrite", "Thread settings"]),
                ("projects", vec!["Settings app"]),
            ]
        );
    }

    #[test]
    fn keywords_need_word_starts_and_never_typos() {
        let terms = |names: &[&str]| names.iter().map(|n| Field::new(n)).collect::<Vec<_>>();
        assert!(score_terms("arch", &terms(&["Search project contents"]), false).is_none());
        assert!(score_terms("duckdb", &terms(&["Search engine", "duckduckgo"]), true).is_none());
        assert!(score_terms("rust", &terms(&["GitHub sharing", "trusted"]), false).is_none());
        assert!(
            score_terms(
                "the ci",
                &terms(&["Context window indicator", "circle"]),
                false
            )
            .is_none()
        );
        let keyword = score_terms("pr", &terms(&["Open pull requests", "pr"]), false).unwrap();
        assert_eq!(
            keyword.group_quality,
            Some(KEYWORD_QUALITY.min(keyword.quality))
        );
        assert!(!keyword.title_matched);
    }

    #[test]
    fn queries_fold_case_accents_quotes_and_space() {
        assert_eq!(fold_query("  Héllo   WORLD "), "hello world");
        assert_eq!(fold_query("\"Fix  Sidebar\""), "\"fix sidebar\"");
        assert_eq!(fold_query("#"), "#");
        assert_eq!(picked_query("  Upl "), "upl");
    }

    #[test]
    fn message_snippets_highlight_long_tokens() {
        assert_eq!(
            spans(token_ranges("Draft the sidebar fix", "sidebar")),
            [(10, 17)]
        );
        assert_eq!(spans(token_ranges("drafts and fts", "fts")), [(11, 14)]);
        assert!(token_ranges("Fix sidebar", "ab").is_empty());
    }
}
