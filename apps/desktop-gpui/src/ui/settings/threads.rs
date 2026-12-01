//! The Threads page's "Snooze options" and "Thread title instructions" rows
//! (`SnoozePresetsSettings.tsx`, `ThreadTitleInstructionsSettings.tsx`). Both keep drafts of
//! their own, so they are views of their own.

use crate::i18n::intl::TimestampFormat;
use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use super::kit::{self, choice};
use super::maintenance::number_field;
use crate::model::snooze::{self, Day, MAX_MINUTES, MAX_PRESETS, Setting};
use crate::state::Stores;
use crate::ui::widgets::Typography;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::{TimeField, TimeFieldEvent, TimeFieldState};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

struct Rows {
    snooze: Entity<SnoozeRow>,
    title: Entity<TitleRow>,
}

impl Global for Rows {}

pub(super) fn init(window: &mut Window, cx: &mut App) {
    if cx.has_global::<Rows>() {
        return;
    }
    let snooze = cx.new(|cx| SnoozeRow::new(window, cx));
    let title = cx.new(|cx| TitleRow::new(window, cx));
    cx.set_global(Rows { snooze, title });
}

pub(super) fn snooze_row(cx: &App) -> AnyElement {
    cx.global::<Rows>().snooze.clone().into_any_element()
}

pub(super) fn title_row(cx: &App) -> AnyElement {
    cx.global::<Rows>().title.clone().into_any_element()
}

fn saved_presets(stores: &Stores, cx: &App) -> Vec<Setting> {
    snooze::settings_from(stores.config.read(cx).config.settings.get("snoozePresets"))
}

