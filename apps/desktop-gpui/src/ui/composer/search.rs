//! The composer's trigger detection and menu ranking: `packages/shared/src/composerTrigger.ts`,
//! `searchRanking.ts`, `apps/web/src/providerSkillSearch.ts`,
//! `components/chat/composerSlashCommandSearch.ts` and `client-runtime/src/providerSkills.ts`.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TriggerKind {
    Path,
    PullRequest,
    SlashCommand,
    Skill,
}

/// A trigger token ending at the caret; `start..end` are byte offsets into the prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    pub kind: TriggerKind,
    pub query: String,
    pub start: usize,
    pub end: usize,
}

impl Trigger {
    /// `isSameTrigger`: one token, however its query has grown.
    pub fn same(&self, other: &Trigger) -> bool {
        self.kind == other.kind && self.start == other.start
    }
}

/// `\p{Sc}`, the currency symbols a `$skill` trigger may start with.
fn is_currency_symbol(c: char) -> bool {
    matches!(c,
        '$' | '\u{a2}'..='\u{a5}' | '\u{58f}' | '\u{60b}' | '\u{7fe}' | '\u{7ff}' | '\u{9f2}'
        | '\u{9f3}' | '\u{9fb}' | '\u{af1}' | '\u{bf9}' | '\u{e3f}' | '\u{17db}'
        | '\u{20a0}'..='\u{20c0}' | '\u{a838}' | '\u{fdfc}' | '\u{fe69}' | '\u{ff04}'
        | '\u{ffe0}' | '\u{ffe1}' | '\u{ffe5}' | '\u{ffe6}')
}

/// `isCurrencyAmountQuery`: `$5`, `$9.99` and `$10k.` are money, not skills.
fn is_currency_amount(query: &str) -> bool {
    let mut rest = query.strip_prefix('.').unwrap_or(query);
    if !rest.starts_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || ",._".contains(c));
    if let Some(after) = rest.strip_prefix(['k', 'K', 'm', 'M', 'b', 'B', 't', 'T']) {
        rest = after;
    } else if let Some(after) = rest.strip_prefix(['e', 'E'])
        && after.starts_with(|c: char| c.is_ascii_digit())
    {
        rest = after.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    rest.chars().all(|c| ".,;:!?)".contains(c))
}

/// `isPathWord`: a second slash or backslash makes the word a path, not a command.
fn is_path_word(text: &str, word_start: usize, cursor: usize) -> bool {
    let word_end = text[cursor..]
        .find(char::is_whitespace)
        .map_or(text.len(), |offset| cursor + offset);
    text[word_start + 1..word_end].contains(['/', '\\'])
}

/// `detectComposerPullRequestTrigger`: `#` at the token's start or after an opening bracket,
/// with a query that starts with a letter or digit. The range covers the `#` and query only.
fn pull_request_trigger(token: &str, cursor: usize) -> Option<Trigger> {
    use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};
    if token.starts_with(|c: char| c == '@' || is_currency_symbol(c)) {
        return None;
    }
    let hash = token.rfind('#')?;
    let opens = |c: char| c.general_category() == GeneralCategory::OpenPunctuation;
    if token[..hash].chars().next_back().is_some_and(|c| !opens(c)) {
        return None;
    }
    let query = &token[hash + 1..];
    let group = |c: char| c.general_category_group();
    let mut chars = query.chars();
    if let Some(first) = chars.next() {
        let starts = matches!(group(first), GeneralCategoryGroup::Letter | GeneralCategoryGroup::Number);
        let continues = |c: char| {
            c == '_'
                || c == '-'
                || matches!(
                    group(c),
                    GeneralCategoryGroup::Letter | GeneralCategoryGroup::Mark | GeneralCategoryGroup::Number
                )
        };
        if !starts || !chars.all(continues) {
            return None;
        }
    }
    Some(Trigger {
        kind: TriggerKind::PullRequest,
        query: query.to_owned(),
        start: cursor - query.len() - 1,
        end: cursor,
    })
}

