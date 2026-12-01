//! `ProviderInstanceCard.tsx`: an instance as a list row, and as the editor beside the list
//! (status, display name and accent color, usage access, setup, runtime, environment,
//! registry sessions and models).

use super::drivers::{self, Advisory};
use super::form::{self, FormHost};
use crate::i18n::t_jsx;
use super::layout;
use crate::i18n::{Rich, t, t_ctx, t_parts, t_with};
use super::{InstanceRow, ProvidersState};
use crate::model::str_field;
use crate::model::toast::Toast;
use crate::ui::popup;
use crate::ui::settings::{SettingsView, kit};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::rc::Rc;

/// Saves an instance's next config (`onUpdate`).
type Save = Rc<dyn Fn(Value, &mut App)>;
/// Runs the version action.
type Run = Rc<dyn Fn(&mut App)>;

/// What both renderings of an instance work out from its settings and live status.
struct CardModel {
    instance_id: String,
    instance: Value,
    live: Option<Value>,
    enabled: bool,
    display_name: String,
    accent: Option<String>,
    status_key: &'static str,
    summary: drivers::Summary,
    version: Option<String>,
    advisory: Option<Advisory>,
    reinstall: bool,
    compatibility_warning: bool,
    inline_detail: Option<String>,
    updating: bool,
    progress: Option<String>,
    problem: Option<String>,
}

impl CardModel {
    fn new(row: &InstanceRow, live: Option<Value>, dispatching: bool) -> Self {
        let instance = row.instance();
        let enabled = drivers::instance_enabled(&instance);
        let effective = live.clone().map(|mut p| {
            p["enabled"] = json!(enabled);
            p
        });
        let status_key = if enabled {
            drivers::status_key(effective.as_ref())
        } else {
            "disabled"
        };
        let summary = if enabled {
            drivers::summary(effective.as_ref())
        } else {
            drivers::Summary {
                headline: t_ctx("Disabled", "provider status"),
                detail: None,
            }
        };
        let version = drivers::version_label(live.as_ref().and_then(|p| str_field(p, "version")));
        let update_advisory = live
            .as_ref()
            .and_then(|p| drivers::version_advisory(p, enabled));
        let reinstall_command = (enabled && update_advisory.is_none())
            .then(|| live.as_ref().and_then(drivers::reinstall_command))
            .flatten();
        let reinstall = reinstall_command.is_some();
        let advisory = update_advisory.or_else(|| {
            reinstall_command.map(|command| Advisory {
                title: t("Reinstall needed"),
                detail: t("This installation is missing files it needs to start. Reinstall it to fix it."),
                update_command: Some(command),
                strong: true,
                target_version: None,
            })
        });
        let compatibility = enabled
            .then(|| live.as_ref().and_then(|p| p.get("compatibilityAdvisory")).cloned())
            .flatten()
            .filter(|c| c.is_object());
        let compatibility_status = compatibility.as_ref().and_then(|c| str_field(c, "status"));
        let compatibility_warning =
            compatibility_status.is_some_and(|s| s != "supported" && s != "unknown");
        let inline_detail = if compatibility_warning {
            Some(match compatibility_status {
                Some("broken") => t("Incompatible"),
                Some("unsupported") => t("Unsupported"),
                _ => t("Limited support"),
            })
        } else {
            summary.detail.clone()
        };
        let updating = dispatching || live.as_ref().is_some_and(drivers::update_active);
        let update_state = live.as_ref().and_then(|p| p.get("updateState"));
        let state_status = update_state.and_then(|s| str_field(s, "status"));
        let progress = updating.then(|| {
            matches!(state_status, Some("queued" | "running"))
                .then(|| update_state.and_then(|s| str_field(s, "message")))
                .flatten()
                .map(str::to_owned)
                .unwrap_or_else(|| t("Starting update"))
        });
        let problem = (!updating && matches!(state_status, Some("failed" | "unchanged")))
            .then(|| update_state.and_then(|s| str_field(s, "message")).map(str::to_owned))
            .flatten();
        let display_name = drivers::instance_name(&instance);
        let accent = drivers::normalize_accent(str_field(&instance, "accentColor"));
        Self {
            instance_id: row.instance_id.clone(),
            instance,
            live,
            enabled,
            display_name,
            accent,
            status_key,
            summary,
            version,
            advisory,
            reinstall,
            compatibility_warning,
            inline_detail,
            updating,
            progress,
            problem,
        }
    }