/// `ADD_CANDIDATES`: offered in order when adding, skipping any already listed.
fn next_candidate(presets: &[Setting]) -> Setting {
    let time = |h| chrono::NaiveTime::from_hms_opt(h, 0, 0).unwrap_or_default();
    let mut candidates = snooze::default_settings();
    candidates.extend([
        Setting::After { minutes: 30 },
        Setting::At {
            day: Day::Weekday(chrono::Weekday::Sat),
            time: time(9),
        },
        Setting::After { minutes: 24 * 60 },
    ]);
    let used: Vec<String> = presets.iter().map(|p| p.id()).collect();
    candidates
        .into_iter()
        .find(|c| !used.contains(&c.id()))
        .unwrap_or(Setting::After { minutes: 60 })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Unit {
    Minutes,
    Hours,
    Days,
}

impl Unit {
    fn minutes(self) -> i64 {
        match self {
            Unit::Minutes => 1,
            Unit::Hours => 60,
            Unit::Days => 24 * 60,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Unit::Minutes => "minutes",
            Unit::Hours => "hours",
            Unit::Days => "days",
        }
    }

    fn label(self, amount: i64) -> String {
        let source = match self {
            Unit::Minutes => "{count, plural, one {minute} other {minutes}}",
            Unit::Hours => "{count, plural, one {hour} other {hours}}",
            Unit::Days => "{count, plural, one {day} other {days}}",
        };
        t_with(source, &[("count", &amount.to_string())])
    }

    /// `splitMinutes`.
    fn of(minutes: i64) -> Unit {
        if minutes % (24 * 60) == 0 {
            Unit::Days
        } else if minutes % 60 == 0 {
            Unit::Hours
        } else {
            Unit::Minutes
        }
    }
}

/// One option's fields.
struct Draft {
    amount: Entity<InputState>,
    time: Entity<TimeFieldState>,
    unit: Unit,
    /// The other kind's last value, so a misclick on "When" can be undone.
    memory: (i64, chrono::NaiveTime),
}

pub struct SnoozeRow {
    stores: Stores,
    presets: Vec<Setting>,
    drafts: Vec<Draft>,
    written: Vec<Vec<Setting>>,
    _subscriptions: Vec<Subscription>,
}

fn clock(time: chrono::NaiveTime) -> jiff::civil::Time {
    use chrono::Timelike;
    jiff::civil::Time::new(time.hour() as i8, time.minute() as i8, 0, 0)
        .unwrap_or(jiff::civil::Time::midnight())
}

impl SnoozeRow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let subscriptions = vec![cx.observe_in(&stores.config, window, |this, _, window, cx| {
            let saved = saved_presets(&this.stores, cx);
            if saved == this.presets {
                this.written.clear();
                return;
            }
            // Echoes of our own writes keep the draft.
            if let Some(index) = this.written.iter().position(|w| *w == saved) {
                this.written.drain(..=index);
                return;
            }
            this.adopt(saved, window, cx);
        })];
        let mut row = Self {
            stores,
            presets: Vec::new(),
            drafts: Vec::new(),
            written: Vec::new(),
            _subscriptions: subscriptions,
        };
        let saved = saved_presets(&row.stores, cx);
        row.adopt(saved, window, cx);
        row
    }

    /// Takes `presets` as the rows, soonest first like the menu (`sortSnoozeRows`).
    fn adopt(&mut self, mut presets: Vec<Setting>, window: &mut Window, cx: &mut Context<Self>) {
        let now = chrono::Local::now();
        let wake = |p: &Setting| {
            snooze::resolve(*p, now, TimestampFormat::Locale)
                .map(|r| r.until)
                .unwrap_or_else(|| "~".into())
        };
        presets.sort_by_key(wake);
        let drafts: Vec<Draft> = presets.iter().map(|p| self.draft(*p, window, cx)).collect();
        self.drafts = drafts;
        self.presets = presets;
        cx.notify();
    }

    fn draft(&self, preset: Setting, window: &mut Window, cx: &mut Context<Self>) -> Draft {
        let (minutes, time) = match preset {
            Setting::After { minutes } => (
                minutes,
                chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap_or_default(),
            ),
            Setting::At { time, .. } => (60, time),
        };
        let unit = Unit::of(minutes);
        let amount = cx.new(|cx| {
            let mut state = InputState::new(window, cx).default_value((minutes / unit.minutes()).to_string());
            state.set_text_align(TextAlign::Center, cx);
            state
        });
        let time_state = cx.new(|cx| {
            let mut state = TimeFieldState::new(window, cx).hour_cycle(crate::ui::widgets::time_input_cycle());
            state.set_time(clock(time), window, cx);
            state
        });
        let key = amount.entity_id();
        cx.subscribe_in(&amount, window, move |this, state, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let text = state.read(cx).value().to_string();
                if let Some(index) = this.drafts.iter().position(|d| d.amount.entity_id() == key) {
                    this.commit_amount(index, &text, window, cx);
                }
            }
        })
        .detach();
        let time_key = time_state.entity_id();
        cx.subscribe(&time_state, move |this, state, _: &TimeFieldEvent, cx| {
            let Some(index) = this.drafts.iter().position(|d| d.time.entity_id() == time_key) else {
                return;
            };
            let time = state.read(cx).time();
            let Some(time) =
                chrono::NaiveTime::from_hms_opt(time.hour() as u32, time.minute() as u32, 0)
            else {
                return;
            };
            if let Setting::At { day, .. } = this.presets[index] {
                this.replace(index, Setting::At { day, time }, cx);
            }
        })
        .detach();
        Draft {
            amount,
            time: time_state,
            unit,
            memory: (minutes, time),
        }
    }

    fn save(&mut self, presets: Vec<Setting>, cx: &mut Context<Self>) {
        if presets == self.presets {
            return;
        }
        self.presets = presets.clone();
        self.written.push(presets.clone());
        let list: Vec<Value> = presets.into_iter().map(Setting::to_json).collect();
        super::patch(&self.stores, json!({ "snoozePresets": list }));
        cx.notify();
    }

    fn replace(&mut self, index: usize, next: Setting, cx: &mut Context<Self>) {
        let mut presets = self.presets.clone();
        presets[index] = next;
        self.save(presets, cx);
    }

    fn commit_amount(&mut self, index: usize, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Setting::After { minutes } = self.presets[index] else {
            return;
        };
        let unit = self.drafts[index].unit;
        let current = minutes / unit.minutes();
        let max = MAX_MINUTES / unit.minutes();
        let next = text
            .trim()
            .parse::<f64>()
            .map(|v| (v.round() as i64).clamp(1, max))
            .unwrap_or(current);
        self.drafts[index].amount.update(cx, |state, cx| {
            state.set_value(next.to_string(), window, cx)
        });
        if next != current {
            self.replace(index, Setting::After { minutes: next * unit.minutes() }, cx);
        }
    }

    fn step(&mut self, index: usize, delta: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Setting::After { minutes } = self.presets[index] else {
            return;
        };
        let unit = self.drafts[index].unit;
        let amount = minutes / unit.minutes() + delta;
        self.commit_amount(index, &amount.to_string(), window, cx);
    }

    /// `withWhen`.
    fn set_when(&mut self, index: usize, when: &str, window: &mut Window, cx: &mut Context<Self>) {
        let preset = self.presets[index];
        let (memory_minutes, memory_time) = self.drafts[index].memory;
        let next = if when == "after" {
            match preset {
                Setting::After { .. } => preset,
                Setting::At { .. } => Setting::After {
                    minutes: memory_minutes,
                },
            }
        } else {
            let Some(day) = Day::parse(when) else {
                return;
            };
            Setting::At {
                day,
                time: match preset {
                    Setting::At { time, .. } => time,
                    Setting::After { .. } => memory_time,
                },
            }
        };
        let draft = &mut self.drafts[index];
        match (preset, next) {
            (Setting::After { minutes }, Setting::At { time, .. }) => {
                draft.memory.0 = minutes;
                draft.time.update(cx, |state, cx| state.set_time(clock(time), window, cx));
            }
            (Setting::At { time, .. }, Setting::After { minutes }) => {
                draft.memory.1 = time;
                draft.unit = Unit::of(minutes);
                let amount = minutes / draft.unit.minutes();
                draft
                    .amount
                    .update(cx, |state, cx| state.set_value(amount.to_string(), window, cx));
            }
            _ => {}
        }
        self.replace(index, next, cx);
    }

    fn set_unit(&mut self, index: usize, unit: Unit, window: &mut Window, cx: &mut Context<Self>) {
        let Setting::After { minutes } = self.presets[index] else {
            return;
        };
        let draft = &mut self.drafts[index];
        let amount = minutes / draft.unit.minutes();
        draft.unit = unit;
        draft
            .amount
            .update(cx, |state, cx| state.set_value(amount.to_string(), window, cx));
        self.replace(
            index,
            Setting::After {
                minutes: (amount * unit.minutes()).min(MAX_MINUTES),
            },
            cx,
        );
    }

    fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        let mut presets = self.presets.clone();
        presets.remove(index);
        self.drafts.remove(index);
        self.save(presets, cx);
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.presets.len() >= MAX_PRESETS {
            return;
        }
        let candidate = next_candidate(&self.presets);
        let draft = self.draft(candidate, window, cx);
        self.drafts.push(draft);
        let mut presets = self.presets.clone();
        presets.push(candidate);
        self.save(presets, cx);
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut defaults = snooze::default_settings();
        let now = chrono::Local::now();
        defaults.sort_by_key(|p| {
            snooze::resolve(*p, now, TimestampFormat::Locale)
                .map(|r| r.until)
                .unwrap_or_else(|| "~".into())
        });
        let drafts: Vec<Draft> = defaults.iter().map(|p| self.draft(*p, window, cx)).collect();
        self.drafts = drafts;
        self.save(defaults, cx);
    }
}