/// `detectComposerTrigger` for `/`, `#`, `$` and `@`.
pub fn detect_trigger(text: &str, cursor: usize) -> Option<Trigger> {
    let mut cursor = cursor.min(text.len());
    while !text.is_char_boundary(cursor) {
        cursor -= 1;
    }
    let start = text[..cursor]
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(index, c)| index + c.len_utf8());
    let token = &text[start..cursor];
    let trigger = |kind, query: &str| {
        Some(Trigger {
            kind,
            query: query.to_owned(),
            start,
            end: cursor,
        })
    };
    let first = token.chars().next()?;
    if first == '/' {
        if is_path_word(text, start, cursor) {
            return None;
        }
        return trigger(TriggerKind::SlashCommand, &token[1..]);
    }
    if let Some(pull_request) = pull_request_trigger(token, cursor) {
        return Some(pull_request);
    }
    if is_currency_symbol(first) {
        let query = &token[first.len_utf8()..];
        if is_currency_amount(query) {
            return None;
        }
        return trigger(TriggerKind::Skill, query);
    }
    if first == '@' {
        return trigger(TriggerKind::Path, &token[1..]);
    }
    None
}

/// `extendReplacementRangeForTrailingSpace`: a replacement ending in a space swallows one that
/// already follows the range.
pub fn replacement_end(text: &str, end: usize, replacement: &str) -> usize {
    if replacement.ends_with(' ') && text.get(end..).is_some_and(|rest| rest.starts_with(' ')) {
        end + 1
    } else {
        end
    }
}

/// `isClearComposerCommand`.
pub fn is_clear_command(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("/clear")
}

/// `parseSideChatCommand`: the prompt after `/side` or `/btw`, trimmed.
pub fn parse_side_chat_command(text: &str) -> Option<String> {
    let text = text.trim();
    ["/side", "/btw"].iter().find_map(|command| {
        let head = text.get(..command.len())?;
        let rest = &text[command.len()..];
        (head.eq_ignore_ascii_case(command) && rest.chars().next().is_none_or(char::is_whitespace))
            .then(|| rest.trim().to_owned())
    })
}

fn char_index(value: &str, byte: usize) -> i64 {
    value[..byte].chars().count() as i64
}

/// `scoreSubsequenceMatch`: the query's characters in order, penalizing gaps and late starts.
fn subsequence_score(value: &str, query: &str) -> Option<i64> {
    let query: Vec<char> = query.chars().collect();
    if query.is_empty() {
        return Some(0);
    }
    let (mut next, mut first, mut previous, mut gaps) = (0, -1i64, -1i64, 0i64);
    let mut length = 0i64;
    for (index, c) in value.chars().enumerate() {
        length += 1;
        let index = index as i64;
        if next >= query.len() || c != query[next] {
            continue;
        }
        if first < 0 {
            first = index;
        }
        if previous >= 0 {
            gaps += index - previous - 1;
        }
        previous = index;
        next += 1;
    }
    if next < query.len() {
        return None;
    }
    let span = previous - first + 1 - query.len() as i64;
    let length_penalty = 64.min(length - query.len() as i64);
    Some(first * 2 + gaps * 3 + span + length_penalty)
}

/// The bases `scoreQueryMatch` adds per kind of match; absent kinds do not match.
#[derive(Clone, Copy, Default)]
struct Bases {
    exact: i64,
    prefix: Option<i64>,
    boundary: Option<i64>,
    includes: Option<i64>,
    fuzzy: Option<i64>,
}

const DEFAULT_BOUNDARIES: &[&str] = &[" ", "-", "_", "/"];
const NAME_BOUNDARIES: &[&str] = &["-", "_", "/"];

/// `scoreQueryMatch`; `value` and `query` are already trimmed and lowercased.
fn score_query(value: &str, query: &str, bases: Bases, boundaries: &[&str]) -> Option<i64> {
    if value.is_empty() || query.is_empty() {
        return None;
    }
    let penalty = 64.min((value.chars().count() as i64 - query.chars().count() as i64).max(0));
    if value == query {
        return Some(bases.exact);
    }
    if let Some(base) = bases.prefix
        && value.starts_with(query)
    {
        return Some(base + penalty);
    }
    if let Some(base) = bases.boundary
        && let Some(index) = boundaries
            .iter()
            .filter_map(|marker| {
                value
                    .find(&format!("{marker}{query}"))
                    .map(|at| char_index(value, at) + marker.chars().count() as i64)
            })
            .min()
    {
        return Some(base + index * 2 + penalty);
    }
    if let Some(base) = bases.includes
        && let Some(at) = value.find(query)
    {
        return Some(base + char_index(value, at) * 2 + penalty);
    }
    bases
        .fuzzy
        .and_then(|base| subsequence_score(value, query).map(|score| base + score))
}

