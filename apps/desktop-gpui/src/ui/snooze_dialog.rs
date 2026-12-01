//! "Custom snooze" (`apps/web/src/components/CustomSnoozeDialog.tsx`): a date and time, or a
//! duration, for one thread's snooze.

use super::dialog::{self, Variant};
use super::popup;
use super::widgets::{Typography, lucide};
use crate::i18n::intl::{self, DateStyle};
use crate::i18n::t;
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::model::snooze::{self, CustomSnooze, Unit};
use crate::theme;
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveTime, Timelike};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::{TimeField, TimeFieldEvent, TimeFieldState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

pub enum SnoozeDialogEvent {
    Close,
    /// "Edit snooze options": Settings, where the presets live.
    EditOptions,
}

/// What picking a time does: the sidebar snoozes the threads it asked for and moves on.
pub type SnoozePick = std::rc::Rc<dyn Fn(String, &mut App)>;

pub struct SnoozeDialog {
    pick: SnoozePick,
    focus: FocusHandle,
    duration: bool,
    date: NaiveDate,
    /// The month the calendar shows.
    month: NaiveDate,
    time: Entity<TimeFieldState>,
    amount: Entity<InputState>,
    unit: Unit,
    error: Option<&'static str>,
    done: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SnoozeDialogEvent> for SnoozeDialog {}

impl SnoozeDialog {
    pub fn new(pick: SnoozePick, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial = Local::now() + Duration::hours(1);
        let clock = jiff::civil::Time::new(initial.hour() as i8, initial.minute() as i8, 0, 0)
            .unwrap_or(jiff::civil::Time::midnight());
        let time = cx.new(|cx| {
            let mut state = TimeFieldState::new(window, cx).hour_cycle(super::widgets::time_input_cycle());
            state.set_time(clock, window, cx);
            state
        });
        let amount = cx.new(|cx| InputState::new(window, cx).default_value("2"));
        let subscriptions = vec![
            cx.subscribe(&time, |this, _, _: &TimeFieldEvent, cx| {
                this.clear_error(cx)
            }),
            cx.subscribe_in(
                &amount,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.clear_error(cx),
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    _ => {}
                },
            ),
        ];
        Self {
            pick,
            focus: cx.focus_handle(),
            duration: false,
            date: initial.date_naive(),
            month: initial.date_naive(),
            time,
            amount,
            unit: Unit::Hours,
            error: None,
            done: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    fn clear_error(&mut self, cx: &mut Context<Self>) {
        if self.error.take().is_some() {
            cx.notify();
        }
    }

    fn set_mode(&mut self, duration: bool, cx: &mut Context<Self>) {
        self.duration = duration;
        self.error = None;
        cx.notify();
    }

    fn step_amount(&mut self, delta: f64, window: &mut Window, cx: &mut Context<Self>) {
        let current: f64 = self.amount.read(cx).value().trim().parse().unwrap_or(0.);
        let next = (current + delta).max(0.);
        self.amount.update(cx, |state, cx| {
            state.set_value(next.to_string(), window, cx)
        });
        self.clear_error(cx);
    }

    fn submit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.done {
            return;
        }
        let amount = self.amount.read(cx).value().to_string();
        let clock = self.time.read(cx).time();
        let input = if self.duration {
            CustomSnooze::After {
                amount: &amount,
                unit: self.unit,
            }
        } else {
            CustomSnooze::At {
                date: self.date,
                time: NaiveTime::from_hms_opt(clock.hour() as u32, clock.minute() as u32, 0)
                    .unwrap_or_default(),
            }
        };
        let Some(until) = snooze::resolve_custom(&input, Local::now()) else {
            self.error = Some(if self.duration {
                "Enter a positive duration."
            } else {
                "Choose a valid date and time in the future."
            });
            cx.notify();
            return;
        };
        self.done = true;
        (self.pick)(until, cx);
        cx.emit(SnoozeDialogEvent::Close);
    }

    fn render_mode_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let dark = theme.is_dark();
        let segment = |id: &'static str, label: String, pressed: bool| {
            let foreground = theme.foreground;
            let hover = if dark {
                theme.input.opacity(0.32)
            } else {
                theme.background.opacity(0.55)
            };
            h_flex()
                .id(id)
                .flex_1()
                .h(px(24.))
                .px(px(10.))
                .justify_center()
                .rounded(px(6.))
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .map(|s| {
                    if pressed {
                        s.bg(if dark {
                            theme.background.blend(theme.input.opacity(0.72))
                        } else {
                            theme.background
                        })
                        .shadow(vec![BoxShadow {
                            color: hsla(0., 0., 0., 0.1),
                            offset: point(px(0.), px(1.)),
                            blur_radius: px(2.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                        .text_color(foreground)
                    } else {
                        s.text_color(theme.muted_foreground)
                            .hover(move |s| s.bg(hover).text_color(foreground))
                    }
                })
                .child(label)
        };
        h_flex()
            .w_full()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(8.))
            .bg(theme.input.opacity(0.4))
            .child(
                segment("mode-date", t_jsx("Date and time"), !self.duration)
                    .on_click(cx.listener(|this, _, _, cx| this.set_mode(false, cx))),
            )
            .child(
                segment("mode-duration", t_jsx("Duration"), self.duration)
                    .on_click(cx.listener(|this, _, _, cx| this.set_mode(true, cx))),
            )
    }

    fn render_calendar(
        view: WeakEntity<Self>,
        selected: NaiveDate,
        month: NaiveDate,
        popover: Entity<gpui_kit::component::popover::PopoverState>,
        cx: &App,
    ) -> Div {
        let theme = cx.theme().clone();
        let today = Local::now().date_naive();
        let cell = 36.;
        let nav = |id: &'static str, icon: Lucide, delta: i32| {
            let view = view.clone();
            let accent = theme.accent;
            div()
                .id(id)
                .size(px(cell))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(accent))
                .child(lucide(icon).size(px(16.)).opacity(0.8))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = view.update(cx, |this, cx| {
                        this.month = shift_month(this.month, delta);
                        cx.notify();
                    });
                })
        };
        let weekday = |label: &'static str| {
            div()
                .size(px(cell))
                .flex()
                .items_center()
                .justify_center()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground.opacity(0.72))
                .child(label)
        };
        // DayPicker's own two-letter English names, else `Intl`'s short weekday.
        let tag = crate::i18n::formatting_locale();
        let week_start = intl::week_starts_on();
        let days = std::iter::successors(Some(week_start), |day| Some(day.succ())).take(7);
        let label = |day: chrono::Weekday| {
            if tag.starts_with("en") {
                ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"][day.num_days_from_sunday() as usize]
            } else {
                intl::weekday(day, false, tag)
            }
        };
        let mut grid = v_flex().child(h_flex().children(days.map(|day| weekday(label(day)))));
        for week in snooze::calendar_weeks(month, week_start) {
            let mut row = h_flex();
            for day in week {
                let outside = day.month() != month.month();
                let disabled = day < today;
                let is_selected = day == selected && !outside;
                let accent = theme.accent;
                let dot = if disabled {
                    theme.foreground.opacity(0.3)
                } else if is_selected {
                    theme.background
                } else {
                    theme.primary
                };
                let view = view.clone();
                let popover = popover.clone();
                let button = div()
                    .id(SharedString::from(format!("day-{day}")))
                    .relative()
                    .size(px(cell))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .tw_sm()
                    .map(|b| {
                        if is_selected {
                            b.bg(theme.primary).text_color(theme.primary_foreground)
                        } else if outside || disabled {
                            b.text_color(theme.muted_foreground.opacity(0.72))
                        } else {
                            b.text_color(theme.foreground)
                        }
                    })
                    .when(disabled, |b| b.line_through().opacity(0.64))
                    .when(!disabled && !is_selected, |b| {
                        b.cursor_pointer().hover(move |s| s.bg(accent))
                    })
                    .child(day.day().to_string())
                    .when(day == today, |b| {
                        b.child(
                            div()
                                .absolute()
                                .bottom_1()
                                .left(px(cell / 2. - 1.5))
                                .size(px(3.))
                                .rounded_full()
                                .bg(dot),
                        )
                    })
                    .when(!disabled, |b| {
                        b.on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            let _ = view.update(cx, |this, cx| {
                                this.date = day;
                                this.month = day;
                                this.error = None;
                                cx.notify();
                            });
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                        })
                    });
                row = row.child(div().py_px().child(button));
            }
            grid = grid.child(row);
        }
        popup::surface(cx).rounded(px(12.)).p_2().child(
            v_flex()
                .child(
                    h_flex()
                        .relative()
                        .h(px(cell))
                        .mb_1()
                        .justify_center()
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(intl::date(DateStyle::MonthYear, month, tag))
                        .child(
                            h_flex()
                                .absolute()
                                .inset_0()
                                .justify_between()
                                .child(nav("month-previous", Lucide::ChevronLeft, -1))
                                .child(nav("month-next", Lucide::ChevronRight, 1)),
                        ),
                )
                .child(grid),
        )
    }

    fn render_date_fields(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let view = cx.entity().downgrade();
        let selected = self.date;
        let month = self.month;
        let hover = if theme.is_dark() {
            theme.input.opacity(0.64)
        } else {
            theme.accent.opacity(0.5)
        };
        let trigger = field_frame("date-trigger", cx)
            .bg(if theme.is_dark() {
                theme.input.opacity(0.32)
            } else {
                theme.popover
            })
            .justify_between()
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .font_weight(FontWeight::MEDIUM)
            .child(intl::date(DateStyle::Medium, self.date, crate::i18n::formatting_locale()))
            .child(
                lucide(Lucide::Calendar)
                    .size(px(16.))
                    .text_color(theme.muted_foreground),
            );
        let date = Popover::new("snooze-date")
            .appearance(false)
            .anchor(Anchor::TopLeft)
            .trigger(popup::trigger(trigger))
            .trigger_style(StyleRefinement::default().w_full())
            .content(move |_, _, cx| {
                Self::render_calendar(view.clone(), selected, month, cx.entity(), cx)
            });
        let time_focus = self.time.read(cx).focus_handle(cx);
        let selection = theme.primary;
        let selection_text = theme.primary_foreground;
        let time = field_frame("time-field", cx)
            .gap_2()
            .font_weight(FontWeight::MEDIUM)
            .child(
                TimeField::new("snooze-time", &self.time)
                    .flex()
                    .flex_1()
                    .items_center()
                    .render_segment(move |segment, state, _, _| {
                        segment
                            .when(
                                state.segment() == gpui_kit::base::TimeSegment::Period,
                                |s| s.ml_1(),
                            )
                            .rounded(px(2.))
                            .when(state.is_selected(), |s| {
                                s.bg(selection).text_color(selection_text)
                            })
                            .into_any_element()
                    }),
            )
            .child(
                div()
                    .id("time-picker")
                    .cursor_pointer()
                    .child(lucide(Lucide::Clock).size(px(14.)))
                    .on_click(move |_, window, cx| time_focus.focus(window, cx)),
            );
        h_flex()
            .gap_3()
            .child(field(t_jsx_ctx("Date", "calendar date"), date))
            .child(field(t_jsx_ctx("Time", "time of day"), time))
    }

    fn render_duration_fields(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let accent = theme.accent;
        let stepper = |id: &'static str, icon: Lucide, left: bool| {
            div()
                .id(id)
                .h_full()
                .px(px(11.))
                .flex()
                .items_center()
                .cursor_pointer()
                .map(|s| {
                    if left {
                        s.rounded_l(px(7.))
                    } else {
                        s.rounded_r(px(7.))
                    }
                })
                .hover(move |s| s.bg(accent))
                .child(lucide(icon).size(px(16.)))
        };
        let amount = super::widgets::input_focus_ring(
            field_frame("amount-field", cx),
            &self.amount.read(cx).focus_handle(cx),
            cx,
        )
        .px_0()
            .child(
                stepper("amount-decrease", Lucide::Minus, true)
                    .on_click(cx.listener(|this, _, window, cx| this.step_amount(-1., window, cx))),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.amount)
                        .appearance(false)
                        .h(px(30.))
                        .px(px(11.))
                        .text_align(TextAlign::Center),
                ),
            )
            .child(
                stepper("amount-increase", Lucide::Plus, false)
                    .on_click(cx.listener(|this, _, window, cx| this.step_amount(1., window, cx))),
            );
        let view = cx.entity().downgrade();
        let current = self.unit;
        let unit_trigger = field_frame("unit-trigger", cx)
            .justify_between()
            .cursor_pointer()
            .child(match current {
                Unit::Minutes => t("Minutes"),
                Unit::Hours => t("Hours"),
                Unit::Days => t("Days"),
            })
            .child(
                lucide(Lucide::ChevronDown)
                    .size(px(14.))
                    .mr(px(-4.))
                    .opacity(0.7)
                    .text_color(theme::extra(cx).icon_muted),
            );
        let unit = Popover::new("snooze-unit")
            .appearance(false)
            .anchor(Anchor::TopLeft)
            .trigger(popup::trigger(unit_trigger))
            .trigger_style(StyleRefinement::default().w_full())
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let theme = cx.theme().clone();
                popup::surface(cx)
                    .min_w(px(213.))
                    .p_1()
                    .children(Unit::ALL.map(|unit| {
                        let view = view.clone();
                        let popover = popover.clone();
                        popup::item(SharedString::from(format!("unit-{}", unit.label())), cx)
                            .when(unit == current, |d| d.bg(theme.foreground.opacity(0.08)))
                            .child(match unit {
                                Unit::Minutes => t_jsx("Minutes"),
                                Unit::Hours => t_jsx("Hours"),
                                Unit::Days => t_jsx("Days"),
                            })


                            .on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.unit = unit;
                                    this.error = None;
                                    cx.notify();
                                });
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                            })
                    }))
            });
        h_flex()
            .gap_3()
            .child(field(t_jsx("Snooze for"), amount))
            .child(field(t_jsx_ctx("Unit", "unit of time"), unit))
    }
}

