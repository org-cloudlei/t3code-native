//! `DictionaryEditor` in `VoiceSettingsPanel.tsx`: terms to spell your way, each with up to
//! eight misspellings that map to it.

use crate::i18n::{t, t_with};
use crate::ui::settings::kit::jsx;
use crate::ui::settings::kit;
use crate::ui::widgets::{Typography, tip};
use crate::voice::speech::Word;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;

pub type Words = Rc<dyn Fn(&App) -> Vec<Word>>;
pub type OnChange = Rc<dyn Fn(Vec<Word>, &mut App)>;

fn normalize(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn spellings(words: &[Word]) -> HashSet<String> {
    words
        .iter()
        .flat_map(|w| std::iter::once(&w.term).chain(&w.aliases))
        .map(|s| s.to_lowercase())
        .collect()
}

/// The terms a draft adds: comma- or line-separated, new, at most 50 characters each.
pub fn new_terms(draft: &str, words: &[Word]) -> Vec<String> {
    let mut seen = spellings(words);
    draft
        .split([',', '\n'])
        .map(normalize)
        .filter(|term| !term.is_empty() && seen.insert(term.to_lowercase()))
        .collect()
}

pub fn can_add(terms: &[String], words: &[Word]) -> bool {
    !terms.is_empty() && terms.iter().all(|t| t.chars().count() <= 50) && words.len() + terms.len() <= 100
}

pub fn add_alias(words: &[Word], term: &str, alias: &str) -> Option<Vec<Word>> {
    let value = normalize(alias);
    if value.is_empty() || value.chars().count() > 50 || spellings(words).contains(&value.to_lowercase()) {
        return None;
    }
    Some(
        words
            .iter()
            .map(|entry| {
                if entry.term == term && entry.aliases.len() < 8 {
                    Word {
                        term: entry.term.clone(),
                        aliases: entry.aliases.iter().cloned().chain([value.clone()]).collect(),
                    }
                } else {
                    entry.clone()
                }
            })
            .collect(),
    )
}

pub struct Dictionary {
    id: &'static str,
    words: Words,
    on_change: OnChange,
    pub disabled: bool,
    draft: Entity<TextareaState>,
    alias: Entity<InputState>,
    alias_term: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Dictionary {
    pub fn localize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let words = t("Add words, separated by commas");
        self.draft.update(cx, |state, cx| state.set_placeholder(words, window, cx));
        super::super::kit::placeholder(&self.alias, t("Misspelling"), window, cx);
    }

    pub fn new(id: &'static str, words: Words, on_change: OnChange, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .submit_on_enter(true)
                .placeholder("Add words, separated by commas")
        });
        let alias = cx.new(|cx| InputState::new(window, cx).placeholder("Misspelling"));
        let subscriptions = vec![
            cx.subscribe_in(&draft, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => this.add_terms(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.subscribe_in(&alias, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.add_alias(window, cx),
                InputEvent::Blur => {
                    this.alias_term = None;
                    cx.notify();
                }
                _ => {}
            }),
        ];
        Self {
            id,
            words,
            on_change,
            disabled: false,
            draft,
            alias,
            alias_term: None,
            _subscriptions: subscriptions,
        }
    }

    fn add_terms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let words = (self.words)(cx);
        let draft = self.draft.read(cx).value().to_string();
        let terms = new_terms(&draft, &words);
        if self.disabled || !can_add(&terms, &words) {
            return;
        }
        let next = words
            .into_iter()
            .chain(terms.into_iter().map(|term| Word { term, aliases: Vec::new() }))
            .collect();
        (self.on_change)(next, cx);
        self.draft.update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    fn add_alias(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(term) = self.alias_term.clone() else { return };
        let value = self.alias.read(cx).value().to_string();
        let words = (self.words)(cx);
        if let Some(next) = add_alias(&words, &term, &value) {
            (self.on_change)(next, cx);
            self.alias_term = None;
            self.alias.update(cx, |state, cx| state.set_value("", window, cx));
        }
        cx.notify();
    }
}