/// `normalizeSearchQuery`: trimmed and lowercased, leading `strip` characters removed.
fn normalize_query(query: &str, strip: impl Fn(char) -> bool) -> String {
    query.trim().trim_start_matches(strip).to_lowercase()
}

/// `insertRankedSearchResult` without a limit: a stable sort by score, then tie-breaker.
fn ranked<T>(mut scored: Vec<(i64, String, T)>) -> Vec<T> {
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

/// `ServerProviderSkill`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skill {
    pub name: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub short_description: Option<String>,
    pub scope: Option<String>,
    pub path: String,
    pub enabled: bool,
    pub user_invocable: bool,
}

impl Skill {
    pub fn parse(value: &Value) -> Option<Self> {
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        Some(Self {
            name: text("name")?,
            display_name: text("displayName"),
            description: text("description"),
            short_description: text("shortDescription"),
            scope: text("scope"),
            path: text("path").unwrap_or_default(),
            enabled: value
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            user_invocable: value.get("userInvocable").and_then(Value::as_bool) != Some(false),
        })
    }

    /// `formatProviderSkillDisplayName`.
    pub fn label(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.name)
    }

    /// The `$` menu's description, falling back like `useComposerMenuItems`.
    pub fn menu_description(&self, fallback: &str) -> String {
        self.short_description
            .clone()
            .or_else(|| self.description.clone())
            .or_else(|| self.scope.as_ref().map(|scope| crate::i18n::t_with("{scope} skill", &[("scope", scope)])))
            .unwrap_or_else(|| fallback.to_owned())
    }

    /// `resolveProviderSkillSourceKind`, as the badge's label: (short, with " Skill").
    pub fn source(&self) -> (&'static str, &'static str) {
        let path = self.path.replace('\\', "/");
        if path.contains("/.codex/plugins/") || path.contains("/.agents/plugins/") {
            return ("App", "App Skill");
        }
        match self
            .scope
            .as_deref()
            .map(|s| s.trim().to_lowercase())
            .as_deref()
        {
            Some("repo" | "repository") => ("Repo", "Repo Skill"),
            Some("project" | "workspace" | "local") => ("Project", "Project Skill"),
            Some("user" | "personal") => ("Personal", "Personal Skill"),
            Some("system") => ("System", "System Skill"),
            _ => ("Provider", "Provider Skill"),
        }
    }
}

/// `isProviderSkillUserInvocable` then `dedupeProviderSkillsByName`.
pub fn invocable_skills(skills: &[Skill]) -> Vec<Skill> {
    let mut seen = std::collections::HashSet::new();
    skills
        .iter()
        .filter(|s| s.enabled && s.user_invocable)
        .filter(|s| seen.insert(s.name.trim().to_lowercase()))
        .cloned()
        .collect()
}

/// `scoreProviderSkill`; `query` is normalized.
fn score_skill(skill: &Skill, query: &str) -> Option<i64> {
    let lower = |value: Option<&str>| value.unwrap_or("").to_lowercase();
    let described = |base: i64| Bases {
        exact: base,
        prefix: Some(base + 2),
        boundary: Some(base + 4),
        includes: Some(base + 6),
        fuzzy: None,
    };
    [
        score_query(
            &skill.name.to_lowercase(),
            query,
            Bases {
                exact: 0,
                prefix: Some(2),
                boundary: Some(4),
                includes: Some(6),
                fuzzy: Some(100),
            },
            NAME_BOUNDARIES,
        ),
        score_query(
            &skill.label().to_lowercase(),
            query,
            Bases {
                exact: 1,
                prefix: Some(3),
                boundary: Some(5),
                includes: Some(7),
                fuzzy: Some(110),
            },
            DEFAULT_BOUNDARIES,
        ),
        score_query(
            &lower(skill.short_description.as_deref()),
            query,
            described(20),
            DEFAULT_BOUNDARIES,
        ),
        score_query(
            &lower(skill.description.as_deref()),
            query,
            described(30),
            DEFAULT_BOUNDARIES,
        ),
        score_query(
            &lower(skill.scope.as_deref()),
            query,
            Bases {
                exact: 40,
                prefix: Some(42),
                includes: Some(44),
                ..Bases::default()
            },
            DEFAULT_BOUNDARIES,
        ),
    ]
    .into_iter()
    .flatten()
    .min()
}