/// Row order is display order only, so it does not make a list differ from the defaults.
fn same_presets(left: &[Setting], right: &[Setting]) -> bool {
    let ids = |list: &[Setting]| {
        let mut ids: Vec<String> = list.iter().map(|p| p.id()).collect();
        ids.sort();
        ids
    };
    ids(left) == ids(right)
}

impl Render for SnoozeRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let now = chrono::Local::now();
        let format = TimestampFormat::of(&self.stores.prefs.read(cx).prefs);
        let mut seen_ids = Vec::new();
        let mut seen_wakes = Vec::new();
        let when_choices: Vec<kit::Choice> =
            std::iter::once(choice("after", t_ctx("In", "snooze for a duration, as in: In 2 hours")))
                .chain(Day::ALL.iter().map(|day| choice(day.id(), day.label())))
                .collect();
        let rows: Vec<AnyElement> = self
            .presets
            .iter()
            .enumerate()
            .map(|(index, preset)| {
                let preview: AnyElement = match snooze::resolve(*preset, now, format) {
                    None => div().truncate().child(t("Passed for today")).into_any_element(),
                    Some(resolved) if seen_ids.contains(&preset.id()) => {
                        let _ = resolved;
                        div().truncate().child(t("Duplicate of an option above")).into_any_element()
                    }
                    Some(resolved) if seen_wakes.contains(&resolved.until) => div()
                        .truncate()
                        .child(t("Same time as an option above"))
                        .into_any_element(),
                    Some(resolved) => {
                        seen_ids.push(preset.id());
                        seen_wakes.push(resolved.until.clone());
                        h_flex()
                            .min_w_0()
                            .child(div().text_color(theme.foreground).child(resolved.label))
                            .child(div().pl_2().child(resolved.detail))
                            .into_any_element()
                    }
                };
                let draft = &self.drafts[index];
                let view = cx.entity().downgrade();
                let when = match preset {
                    Setting::After { .. } => "after",
                    Setting::At { day, .. } => day.id(),
                };
                let when_view = view.clone();
                let when_select = kit::select(
                    SharedString::from(format!("snooze-when-{index}")),
                    when_choices.clone(),
                    when,
                    move |value, window, cx| {
                        let _ = when_view.update(cx, |this, cx| this.set_when(index, &value, window, cx));
                    },
                )
                .width(128.);
                let fields: AnyElement = match preset {
                    Setting::After { minutes } => {
                        let amount = minutes / draft.unit.minutes();
                        let step_view = view.clone();
                        let unit_view = view.clone();
                        let units: Vec<kit::Choice> = [Unit::Minutes, Unit::Hours, Unit::Days]
                            .iter()
                            .map(|u| choice(u.id(), u.label(amount)))
                            .collect();
                        h_flex()
                            .gap_2()
                            .child(div().w(px(128.)).child(number_field(
                                "snooze-amount",
                                &draft.amount,
                                48.,
                                None,
                                move |delta, window, cx| {
                                    let _ = step_view
                                        .update(cx, |this, cx| this.step(index, delta, window, cx));
                                },
                                cx,
                            )))
                            .child(
                                kit::select(
                                    SharedString::from(format!("snooze-unit-{index}")),
                                    units,
                                    draft.unit.id(),
                                    move |value, window, cx| {
                                        let unit = match value.as_ref() {
                                            "minutes" => Unit::Minutes,
                                            "hours" => Unit::Hours,
                                            _ => Unit::Days,
                                        };
                                        let _ = unit_view
                                            .update(cx, |this, cx| this.set_unit(index, unit, window, cx));
                                    },
                                )
                                .width(112.),
                            )
                            .into_any_element()
                    }
                    Setting::At { .. } => h_flex()
                        .gap_2()
                        .child(div().tw_xs().text_color(theme.muted_foreground).child(t_ctx(
                            "at",
                            "before a time of day, as in: Monday at 09:00",
                        )))
                        .child(
                            div()
                                .w(px(128.))
                                .h(px(28.))
                                .flex()
                                .items_center()
                                .px(px(9.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(theme.input)
                                .bg(crate::ui::dialog::control_fill(cx))
                                .shadow(crate::ui::dialog::control_shadow())
                                .tw_sm()
                                .child(
                                    TimeField::new(
                                        SharedString::from(format!("snooze-time-{index}")),
                                        &draft.time,
                                    )
                                    .flex()
                                    .flex_1()
                                    .items_center(),
                                ),
                        )
                        .into_any_element(),
                };
                let remove_view = view.clone();
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(h_flex().min_w_0().flex_wrap().gap_2().child(when_select).child(fields))
                    .child(
                        h_flex()
                            .ml_auto()
                            .min_w_0()
                            .gap_2()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(preview)
                            .child(
                                kit::ghost_icon_button(
                                    SharedString::from(format!("snooze-remove-{index}")),
                                    Lucide::X,
                                    28.,
                                    16.,
                                    cx,
                                )
                                .tooltip(crate::ui::widgets::tip(t_with(
                                    "Remove snooze option {number}",
                                    &[("number", &crate::i18n::number(index + 1))],
                                )))
                                .on_click(move |_, _, cx| {
                                    let _ = remove_view.update(cx, |this, cx| this.remove(index, cx));
                                }),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        let menu = snooze::presets_from(&self.presets, now, format);
        let labels: Vec<&str> = menu
            .iter()
            .filter(|p| p.until != snooze::INDEFINITE)
            .map(|p| p.label.as_str())
            .collect();
        let menu_order: Vec<String> = menu
            .iter()
            .filter(|p| p.until != snooze::INDEFINITE)
            .map(|p| {
                if labels.iter().filter(|l| **l == p.label).count() > 1 {
                    format!("{} {}", p.label, p.detail)
                } else {
                    p.label.clone()
                }
            })
            .collect();
        let at_max = self.presets.len() >= MAX_PRESETS;
        let add = kit::ghost_button("snooze-add", Some(Lucide::Plus), 14., jsx("Add option"), cx)
            .h(px(28.))
            .when(at_max, |b| b.opacity(0.64))
            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx)));
        let changed = !same_presets(&self.presets, &snooze::default_settings());
        let reset = cx.entity().downgrade();
        kit::row("snooze-options", t("Snooze options"))
            .desc(t("Choices in every snooze menu, listed soonest first. Weekdays mean the next one after today."))
            .reset(changed, move |window, cx| {
                let _ = reset.update(cx, |this, cx| this.reset(window, cx));
            })
            .child(
                v_flex()
                    .gap(px(6.))
                    .pt_3()
                    .pb_2()
                    .children(rows)
                    .child(div().tw_xs().text_color(theme.muted_foreground).child(
                        if menu_order.is_empty() {
                            t("Menus offer only Custom…")
                        } else {
                            t_with("Menu now: {options}", &[("options", &menu_order.join(" · "))])
                        },
                    ))
                    .child(
                        h_flex()
                            .child(add)
                            .when(at_max, |d| {
                                d.child(
                                    div()
                                        .pl_2()
                                        .tw_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(crate::i18n::t_text(
                                            "Up to {1} options",
                                            &[&MAX_PRESETS.to_string()],
                                            None,
                                        )),
                                )
                            }),
                    ),
            )
    }
}

pub struct TitleRow {
    stores: Stores,
    input: Entity<TextareaState>,
    edited: bool,
    /// The locale the placeholder is in.
    locale: &'static str,
    _subscriptions: Vec<Subscription>,
}

fn saved_title(stores: &Stores, cx: &App) -> String {
    stores
        .config
        .read(cx)
        .config
        .settings
        .get("threadTitleInstructions")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

impl TitleRow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let initial = saved_title(&stores, cx);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 4)
                .placeholder("Keep titles to a few words. Lead with the main subject.")
                .default_value(initial)
        });
        let subscriptions = vec![
            cx.subscribe(&input, |this, state, event: &InputEvent, cx| match event {
                InputEvent::Change => this.edited = true,
                InputEvent::Blur => {
                    let value = state.read(cx).value().trim().to_owned();
                    if this.edited && value != saved_title(&this.stores, cx) {
                        super::patch(&this.stores, json!({"threadTitleInstructions": value}));
                    }
                    this.edited = false;
                }
                _ => {}
            }),
            cx.observe_in(&stores.config, window, |this, _, window, cx| {
                let saved = saved_title(&this.stores, cx);
                let focused = this.input.read(cx).focus_handle(cx).is_focused(window);
                if !focused && this.input.read(cx).value().as_ref() != saved {
                    this.input
                        .update(cx, |state, cx| state.set_value(saved, window, cx));
                    this.edited = false;
                }
                cx.notify();
            }),
        ];
        Self {
            stores,
            input,
            edited: false,
            locale: "en",
            _subscriptions: subscriptions,
        }
    }
}