/// `Label` over its control, as both columns lay out.
fn field(label: String, control: impl IntoElement) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap_2()
        .child(
            div()
                .tw(14., 16.)
                .font_weight(FontWeight::MEDIUM)
                .child(label),
        )
        .child(control)
}

/// The `ui/input` frame at the dialog's 32px control height.
fn field_frame(id: &'static str, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    h_flex()
        .id(id)
        .w_full()
        .h(px(32.))
        .px(px(11.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(dialog::control_fill(cx))
        .shadow(dialog::control_shadow())
        .tw_sm()
        .text_color(theme.foreground)
}

fn shift_month(month: NaiveDate, delta: i32) -> NaiveDate {
    let index = month.year() * 12 + month.month0() as i32 + delta;
    NaiveDate::from_ymd_opt(index.div_euclid(12), index.rem_euclid(12) as u32 + 1, 1)
        .unwrap_or(month)
}

impl Render for SnoozeDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let close = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |_, cx| cx.emit(SnoozeDialogEvent::Close));
        };
        let fields = if self.duration {
            self.render_duration_fields(cx).into_any_element()
        } else {
            self.render_date_fields(cx).into_any_element()
        };
        let danger = cx.theme().danger;
        dialog::overlay("snooze-dialog", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => cx.emit(SnoozeDialogEvent::Close),
                    "enter" => this.submit(window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .on_click(close.clone())
            .child(
                dialog::popup("snooze-popup", 448., cx)
                    .child(
                        dialog::header(
                            t_jsx("Custom snooze"),
                            Some(t_jsx("Choose when snoozed threads return to your inbox.").into()),
                            cx,
                        )
                        .pb_3(),
                    )
                    .child(
                        v_flex()
                            .px_6()
                            .pt_1()
                            .pb_6()
                            .gap_4()
                            .child(self.render_mode_toggle(cx))
                            .child(fields)
                            .children(
                                self.error
                                    .map(|error| div().text_color(danger).child(t(error))),
                            ),
                    )
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button(
                                    "snooze-options",
                                    Some(Lucide::Settings2),
                                    t_jsx("Edit snooze options"),
                                    Variant::GhostMuted,
                                    cx,
                                )
                                .mr_auto()
                                .on_click(cx.listener(
                                    |_, _, _, cx| cx.emit(SnoozeDialogEvent::EditOptions),
                                )),
                            )
                            .child(
                                dialog::button(
                                    "snooze-cancel",
                                    None,
                                    t_jsx("Cancel"),
                                    Variant::Outline,
                                    cx,
                                )
                                .on_click(close.clone()),
                            )
                            .child(
                                dialog::button(
                                    "snooze-submit",
                                    None,
                                    t_jsx_ctx("Snooze", "verb"),
                                    Variant::Primary,
                                    cx,
                                )
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.submit(window, cx)),
                                ),
                            ),
                    )
                    .child(dialog::close_button("snooze-close", cx).on_click(close.clone())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::shift_month;
    use chrono::NaiveDate;

    #[test]
    fn months_wrap_across_years() {
        let december = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        assert_eq!(
            shift_month(december, 1),
            NaiveDate::from_ymd_opt(2027, 1, 1).unwrap()
        );
        assert_eq!(
            shift_month(NaiveDate::from_ymd_opt(2026, 1, 31).unwrap(), -1),
            NaiveDate::from_ymd_opt(2025, 12, 1).unwrap()
        );
    }
}
