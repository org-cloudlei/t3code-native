//! Find in thread: `packages/shared/src/threadSearch.ts`'s matching, the results of
//! `orchestration.searchThread` (`OrchestrationV2SearchThreadResult`) and the selection rules of
//! `apps/web/src/components/chat/threadFind.ts` and `useThreadFind.ts`.

use serde_json::{Value, json};
use std::ops::Range;
use std::rc::Rc;

/// `maxLength={200}` on the field, and the server's limit on `query`.
pub const MAX_QUERY: usize = 200;

/// A typed straight apostrophe finds a curly one, and a final sigma finds `σ`
/// (`foldThreadSearchCase`): lowercased char by char, keeping a char whose lowercase is longer.
fn fold_char(c: char) -> char {
    let lowered = if c == '\u{130}' {
        // Lowercasing İ adds a combining dot; the web drops it to keep offsets.
        'i'
    } else {
        let mut lower = c.to_lowercase();
        match (lower.next(), lower.next()) {
            (Some(one), None) => one,
            _ => c,
        }
    };
    match lowered {
        'ς' => 'σ',
        '\u{2018}' | '\u{2019}' => '\'',
        other => other,
    }
}

pub fn fold(text: &str) -> String {
    text.chars().map(fold_char).collect()
}

/// `findThreadSearchOccurrences`: the non-overlapping case-folded matches of `query` (already
/// [`fold`]ed) in `text`, as byte ranges of `text`.
pub fn occurrences(text: &str, folded_query: &str) -> Vec<Range<usize>> {
    if text.is_empty() || folded_query.is_empty() {
        return Vec::new();
    }
    let mut hay = String::with_capacity(text.len());
    // The original offset of each folded byte, only when folding changed a char's length.
    let mut map: Option<Vec<usize>> = None;
    for (offset, c) in text.char_indices() {
        let folded = fold_char(c);
        if map.is_none() && folded.len_utf8() != c.len_utf8() {
            map = Some((0..hay.len()).collect());
        }
        if let Some(map) = map.as_mut() {
            map.extend(std::iter::repeat_n(offset, folded.len_utf8()));
        }
        hay.push(folded);
    }
    if let Some(map) = map.as_mut() {
        map.push(text.len());
    }
    let original = |at: usize| map.as_ref().map_or(at, |map| map[at]);
    hay.match_indices(folded_query)
        .map(|(at, found)| original(at)..original(at + found.len()))
        .collect()
}

/// `stepThreadFindIndex`.
pub fn step_index(index: usize, total: usize, delta: i64) -> usize {
    if total == 0 {
        return 0;
    }
    let total = total as i64;
    let clamped = (index as i64).min(total - 1);
    (((clamped + delta) % total) + total) as usize % total as usize
}

/// `formatThreadFindCount`.
pub fn format_count(index: usize, total: usize) -> String {
    if total == 0 {
        "0/0".into()
    } else {
        format!("{}/{total}", index.min(total - 1) + 1)
    }
}

/// Where a search starts: a message (or plan) and the match within it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub entry_id: String,
    pub occurrence: usize,
}

/// `OrchestrationV2ThreadFindMatch`: the selected match, by its entry (a message id, or a plan's
/// item id) and its place among that entry's matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindMatch {
    pub entry_id: String,
    pub run_id: Option<String>,
    pub occurrence: usize,
}

/// One entry of the result's `navigation`: where its matches sit in the thread's count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavEntry {
    pub entry_id: String,
    pub run_id: Option<String>,
    pub start_index: usize,
    pub count: usize,
}

/// `OrchestrationV2SearchThreadResult`.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SearchResult {
    /// `false` on a progressive search's first frame, which knows one match and not the count.
    pub complete: bool,
    pub total: usize,
    pub active_index: usize,
    pub matched: Option<FindMatch>,
    /// Up to 17 entries around the selected one, which steps within them need no request for.
    pub navigation: Vec<NavEntry>,
}

fn run_id(value: &Value) -> Option<String> {
    value.get("runId").and_then(Value::as_str).map(str::to_owned)
}