impl Render for Dictionary {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let words = (self.words)(cx);
        let terms = new_terms(&self.draft.read(cx).value(), &words);
        let addable = !self.disabled && can_add(&terms, &words);
        let frame = div()
            .flex_1()
            .min_w_0()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.input)
            .bg(crate::ui::dialog::control_fill(cx))
            .shadow(crate::ui::dialog::control_shadow())
            .min_h(px(32.))
            .px(px(7.))
            .py(px(3.))
            .when(self.disabled, |d| d.opacity(0.64));
        let editor = crate::ui::widgets::input_focus_ring(frame, &self.draft.read(cx).focus_handle(cx), cx)
            .tw_sm()
            .child(Textarea::new(&self.draft).appearance(false).xsmall().tw_sm().w_full().readonly(self.disabled));
        let add = kit::outline_button(SharedString::from(format!("{}-add", self.id)), Some(Lucide::Plus), t("Add"), addable, cx)
            .h(px(32.))
            .px(px(11.))
            .when(addable, |b| b.on_click(cx.listener(|this, _, window, cx| this.add_terms(window, cx))));
        let view = cx.entity().downgrade();
        let entries = (!words.is_empty()).then(|| {
            h_flex()
                .mt(px(10.))
                .flex_wrap()
                .gap(px(6.))
                .children(words.iter().enumerate().map(|(index, word)| {
                    let term = word.term.clone();
                    let editing = self.alias_term.as_deref() == Some(term.as_str());
                    let full = word.aliases.len() >= 8;
                    let disabled = self.disabled;
                    let remove = {
                        let (view, term) = (view.clone(), term.clone());
                        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            let _ = view.update(cx, |this, cx| {
                                let next = (this.words)(cx).into_iter().filter(|w| w.term != term).collect();
                                (this.on_change)(next, cx);
                            });
                        }
                    };
                    let start_alias = {
                        let (view, term) = (view.clone(), term.clone());
                        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            let _ = view.update(cx, |this, cx| {
                                this.alias_term = Some(term.clone());
                                this.alias.update(cx, |state, cx| {
                                    state.set_value("", window, cx);
                                    state.focus(window, cx);
                                });
                                cx.notify();
                            });
                        }
                    };
                    h_flex()
                        .gap_1()
                        .py_0p5()
                        .pl_2()
                        .pr_0p5()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme.border.opacity(0.6))
                        .bg(theme.muted.opacity(0.3))
                        .tw_xs()
                        .child(div().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(term.clone()))
                        .when(!word.aliases.is_empty(), |d| {
                            d.child(div().text_color(theme.muted_foreground).child(format!("← {}", word.aliases.join(", "))))
                        })
                        .map(|d| {
                            if editing {
                                d.child(div().ml_auto().child(kit::input_field(&self.alias, 126., true, cx)))
                            } else {
                                let button = kit::ghost_button(SharedString::from(format!("{}-alias-{index}", self.id)), None, 14., jsx("Alias"), cx)
                                    .tooltip(tip(t_with("Add an alias for {term}", &[("term", &term)])))
                                    .ml_auto();
                                d.child(if disabled || full {
                                    button.opacity(0.64).into_any_element()
                                } else {
                                    button.on_click(start_alias).into_any_element()
                                })
                            }
                        })
                        .child({
                            let button = kit::ghost_icon_button(SharedString::from(format!("{}-remove-{index}", self.id)), Lucide::X, 24., 14., cx)
                                .tooltip(tip(t_with("Remove {term}", &[("term", &term)])));
                            if disabled {
                                button.opacity(0.64).into_any_element()
                            } else {
                                button.on_click(remove).into_any_element()
                            }
                        })
                }))
        });
        v_flex()
            .mt_3()
            .pb_2()
            .child(h_flex().items_start().gap_2().child(editor).child(add))
            .children(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::{add_alias, can_add, new_terms};
    use crate::voice::speech::Word;

    fn word(term: &str, aliases: &[&str]) -> Word {
        Word {
            term: term.into(),
            aliases: aliases.iter().map(|a| (*a).to_owned()).collect(),
        }
    }

    #[test]
    fn drafts_add_new_trimmed_terms_once() {
        let words = vec![word("Effect", &["a fact"])];
        assert_eq!(new_terms(" T3  Code, effect,\nPGlite , T3 code", &words), ["T3 Code", "PGlite"]);
        assert!(can_add(&["x".repeat(50)], &words));
        assert!(!can_add(&["x".repeat(51)], &words));
        assert!(!can_add(&[], &words));
    }

    #[test]
    fn aliases_are_unique_and_capped() {
        let words = vec![word("Effect", &["a fact"]), word("Zod", &[])];
        assert!(add_alias(&words, "Zod", "A FACT").is_none());
        assert_eq!(add_alias(&words, "Zod", " zed ").unwrap()[1], word("Zod", &["zed"]));
        let full = vec![word("T", &["a", "b", "c", "d", "e", "f", "g", "h"])];
        assert_eq!(add_alias(&full, "T", "i").unwrap(), full);
    }
}
