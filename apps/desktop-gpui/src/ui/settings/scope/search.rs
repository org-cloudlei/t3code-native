//! `ScopeMenu` past six options: the scope sentence's menu becomes a combobox
//! (`ComboboxPopup` with `ComboboxSearchInput`) that filters its options by what is typed, keeps
//! the first match highlighted, and picks with Enter or a click.

use crate::i18n::t_jsx;
use crate::ui::widgets::{Typography, lucide, project_badge};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{self, Input, InputEvent, InputState};
use gpui_kit::component::popover::PopoverState;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::rc::Rc;

/// `options.length > 6`: when a scope menu searches.
pub const SEARCH_AFTER: usize = 6;
/// `ComboboxPopup className="w-80"`.
const WIDTH: f32 = 320.;
/// `max-h-[min(var(--available-height),23rem)]`.
const MAX_HEIGHT: f32 = 368.;

#[derive(Clone)]
pub enum Glyph {
    None,
    Icon(Lucide),
    Project(String),
}

/// `ScopeOption`.
#[derive(Clone)]
pub struct Choice {
    pub value: String,
    pub label: String,
    pub secondary: String,
    pub glyph: Glyph,
    pub offline: bool,
    pub checked: bool,
}

/// `filteredItems`: the options whose label, secondary line or value holds the query.
pub fn filter<'a>(choices: &'a [Choice], query: &str) -> Vec<(usize, &'a Choice)> {
    let needle = query.trim().to_lowercase();
    choices
        .iter()
        .enumerate()
        .filter(|(_, choice)| {
            format!("{} {} {}", choice.label, choice.secondary, choice.value)
                .to_lowercase()
                .contains(&needle)
        })
        .collect()
}

type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

pub struct ScopeSearch {
    query: Entity<InputState>,
    choices: Rc<Vec<Choice>>,
    /// The highlighted row among the matches (`autoHighlight`).
    highlight: usize,
    pick: Option<Pick>,
    _subscription: Subscription,
}

impl ScopeSearch {
    fn new(placeholder: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        // Built while the popover draws; the field takes focus once that frame is done.
        let field = query.clone();
        window.defer(cx, move |window, cx| field.update(cx, |state, cx| state.focus(window, cx)));
        let subscription = cx.subscribe_in(&query, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                this.highlight = 0;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.pick_highlighted(window, cx),
            _ => {}
        });
        Self {
            query,
            choices: Rc::default(),
            highlight: 0,
            pick: None,
            _subscription: subscription,
        }
    }

    fn matches(&self, cx: &App) -> Vec<usize> {
        let query = self.query.read(cx).value().to_string();
        filter(&self.choices, &query).into_iter().map(|(index, _)| index).collect()
    }

    fn pick_highlighted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&index) = self.matches(cx).get(self.highlight) else { return };
        if let Some(pick) = self.pick.clone() {
            pick(index, window, cx);
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.matches(cx).len();
        if count == 0 {
            return;
        }
        self.highlight = (self.highlight as isize + by).rem_euclid(count as isize) as usize;
        cx.notify();
    }
}

/// The combobox inside a scope menu's popover: `choices` with `placeholder` in the search
/// field, `pick` called with the picked choice's index once the popover has closed.
pub fn render(
    id: &'static str,
    placeholder: String,
    choices: Rc<Vec<Choice>>,
    pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut Context<PopoverState>,
) -> AnyElement {
    let popover = cx.entity();
    let search = window.use_keyed_state(id, cx, |window, cx| ScopeSearch::new(placeholder, window, cx));
    let pick: Pick = Rc::new(move |index, window, cx| {
        popover.update(cx, |state, cx| state.dismiss(window, cx));
        pick(index, window, cx);
    });
    search.update(cx, |search, _| {
        search.choices = choices;
        search.pick = Some(pick);
    });
    search.into_any_element()
}

