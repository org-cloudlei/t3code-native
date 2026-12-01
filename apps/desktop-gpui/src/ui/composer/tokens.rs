//! The prompt's chips, as `ComposerPromptEditorTiptap.tsx` keeps them: the prompt text stays the
//! message, and the references in it show as atomic chips. A prompt the composer sets (a draft
//! coming back, a paste) gets chips for every reference it holds; menu picks get a chip for what
//! they insert; typing never makes one. Skills and models chip only while the provider offers
//! them (`skillChipReplacements`).

use super::ComposerView;
use super::chip::{self, ChipIcon};
use crate::model::prompt::{self, Token, TokenKind};
use crate::state::Route;
use gpui_kit::component::input::{InlineTokenClickEvent, InputContent};
use gpui_kit::*;
use serde_json::Value;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// Which references a reconcile may turn into chips.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Derive {
    /// Only text the composer itself inserted (`remember`), so a redone pick gets its chip back.
    Inserted,
    /// Every reference in the prompt, as a draft set from outside is read.
    All,
    /// Skills and models, after the provider's catalog changed.
    Catalog,
}

impl ComposerView {
    /// The skills the selected provider offers users, by name and the label a chip shows
    /// (`composerSkillMeta`).
    pub(crate) fn skill_labels(&self, cx: &App) -> Vec<(String, String)> {
        self.provider_catalog(cx)
            .0
            .into_iter()
            .filter(|skill| skill.enabled && skill.user_invocable)
            .map(|skill| (skill.name.clone(), skill.label().to_owned()))
            .collect()
    }

