//! Link several environments (`LinkSeveralEnvironments.tsx`): links the machines this app
//! already reaches in one go, each with a pairing code minted on that machine and handed
//! straight to the linking environment.

use super::environments::EnvironmentsPane;
use super::linked::{PeerLinks, access_picker, batch_machine, check_row, link_on, linkable_machines, mint_code};
use crate::environment::EnvId;
use crate::environment::link_batch::{
    self, Attempt, Back, BackOffer, BatchMachine, Block, ListState, Outcome, block_label, failure_label,
};
use crate::i18n::{t, t_ctx, t_with};
use crate::state::Stores;
use crate::ui::details::overlay;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::kit::jsx;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub(super) struct LinkSeveralDialog {
    stores: Stores,
    pane: WeakEntity<EnvironmentsPane>,
    source: EnvId,
    /// Machines picked before the dialog opened, such as on the map.
    preset: Option<Vec<EnvId>>,
    /// Lists only the preset machines: they were picked for this link, not as a suggestion.
    preset_only: bool,
    selected: HashSet<EnvId>,
    access: String,
    outcomes: HashMap<EnvId, Outcome>,
    linking: HashSet<EnvId>,
    also_link_back: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// What the dialog lists, from the pane's sessions and link lists.
struct Listing {
    candidates: Vec<(BatchMachine, Option<Block>, gpui_kit::assets::IconName)>,
    links: ListState,
    links_error: Option<String>,
    back_source: Option<BatchMachine>,
    back: HashMap<EnvId, BackOffer>,
}

impl LinkSeveralDialog {
    pub(super) fn open(
        stores: &Stores,
        pane: WeakEntity<EnvironmentsPane>,
        source: &EnvId,
        preset: Option<Vec<EnvId>>,
        preset_only: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(pane_entity) = pane.upgrade() else { return };
        // The discovery asks T3 Connect for the account's machines only once something asked.
        let discovery = &stores.environments.read(cx).cloud.discovery;
        if stores.environments.read(cx).cloud.signed_in() && discovery.environments.is_empty() && !discovery.refreshing {
            stores.refresh_relay_discovery(cx);
        }
        let dialog = cx.new(|cx| Self {
            stores: stores.clone(),
            pane,
            source: source.clone(),
            selected: preset.iter().flatten().cloned().collect(),
            preset,
            preset_only,
            access: "approval-required".into(),
            outcomes: HashMap::new(),
            linking: HashSet::new(),
            also_link_back: false,
            focus: cx.focus_handle(),
            _subscriptions: vec![
                cx.observe(&pane_entity, |_, _, cx| cx.notify()),
                cx.observe(&stores.environments, |_, _, cx| cx.notify()),
            ],
        });
        let focus = dialog.read(cx).focus.clone();
        overlay::open(dialog.into(), &focus, window, cx);
    }

    fn listing(&self, cx: &mut Context<Self>) -> Option<Listing> {
        let pane = self.pane.upgrade()?;
        let views = self.stores.environment_views(cx);
        let (source, preset, preset_only) = (self.source.clone(), self.preset.clone(), self.preset_only);
        Some(pane.update(cx, |pane, cx| {
            pane.load_peer_links(std::slice::from_ref(&source), cx);
            let (links, links_error, list) = match pane.peer_links.get(&source) {
                Some(PeerLinks::Loaded(links)) => (ListState::Loaded, None, links.clone()),
                Some(PeerLinks::Failed(error)) => (ListState::Failed, Some(error.clone()), Vec::new()),
                _ => (ListState::Loading, None, Vec::new()),
            };
            let known = linkable_machines(&pane.stores, Some(&source), &list, &views, cx);
            let machines: Vec<_> = known
                .into_iter()
                .filter(|m| !preset_only || preset.as_ref().is_some_and(|p| p.contains(&m.env)))
                .collect();
            let envs: Vec<EnvId> = machines.iter().map(|m| m.env.clone()).collect();
            pane.ensure_sessions(&envs, cx);
            let writable: HashSet<EnvId> = envs.iter().filter(|e| pane.session_grants(e, "access:write")).cloned().collect();
            let batch: Vec<BatchMachine> = machines.iter().map(|m| batch_machine(m, &pane.environment_id_of(&m.env, cx))).collect();
            let candidates: Vec<_> = link_batch::candidates(&batch, &writable, links)
                .into_iter()
                .zip(machines.iter().map(|m| m.icon))
                .map(|((machine, blocked), icon)| (machine, blocked, icon))
                .collect();
            let selectable: Vec<EnvId> = candidates
                .iter()
                .filter(|(m, blocked, _)| blocked.is_none() && !matches!(self.outcomes.get(&m.env), Some(Outcome::Linked { .. })))
                .map(|(m, _, _)| m.env.clone())
                .collect();
            let (back_source, back) = pane.link_back_offers(&source, &selectable, &views, cx);
            Listing { candidates, links, links_error, back_source, back }
        }))
    }

    fn selectable<'a>(&self, listing: &'a Listing) -> Vec<&'a BatchMachine> {
        listing
            .candidates
            .iter()
            .filter(|(m, blocked, _)| blocked.is_none() && !matches!(self.outcomes.get(&m.env), Some(Outcome::Linked { .. })))
            .map(|(m, _, _)| m)
            .collect()
    }

    fn busy(&self) -> bool {
        !self.linking.is_empty()
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.busy() {
            overlay::close(window, cx);
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(listing) = self.listing(cx) else { return };
        let chosen: Vec<BatchMachine> = self
            .selectable(&listing)
            .into_iter()
            .filter(|m| self.selected.contains(&m.env))
            .cloned()
            .collect();
        if self.busy() || chosen.is_empty() {
            return;
        }
        self.linking = chosen.iter().map(|m| m.env.clone()).collect();
        cx.notify();
        let back = (self.also_link_back)
            .then(|| {
                let source = listing.back_source.clone()?;
                let targets: HashSet<EnvId> = chosen
                    .iter()
                    .filter(|m| listing.back.get(&m.env) == Some(&BackOffer::Offered))
                    .map(|m| m.env.clone())
                    .collect();
                Some((source, targets))
            })
            .flatten();
        let (stores, source, access) = (self.stores.clone(), self.source.clone(), self.access.clone());
        cx.spawn(async move |this, cx| {
            // Each code is minted when its machine's turn comes, from the app's state then.
            let app = cx.clone();
            let mint = async |env: &EnvId, access: &str| {
                let minted = app.update(|cx| mint_code(&stores, env, access, cx));
                minted.await.ok()
            };
            let link = async |input: Value| link_on(&stores, &source, input).await;
            let back_link = async |env: &EnvId, input: Value| link_on(&stores, env, input).await;
            let back = back.as_ref().map(|(source, targets)| Back { source, targets: targets.clone(), link: back_link });
            let refresh = || {
                let _ = this.update(&mut cx.clone(), |this, cx| {
                    let _ = this.pane.update(cx, |pane, cx| pane.refresh_peer_links(&source, cx));
                });
            };
            let report = |env: &EnvId, outcome: &Outcome| {
                let _ = this.update(&mut cx.clone(), |this, cx| {
                    this.outcomes.insert(env.clone(), outcome.clone());
                    this.linking.remove(env);
                    cx.notify();
                });
            };
            let results = link_batch::run(&chosen, &access, mint, link, back, refresh, report).await;
            let _ = this.update(cx, |this, cx| {
                this.linking.clear();
                // What failed stays picked, so linking again retries only those.
                this.selected = link_batch::summary(&results).1.into_iter().collect();
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for LinkSeveralDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(listing) = self.listing(cx) else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let busy = self.busy();
        let source_label = self.stores.environment_view(&self.source, cx).map(|v| v.label);
        let selectable: Vec<EnvId> = self.selectable(&listing).into_iter().map(|m| m.env.clone()).collect();
        let chosen = selectable.iter().filter(|e| self.selected.contains(e)).count();
        let can_link_back = |env: &EnvId| listing.back.get(env) == Some(&BackOffer::Offered);
        let back_offered = listing.back_source.is_some() && selectable.iter().any(can_link_back);
        let one_way_only = selectable
            .iter()
            .filter(|e| self.selected.contains(e) && !can_link_back(e))
            .count();
        let (linked, failed) = link_batch::summary(&self.outcomes);
        let back_failed = self
            .outcomes
            .values()
            .filter(|o| matches!(o, Outcome::Linked { back: Some(Attempt::Failed { .. }) }))
            .count();
        // Picked on the map, but only another machine's link names them: this app has no
        // session there.
        let unlisted = self
            .preset
            .iter()
            .flatten()
            .filter(|id| !listing.candidates.iter().any(|(m, _, _)| &m.env == *id))
            .count();
        let title = match &source_label {
            None => t("Link several environments"),
            Some(source) => t_with("Link several machines from {source}", &[("source", source)]),
        };
        let note = |text: String| div().tw_xs().text_color(theme.muted_foreground).child(text);
        let mut body = v_flex().gap_4();
        if listing.candidates.is_empty() {
            body = body.child(div().tw_sm().text_color(theme.muted_foreground).child(jsx(if self.preset_only {
                "This app is not connected to any of the machines you picked."
            } else {
                "This app knows no other machines. Add them under Environments first."
            })));
        } else {
            let all = chosen == selectable.len() && !selectable.is_empty();
            let toggle_all = super::super::panes::xs_button(
                "link-several-all",
                None,
                t(if all { "Select none" } else { "Select all" }),
                Variant::GhostMuted,
                !busy && !selectable.is_empty(),
                cx,
            )
            .when(!busy && !selectable.is_empty(), |b| {
                let selectable = selectable.clone();
                b.on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = if all { HashSet::new() } else { selectable.iter().cloned().collect() };
                    cx.notify();
                }))
            });
            let mut list = v_flex()
                .gap(px(6.))
                .child(
                    h_flex()
                        .justify_between()
                        .gap_2()
                        .child(div().tw_xs().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(jsx("Machines")))
                        .child(toggle_all),
                );
            match listing.links {
                ListState::Loaded => {}
                ListState::Loading => {
                    list = list.child(note(jsx("Checking which machines are already linked…")));
                }
                ListState::Failed => {
                    let source = self.source.clone();
                    list = list.child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .tw_xs()
                            .child(div().text_color(theme.danger).child(t_with(
                                "Could not check which machines are already linked, so none can be picked: {error}",
                                &[("error", listing.links_error.as_deref().unwrap_or_default())],
                            )))
                            .child(
                                super::super::panes::xs_button("link-several-retry", None, jsx("Retry"), Variant::Outline, true, cx)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = this.pane.update(cx, |pane, cx| pane.refresh_peer_links(&source, cx));
                                    })),
                            ),
                    );
                }
            }
            let rows = listing.candidates.iter().map(|(machine, blocked, icon)| {
                let id = machine.env.clone();
                let outcome = self.outcomes.get(&id);
                let available = blocked.is_none() && !matches!(outcome, Some(Outcome::Linked { .. }));
                let back = match outcome {
                    Some(Outcome::Linked { back }) => back.as_ref(),
                    _ => None,
                };
                let failed_here = matches!(outcome, Some(Outcome::Failed { .. })) || matches!(back, Some(Attempt::Failed { .. }));
                let status = if self.linking.contains(&id) {
                    Some(t("Linking…"))
                } else {
                    match outcome {
                        Some(Outcome::Linked { back: Some(Attempt::Linked) }) => Some(t_ctx(
                            "Linked both ways",
                            "status of a machine that was just linked in both directions",
                        )),
                        Some(Outcome::Linked { back: Some(Attempt::Failed { .. }) }) => Some(t_ctx(
                            "Linked one way",
                            "status of a machine: the link to it was made, the link back from it failed",
                        )),
                        Some(Outcome::Linked { back: None }) => Some(t_ctx("Linked", "status of a machine that was just linked")),
                        Some(Outcome::Failed { failure, .. }) => Some(failure_label(*failure)),
                        None => blocked.map(block_label),
                    }
                };
                let checked = available && self.selected.contains(&id);
                let enabled = !busy && available;
                h_flex()
                    .id(SharedString::from(format!("link-several-{id}")))
                    .gap(px(10.))
                    .px_3()
                    .py_2()
                    .tw_sm()
                    .when(enabled, |d| {
                        d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            if !this.selected.remove(&id) {
                                this.selected.insert(id.clone());
                            }
                            cx.notify();
                        }))
                    })
                    .child(div().when(!enabled, |d| d.opacity(0.64)).child(super::super::access::checkbox(checked, cx)))
                    .child(lucide(*icon).size(px(16.)).flex_none().text_color(theme.muted_foreground))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().font_weight(FontWeight::MEDIUM).child(machine.label.clone()))
                            .children(match outcome {
                                Some(Outcome::Failed { detail: Some(detail), .. }) => {
                                    Some(div().tw_xs().text_color(theme.danger).child(detail.clone()))
                                }
                                _ => None,
                            })
                            .children(match back {
                                Some(Attempt::Failed { failure, detail }) => Some(div().tw_xs().text_color(theme.danger).child(t_with(
                                    "Could not link back: {reason}",
                                    &[("reason", &detail.clone().unwrap_or_else(|| failure_label(*failure)))],
                                ))),
                                _ => None,
                            }),
                    )
                    .children(status.map(|status| {
                        div()
                            .flex_none()
                            .tw_xs()
                            .text_color(if failed_here { theme.danger } else { theme.muted_foreground })
                            .child(status)
                    }))
            });
            let divider = theme.border;
            list = list.child(
                div()
                    .id("link-several-machines")
                    .max_h(px(288.))
                    .overflow_y_scroll()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(divider)
                    .children(rows.enumerate().map(|(index, row)| {
                        div().when(index > 0, |d| d.border_t_1().border_color(divider)).child(row)
                    })),
            );
            body = body.child(list);
        }
        if unlisted > 0 {
            body = body.child(note(t_with(
                "{count, plural, one {# machine needs a pairing code, so it is not listed.} other {# machines need a pairing code, so they are not listed.}}",
                &[("count", &unlisted.to_string())],
            )));
        }
        if !self.outcomes.is_empty() && !busy {
            let mut text = if failed.is_empty() {
                t_with(
                    "{linked, plural, one {Linked # machine.} other {Linked # machines.}}",
                    &[("linked", &linked.to_string())],
                )
            } else {
                t_with(
                    "Linked {linked} of {total}. The ones that failed stay selected, so you can try them again.",
                    &[("linked", &crate::i18n::number(linked)), ("total", &crate::i18n::number(self.outcomes.len()))],
                )
            };
            if back_failed > 0 {
                text.push(' ');
                text.push_str(&t_with(
                    "{count, plural, one {# machine could not link back.} other {# machines could not link back.}}",
                    &[("count", &back_failed.to_string())],
                ));
            }
            body = body.child(note(text));
        }
        let dialog = cx.entity().downgrade();
        body = body.child(access_picker(
            "link-several-access",
            &self.access,
            !busy,
            move |value, cx| {
                let _ = dialog.update(cx, |this, cx| {
                    this.access = value;
                    cx.notify();
                });
            },
            cx,
        ));
        if let (true, Some(source)) = (back_offered, &source_label) {
            let mut detail = t_with("Agents there can then work on {source} too.", &[("source", source)]);
            if self.also_link_back && one_way_only > 0 {
                detail.push(' ');
                detail.push_str(&t_with(
                    "{count, plural, one {# machine stays one-way.} other {# machines stay one-way.}}",
                    &[("count", &one_way_only.to_string())],
                ));
            }
            body = body.child(
                check_row(
                    "link-several-back",
                    self.also_link_back,
                    !busy,
                    t_with("Also link each machine back to {source}", &[("source", source)]),
                    detail,
                    cx,
                )
                .when(!busy, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| {
                        this.also_link_back ^= true;
                        cx.notify();
                    }))
                }),
            );
        }
        let done = !self.outcomes.is_empty();
        let show_submit = !(done && !busy && chosen == 0);
        dialog::overlay("link-several-dialog", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(window, cx);
                }
                if event.keystroke.key == "enter" {
                    this.submit(cx);
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .child(
                dialog::popup("link-several-popup", 448., cx)
                    .child(dialog::header(
                        title,
                        Some(jsx("Agents here can then launch, message and wait on threads on each machine you pick. Each appears under Authorized clients in that machine's Sharing & access, where it can be revoked.").into()),
                        cx,
                    ))
                    .child(div().px_6().pb_6().child(body))
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .px_6()
                            .pb_6()
                            .child(
                                dialog::button_with(
                                    "link-several-cancel",
                                    None,
                                    t(if done { "Done" } else { "Cancel" }),
                                    Variant::Outline,
                                    !busy,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                            )
                            .when(show_submit, |d| {
                                d.child(
                                    dialog::button_with(
                                        "link-several-submit",
                                        None,
                                        if busy {
                                            t("Linking…")
                                        } else {
                                            t_with(
                                                "{count, plural, one {Link # machine} other {Link # machines}}",
                                                &[("count", &chosen.to_string())],
                                            )
                                        },
                                        Variant::Primary,
                                        !busy && chosen > 0,
                                        cx,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                                )
                            }),
                    )
                    .child(
                        dialog::close_button("link-several-close", cx)
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
            .into_any_element()
    }
}

/// The section header's "Link several…" button.
pub(super) fn action(stores: &Stores, pane: WeakEntity<EnvironmentsPane>, source: &EnvId, cx: &App) -> AnyElement {
    let (stores, source) = (stores.clone(), source.clone());
    super::super::panes::xs_button(
        SharedString::from(format!("link-several-{source}")),
        None,
        jsx("Link several…"),
        Variant::Outline,
        true,
        cx,
    )
    .on_click(move |_, window, cx| LinkSeveralDialog::open(&stores, pane.clone(), &source, None, false, window, cx))
    .into_any_element()
}