impl Render for ScopeSearch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let matches = self.matches(cx);
        self.highlight = self.highlight.min(matches.len().saturating_sub(1));
        let muted = theme.muted_foreground;
        let row_fill = theme.foreground.opacity(0.09);
        let checked_fill = theme.foreground.opacity(0.06);
        let rows = matches.iter().enumerate().map(|(row, &index)| {
            let choice = &self.choices[index];
            let highlighted = row == self.highlight;
            let glyph = match &choice.glyph {
                Glyph::None => None,
                Glyph::Icon(icon) => Some(lucide(*icon).size(px(14.)).flex_none().text_color(muted).into_any_element()),
                Glyph::Project(name) => Some(project_badge(name, 14., cx).into_any_element()),
            };
            h_flex()
                .id(("scope-search-option", index))
                .min_h(px(28.))
                .px_2()
                .py_1()
                .gap_2()
                .rounded(px(2.))
                .tw_sm()
                .text_color(theme.foreground)
                .cursor_pointer()
                .when(choice.checked, |d| d.bg(checked_fill))
                .when(highlighted, |d| d.bg(row_fill))
                .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                    if this.highlight != row {
                        this.highlight = row;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(pick) = this.pick.clone() {
                        pick(index, window, cx);
                    }
                }))
                .children(glyph)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(choice.label.clone()))
                        .when(!choice.secondary.is_empty(), |d| {
                            d.child(div().truncate().tw_xs().text_color(muted).child(choice.secondary.clone()))
                        }),
                )
                .when(choice.offline, |d| {
                    d.child(div().flex_none().tw_xs().text_color(muted).child(t_jsx("Offline")))
                })
                .when(choice.checked, |d| d.child(lucide(Lucide::Check).size(px(14.)).flex_none()))
                .into_any_element()
        });
        let empty = matches.is_empty();
        crate::ui::popup::surface(cx)
            .w(px(WIDTH))
            .max_h(px(MAX_HEIGHT))
            .overflow_hidden()
            .capture_action(cx.listener(|this, _: &input::MoveDown, _, cx| {
                cx.stop_propagation();
                this.step(1, cx);
            }))
            .capture_action(cx.listener(|this, _: &input::MoveUp, _, cx| {
                cx.stop_propagation();
                this.step(-1, cx);
            }))
            .child(
                div().flex_none().px_3().pt(px(10.)).child(
                    div()
                        .relative()
                        .border_b_1()
                        .border_color(theme.border.opacity(0.7))
                        .pb(px(6.))
                        .child(
                            lucide(Lucide::Search)
                                .absolute()
                                .top(px(6.))
                                .left_0()
                                .size(px(16.))
                                .text_color(muted.opacity(0.55)),
                        )
                        .child(
                            Input::new(&self.query)
                                .appearance(false)
                                .h(px(26.))
                                .pl(px(20.))
                                .pr_0()
                                .py_0()
                                .text_size(px(14.)),
                        ),
                ),
            )
            .when(empty, |d| {
                d.child(
                    div()
                        .p_2()
                        .text_center()
                        .tw_sm()
                        .text_color(muted)
                        .child(t_jsx("No matches found.")),
                )
            })
            .when(!empty, |d| {
                d.child(
                    v_flex()
                        .id("scope-search-list")
                        .min_h_0()
                        .flex_1()
                        .overflow_y_scroll()
                        .p_1()
                        .children(rows),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Choice, Glyph, filter};

    fn choice(value: &str, label: &str, secondary: &str) -> Choice {
        Choice {
            value: value.into(),
            label: label.into(),
            secondary: secondary.into(),
            glyph: Glyph::None,
            offline: false,
            checked: false,
        }
    }

    #[test]
    fn the_query_matches_label_secondary_line_and_value() {
        let choices = [choice("env-a", "Studio", "10.0.0.2:3773"), choice("env-b", "Laptop", "laptop.ts.net")];
        let found = |query: &str| filter(&choices, query).into_iter().map(|(i, _)| i).collect::<Vec<_>>();
        assert_eq!(found(""), [0, 1]);
        assert_eq!(found(" stud "), [0]);
        assert_eq!(found("TS.NET"), [1]);
        assert_eq!(found("env-b"), [1]);
        assert!(found("nothing").is_empty());
    }
}