impl SearchResult {
    pub fn parse(value: &Value) -> Option<Self> {
        let count = |key: &str| value.get(key).and_then(Value::as_u64).map(|n| n as usize);
        Some(Self {
            complete: value.get("complete").and_then(Value::as_bool) != Some(false),
            total: count("totalMatches")?,
            active_index: count("activeIndex").unwrap_or(0),
            matched: value.get("match").and_then(|m| {
                Some(FindMatch {
                    entry_id: m.get("entryId")?.as_str()?.to_owned(),
                    run_id: run_id(m),
                    occurrence: m.get("occurrence")?.as_u64()? as usize,
                })
            }),
            navigation: value
                .get("navigation")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|entry| {
                    Some(NavEntry {
                        entry_id: entry.get("entryId")?.as_str()?.to_owned(),
                        run_id: run_id(entry),
                        start_index: entry.get("startIndex")?.as_u64()? as usize,
                        count: entry.get("count")?.as_u64()? as usize,
                    })
                })
                .collect(),
        })
    }

    /// The navigation entry holding the thread's `index`th match.
    fn entry_at(&self, index: usize) -> Option<&NavEntry> {
        self.navigation
            .iter()
            .find(|entry| index >= entry.start_index && index < entry.start_index + entry.count)
    }
}

/// What a search asks for: `OrchestrationV2SearchThreadInput` less the thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub query: String,
    pub start: Option<Start>,
    pub offset: i64,
}

impl Target {
    pub fn payload(&self, thread_id: &str, dark: bool, skills: &[(String, String)]) -> Value {
        let mut payload = json!({
            "threadId": thread_id,
            "query": self.query,
            "theme": if dark { "dark" } else { "light" },
            "skills": skills
                .iter()
                .take(1_000)
                .map(|(name, label)| json!({"name": name, "displayName": label}))
                .collect::<Vec<_>>(),
        });
        if let Some(start) = &self.start {
            payload["start"] = json!({"entryId": start.entry_id, "occurrence": start.occurrence});
        }
        if self.offset != 0 {
            payload["offset"] = json!(self.offset);
        }
        payload
    }
}

/// `ThreadFindLocalSelection`: a step taken within the result's navigation, without a request.
#[derive(Clone, Debug)]
pub struct LocalSelection {
    pub base: Rc<SearchResult>,
    pub base_navigation_id: u64,
    pub active_index: usize,
    pub matched: FindMatch,
    pub navigation_id: u64,
}

/// `rebaseLocalSelection`: a local step survives a refreshed result for an older navigation, at
/// its match's new place in the count.
pub fn rebase(
    selection: Option<&LocalSelection>,
    data: Option<&Rc<SearchResult>>,
    navigation_id: u64,
) -> Option<LocalSelection> {
    let (selection, data) = (selection?, data?);
    if Rc::ptr_eq(&selection.base, data) && selection.base_navigation_id == navigation_id {
        return Some(selection.clone());
    }
    if navigation_id >= selection.navigation_id {
        return None;
    }
    let Some(entry) = data
        .navigation
        .iter()
        .find(|entry| entry.entry_id == selection.matched.entry_id)
        .filter(|entry| selection.matched.occurrence < entry.count)
    else {
        return Some(selection.clone());
    };
    Some(LocalSelection {
        active_index: entry.start_index + selection.matched.occurrence,
        ..selection.clone()
    })
}