    /// What a reference shows as, or `None` while it reads as text.
    fn chip_for(
        &self,
        kind: &TokenKind,
        skills: &[(String, String)],
        cx: &App,
    ) -> Option<(ChipIcon, String)> {
        match kind {
            // Mentioned macOS paths can be NFD; the chip composes its name.
            TokenKind::Mention { path } => Some((
                ChipIcon::File(path.clone()),
                crate::ui::text::nfc(path.rsplit(['/', '\\']).next().unwrap_or(path)).into_owned(),
            )),
            TokenKind::Skill { name } => skills
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, label)| (ChipIcon::Skill, label.clone())),
            TokenKind::Model { instance, model } => {
                let config = &self.stores.view_config(cx).read(cx).config;
                let provider = config.provider(instance)?;
                let option = provider.model(model)?;
                Some((
                    ChipIcon::Model(provider.driver.clone()),
                    crate::ui::model_picker::model_display_name(
                        &option.name,
                        option.sub_provider.as_deref(),
                    ),
                ))
            }
            TokenKind::Context {
                kind,
                context_id,
                label,
            } => {
                if kind == "thread"
                    && let Some(record) = self.thread_record(context_id)
                {
                    let shell = &self.stores.shell.read(cx).shell;
                    let thread_id = record.get("threadId").and_then(Value::as_str).unwrap_or("");
                    let thread = shell.thread(thread_id);
                    let title = thread
                        .map(|t| t.title.trim())
                        .filter(|t| !t.is_empty())
                        .or_else(|| record.get("title").and_then(Value::as_str))
                        .unwrap_or(label)
                        .to_owned();
                    let project = thread
                        .and_then(|t| shell.project(&t.project_id))
                        .map(|p| p.title.clone());
                    return Some((ChipIcon::Thread(project), title));
                }
                match (kind.as_str(), self.thread_record(context_id)) {
                    ("review-comment", Some(record)) => Some(review_chip(record)),
                    ("environment", Some(record)) => {
                        let (label, machine) = self.machine_chip(record, cx);
                        Some((ChipIcon::Machine(machine), label))
                    }
                    _ => Some((ChipIcon::Unresolved, label.clone())),
                }
            }
            TokenKind::Citation { href } => crate::ui::markdown::links::citation(href)
                .map(|citation| (ChipIcon::Citation, citation.label())),
        }
    }

    /// The environment this client serves, which thread records and citations name.
    pub(super) fn environment_id(&self, cx: &App) -> String {
        self.stores
            .config
            .read(cx)
            .config
            .raw
            .pointer("/environment/environmentId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }

    /// The thread records this draft attached (`composerThreadContexts`).
    pub(super) fn thread_record(&self, context_id: &str) -> Option<&Value> {
        self.thread_contexts
            .get(&self.route_key)?
            .iter()
            .find(|r| r.get("contextId").and_then(Value::as_str) == Some(context_id))
    }

    /// Text the composer is about to insert: its references get chips once it lands.
    pub(super) fn remember(&mut self, inserted: &str) {
        // A pasted or inserted reference may end the text, which the reader only accepts
        // before whitespace.
        let probe = format!("{inserted}\n");
        for token in prompt::inline_tokens(&probe) {
            self.remembered
                .insert(probe[token.start..token.end].to_owned(), token.kind);
        }
    }

    fn remembered_tokens(&self, text: &str) -> Vec<Token> {
        let mut found = Vec::new();
        for (source, kind) in &self.remembered {
            for (at, _) in text.match_indices(source.as_str()) {
                let starts = at == 0
                    || text[..at]
                        .chars()
                        .next_back()
                        .is_some_and(|c| prompt::js_space(c) || c == '!');
                // The reference must end where its text does: `$review` is not in `$reviewer`.
                let end = at + source.len();
                let next = text[end..].chars().next().map(String::from).unwrap_or_default();
                let whole = prompt::inline_tokens(&format!("{source}{next}\n"))
                    .first()
                    .is_some_and(|t| t.start == 0 && t.end == source.len());
                if starts && whole {
                    found.push(Token {
                        kind: kind.clone(),
                        start: at,
                        end: at + source.len(),
                    });
                }
            }
        }
        found.sort_by_key(|t| t.start);
        found
    }

    /// Brings the textarea's chips in line with its text: keeps or relabels the chips it has,
    /// drops skills and models the provider stopped offering, and adds what `derive` allows.
    pub(super) fn reconcile_tokens(&mut self, derive: Derive, cx: &mut Context<Self>) {
        let state = self.input.read(cx);
        let text = state.value();
        let existing = state.tokens().to_vec();
        let selection = state.selected_range();
        if existing.is_empty() && derive == Derive::Inserted && self.remembered.is_empty() {
            return;
        }
        let skills = self.skill_labels(cx);
        let mut wanted: Vec<(Token, ChipIcon, String)> = Vec::new();
        for span in &existing {
            let range = span.range();
            let source = &text[range.clone()];
            let Some(token) = prompt::inline_tokens(&format!("{source}\n"))
                .into_iter()
                .find(|t| t.start == 0 && t.end == source.len())
            else {
                continue;
            };
            let token = Token {
                start: range.start,
                end: range.end,
                ..token
            };
            if let Some((icon, label)) = self.chip_for(&token.kind, &skills, cx) {
                wanted.push((token, icon, label));
            }
        }
        let candidates = match derive {
            Derive::Inserted => self.remembered_tokens(&text),
            Derive::All => prompt::inline_tokens(&text),
            Derive::Catalog => prompt::inline_tokens(&text)
                .into_iter()
                .filter(|t| matches!(t.kind, TokenKind::Skill { .. } | TokenKind::Model { .. }))
                .collect(),
        };
        // A chip cannot cut through the caret or the selection.
        let splits = |t: &Token| {
            [selection.start, selection.end]
                .iter()
                .any(|at| t.start < *at && *at < t.end)
        };
        for token in candidates {
            if splits(&token)
                || wanted
                    .iter()
                    .any(|(w, ..)| token.start < w.end && token.end > w.start)
            {
                continue;
            }
            if let Some((icon, label)) = self.chip_for(&token.kind, &skills, cx) {
                wanted.push((token, icon, label));
            }
        }
        wanted.sort_by_key(|(t, ..)| t.start);
        let mut content = InputContent::new(text.clone());
        for (token, icon, label) in &wanted {
            let source = &text[token.start..token.end];
            let inline = chip::token(&token.kind, source, icon, label);
            if let Ok(next) = content.clone().with_token(token.start..token.end, inline) {
                content = next;
            }
        }
        if content.tokens() == existing.as_slice() {
            return;
        }
        self.input.update(cx, |state, cx| {
            let _ = state.set_tokens(content, cx);
        });
    }

    /// Sets the prompt with a chip for every reference it holds (`buildDocJson`).
    pub(super) fn set_prompt(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |state, cx| state.set_value(text, window, cx));
        // The history went with the old text.
        self.remembered.clear();
        self.reconcile_tokens(Derive::All, cx);
    }

    /// Skills and models the provider offers, and thread titles, as of the last reconcile.
    pub(super) fn chip_catalog(&self, cx: &App) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.skill_labels(cx).hash(&mut hasher);
        let config = &self.stores.view_config(cx).read(cx).config;
        for provider in &config.providers {
            provider.instance_id.hash(&mut hasher);
            for model in &provider.models {
                model.slug.hash(&mut hasher);
                model.name.hash(&mut hasher);
            }
        }
        for view in self.stores.environment_views(cx) {
            (view.label, view.machine).hash(&mut hasher);
        }
        if let Some(records) = self.thread_contexts.get(&self.route_key) {
            let shell = &self.stores.shell.read(cx).shell;
            for record in records {
                let id = record.get("threadId").and_then(Value::as_str).unwrap_or("");
                if let Some(thread) = shell.thread(id) {
                    thread.title.hash(&mut hasher);
                }
            }
        }
        hasher.finish()
    }

    /// After the stores changed: relabel chips and chip newly offered skills and models.
    pub(super) fn refresh_chips(&mut self, cx: &mut Context<Self>) {
        let state = self.input.read(cx);
        let text = state.value();
        if state.tokens().is_empty()
            && !text.contains(prompt::is_currency_symbol)
            && !text.contains("model:")
        {
            return;
        }
        let catalog = self.chip_catalog(cx);
        if catalog == self.chip_catalog_seen {
            return;
        }
        self.chip_catalog_seen = catalog;
        self.reconcile_tokens(Derive::Catalog, cx);
    }

    /// The caret sits against a chip, where no menu opens (`suppressTrigger`).
    pub(super) fn caret_at_chip(&self, cx: &App) -> bool {
        let state = self.input.read(cx);
        let cursor = state.cursor();
        state
            .tokens()
            .iter()
            .any(|span| span.range().start == cursor || span.range().end == cursor)
    }

    /// A thread chip opens its thread, a pull request its pull request, a citation its source
    /// or, from its pencil, its comment editor; skills, models and review comments toggle their
    /// popover; other chips only take the selection.
    pub(super) fn open_chip(
        &mut self,
        event: &InlineTokenClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(href) = chip::token_citation(event.token().id()) {
            self.open_citation_chip(href.to_owned(), event, window, cx);
            return;
        }
        if self.toggle_chip_popover(event, cx) {
            return;
        }
        let Some(context_id) = chip::token_context_id(event.token().id()) else {
            return;
        };
        if let Some(url) = self
            .thread_record(context_id)
            .and_then(|r| r.pointer("/pullRequest/url"))
            .and_then(Value::as_str)
            .map(str::to_owned)
        {
            let external = event.click().modifiers().secondary(cx);
            self.open_pull_request_chip(&url, external, cx);
            return;
        }
        let Some(thread_id) = self
            .thread_record(context_id)
            .and_then(|r| r.get("threadId").and_then(Value::as_str))
            .map(str::to_owned)
        else {
            return;
        };
        if self
            .stores
            .shell
            .read(cx)
            .shell
            .thread(&thread_id)
            .is_some()
        {
            self.stores.navigate(Route::Thread(thread_id), cx);
        }
    }

    /// `resolvePullRequestPreviewTarget`: the pull request a link names, read through the project
    /// here that holds its repository (the routed thread's own first).
    pub(super) fn pull_request_target(&self, url: &str, cx: &App) -> Option<crate::model::change_request::Reference> {
        use crate::model::change_request::{Reference, parse_change_request_url};
        let link = parse_change_request_url(url)?;
        let shell = &self.stores.shell.read(cx).shell;
        let own = match self.route(cx) {
            Route::Thread(id) => shell.thread(&id).map(|t| t.project_id.clone()),
            _ => self.draft_project(cx),
        };
        let env = self.stores.view_env(cx);
        let mut projects: Vec<_> = shell.projects.iter().filter(|p| p.environment_id == env).collect();
        projects.sort_by_key(|p| Some(&p.id) != own.as_ref());
        let project = projects.into_iter().find(|p| {
            p.repository_identity
                .as_ref()
                .and_then(super::pull_requests::repository_selector)
                .is_some_and(|r| r.eq_ignore_ascii_case(&link.repository))
        })?;
        Some(Reference {
            project_id: project.id.clone(),
            host: Some(link.host),
            repository: link.repository,
            number: link.number,
        })
    }

    /// `useOpenPrLink`: a pull request chip opens in the right panel when a project here holds
    /// its repository and links open in the app, else in the browser.
    fn open_pull_request_chip(&self, url: &str, external: bool, cx: &mut Context<Self>) {
        let prefs = &self.stores.prefs.read(cx).prefs;
        let in_app = crate::ui::settings::client_value(prefs, "pullRequestLinksOpenInApp")
            .as_bool()
            .unwrap_or(true);
        let target = self.pull_request_target(url, cx);
        let key = crate::ui::right_panel::panel_key(&self.stores, cx);
        match (target, key) {
            (Some(reference), Some(key)) if in_app && !external => {
                let url = url.to_owned();
                crate::ui::right_panel::update(&self.stores, &key, cx, |panel| {
                    panel.open_pull_request(&reference, Some(&url))
                });
            }
            _ => cx.open_url(url),
        }
    }

    /// The thread records still referenced by `text`, in the order they were attached.
    pub(super) fn referenced_thread_records(&self, text: &str) -> Vec<Value> {
        let ids = prompt::context_ids(text);
        self.thread_contexts
            .get(&self.route_key)
            .map(|records| {
                records
                    .iter()
                    .filter(|r| {
                        r.get("contextId")
                            .and_then(Value::as_str)
                            .is_some_and(|id| ids.iter().any(|i| i == id))
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// A review comment record's chip: a pull request summary as its state glyph and `#N`, any
/// other comment as its file and lines (`reviewCommentContextLabel`).
fn review_chip(record: &Value) -> (ChipIcon, String) {
    let text = |key| record.get(key).and_then(Value::as_str).unwrap_or_default();
    let legacy_number = text("filePath")
        .strip_prefix("PR #")
        .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    let summary = record.get("pullRequest").is_some_and(Value::is_object)
        || (text("sectionId").starts_with("pull-request:")
            && text("diff").trim().is_empty()
            && legacy_number.is_some());
    if summary {
        let state = match record.get("pullRequest") {
            Some(pr) if pr.is_object() => crate::model::change_request::state_key(
                pr.get("state").and_then(Value::as_str).unwrap_or_default(),
                pr.get("isDraft").and_then(Value::as_bool) == Some(true),
            ),
            _ => "unknown",
        };
        let number = record
            .pointer("/pullRequest/number")
            .and_then(Value::as_u64)
            .map(|n| n.to_string())
            .or(legacy_number.map(str::to_owned));
        if let Some(number) = number {
            return (ChipIcon::PullRequest(state.to_owned()), format!("#{number}"));
        }
    }
    let path = text("filePath");
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let prefix = text("sectionId")
        .strip_prefix("pull-request:")
        .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        .map(|n| format!("#{n} "))
        .unwrap_or_default();
    let icon = if summary { ChipIcon::PullRequest("unknown".into()) } else { ChipIcon::ReviewComment };
    (icon, format!("{prefix}{base} {}", diff_range_label(text("rangeLabel"))))
}

/// `diffRangeLabel` for `+12`, `+12 to +15` and `-3`: line numbers, the old side marked.
fn diff_range_label(range: &str) -> String {
    let Some(sign) = range.chars().next().filter(|c| matches!(c, '+' | '-')) else {
        return range.to_owned();
    };
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    let rest = &range[1..];
    let (start, end) = match rest.split_once(" to ") {
        Some((start, end)) => match end.strip_prefix(sign) {
            Some(end) if digits(start) && digits(end) => (start, Some(end)),
            _ => return range.to_owned(),
        },
        None if digits(rest) => (rest, None),
        None => return range.to_owned(),
    };
    let before = sign == '-';
    match (end, before) {
        (None, false) => format!("L{start}"),
        (None, true) => crate::i18n::t_ctx_with(
            "L{start} (before)",
            "line in the old version of a diff",
            &[("start", start)],
        ),
        (Some(end), false) => crate::i18n::t_ctx_with(
            "L{start} to L{end}",
            "line range in a diff",
            &[("start", start), ("end", end)],
        ),
        (Some(end), true) => crate::i18n::t_ctx_with(
            "L{start} to L{end} (before)",
            "line range in the old version of a diff",
            &[("start", start), ("end", end)],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{ChipIcon, diff_range_label, review_chip};
    use serde_json::json;

    #[test]
    fn review_chips_follow_the_web_labels() {
        let pr = json!({
            "kind": "review-comment", "sectionId": "pull-request:42", "filePath": "PR #42",
            "diff": "", "rangeLabel": "Fix it",
            "pullRequest": {"number": 42, "state": "open", "isDraft": true}
        });
        assert_eq!(review_chip(&pr), (ChipIcon::PullRequest("draft".into()), "#42".into()));
        let legacy = json!({"sectionId": "pull-request:9", "filePath": "PR #9", "diff": " ", "rangeLabel": "x"});
        assert_eq!(review_chip(&legacy), (ChipIcon::PullRequest("unknown".into()), "#9".into()));
        let comment = json!({"sectionId": "pull-request:9", "filePath": "src/a/b.rs", "diff": "@@", "rangeLabel": "+3 to +5"});
        assert_eq!(review_chip(&comment), (ChipIcon::ReviewComment, "#9 b.rs L3 to L5".into()));
        assert_eq!(diff_range_label("-7"), "L7 (before)");
        assert_eq!(diff_range_label("+7"), "L7");
        assert_eq!(diff_range_label("+7 to -9"), "+7 to -9");
        assert_eq!(diff_range_label("comment"), "comment");
    }
}