/// `searchProviderSkills` for the `$` menu.
pub fn search_skills(skills: &[Skill], query: &str) -> Vec<Skill> {
    let skills = invocable_skills(skills);
    let query = normalize_query(query, is_currency_symbol);
    if query.is_empty() {
        return skills;
    }
    ranked(
        skills
            .into_iter()
            .filter_map(|skill| {
                let score = score_skill(&skill, &query)?;
                let tie = format!("{}\u{0}{}", skill.label().to_lowercase(), skill.name);
                Some((score, tie, skill))
            })
            .collect(),
    )
}

/// T3's own slash commands (`ComposerSlashCommand`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    Model,
    Side,
    Btw,
    Clear,
}

impl Builtin {
    pub fn name(self) -> &'static str {
        match self {
            Builtin::Model => "model",
            Builtin::Side => "side",
            Builtin::Btw => "btw",
            Builtin::Clear => "clear",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SlashCommand {
    Builtin(Builtin),
    /// `ServerProviderSlashCommand`, by name.
    Provider(String),
    Skill(Skill),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SlashItem {
    pub command: SlashCommand,
    pub description: String,
}

/// `slashCommandItemsForPromptPosition`: provider commands, `/side`, `/btw` and `/clear` work only
/// at the start of the message.
pub fn slash_items_for_position(items: Vec<SlashItem>, at_prompt_start: bool) -> Vec<SlashItem> {
    if at_prompt_start {
        return items;
    }
    items
        .into_iter()
        .filter(|item| {
            matches!(
                item.command,
                SlashCommand::Skill(_) | SlashCommand::Builtin(Builtin::Model)
            )
        })
        .collect()
}

fn score_slash_item(item: &SlashItem, query: &str) -> Option<i64> {
    let name = match &item.command {
        SlashCommand::Skill(skill) => {
            if query == "skill" {
                return Some(0);
            }
            let skill_query = query.strip_prefix("skill:").unwrap_or(query);
            let score = if skill_query.is_empty() {
                Some(0)
            } else {
                score_skill(skill, skill_query)
            };
            return score.or_else(|| "skill".starts_with(query).then_some(i64::MAX));
        }
        SlashCommand::Builtin(builtin) => builtin.name().to_owned(),
        SlashCommand::Provider(name) => name.to_lowercase(),
    };
    [
        score_query(
            &name,
            query,
            Bases {
                exact: 0,
                prefix: Some(2),
                boundary: Some(4),
                includes: Some(6),
                fuzzy: Some(100),
            },
            NAME_BOUNDARIES,
        ),
        score_query(
            &item.description.to_lowercase(),
            query,
            Bases {
                exact: 20,
                prefix: Some(22),
                boundary: Some(24),
                includes: Some(26),
                fuzzy: None,
            },
            DEFAULT_BOUNDARIES,
        ),
    ]
    .into_iter()
    .flatten()
    .min()
}

/// `searchSlashCommandItems`.
pub fn search_slash_items(items: Vec<SlashItem>, query: &str) -> Vec<SlashItem> {
    let query = normalize_query(query, |c| c == '/');
    if query.is_empty() {
        return items;
    }
    ranked(
        items
            .into_iter()
            .filter_map(|item| {
                let score = score_slash_item(&item, &query)?;
                let tie = match &item.command {
                    SlashCommand::Builtin(builtin) => format!("0\u{0}{}", builtin.name()),
                    SlashCommand::Provider(name) => format!("1\u{0}{name}"),
                    SlashCommand::Skill(skill) => format!("2\u{0}{}", skill.name),
                };
                Some((score, tie, item))
            })
            .collect(),
    )
}

/// `getProviderSlashCommandsForSlashMenu`: provider commands a listed skill does not shadow.
pub fn provider_commands_beside_skills<'a>(
    commands: &'a [(String, String)],
    skills: &[Skill],
) -> impl Iterator<Item = &'a (String, String)> {
    let names: std::collections::HashSet<String> = skills
        .iter()
        .map(|s| s.name.trim().to_lowercase())
        .collect();
    commands
        .iter()
        .filter(move |(name, _)| !names.contains(&name.trim().to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(text: &str) -> Option<(TriggerKind, String, usize)> {
        detect_trigger(text, text.len()).map(|t| (t.kind, t.query, t.start))
    }

    #[test]
    fn detects_triggers_at_the_caret() {
        assert_eq!(
            kind("/"),
            Some((TriggerKind::SlashCommand, String::new(), 0))
        );
        assert_eq!(
            kind("hi /re"),
            Some((TriggerKind::SlashCommand, "re".into(), 3))
        );
        assert_eq!(
            kind("look at @src"),
            Some((TriggerKind::Path, "src".into(), 8))
        );
        assert_eq!(kind("$"), Some((TriggerKind::Skill, String::new(), 0)));
        assert_eq!(
            kind("use €deploy"),
            Some((TriggerKind::Skill, "deploy".into(), 4))
        );
        assert_eq!(kind("hello"), None);
        assert_eq!(kind("hello "), None);
        assert_eq!(kind("@src "), None);
    }

    fn pr(text: &str) -> Option<(String, usize, usize)> {
        detect_trigger(text, text.len())
            .filter(|t| t.kind == TriggerKind::PullRequest)
            .map(|t| (t.query, t.start, t.end))
    }

    #[test]
    fn detects_pull_request_triggers_after_unicode_spaces() {
        for space in ["\u{3000}", "\u{a0}"] {
            let prefix = format!("日本語{space}");
            let text = format!("{prefix}#123");
            assert_eq!(pr(&text), Some(("123".into(), prefix.len(), text.len())));
        }
    }

    #[test]
    fn keeps_brackets_outside_the_pull_request_range() {
        for (prefix, query, suffix) in [
            ("", "", ""),
            ("Compare ", "8737", ""),
            ("Compare (", "", ")"),
            ("Compare(", "fix-name", ")"),
            ("((", "fix_name", "))"),
            ("[", "8737", "]"),
            ("{", "8737", "}"),
            ("【", "修正", "】"),
        ] {
            let text = format!("{prefix}#{query}");
            let trigger = detect_trigger(&format!("{text}{suffix}"), text.len()).unwrap();
            assert_eq!(trigger.kind, TriggerKind::PullRequest, "{text}");
            assert_eq!(
                (trigger.query.as_str(), trigger.start, trigger.end),
                (query, prefix.len(), text.len())
            );
        }
    }

    #[test]
    fn pull_request_queries_keep_combining_marks() {
        assert_eq!(pr("#cafe\u{301}"), Some(("cafe\u{301}".into(), 0, 7)));
        let hindi = "#नमस्ते";
        assert_eq!(pr(hindi), Some(("नमस्ते".into(), 0, hindi.len())));
    }

    #[test]
    fn pull_requests_need_a_hash_at_a_word_start() {
        for text in [
            "# Heading",
            "#\u{301}",
            "issue#123",
            "https://example.com/#123",
            "(#123)",
            "[issue#123",
            "[#_fix",
            "]#123",
        ] {
            assert_eq!(detect_trigger(text, text.len()), None, "{text}");
        }
        assert_eq!(kind("Use @src/(#1"), Some((TriggerKind::Path, "src/(#1".into(), 4)));
        assert_eq!(kind("Use $review(#1"), Some((TriggerKind::Skill, "review(#1".into(), 4)));
    }

    #[test]
    fn paths_and_money_are_not_triggers() {
        assert_eq!(kind("/src/a.ts"), None);
        assert_eq!(detect_trigger("/src/a.ts", 2), None);
        assert_eq!(kind("costs $5"), None);
        assert_eq!(kind("about $9.99,"), None);
        assert_eq!(kind("($10k)"), None);
        assert!(kind("$10kx").is_some());
        assert_eq!(kind("$1e5"), None);
    }

    #[test]
    fn caret_inside_a_word_ends_the_token() {
        let trigger = detect_trigger("/model rest", 4).unwrap();
        assert_eq!(
            (trigger.query.as_str(), trigger.start, trigger.end),
            ("mod", 0, 4)
        );
        assert_eq!(detect_trigger("@é", 2).unwrap().query, "");
        assert_eq!(detect_trigger("@é", 3).unwrap().query, "é");
    }

    #[test]
    fn replacement_swallows_one_following_space() {
        assert_eq!(replacement_end("$a  b", 2, "$skill "), 3);
        assert_eq!(replacement_end("$a b", 2, ""), 2);
    }

    #[test]
    fn parses_whole_message_commands() {
        assert!(is_clear_command(" /CLEAR "));
        assert!(!is_clear_command("/clear now"));
        assert!(parse_side_chat_command("/side what is this").is_some());
        assert!(parse_side_chat_command("/btw").is_some());
        assert_eq!(
            parse_side_chat_command(" /Side  what is this \n").as_deref(),
            Some("what is this")
        );
        assert_eq!(parse_side_chat_command("/btw").as_deref(), Some(""));
        assert!(parse_side_chat_command("/sidebar").is_none());
    }

    fn builtins() -> Vec<SlashItem> {
        [
            (Builtin::Model, "Switch response model for this thread"),
            (Builtin::Side, "Ask a side question in a new side chat"),
            (Builtin::Btw, "Same as /side"),
            (
                Builtin::Clear,
                "Start a fresh session; earlier messages stay visible",
            ),
        ]
        .into_iter()
        .map(|(builtin, description)| SlashItem {
            command: SlashCommand::Builtin(builtin),
            description: description.into(),
        })
        .collect()
    }

    fn names(items: &[SlashItem]) -> Vec<String> {
        items
            .iter()
            .map(|item| match &item.command {
                SlashCommand::Builtin(b) => b.name().to_owned(),
                SlashCommand::Provider(name) => name.clone(),
                SlashCommand::Skill(skill) => format!("skill:{}", skill.name),
            })
            .collect()
    }

    #[test]
    fn slash_search_matches_the_web() {
        assert_eq!(names(&search_slash_items(builtins(), "")).len(), 4);
        assert_eq!(
            names(&search_slash_items(builtins(), "/re")),
            ["model", "clear"]
        );
        assert_eq!(names(&search_slash_items(builtins(), "cl")), ["clear"]);
        assert_eq!(names(&search_slash_items(builtins(), "mdl")), ["model"]);
    }

    #[test]
    fn slash_items_past_the_prompt_start_keep_model_and_skills() {
        let mut items = builtins();
        items.push(SlashItem {
            command: SlashCommand::Provider("compact".into()),
            description: String::new(),
        });
        assert_eq!(names(&slash_items_for_position(items, false)), ["model"]);
    }

    fn skill(name: &str, description: &str) -> Skill {
        Skill {
            name: name.into(),
            description: Some(description.into()),
            enabled: true,
            user_invocable: true,
            ..Skill::default()
        }
    }

    #[test]
    fn skill_search_ranks_names_before_descriptions() {
        let skills = vec![
            skill("review", "Look over a pull request"),
            skill("deploy", "Ship a review build"),
            Skill {
                enabled: false,
                ..skill("debug", "")
            },
            skill("Review", "duplicate"),
        ];
        let found: Vec<String> = search_skills(&skills, "$rev")
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(found, ["review", "deploy"]);
        assert_eq!(search_skills(&skills, "").len(), 2);
    }

    #[test]
    fn slash_menu_skills_answer_to_skill_prefix() {
        let items = vec![SlashItem {
            command: SlashCommand::Skill(skill("review", "x")),
            description: "x".into(),
        }];
        assert_eq!(search_slash_items(items.clone(), "skill").len(), 1);
        assert_eq!(search_slash_items(items.clone(), "skill:rev").len(), 1);
        assert_eq!(search_slash_items(items.clone(), "sk").len(), 1);
        assert!(search_slash_items(items, "zz").is_empty());
    }

    #[test]
    fn skill_sources_follow_scope_and_path() {
        let mut s = skill("a", "");
        s.scope = Some("user".into());
        assert_eq!(s.source().0, "Personal");
        s.path = "/home/me/.codex/plugins/x/SKILL.md".into();
        assert_eq!(s.source().1, "App Skill");
    }
}
