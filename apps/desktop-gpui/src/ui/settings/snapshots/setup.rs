//! The setup dialog (`SnapShotSetupDialog.tsx` in `WizardPopup`): capture access for this
//! desktop, then the shortcut.

use super::logic::{self, SetupBackend, Step};
use super::{Dialog, SnapShotPane};
use crate::i18n::{t, t_ctx, t_jsx, t_with};
use crate::snapshot::state::{ExtensionStatus, HelperStatus, Mode, SetupAction};
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// `GNOME_ACCESS_COPY`.
fn gnome_copy(status: ExtensionStatus) -> (String, String) {
    match status {
        ExtensionStatus::NotInstalled => (
            t("Install the extension"),
            t("The T3 Code GNOME extension lets you capture other windows and bring them into your draft. Sign out once after installing."),
        ),
        ExtensionStatus::RestartRequired => (
            t("Extension installed"),
            t("Save your work, then sign out and back in. Your setup will be waiting here."),
        ),
        ExtensionStatus::UpdateRequired => (t("Update the extension"), t("Install the update, then sign out and back in.")),
        ExtensionStatus::ExtensionsDisabled => (
            t("Allow GNOME extensions"),
            t("Open GNOME Extensions and turn on extensions, then check again."),
        ),
        ExtensionStatus::Disabled => (
            t("Enable the extension"),
            t("Enable T3 Code SnapShots to start capturing windows."),
        ),
        ExtensionStatus::Enabled => (t("Capture is ready"), t("Next, choose your shortcut.")),
        ExtensionStatus::Unsupported => (
            t("Automatic capture isn't available"),
            t("Use Take snapshot from the command palette to choose a window."),
        ),
        ExtensionStatus::Error => (
            t("Couldn't set up the extension"),
            t("Check T3 Code SnapShots in GNOME Extensions, then try again."),
        ),
    }
}

/// `MacScreenRecordingIcon` / `MacAccessibilityIcon`: a gradient tile under white marks.
fn mac_icon(glyph: &'static str, top: u32, bottom: u32) -> Div {
    div()
        .relative()
        .size(px(32.))
        .flex_none()
        .rounded(px(7.))
        .border_1()
        .border_color(white().opacity(0.25))
        .bg(linear_gradient(
            180.,
            linear_color_stop(rgb(top), 0.),
            linear_color_stop(rgb(bottom), 1.),
        ))
        .child(svg().absolute().inset_0().size(px(32.)).path(glyph).text_color(white()))
}

impl SnapShotPane {
    fn dialog_mut(&mut self) -> Option<&mut Dialog> {
        self.dialog.as_mut()
    }

