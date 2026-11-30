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
            TokenKind::Mention { path } => Some((
                ChipIcon::File(path.clone()),
                path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned(),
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
                Some((ChipIcon::Unresolved, label.clone()))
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

    /// A thread chip opens its thread, a citation its source or, from its pencil, its comment
    /// editor; other chips only take the selection.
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
        let Some(context_id) = chip::token_context_id(event.token().id()) else {
            return;
        };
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