impl Render for TitleRow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.locale != crate::i18n::locale() {
            self.locale = crate::i18n::locale();
            let placeholder = t("Keep titles to a few words. Lead with the main subject.");
            self.input.update(cx, |state, cx| state.set_placeholder(placeholder, window, cx));
        }
        let theme = cx.theme().clone();
        let saved = saved_title(&self.stores, cx);
        let reset = self.stores.clone();
        let frame = div()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.input)
            .bg(crate::ui::dialog::control_fill(cx))
            .shadow(crate::ui::dialog::control_shadow())
            // `px-[11px] py-[5px]`, less the 4px and 2px the xsmall editor keeps.
            .px(px(7.))
            .py(px(3.));
        kit::row("thread-title-instructions", t("Thread title instructions"))
            .desc(t("Appended to the prompt for new and regenerated thread titles."))
            .reset(!saved.is_empty(), move |_, _| {
                super::patch(&reset, json!({"threadTitleInstructions": ""}))
            })
            .child(
                div().mt_3().max_w(px(672.)).pb(px(14.)).child(
                    crate::ui::widgets::input_focus_ring(frame, &self.input.read(cx).focus_handle(cx), cx)
                        .tw_sm()
                        .child(Textarea::new(&self.input).appearance(false).xsmall().w_full()),
                ),
            )
    }
}