    fn change_step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.stop_recording(cx);
        if let Some(dialog) = self.dialog_mut() {
            dialog.checked = false;
            dialog.step = step;
        }
        cx.notify();
    }

    fn check_again(&mut self, cx: &mut Context<Self>) {
        if self.dialog_busy(cx) {
            return;
        }
        if let Some(dialog) = self.dialog_mut() {
            dialog.checking = true;
            dialog.checked = false;
        }
        let weak = cx.entity().downgrade();
        self.refresh(
            move |state, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if let Some(dialog) = this.dialog_mut() {
                        dialog.checking = false;
                        dialog.checked = state.is_some();
                    }
                    cx.notify();
                });
            },
            cx,
        );
        cx.notify();
    }

    fn dialog_busy(&self, _: &App) -> bool {
        self.busy || self.dialog.as_ref().is_some_and(|d| d.checking || d.config_busy)
    }

    pub(super) fn render_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let wizard = self.wizard(cx)?;
        let state = self.state(cx)?.clone();
        if self.dialog.is_none() {
            self.dialog = Some(Dialog {
                step: logic::initial_step(&state, Some(wizard.initial)),
                checking: false,
                checked: false,
                config_busy: false,
                advanced: false,
            });
        }
        let dialog = self.dialog.clone()?;
        let theme = cx.theme().clone();
        let settings = self.settings(cx);
        let busy = self.dialog_busy(cx);
        let backend = logic::backend(&state);
        let config_shortcut = matches!(backend, SetupBackend::Niri | SetupBackend::Hyprland);
        let desktop = logic::desktop_name(&state);
        let extension = state.gnome_extension.clone();
        let helper_backend = matches!(backend, SetupBackend::Kde | SetupBackend::Hyprland);
        let helper = if backend == SetupBackend::Hyprland {
            state.hyprland_helper.clone()
        } else {
            state.kde_helper.clone()
        };
        let (install_helper, remove_helper) = if backend == SetupBackend::Hyprland {
            (SetupAction::InstallHyprlandHelper, SetupAction::RemoveHyprlandHelper)
        } else {
            (SetupAction::InstallKdeHelper, SetupAction::RemoveKdeHelper)
        };
        let access_ready = logic::access_ready(&state);
        let mac = state.mac_permissions;
        let mac_ready = logic::mac_permissions_ready(&state, settings.include_accessibility);
        let shortcut_changed = self.changed(cx);
        let shortcut_ready = logic::shortcut_ready(&state, shortcut_changed);
        let can_save = self.can_save_shortcut(cx);
        let extension_status = extension.as_ref().map(|e| e.status);
        let install = matches!(extension_status, Some(ExtensionStatus::NotInstalled | ExtensionStatus::UpdateRequired));
        let enable = extension_status == Some(ExtensionStatus::Disabled);
        let helper_status = helper.as_ref().map(|h| h.status);
        let error = self
            .setup_error
            .clone()
            .or_else(|| self.store.read(cx).refresh_error.clone())
            .map(|(_, message)| message);

        let (access_title, access_description) = if state.message.is_some() && mac.is_none() {
            (t("Let's try that again"), t("Couldn't check snapshots. Try again to continue."))
        } else if backend == SetupBackend::Gnome && let Some(extension) = &extension {
            if extension.status == ExtensionStatus::Enabled && !access_ready {
                (t("Check capture access"), t("The extension isn't ready yet. Try again in a moment."))
            } else {
                gnome_copy(extension.status)
            }
        } else if helper_backend {
            match helper_status {
                Some(HelperStatus::Ready) => (t("Capture is ready"), t("Next, choose your shortcut.")),
                Some(HelperStatus::Error) => (
                    t("Let's fix capture access"),
                    t("Try reinstalling the capture helper, then check again."),
                ),
                status => (
                    if status == Some(HelperStatus::UpdateRequired) {
                        t("Update the capture helper")
                    } else {
                        t("Allow snapshots")
                    },
                    t("T3 Code's capture helper lets you capture other apps and return to your draft. It's included with T3 Code."),
                ),
            }
        } else if backend == SetupBackend::Niri {
            (t("Capture is ready"), t("Next, choose your shortcut."))
        } else if backend == SetupBackend::Picker {
            (
                t("Choose a window each time"),
                t("Your desktop doesn't support automatic capture. You'll choose the window to capture instead."),
            )
        } else {
            (
                t("Allow snapshots"),
                if backend == SetupBackend::Portal {
                    t("Your desktop may ask for permission when you first capture.")
                } else if mac.is_some() {
                    if mac_ready {
                        t("Test a snapshot of the current window. If macOS asks to bypass its window picker, choose Allow. The test image is discarded.")
                    } else {
                        t("Allow each permission, then continue.")
                    }
                } else {
                    t("Allow access when prompted to start capturing windows.")
                },
            )
        };
        let (title, description) = match dialog.step {
            Step::Access => (access_title, access_description),
            Step::Shortcut => (
                t("Choose your shortcut"),
                if config_shortcut {
                    t("Click the shortcut, then press the keys you want.")
                } else if state.mode == Mode::Portal {
                    t("Choose your keys, then approve the permission prompt if asked.")
                } else {
                    t("Use both Shift keys, or record a different shortcut.")
                },
            ),
        };
        let mut details: Vec<String> = Vec::new();
        let mut push = |detail: Option<String>| {
            if let Some(detail) = detail
                && !details.contains(&detail)
            {
                details.push(detail);
            }
        };
        push(error.clone());
        if dialog.step == Step::Access {
            push(state.message.clone());
            push(
                extension
                    .as_ref()
                    .filter(|e| {
                        backend == SetupBackend::Gnome
                            && matches!(e.status, ExtensionStatus::Error | ExtensionStatus::Unsupported)
                    })
                    .map(|e| e.message.clone()),
            );
            push(
                helper
                    .as_ref()
                    .filter(|h| helper_backend && h.status == HelperStatus::Error)
                    .map(|h| h.message.clone()),
            );
        }

        let step_index = if dialog.step == Step::Access { 0 } else { 1 };
        let steps = [
            t_ctx("Access", "setup step: capture permissions"),
            t_ctx("Shortcut", "setup step: keyboard shortcut"),
        ];
        let stepper = h_flex()
            .gap_1()
            .p_1()
            .rounded(px(12.))
            .bg(theme.background)
            .border_1()
            .border_color(theme.foreground.opacity(0.05))
            .children(steps.iter().enumerate().map(|(index, label)| {
                let current = index == step_index;
                let done = index < step_index;
                let disabled = busy || index > step_index;
                let ring = theme.foreground.opacity(0.1);
                let circle = div()
                    .size(px(20.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .map(|d| {
                        if done {
                            d.bg(theme.primary)
                                .border_color(theme.primary)
                                .text_color(theme.primary_foreground)
                                .child(lucide(Lucide::Check).size(px(16.)))
                        } else if current {
                            d.bg(theme.background.blend(theme.primary.opacity(0.1)))
                                .border_color(theme.primary.opacity(0.3))
                                .text_color(theme.primary)
                                .child((index + 1).to_string())
                        } else {
                            d.bg(theme.popover)
                                .border_color(ring)
                                .text_color(theme.muted_foreground)
                                .child((index + 1).to_string())
                        }
                    });
                let card = theme.popover;
                div()
                    .id(SharedString::from(format!("snap-shot-setup-step-{index}")))
                    .flex_1()
                    .min_w_0()
                    .h(px(36.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(8.))
                    .when(current, |d| {
                        d.bg(card)
                            .border_1()
                            .border_color(theme.foreground.opacity(0.05))
                            .shadow(dialog::control_shadow())
                    })
                    .when(!current && !disabled, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(card))
                            .on_click(cx.listener(|this, _, _, cx| this.change_step(Step::Access, cx)))
                    })
                    .child(circle)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if current { theme.foreground } else { theme.muted_foreground })
                            .child(label.clone()),
                    )
                    .into_any_element()
            }));

        let muted = theme.muted_foreground;
        let xs_button = |id: &'static str, label: String, variant: Variant, enabled: bool, cx: &App| {
            dialog::button_with(id, None, label, variant, enabled, cx).h(px(24.)).px(px(7.)).tw_xs()
        };
        let mut panel: Vec<AnyElement> = vec![v_flex()
            .gap_2()
            .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(title))
            .child(div().tw_sm().text_color(muted).child(description))
            .into_any_element()];
        match dialog.step {
            Step::Access => {
                if dialog.checked && !busy && error.is_none() {
                    panel.push(div().tw_xs().text_color(muted).child(logic::check_message(&state)).into_any_element());
                }
                if let Some(permissions) = mac {
                    let row = |id: &'static str, icon: Div, title: String, description: String, granted: bool, action: SetupAction, cx: &mut Context<Self>| {
                        h_flex()
                            .gap_3()
                            .px_3()
                            .py_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme.border)
                            .child(icon)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(title))
                                    .child(div().tw_xs().text_color(muted).child(description)),
                            )
                            .child(if granted {
                                h_flex()
                                    .gap_1()
                                    .tw_xs()
                                    .text_color(crate::theme::extra(cx).success_foreground)
                                    .child(lucide(Lucide::CircleCheck).size(px(16.)))
                                    .child(t_jsx_ctx_allowed())
                                    .into_any_element()
                            } else {
                                crate::ui::settings::kit::outline_button_xs(id, None, t_jsx_ctx_allow(), !busy, cx)
                                    .when(!busy, |b| b.on_click(cx.listener(move |this, _, _, cx| this.setup(action, cx))))
                                    .into_any_element()
                            })
                            .into_any_element()
                    };
                    let screen = row(
                        "snap-shot-allow-screen",
                        mac_icon("app-icons/MacScreenRecordingGlyph.svg", 0xff6972, 0xff2938),
                        t("Screen Recording"),
                        t("Capture the window you're using."),
                        permissions.screen_recording,
                        SetupAction::AllowScreenRecording,
                        cx,
                    );
                    let accessibility = row(
                        "snap-shot-allow-accessibility",
                        mac_icon("app-icons/MacAccessibilityGlyph.svg", 0x48b6ff, 0x0085ff),
                        t("Accessibility"),
                        if settings.include_accessibility {
                            t("Include text and controls from the captured app.")
                        } else {
                            t("Optional. Include text and controls from the captured app.")
                        },
                        permissions.accessibility,
                        SetupAction::AllowAccessibility,
                        cx,
                    );
                    panel.push(v_flex().gap_2().child(screen).child(accessibility).into_any_element());
                }
                if helper_backend && helper_status == Some(HelperStatus::Error) {
                    panel.push(
                        h_flex()
                            .child(
                                crate::ui::settings::kit::outline_button_xs("snap-shot-reinstall", None, t_jsx("Reinstall helper"), !busy, cx)
                                    .when(!busy, |b| b.on_click(cx.listener(move |this, _, _, cx| this.setup(install_helper, cx)))),
                            )
                            .into_any_element(),
                    );
                }
            }
            Step::Shortcut if config_shortcut => {
                panel.push(self.render_config(&state, busy || !access_ready, window, cx));
            }
            Step::Shortcut => {
                let label = (!shortcut_changed).then(|| state.shortcut_label.clone()).flatten();
                let input = self.render_recorder(
                    "snap-shot-setup-shortcut",
                    &self.display_shortcut(cx),
                    label.as_deref(),
                    state.mode != Mode::Portal,
                    !busy,
                    |this, window, cx| this.start_recording(window, cx),
                    cx,
                );
                let status = self.shortcut_status(cx);
                let retry = !shortcut_changed
                    && !state.shortcut_registered
                    && state.shortcut_pending != Some(true)
                    && state.shortcut_can_retry != Some(false)
                    && state.shortcut.pair().is_none();
                panel.push(
                    v_flex()
                        .gap_3()
                        .child(h_flex().child(input))
                        .children(status.map(|s| div().tw_xs().text_color(muted).child(s)))
                        .when(retry, |v| {
                            v.child(
                                h_flex().child(
                                    dialog::button_with(
                                        "snap-shot-setup-retry",
                                        None,
                                        if state.mode == Mode::Portal { t("Shortcut permissions") } else { t("Try again") },
                                        Variant::Ghost,
                                        !busy,
                                        cx,
                                    )
                                    .h(px(28.))
                                    .px(px(9.))
                                    .when(!busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.setup(SetupAction::RetryShortcut, cx)))),
                                ),
                            )
                        })
                        .into_any_element(),
                );
            }
        }
        if dialog.step == Step::Shortcut && !access_ready {
            panel.push(
                div()
                    .tw_sm()
                    .text_color(theme.danger)
                    .child(t_jsx("Capture needs attention. Go back to check access."))
                    .into_any_element(),
            );
        }
        if error.is_some() {
            panel.push(
                div()
                    .tw_sm()
                    .text_color(theme.danger)
                    .child(t_jsx("Couldn't finish this step. Try again or check Advanced for help."))
                    .into_any_element(),
            );
        }
        let advanced_extras = dialog.step == Step::Access && (backend == SetupBackend::Gnome || helper_backend);
        if !details.is_empty() || advanced_extras {
            let open = dialog.advanced;
            let mut body: Vec<AnyElement> = details
                .iter()
                .map(|detail| div().child(detail.clone()).into_any_element())
                .collect();
            if advanced_extras {
                body.push(div().child(t_jsx("Included with T3 Code. No download needed.")).into_any_element());
            }
            if dialog.step == Step::Access && backend == SetupBackend::Gnome && extension_status == Some(ExtensionStatus::Enabled) {
                body.push(
                    h_flex()
                        .child(
                            xs_button("snap-shot-disable-extension", t_jsx("Disable extension"), Variant::Ghost, !busy, cx)
                                .when(!busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.setup(SetupAction::DisableExtension, cx)))),
                        )
                        .into_any_element(),
                );
            }
            if dialog.step == Step::Access && helper_backend && helper_status != Some(HelperStatus::NotInstalled) {
                body.push(
                    h_flex()
                        .child(
                            xs_button("snap-shot-remove-helper", t_jsx("Remove capture helper"), Variant::Ghost, !busy, cx)
                                .when(!busy, |b| b.on_click(cx.listener(move |this, _, _, cx| this.setup(remove_helper, cx)))),
                        )
                        .into_any_element(),
                );
            }
            panel.push(
                v_flex()
                    .tw_xs()
                    .text_color(muted)
                    .child(
                        h_flex()
                            .id("snap-shot-setup-advanced")
                            .gap_1()
                            .cursor_pointer()
                            .child(lucide(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).size(px(12.)))
                            .child(t_jsx("Advanced"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(dialog) = this.dialog_mut() {
                                    dialog.advanced = !dialog.advanced;
                                }
                                cx.notify();
                            })),
                    )
                    .when(open, |v| v.child(v_flex().mt_3().gap_3().children(body)))
                    .into_any_element(),
            );
        }

        let footer_button = |id: &'static str, label: String, variant: Variant, enabled: bool, cx: &App| {
            dialog::button_with(id, None, label, variant, enabled, cx)
        };
        let mut footer: Vec<AnyElement> = Vec::new();
        if dialog.step != Step::Access {
            footer.push(
                footer_button("snap-shot-setup-back", t_jsx("Back"), Variant::Ghost, !busy, cx)
                    .when(!busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.change_step(Step::Access, cx))))
                    .into_any_element(),
            );
        }
        footer.push(
            footer_button(
                "snap-shot-setup-close",
                if wizard.was_enabled { t("Close") } else { t("Finish later") },
                Variant::Ghost,
                !busy,
                cx,
            )
            .when(!busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.close_setup(false, cx))))
            .into_any_element(),
        );
        let checking = dialog.checking;
        let primary: Option<AnyElement> = match dialog.step {
            Step::Access if helper_backend && !access_ready && helper_status != Some(HelperStatus::Ready) => {
                let label = if checking {
                    t("Checking…")
                } else if busy {
                    t("Installing…")
                } else {
                    match helper_status {
                        Some(HelperStatus::Error) => t("Check again"),
                        Some(HelperStatus::UpdateRequired) => t("Update helper"),
                        _ => t("Install helper"),
                    }
                };
                let error_state = helper_status == Some(HelperStatus::Error);
                Some(
                    footer_button("snap-shot-setup-helper", label, Variant::Primary, !busy, cx)
                        .when(!busy, |b| {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                if error_state {
                                    this.check_again(cx)
                                } else {
                                    this.setup(install_helper, cx)
                                }
                            }))
                        })
                        .into_any_element(),
                )
            }
            Step::Access if backend == SetupBackend::Gnome && !access_ready && extension_status != Some(ExtensionStatus::Enabled) => {
                let label = if checking {
                    t("Checking…")
                } else if busy {
                    if install {
                        t("Installing…")
                    } else if enable {
                        t("Enabling…")
                    } else {
                        t("Working…")
                    }
                } else if install {
                    if extension_status == Some(ExtensionStatus::UpdateRequired) {
                        t("Update extension")
                    } else {
                        t("Install extension")
                    }
                } else if enable {
                    t("Enable extension")
                } else {
                    t("Check again")
                };
                Some(
                    footer_button("snap-shot-setup-extension", label, Variant::Primary, !busy, cx)
                        .when(!busy, |b| {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                if install {
                                    this.setup(SetupAction::InstallExtension, cx)
                                } else if enable {
                                    this.setup(SetupAction::EnableExtension, cx)
                                } else {
                                    this.check_again(cx)
                                }
                            }))
                        })
                        .into_any_element(),
                )
            }
            Step::Access => {
                let label = if busy {
                    t("Working…")
                } else if mac.is_some() {
                    t("Test capture and continue")
                } else if backend == SetupBackend::Direct {
                    t("Allow capture")
                } else if !access_ready {
                    t("Try again")
                } else {
                    t("Continue")
                };
                let enabled = mac_ready && !busy;
                Some(
                    footer_button("snap-shot-setup-continue", label, Variant::Primary, enabled, cx)
                        .when(enabled, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.enable_for_setup(
                                    |this, ready, cx| {
                                        if ready {
                                            this.change_step(Step::Shortcut, cx)
                                        }
                                    },
                                    cx,
                                )
                            }))
                        })
                        .into_any_element(),
                )
            }
            Step::Shortcut if !config_shortcut => {
                let enabled = !busy && access_ready && if shortcut_changed { can_save } else { shortcut_ready };
                let label = if busy {
                    t("Saving…")
                } else if shortcut_changed {
                    t("Save and finish")
                } else {
                    t("Done")
                };
                Some(
                    footer_button("snap-shot-setup-done", label, Variant::Primary, enabled, cx)
                        .when(enabled, |b| {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                if shortcut_changed {
                                    this.save_shortcut(
                                        |this, ok, cx| {
                                            if ok {
                                                this.close_setup(true, cx)
                                            }
                                        },
                                        cx,
                                    )
                                } else {
                                    this.close_setup(true, cx)
                                }
                            }))
                        })
                        .into_any_element(),
                )
            }
            Step::Shortcut => None,
        };
        footer.extend(primary);

        let header_title = match desktop {
            Some(desktop) => t_with("Set up snapshots for {desktop}", &[("desktop", desktop)]),
            None => t("Set up snapshots"),
        };
        let escape = cx.entity().downgrade();
        let viewport = window.viewport_size();
        let popup = dialog::popup("snap-shot-setup-popup", 576., cx).child(
            v_flex()
                .id("snap-shot-setup-scroll")
                .max_h(viewport.height - px(32.))
                .overflow_y_scroll()
                .child(
                v_flex()
                    .gap_2()
                    .px_6()
                    .pt_6()
                    .pb_3()
                    .child(div().tw(20., 27.5).font_weight(FontWeight::SEMIBOLD).child(header_title))
                    .child(stepper),
            )
            .child(
                v_flex()
                    .px_6()
                    .py_5()
                    .gap_4()
                    .tw_sm()
                    .bg(theme.background.opacity(0.8))
                    .border_t_1()
                    .border_b_1()
                    .border_color(theme.foreground.opacity(0.05))
                    .children(panel),
            )
            .child(h_flex().justify_end().gap_2().px_6().py_4().children(footer)),
            )
            .when(!busy, |p| {
                p.child(dialog::close_button("snap-shot-setup-x", cx).on_click(cx.listener(|this, _, _, cx| this.close_setup(false, cx))))
            });
        let overlay = dialog::overlay("snap-shot-setup", cx)
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    let _ = escape.update(cx, |this, cx| {
                        if !this.dialog_busy(cx) {
                            this.close_setup(false, cx)
                        }
                    });
                }
            })
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.dialog_busy(cx) {
                    this.close_setup(false, cx)
                }
            }))
            .child(popup);
        Some(
            deferred(
                anchored()
                    .position(point(px(0.), px(0.)))
                    .child(div().w(viewport.width).h(viewport.height).child(overlay)),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

fn t_jsx_ctx_allowed() -> String {
    crate::i18n::t_jsx_ctx("Allowed", "permission status")
}

fn t_jsx_ctx_allow() -> String {
    crate::i18n::t_jsx_ctx("Allow", "verb, grant a permission")
}

