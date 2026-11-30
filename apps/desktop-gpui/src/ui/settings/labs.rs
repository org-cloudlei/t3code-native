//! Labs (`LabsSettingsPanel.tsx`): the beta switches, their links to other settings pages, and
//! the agent feedback mode.

use super::kit::{self, choice};
use super::panes::pretty;
use super::{Pane, SettingsView, patch};
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

const SIMLOCK_URL: &str = "https://incubator.callstack.com/simlock/";
const DEFAULT_SKIPPED_RUNS: u64 = 500;
const MAX_SKIPPED_RUNS: u64 = 10_000;

/// Where an inline link in a description goes.
#[derive(Clone, Copy)]
enum Link {
    Pane(Pane),
    Url(&'static str),
}

const FEEDBACK_MODES: [(&str, &str, &str); 3] = [
    ("off", "Off", "Agents send no feedback to the T3 team."),
    (
        "on-request",
        "When I ask",
        "When you ask, agents show you a short report about T3 Code and send it to the T3 team if you approve.",
    ),
    (
        "auto",
        "Automatic",
        "Agents also report T3 Code problems they hit on their own, such as a T3 tool that failed.",
    ),
];

impl SettingsView {
    /// A description with underlined links (`<Link className="underline underline-offset-2">`).
    fn linked(
        &self,
        id: &'static str,
        parts: &[(&'static str, Option<Link>)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut text = String::new();
        let mut ranges = Vec::new();
        let mut links = Vec::new();
        for (part, link) in parts {
            let start = text.len();
            text.push_str(part);
            if let Some(link) = link {
                ranges.push(start..text.len());
                links.push(*link);
            }
        }
        let underline = HighlightStyle {
            underline: Some(UnderlineStyle {
                thickness: px(1.),
                color: None,
                wavy: false,
            }),
            ..Default::default()
        };
        let styled = StyledText::new(text)
            .with_highlights(ranges.iter().map(|range| (range.clone(), underline)));
        let view = cx.entity().downgrade();
        InteractiveText::new(id, styled)
            .on_click(ranges, move |index, window, cx| match links[index] {
                Link::Pane(pane) => {
                    let _ = view.update(cx, |this, cx| this.select(pane, window, cx));
                }
                Link::Url(url) => cx.open_url(url),
            })
            .into_any_element()
    }

    pub(super) fn commit_skipped_runs(&mut self, text: &str, cx: &mut Context<Self>) {
        let kept = self
            .settings(cx)
            .get("workflowSkippedRunsKept")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_SKIPPED_RUNS);
        if let Ok(value) = text.parse::<u64>()
            && value <= MAX_SKIPPED_RUNS
            && value != kept
        {
            patch(&self.stores, json!({"workflowSkippedRunsKept": value}));
        }
        cx.notify();
    }

    pub(super) fn render_labs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let settings = self.settings(cx).clone();
        let capabilities = self
            .stores
            .config
            .read(cx)
            .config
            .raw
            .pointer("/environment/capabilities")
            .cloned()
            .unwrap_or(Value::Null);
        let flag = |key: &str| settings.get(key) == Some(&json!(true));
        let boring = self.client("boringSidebarEnabled", cx) == json!(true);
        let multiline = self.client("boringSidebarMultilineRows", cx) == json!(true);
        let device_switch = |id: &'static str, key: &'static str, on: bool, cx: &App| {
            let stores = self.stores.clone();
            kit::switch(
                id,
                on,
                true,
                move |checked, _, cx| {
                    stores.prefs.update(cx, |store, cx| {
                        store.update(
                            |prefs| {
                                if checked {
                                    prefs.client.insert(key.into(), json!(true));
                                } else {
                                    prefs.client.remove(key);
                                }
                            },
                            cx,
                        )
                    })
                },
                cx,
            )
        };
        let boring_row = kit::row("boring-sidebar", "Boring sidebar (group by project)")
            .desc(pretty("Group sidebar threads into project folders. Pinned threads stay on top, and Snoozed and Settled stay below the folders."))
            .control(device_switch("boring-sidebar", "boringSidebarEnabled", boring, cx))
            .when(boring, |row| {
                row.child(
                    div()
                        .mt_2()
                        .mb_2()
                        .border_l_2()
                        .border_color(theme.border.opacity(0.6))
                        .pl_3()
                        // The inner row is `px-0 py-2`; the kit row pads 16 by 12.
                        .child(div().mx(px(-16.)).my(px(-4.)).child(
                            kit::row("boring-sidebar-multiline", "Two-line folder rows")
                                .desc(pretty("Show folder threads on two lines: the title, then the items you place on the sidebar thread card in Appearance."))
                                .control(device_switch(
                                    "boring-sidebar-multiline",
                                    "boringSidebarMultilineRows",
                                    multiline,
                                    cx,
                                )),
                        )),
                )
            });
        let mut rows: Vec<AnyElement> = vec![boring_row.into_any_element()];
        rows.push(
            self.server_flag(
                "guest-links",
                "Guest links",
                self.linked(
                    "guest-links-description",
                    &[
                        ("Share a thread with a guest who watches it live in a browser and sends messages you approve. Needs T3 Connect: sign in and link this machine in ", None),
                        ("Sharing & access", Some(Link::Pane(Pane::Access))),
                        (". Turning it off stops every guest link.", None),
                    ],
                    cx,
                ),
                "guestSharingEnabled",
                false,
                cx,
            )
            .into_any_element(),
        );
        rows.push(
            self.server_flag(
                "linked-environments-beta",
                "Linked environments",
                self.linked(
                    "linked-environments-description",
                    &[
                        ("Let agents here work on your other machines, and theirs here. Turn it on for each machine, then link them in ", None),
                        ("Connections", Some(Link::Pane(Pane::Environments))),
                        (". While off, nothing new starts over a link; running tasks finish.", None),
                    ],
                    cx,
                ),
                "linkedEnvironmentsEnabled",
                false,
                cx,
            )
            .into_any_element(),
        );
        rows.push(
            self.server_flag(
                "workflows-beta",
                "Workflows",
                pretty("Run multi-step workflows from files in the workflows folder of this server's T3 home. Open them from the command palette. While off, nothing in that folder runs; runs wait until it is on again."),
                "workflowsEnabled",
                false,
                cx,
            )
            .into_any_element(),
        );
        if flag("workflowsEnabled") {
            let kept = settings
                .get("workflowSkippedRunsKept")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_SKIPPED_RUNS);
            let input = self.panes.skipped_runs.clone();
            if !input.read(cx).focus_handle(cx).is_focused(window)
                && input.read(cx).value().as_ref() != kept.to_string()
            {
                input.update(cx, |state, cx| {
                    state.set_value(kept.to_string(), window, cx)
                });
            }
            let reset = self.stores.clone();
            rows.push(
                kit::row("workflow-skipped-runs", "Skipped runs kept")
                    .desc(pretty("How many skipped runs each workflow keeps in its history. Older skipped runs are deleted; runs that did something are always kept."))
                    .marker(self.default_marker(
                        "workflow-skipped-runs",
                        kept != DEFAULT_SKIPPED_RUNS,
                        kept.to_string(),
                        DEFAULT_SKIPPED_RUNS.to_string(),
                        cx,
                    ))
                    .reset(kept != DEFAULT_SKIPPED_RUNS, move |_, _| {
                        patch(&reset, json!({"workflowSkippedRunsKept": DEFAULT_SKIPPED_RUNS}))
                    })
                    .control(kit::input_field(&input, 94., true, cx))
                    .into_any_element(),
            );
        }
        rows.push(
            self.server_flag(
                "prompt-suggestions-beta",
                "Suggest next prompt",
                pretty("Show a predicted next message in the empty composer after a Claude or Codex turn. Tab uses it. Each is an extra cached request on your plan. Needs Codex 0.165+. Claude threads update on restart."),
                "promptSuggestionsEnabled",
                false,
                cx,
            )
            .into_any_element(),
        );
        rows.push(
            self.server_flag(
                "simlock-hosts",
                "Simlock device hosts (alpha)",
                self.linked(
                    "simlock-description",
                    &[
                        (
                            "Let the Device panel lease simulators and emulators from your own ",
                            None,
                        ),
                        ("Simlock", Some(Link::Url(SIMLOCK_URL))),
                        (" pool, added in ", None),
                        ("Devices", Some(Link::Pane(Pane::Devices))),
                        (
                            ". An alpha that may change or break. T3 Code never installs Simlock.",
                            None,
                        ),
                    ],
                    cx,
                ),
                "simlockDeviceHostsEnabled",
                false,
                cx,
            )
            .into_any_element(),
        );
        if capabilities.get("fastWorktreeCheckout") == Some(&json!(true)) {
            rows.push(
                self.server_flag(
                    "worktree-fast-checkout",
                    "Fast worktree checkout",
                    pretty("On a Mac, clone new worktrees from a checkout cached in the T3 home folder instead of writing every file. Uses Git’s normal checkout when it can’t. Turning it off deletes the cache."),
                    "fastWorktreeCheckout",
                    false,
                    cx,
                )
                .into_any_element(),
            );
        }
        if capabilities.get("agentFeedback") == Some(&json!(true)) {
            let mode = settings
                .pointer("/agentFeedback/mode")
                .and_then(Value::as_str)
                .unwrap_or("off");
            let (_, label, description) = FEEDBACK_MODES
                .iter()
                .find(|(key, ..)| *key == mode)
                .copied()
                .unwrap_or(FEEDBACK_MODES[0]);
            let pick = self.stores.clone();
            rows.push(
                kit::row("agent-feedback", "Agent feedback")
                    .desc(pretty(description))
                    .marker(self.default_marker("agent-feedback", mode != "off", label, "Off", cx))
                    .select(kit::select(
                        "agent-feedback",
                        FEEDBACK_MODES
                            .iter()
                            .map(|(k, l, _)| choice(*k, *l))
                            .collect(),
                        mode,
                        move |value, _, _| {
                            patch(&pick, json!({"agentFeedback": {"mode": value.as_ref()}}))
                        },
                    ))
                    .into_any_element(),
            );
        }
        vec![kit::section("Beta").children(rows).into_any_element()]
    }
}