    fn needs_attention(&self) -> bool {
        self.status_key == "warning" || self.status_key == "error"
    }
}

/// A driver's 16px logo (`ProviderInstanceIcon`'s glyph): marks drawn in `currentColor` take
/// `tint`, the others keep their own colors, and unknown drivers show their initials.
pub(crate) fn driver_logo(driver: &str, display_name: &str, tint: Hsla, window: &Window, cx: &App) -> AnyElement {
    let tinted = |path: &'static str| {
        svg()
            .path(path)
            .size(px(16.))
            .flex_none()
            .text_color(tint)
            .into_any_element()
    };
    match driver {
        "codex" => tinted("app-icons/OpenAI.svg"),
        "acpRegistry" => tinted("app-icons/ACPRegistryIcon.svg"),
        _ if drivers::driver(driver).is_some() => {
            crate::ui::pages::welcome::icons::agent_icon(driver, display_name, 16., false, window, cx)
        }
        _ => div()
            .text_size(px(10.))
            .font_weight(FontWeight::SEMIBOLD)
            .line_height(px(10.))
            .child(drivers::initials(display_name))
            .into_any_element(),
    }
}

/// `ProviderInstanceIcon` at the card's size: the driver's logo in a 20px slot, with the
/// initials badge in the accent color when one is set.
pub(crate) fn instance_icon(
    driver: &str,
    display_name: &str,
    accent: Option<&str>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    // `iconClassName="size-4 text-foreground/80"`.
    let logo = driver_logo(driver, display_name, cx.theme().foreground.opacity(0.8), window, cx);
    div()
        .relative()
        .size(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(logo)
        .children(accent.map(|accent| {
            let foreground = drivers::accent_foreground(accent);
            let parse = |hex: &str| -> Hsla {
                rgb(u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0)).into()
            };
            div()
                .absolute()
                .right(px(-2.))
                .bottom(px(-2.))
                .h(px(12.))
                .min_w(px(12.))
                .px(px(2.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(layout::card_bg(cx))
                .bg(parse(accent))
                .text_size(px(7.))
                .line_height(px(7.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(parse(foreground))
                .child(drivers::initials(display_name))
        }))
        .into_any_element()
}

fn host(cx: &mut Context<SettingsView>) -> FormHost<SettingsView> {
    FormHost {
        view: cx.entity().downgrade(),
        state: |this: &mut SettingsView| &mut this.providers.form,
    }
}

impl SettingsView {
    fn card_model(&self, row: &InstanceRow, cx: &App) -> CardModel {
        CardModel::new(
            row,
            self.live_provider(&row.instance_id, cx),
            self.providers.updating.contains(&row.instance_id),
        )
    }

    /// The `onUpdate` every editor control saves through.
    fn instance_saver(&self, row: &InstanceRow, cx: &mut Context<Self>) -> Save {
        let view = cx.entity().downgrade();
        let (instance_id, previous) = (row.instance_id.clone(), row.instance());
        Rc::new(move |next, cx| {
            let _ = view.update(cx, |this, cx| this.update_instance(&instance_id, &previous, next, cx));
        })
    }

    /// `ProviderInstanceCard mode="list"`.
    pub(super) fn render_instance_list_row(
        &self,
        row: &InstanceRow,
        selected: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let model = self.card_model(row, cx);
        let (hover, selected_bg) = (theme.muted.opacity(0.25), theme.foreground.opacity(0.06));
        let id = model.instance_id.clone();
        let group = SharedString::from(format!("provider-row-{id}"));
        let dot = model
            .needs_attention()
            .then(|| layout::dot(layout::status_dot_color(model.status_key, cx)));
        let status_text = match &model.progress {
            Some(progress) => t_with("Updating · {progress}", &[("progress", progress)]),
            None => match (&model.inline_detail, model.needs_attention()) {
                (Some(detail), true) => format!("{} · {detail}", model.summary.headline),
                _ => model.summary.headline.clone(),
            },
        };
        let diagnostic = (model.compatibility_warning && model.needs_attention())
            .then(|| model.summary.detail.clone())
            .flatten();
        let save = self.instance_saver(row, cx);
        let instance = model.instance.clone();
        let toggle = kit::switch(
            SharedString::from(format!("enable-{id}")),
            model.enabled,
            true,
            move |enabled, _, cx| {
                let mut next = instance.clone();
                next["enabled"] = json!(enabled);
                save(next, cx);
            },
            cx,
        );
        let advisory = self.advisory_button(&model, row, true, cx);
        let pick = id.clone();
        h_flex()
            .id(SharedString::from(format!("provider-{id}")))
            .group(group.clone())
            .relative()
            .min_h(px(72.))
            .px_4()
            .py_3()
            .gap_3()
            .cursor_pointer()
            .when(selected, |d| d.bg(selected_bg))
            .when(!selected, |d| d.hover(move |s| s.bg(hover)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.providers.selected = Some(pick.clone());
                cx.notify();
            }))
            .child(
                h_flex()
                    .id(SharedString::from(format!("provider-{id}-body")))
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .gap_3()
                    .when(!model.enabled && !selected, |d| {
                        d.opacity(0.6).group_hover(group, |s| s.opacity(1.))
                    })
                    .child(instance_icon(&row.driver, &model.display_name, model.accent.as_deref(), window, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .gap_2()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .tw_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.foreground)
                                            .child(model.display_name.clone()),
                                    )
                                    .children(model.version.clone().map(|version| {
                                        layout::code(version, cx)
                                            .max_w(px(96.))
                                            .flex_none()
                                            .truncate()
                                            .tw_xs()
                                            .text_color(theme.muted_foreground)
                                    }))
                                    .children(advisory),
                            )
                            .child(
                                h_flex()
                                    .mt_0p5()
                                    .items_start()
                                    .gap(px(6.))
                                    .tw_xs()
                                    .line_height(px(18.))
                                    .text_color(theme.muted_foreground.opacity(0.8))
                                    .children(
                                        dot.filter(|_| model.progress.is_none())
                                            .map(|dot| h_flex().h(px(17.4)).flex_none().child(dot)),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("provider-{id}-status")))
                                            .min_w_0()
                                            .line_clamp(2)
                                            .when_some(diagnostic, |d, detail| d.tooltip(tip(detail)))
                                            .child(status_text),
                                    ),
                            ),
                    ),
            )
            .child(h_flex().h(px(20.)).flex_none().gap_1().child(toggle))
            .into_any_element()
    }

    /// The version advisory's button and popover: what is wrong, the update action, and the
    /// command to run by hand.
    fn advisory_button(&self, model: &CardModel, row: &InstanceRow, list: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let advisory = model.advisory.clone()?;
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let id = &model.instance_id;
        let warn = model.compatibility_warning || model.reinstall;
        let icon: AnyElement = if model.progress.is_some() {
            layout::spinner(if list { 12. } else { 14. }, cx).into_any_element()
        } else {
            lucide(if warn {
                Lucide::TriangleAlert
            } else {
                Lucide::CircleArrowUp
            })
            .size(px(14.))
            .when(warn, |i| i.text_color(extra.warning_foreground))
            .into_any_element()
        };
        let (accent, foreground) = (theme.accent, theme.foreground);
        let size = if list { 20. } else { 24. };
        let trigger = div()
            .id(SharedString::from(format!("{id}-advisory-{list}")))
            .size(px(size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(if list { 4. } else { 8. }))
            .cursor_pointer()
            .text_color(theme.muted_foreground)
            .hover(move |s| s.bg(accent).text_color(foreground))
            .child(icon);
        let label = if model.progress.is_some() {
            t("Updating")
        } else {
            advisory.title.clone()
        };
        let run = self.version_action(model, row, cx);
        let spec = run.map(|run| ActionSpec::new(model, &advisory, run));
        let command = advisory.update_command.clone();
        let name = model.display_name.clone();
        let stores = self.stores.clone();
        let has_run = spec.is_some();
        Some(
            Popover::new(SharedString::from(format!("{id}-advisory-popover-{list}")))
                .anchor(Anchor::TopRight)
                .appearance(false)
                .trigger(popup::trigger(trigger).tooltip(label))
                .content(move |_, _, cx| {
                    let theme = cx.theme().clone();
                    let extra = crate::theme::extra(cx);
                    let copy = command.clone().map(|command| {
                        let (stores, name, copied) = (stores.clone(), name.clone(), command.clone());
                        h_flex()
                            .min_w_0()
                            .gap_1()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme.border.opacity(0.7))
                            .bg(theme.muted.opacity(0.4))
                            .py_0p5()
                            .pr_0p5()
                            .pl_2()
                            .child(
                                layout::code(command, cx)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(theme.foreground),
                            )
                            .child(
                                kit::ghost_icon_button("copy-update-command", Lucide::Copy, 24., 12., cx)
                                    .tooltip(tip(t_jsx("Copy command")))
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                                        stores.show_toast(
                                            Toast::success(t_with(
                                                "{provider} update command copied",
                                                &[("provider", &name)],
                                            ))
                                            .description(t("Run it in a terminal when you are ready to update.")),
                                            cx,
                                        );
                                    }),
                            )
                    });
                    popup::surface(cx)
                        .w(px(320.))
                        .p_4()
                        .mt_1()
                        .child(
                            v_flex()
                                .min_w_0()
                                .gap_3()
                                .child(
                                    v_flex()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .tw_sm()
                                                .line_height(px(17.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.foreground)
                                                .child(advisory.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .tw_xs()
                                                .line_height(px(16.5))
                                                .text_color(if advisory.strong {
                                                    extra.warning_foreground
                                                } else {
                                                    theme.muted_foreground
                                                })
                                                .child(advisory.detail.clone()),
                                        ),
                                )
                                .children(spec.as_ref().map(|spec| update_action(spec, true, cx)))
                                .when(has_run && command.is_some(), |d| {
                                    d.child(
                                        h_flex()
                                            .gap_2()
                                            .text_size(px(10.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.muted_foreground)
                                            .child(div().h_px().flex_1().bg(theme.border))
                                            .child(t_jsx("or, update manually using").to_uppercase())
                                            .child(div().h_px().flex_1().bg(theme.border)),
                                    )
                                })
                                .children(copy),
                        )
                })
                .into_any_element(),
        )
    }

    /// What the version action runs: the recommended version, or the update.
    fn version_action(&self, model: &CardModel, row: &InstanceRow, cx: &mut Context<Self>) -> Option<Run> {
        let advisory = model.advisory.as_ref()?;
        let live = model.live.as_ref()?;
        let view = cx.entity().downgrade();
        let (driver, instance_id) = (row.driver.clone(), row.instance_id.clone());
        if let Some(target) = advisory.target_version.clone() {
            let installable = str_field(live.get("compatibilityAdvisory")?, "message").is_some()
                && live
                    .pointer("/versionAdvisory/canInstallVersion")
                    .and_then(Value::as_bool)
                    == Some(true);
            return installable.then(|| {
                Rc::new(move |cx: &mut App| {
                    let _ = view.update(cx, |this, cx| {
                        this.run_provider_update(&driver, &instance_id, Some(target.clone()), cx)
                    });
                }) as Run
            });
        }
        let candidate = drivers::update_candidate(live) || drivers::reinstall_command(live).is_some();
        let updating = model.updating;
        candidate.then(|| {
            Rc::new(move |cx: &mut App| {
                if updating {
                    return;
                }
                let _ = view.update(cx, |this, cx| this.run_provider_update(&driver, &instance_id, None, cx));
            }) as Run
        })
    }

    /// `ProviderInstanceCard mode="editor"`: the instance's sections in the detail pane.
    pub(super) fn render_instance_editor(&mut self, row: &InstanceRow, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let model = self.card_model(row, cx);
        let driver = drivers::driver(&row.driver);
        let id = model.instance_id.clone();
        let save = self.instance_saver(row, cx);
        let mut sections = Vec::new();

        // Header: the badge, the version, the advisory, and reset or delete.
        let badge = driver.and_then(|d| d.badge).map(|badge| {
            let extra = crate::theme::extra(cx);
            kit::badge(badge, 12., extra.warning_foreground, extra.warning_foreground.opacity(0.16))
                .h(px(18.))
                .flex()
                .items_center()
        });
        let version = model.version.clone().map(|version| {
            layout::code(version, cx)
                .tw_xs()
                .text_color(theme.muted_foreground)
        });
        let advisory = self.advisory_button(&model, row, false, cx);
        let reset = (row.is_default && row.is_dirty).then(|| {
            let view = cx.entity().downgrade();
            let driver = row.driver.clone();
            kit::micro_button(SharedString::from(format!("{id}-reset")), Lucide::Undo2, cx)
                .tooltip(tip(t_with(
                    "Reset {provider} provider settings to default",
                    &[("provider", drivers::driver(&row.driver).map_or(row.driver.as_str(), |d| d.label))],
                )))
                .on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.reset_default_instance(&driver, window, cx));
                })
        });
        let delete = (!row.is_default).then(|| {
            let view = cx.entity().downgrade();
            let (instance_id, instance) = (id.clone(), model.instance.clone());
            layout::ghost_destructive_icon(SharedString::from(format!("{id}-delete")), layout::trash_2(), 24., 14., cx)
                .tooltip(tip(t_with("Delete instance {instanceId}", &[("instanceId", &instance_id)])))
                .on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.delete_instance(&instance_id, &instance, window, cx));
                })
        });
        let header_action = h_flex()
            .flex_none()
            .gap(px(6.))
            .children(badge)
            .children(version)
            .children(advisory)
            .when(reset.is_some() || delete.is_some(), |d| {
                d.child(h_flex().gap_1().children(reset).children(delete))
            })
            .into_any_element();

        let status = self.status_content(&model, row, cx);
        let accent_save = save.clone();
        let accent_instance = model.instance.clone();
        let picker = super::accent::accent_picker(
            &mut self.providers.accent,
            &id,
            &model.display_name,
            str_field(&model.instance, "accentColor").unwrap_or_default(),
            Rc::new(move |color, cx| {
                let mut next = accent_instance.clone();
                match drivers::normalize_accent(Some(&color)) {
                    Some(color) => next["accentColor"] = json!(color),
                    None => {
                        next.as_object_mut().map(|m| m.remove("accentColor"));
                    }
                }
                accent_save(next, cx);
            }),
            window,
            cx,
        );
        let name_save = save.clone();
        let name_instance = model.instance.clone();
        let name_input = self.providers.drafts.input(
            format!("provider-instance-{id}-display-name"),
            str_field(&model.instance, "displayName").unwrap_or_default(),
            &driver.map_or_else(|| t("Instance label"), |d| d.label.to_owned()),
            Default::default(),
            window,
            cx,
            move |value, _, cx| {
                let mut next = name_instance.clone();
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    next.as_object_mut().map(|m| m.remove("displayName"));
                } else {
                    next["displayName"] = json!(trimmed);
                }
                name_save(next, cx);
                true
            },
        );
        let mut identity = vec![
            kit::row(format!("{id}-status"), t("Status")).status(status).into_any_element(),
            kit::row(format!("{id}-display-name"), t("Display name"))
                .control(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(picker)
                        .child(h_flex().w(px(224.)).child(form::sm_input(&name_input, false, false, cx))),
                )
                .into_any_element(),
        ];
        if drivers::reads_usage(&row.driver) {
            let (usage_save, usage_instance) = (save.clone(), model.instance.clone());
            identity.push(
                kit::row(format!("{id}-usage-access"), t("Usage access"))
                    .desc(super::super::panes::pretty(drivers::usage_access_reads(&row.driver)))
                    .control(kit::switch(
                        SharedString::from(format!("{id}-usage-access")),
                        str_field(&model.instance, "usageAccess") == Some("allowed"),
                        true,
                        move |allowed, _, cx| {
                            let mut next = usage_instance.clone();
                            next["usageAccess"] = json!(if allowed { "allowed" } else { "denied" });
                            usage_save(next, cx);
                        },
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        sections.push(layout::flat_section(
            model.display_name.clone(),
            Some(instance_icon(&row.driver, &model.display_name, model.accent.as_deref(), window, cx)),
            Some(header_action),
            identity,
            cx,
        ));

        // Setup: sign-in and the driver's dedicated variables.
        let host = host(cx);
        let environment: Vec<Value> = model
            .instance
            .get("environment")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut setup = self.render_provider_setup(row, model.live.as_ref(), window, cx);
        if let Some(driver) = driver.filter(|d| !d.environment_fields.is_empty()) {
            let env_save = save.clone();
            let env_instance = model.instance.clone();
            let stores = self.stores.clone();
            let ProvidersState { drafts, form, .. } = &mut self.providers;
            setup.extend(form::env_field_rows(
                &host,
                drafts,
                form,
                &stores,
                &format!("provider-instance-{id}"),
                driver.environment_fields,
                &environment,
                Rc::new(move |env, cx| env_save(with_environment(&env_instance, env), cx)),
                window,
                cx,
            ));
        }
        if !setup.is_empty() {
            sections.push(layout::flat_section(t("Setup"), None, None, setup, cx));
        }

        // Runtime: the driver's settings form, folded for ChatGPT-managed Codex.
        let config = model.instance.get("config").cloned();
        let runtime_fields: Vec<AnyElement> = match driver {
            Some(driver) => {
                let (config_save, config_instance) = (save.clone(), model.instance.clone());
                let stores = self.stores.clone();
                let ProvidersState { drafts, form, .. } = &mut self.providers;
                form::settings_form(
                    &host,
                    drafts,
                    form,
                    &stores,
                    &format!("provider-instance-{id}"),
                    driver,
                    config.as_ref(),
                    Rc::new(move |config, cx| config_save(drivers::with_config(&config_instance, config), cx)),
                    window,
                    cx,
                )
            }
            None => vec![
                kit::row(format!("{id}-driver"), t("Driver"))
                    .desc(
                        h_flex().flex_wrap().children(
                            t_parts("This instance uses <code>{2}</code>, which is not available in this build. Its configuration is preserved.")
                                .into_iter()
                                .map(|part| match part {
                                    Rich::Text(text) => div().child(text.replace(' ', "\u{a0}")).into_any_element(),
                                    _ => layout::code(row.driver.clone(), cx)
                                        .text_color(theme.foreground)
                                        .into_any_element(),
                                }),
                        ),
                    )
                    .into_any_element(),
            ],
        };
        let managed_codex = row.driver == "codex"
            && drivers::config_string(config.as_ref(), "setupMode") == Some("managed");
        if managed_codex {
            let runtime = self
                .render_codex_runtime(row, model.live.as_ref(), window, cx)
                .unwrap_or(runtime_fields);
            sections.push(self.runtime_fold(&id, runtime, cx));
        } else if driver.is_none_or(|d| !d.fields.is_empty()) {
            sections.push(layout::flat_section(t("Runtime"), None, None, runtime_fields, cx));
        }

        // Environment: the generic variables, without the driver's dedicated ones.
        let dedicated: Vec<&str> = driver
            .map(|d| d.environment_fields.iter().map(|f| f.name).collect())
            .unwrap_or_default();
        let generic: Vec<Value> = environment
            .iter()
            .filter(|v| !dedicated.contains(&str_field(v, "name").unwrap_or_default()))
            .cloned()
            .collect();
        let kept: Vec<Value> = environment
            .iter()
            .filter(|v| dedicated.contains(&str_field(v, "name").unwrap_or_default()))
            .cloned()
            .collect();
        let (env_save, env_instance) = (save.clone(), model.instance.clone());
        let stores = self.stores.clone();
        let variables = {
            let ProvidersState { drafts, form, .. } = &mut self.providers;
            form::env_section(
                &host,
                drafts,
                form,
                &stores,
                &format!("provider-instance-{id}"),
                &generic,
                Rc::new(move |env, cx| {
                    let mut all = kept.clone();
                    all.extend(env);
                    env_save(with_environment(&env_instance, all), cx)
                }),
                window,
                cx,
            )
        };
        sections.push(layout::flat_section(t("Environment"), None, None, vec![variables], cx));

        if let Some(live) = model.live.as_ref().filter(|p| str_field(p, "driver") == Some("acpRegistry"))
            && let Some(acp) = self.render_acp_sessions(row, live, window, cx)
        {
            sections.push(acp);
        }

        if driver.is_some() {
            let models = self.render_models_section(row, model.live.as_ref(), window, cx);
            sections.push(layout::flat_section(
                t("Models"),
                None,
                None,
                vec![
                    v_flex()
                        .px_4()
                        .py_3()
                        .child(
                            div()
                                .mb_3()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(super::super::panes::pretty(t_jsx(
                                    "Model preferences and custom models are saved on the selected environment and shared across connected devices.",
                                ))),
                        )
                        .child(models)
                        .into_any_element(),
                ],
                cx,
            ));
        }
        sections
    }

    /// `FoldedSettingsSection headerPlacement="outside"` for a ChatGPT-managed Codex's runtime.
    fn runtime_fold(&self, id: &str, rows: Vec<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let open = self.providers.runtime_open.contains(id);
        let toggle_id = id.to_owned();
        v_flex()
            .gap(px(10.))
            .child(
                h_flex().min_h(px(28.)).px_4().child(
                    h_flex()
                        .id(SharedString::from(format!("provider-instance-{id}-runtime")))
                        .min_h(px(28.))
                        .gap_2()
                        .tw_sm()
                        .text_color(theme.foreground.opacity(0.7))
                        .cursor_pointer()
                        .child(t("Runtime"))
                        .child(
                            lucide(if open {
                                Lucide::ChevronDown
                            } else {
                                Lucide::ChevronRight
                            })
                            .size(px(16.)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.providers.runtime_open.remove(&toggle_id) {
                                this.providers.runtime_open.insert(toggle_id.clone());
                            }
                            cx.notify();
                        })),
                ),
            )
            .when(open, |d| d.child(layout::divided(rows, cx)))
            .into_any_element()
    }

    /// The Status row: the summary, or who is signed in; a restart notice; the update action;
    /// and a registry agent's request to continue sign-in in the browser.
    fn status_content(&mut self, model: &CardModel, row: &InstanceRow, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let id = model.instance_id.clone();
        let live = model.live.as_ref();
        let email = live
            .and_then(|p| p.pointer("/auth/email"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(str::to_owned);
        let authenticated = model.enabled
            && live.and_then(|p| p.pointer("/auth/status")).and_then(Value::as_str) == Some("authenticated");
        let auth_label = authenticated
            .then(|| drivers::auth_label(live.and_then(|p| p.get("auth"))))
            .flatten();
        let dot = model
            .needs_attention()
            .then(|| layout::dot(layout::status_dot_color(model.status_key, cx)));
        let diagnostic = (model.compatibility_warning && model.needs_attention())
            .then(|| model.summary.detail.clone())
            .flatten();
        let mut line = h_flex()
            .id(SharedString::from(format!("{id}-status-line")))
            .flex_wrap()
            .min_w_0()
            .gap_x(px(6.))
            .when_some(diagnostic, |d, detail| d.tooltip(tip(detail)));
        match (&email, authenticated) {
            (Some(email), true) => {
                let revealed = self.providers.revealed.contains(&id);
                let reveal_id = id.clone();
                let mut email_link = Some(
                    div()
                        .id(SharedString::from(format!("{id}-email")))
                        .min_w_0()
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .cursor_pointer()
                        .hover(|s| s.text_color(theme.foreground))
                        .tooltip(tip(if revealed {
                            t("Click to hide email")
                        } else {
                            t("Click to reveal email")
                        }))
                        .child(if revealed {
                            email.clone()
                        } else {
                            drivers::redacted(email)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.providers.revealed.remove(&reveal_id) {
                                this.providers.revealed.insert(reveal_id.clone());
                            }
                            cx.notify();
                        })),
                );
                line = line
                    .children(dot)
                    .child(h_flex().min_w_0().children(t_parts("Authenticated as {1}").into_iter().map(
                        |part| match part {
                            Rich::Text(text) => div().flex_none().child(text.replace(' ', "\u{a0}")).into_any_element(),
                            _ => email_link.take().map_or_else(|| div().into_any_element(), IntoElement::into_any_element),
                        },
                    )))
                    .children(auth_label.map(|label| div().child(format!("· {label}"))))
                    .children(model.inline_detail.clone().map(|d| div().min_w_0().child(format!("· {d}"))));
            }
            _ => {
                line = line
                    .children(dot.map(|dot| h_flex().h(px(16.)).child(dot)))
                    .child(div().child(model.summary.headline.clone()))
                    .children(model.inline_detail.clone().map(|d| div().min_w_0().child(format!("· {d}"))));
            }
        }
        let restart = (model.enabled && !model.updating)
            .then(|| live.and_then(drivers::restart_notice))
            .flatten()
            .map(|notice| div().tw_xs().line_height(px(16.5)).child(notice));
        let action = model.advisory.clone().and_then(|advisory| {
            let run = self.version_action(model, row, cx)?;
            let spec = ActionSpec::new(model, &advisory, run);
            Some(h_flex().flex_wrap().gap_2().pt_1().child(update_action(&spec, false, cx)))
        });
        let url_auth = live.and_then(|p| p.pointer("/auth/action")).filter(|a| a.is_object()).map(|action| {
            let url = str_field(action, "url").unwrap_or_default().to_owned();
            let elicitation = str_field(action, "elicitationId").unwrap_or_default().to_owned();
            let stores = self.stores.clone();
            let instance_id = id.clone();
            v_flex()
                .max_w(px(576.))
                .gap(px(6.))
                .pt_1()
                .tw_xs()
                .child(div().text_color(theme.foreground).child(str_field(action, "message").unwrap_or_default().to_owned()))
                .child(layout::code(url.clone(), cx).text_size(px(11.)))
                .child(
                    kit::outline_button_xs(SharedString::from(format!("{id}-continue-auth")), Some(Lucide::ExternalLink), t_jsx("Continue authentication"), true, cx)
                        .on_click(move |_, _, cx| {
                            cx.open_url(&url);
                            accept_url_auth(&stores, &instance_id, &elicitation, cx);
                        }),
                )
        });
        v_flex()
            .gap_1()
            .child(line)
            .children(restart)
            .children(action)
            .children(url_auth)
            .into_any_element()
    }
}

/// What `ProviderVersionUpdateAction` shows: the button's label, and the progress or problem line.
#[derive(Clone)]
struct ActionSpec {
    id: String,
    label: String,
    updating: bool,
    line: Option<(String, bool)>,
    run: Run,
}

impl ActionSpec {
    fn new(model: &CardModel, advisory: &Advisory, run: Run) -> Self {
        let label = if model.updating {
            t("Updating")
        } else if let Some(target) = &advisory.target_version {
            t_with(
                "Install {version}",
                &[("version", &drivers::version_label(Some(target)).unwrap_or_else(|| target.clone()))],
            )
        } else if model.reinstall {
            t("Reinstall")
        } else {
            t("Update now")
        };
        let line = match (&model.progress, &model.problem) {
            (Some(progress), _) => Some((progress.clone(), false)),
            (None, Some(problem)) => Some((problem.clone(), true)),
            _ => None,
        };
        Self {
            id: model.instance_id.clone(),
            label,
            updating: model.updating,
            line,
            run,
        }
    }
}

/// `ProviderVersionUpdateAction`: the update button and its progress or problem line.
fn update_action(spec: &ActionSpec, stretch: bool, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let extra = crate::theme::extra(cx);
    let run = spec.run.clone();
    let button = kit::outline_button_xs(
        SharedString::from(format!("{}-update-{stretch}", spec.id)),
        None,
        "",
        !spec.updating,
        cx,
    )
    .when(stretch, |b| b.w_full().justify_center())
    .child(if spec.updating {
        layout::spinner(14., cx).into_any_element()
    } else {
        lucide(Lucide::Download)
            .size(px(14.))
            .mx(px(-2.))
            .text_color(theme.muted_foreground)
            .into_any_element()
    })
    .child(spec.label.clone())
    .when(!spec.updating, |b| b.on_click(move |_, _, cx| run(cx)));
    let line = spec.line.clone().map(|(text, warn)| {
        div()
            .tw_xs()
            .line_height(px(16.5))
            .text_color(if warn {
                extra.warning_foreground
            } else {
                theme.muted_foreground
            })
            .child(text)
    });
    v_flex()
        .gap_3()
        .when(!stretch, |d| d.items_start())
        .child(button)
        .children(line)
        .into_any_element()
}

fn with_environment(instance: &Value, environment: Vec<Value>) -> Value {
    let mut next = instance.clone();
    let cleaned: Vec<Value> = environment
        .into_iter()
        .filter(|v| str_field(v, "name").is_some_and(|n| !n.trim().is_empty()))
        .collect();
    if let Some(map) = next.as_object_mut() {
        if cleaned.is_empty() {
            map.remove("environment");
        } else {
            map.insert("environment".into(), Value::Array(cleaned));
        }
    }
    next
}

/// `acceptUrlAuthentication`.
fn accept_url_auth(stores: &crate::state::Stores, instance_id: &str, elicitation_id: &str, cx: &mut App) {
    let reply = stores.client.call_with_reply(
        "server.acceptAcpRegistryUrlAuth",
        json!({"instanceId": instance_id, "elicitationId": elicitation_id}),
    );
    let stores = stores.clone();
    cx.spawn(async move |cx| {
        let result = reply.recv().await;
        cx.update(|cx| match result {
            Ok(Ok(value)) if value.get("accepted").and_then(Value::as_bool) == Some(false) => {
                stores.show_toast(
                    Toast::warning(t("Authentication request expired"))
                        .description(t("Refresh the provider and start the authentication flow again.")),
                    cx,
                );
            }
            Ok(Err(error)) => {
                stores.show_toast(
                    Toast::error(t("Could not continue authentication")).error_description(error),
                    cx,
                );
            }
            _ => {}
        });
    })
    .detach();
}