/// A step: the local selection it lands on when the result's navigation covers it.
pub fn local_step(
    selection: Option<&LocalSelection>,
    data: &Rc<SearchResult>,
    data_navigation_id: u64,
    delta: i64,
    next_navigation_id: u64,
) -> Option<LocalSelection> {
    let index = selection.map_or(data.active_index, |s| s.active_index);
    let next = step_index(index, data.total, delta);
    let entry = data.entry_at(next)?;
    let current = selection.is_none_or(|selection| {
        Rc::ptr_eq(&selection.base, data)
            || data.navigation.iter().any(|entry| {
                entry.entry_id == selection.matched.entry_id
                    && selection.matched.occurrence < entry.count
            })
    });
    current.then(|| LocalSelection {
        base: data.clone(),
        base_navigation_id: data_navigation_id,
        active_index: next,
        matched: FindMatch {
            entry_id: entry.entry_id.clone(),
            run_id: entry.run_id.clone(),
            occurrence: next - entry.start_index,
        },
        navigation_id: next_navigation_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found<'a>(text: &'a str, query: &str) -> Vec<&'a str> {
        occurrences(text, &fold(query))
            .into_iter()
            .map(|range| &text[range])
            .collect()
    }

    #[test]
    fn matches_fold_case_and_do_not_overlap() {
        assert_eq!(found("Clamp clamp CLAMP", "clamp"), ["Clamp", "clamp", "CLAMP"]);
        assert_eq!(found("aaaa", "aa"), ["aa", "aa"]);
        assert_eq!(found("it’s", "it's"), ["it’s"]);
        assert_eq!(found("ΟΔΟΣ", "οδος"), ["ΟΔΟΣ"]);
        assert!(found("", "a").is_empty());
        assert!(found("abc", "").is_empty());
    }

    #[test]
    fn offsets_stay_on_the_source_when_folding_changes_a_length() {
        // `İ` (2 bytes) folds to `i` (1 byte); the match after it keeps its source bytes.
        let text = "İstanbul KELVIN İ";
        assert_eq!(found(text, "istanbul"), ["İstanbul"]);
        assert_eq!(found(text, "kelvin"), ["KELVIN"]);
        assert_eq!(found(text, "i"), ["İ", "I", "İ"]);
    }

    #[test]
    fn steps_wrap_and_counts_read_like_the_web() {
        assert_eq!(step_index(0, 16, -1), 15);
        assert_eq!(step_index(15, 16, 1), 0);
        assert_eq!(step_index(40, 16, 1), 0);
        assert_eq!(step_index(3, 0, 1), 0);
        assert_eq!(format_count(0, 16), "1/16");
        assert_eq!(format_count(30, 16), "16/16");
        assert_eq!(format_count(0, 0), "0/0");
    }

    fn result(active: usize) -> Rc<SearchResult> {
        Rc::new(
            SearchResult::parse(&json!({
                "snapshotSequence": 4,
                "totalMatches": 5,
                "activeIndex": active,
                "match": {"entryId": "m1", "runId": "r1", "occurrence": active},
                "navigation": [
                    {"entryId": "m1", "runId": "r1", "startIndex": 0, "count": 2},
                    {"entryId": "m2", "runId": null, "startIndex": 2, "count": 3},
                ],
            }))
            .unwrap(),
        )
    }

    #[test]
    fn parses_results_and_progressive_frames() {
        let data = result(1);
        assert!(data.complete);
        assert_eq!(data.total, 5);
        assert_eq!(data.navigation[1].run_id, None);
        let first = SearchResult::parse(&json!({
            "complete": false, "snapshotSequence": 1, "totalMatches": 1, "activeIndex": 0,
            "match": {"entryId": "m9", "runId": null, "occurrence": 0},
        }))
        .unwrap();
        assert!(!first.complete);
        assert!(first.navigation.is_empty());
    }

    #[test]
    fn steps_locally_within_the_navigation() {
        let data = result(1);
        let next = local_step(None, &data, 3, 1, 4).unwrap();
        assert_eq!(next.active_index, 2);
        assert_eq!(next.matched.entry_id, "m2");
        assert_eq!(next.matched.occurrence, 0);
        let back = local_step(Some(&next), &data, 3, -3, 5).unwrap();
        assert_eq!(back.active_index, 4);
        assert_eq!(back.matched.occurrence, 2);
    }

    #[test]
    fn a_refresh_keeps_a_local_step_at_its_new_place() {
        let data = result(0);
        let step = local_step(None, &data, 1, 3, 2).unwrap();
        assert_eq!(step.active_index, 3);
        // A live refresh for the older navigation finds one more match before `m2`.
        let refreshed = Rc::new(SearchResult {
            navigation: vec![
                NavEntry {
                    entry_id: "m1".into(),
                    run_id: None,
                    start_index: 0,
                    count: 3,
                },
                NavEntry {
                    entry_id: "m2".into(),
                    run_id: None,
                    start_index: 3,
                    count: 3,
                },
            ],
            total: 6,
            ..(*data).clone()
        });
        let rebased = rebase(Some(&step), Some(&refreshed), 1).unwrap();
        assert_eq!(rebased.active_index, 4);
        // A result answering this step or a later one replaces it.
        assert!(rebase(Some(&step), Some(&refreshed), 2).is_none());
    }

    #[test]
    fn payload_names_only_what_is_set() {
        let target = Target {
            query: "clamp".into(),
            start: Some(Start {
                entry_id: "m1".into(),
                occurrence: 2,
            }),
            offset: -1,
        };
        let payload = target.payload("t1", false, &[("review".into(), "Review".into())]);
        assert_eq!(payload["theme"], "light");
        assert_eq!(payload["start"]["occurrence"], 2);
        assert_eq!(payload["offset"], -1);
        assert_eq!(payload["skills"][0]["displayName"], "Review");
        let plain = Target {
            query: "clamp".into(),
            start: None,
            offset: 0,
        }
        .payload("t1", true, &[]);
        assert!(plain.get("start").is_none() && plain.get("offset").is_none());
    }
}
