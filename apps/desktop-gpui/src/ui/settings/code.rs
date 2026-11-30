//! The Code pages: Projects, Source control & issues, and Worktrees (`ProjectsSettings.tsx`,
//! `SourceControlSettings.tsx`, `SourceControlWritingSettings.tsx`, `WorktreesSettings.tsx`,
//! `BranchNamingSettings.tsx`, `StorageSettings.tsx`).

use super::kit::{self, Row, choice};
use super::{SettingsView, patch};
use crate::model::str_field;
use crate::theme;
use crate::ui::widgets::{Typography, lucide, project_badge, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

/// `storageCleanup` defaults (`StorageCleanupSettings`).
fn cleanup_default(key: &str) -> Value {
    match key {
        "worktreeKeepWhen" => json!("uncommitted-changes"),
        "worktreeAfterDays" | "worktreeSettledAfterDays" => Value::Null,
        _ => json!(false),
    }
}

impl SettingsView {
    fn cleanup(&self, key: &str, cx: &App) -> Value {
        self.settings(cx)
            .pointer(&format!("/storageCleanup/{key}"))
            .cloned()
            .unwrap_or_else(|| cleanup_default(key))
    }

    fn cleanup_toggle(
        &self,
        id: &'static str,
        title: &'static str,
        description: &'static str,
        key: &'static str,
        cx: &App,
    ) -> Row {
        let value = self.cleanup(key, cx);
        let (reset, toggle) = (self.stores.clone(), self.stores.clone());
        kit::row(id, title)
            .desc(description)
            .reset(value != cleanup_default(key), move |_, _| {
                patch(
                    &reset,
                    json!({"storageCleanup": { key: cleanup_default(key) }}),
                )
            })
            .control(kit::switch(
                id,
                value == json!(true),
                true,
                move |on, _, _| patch(&toggle, json!({"storageCleanup": { key: on }})),
                cx,
            ))
    }

    /// The strip above Projects (`ProjectsSettings.tsx`): importing opens the Welcome page.
    pub(super) fn render_import_strip(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        h_flex()
            .px(px(40.))
            .py_6()
            .gap_4()
            .border_b_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child("Import projects and their threads"),
                    )
                    .child(
                        div()
                            .tw_xs()
                            .line_height(px(18.))
                            .text_color(theme.muted_foreground)
                            .child(self.environment_label(cx)),
                    ),
            )
            .child(
                kit::outline_button("import-projects", None, "Open", true, cx).on_click({
                    let stores = self.stores.clone();
                    move |_, _, cx| {
                        stores.navigate(
                            crate::state::Route::Page(crate::state::Page::Welcome {
                                review_projects: true,
                            }),
                            cx,
                        )
                    }
                }),
            )
            .into_any_element()
    }

    pub(super) fn render_projects(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if self.projects.selected.is_some() {
            return self.render_project_page(window, cx);
        }
        let theme = cx.theme().clone();
        let scripts = self
            .server("defaultProjectScripts", cx)
            .as_array()
            .cloned()
            .unwrap_or_default();
        let projects = self.stores.shell.read(cx).shell.projects.clone();
        let project_rows: Vec<AnyElement> = projects
            .iter()
            .filter(|p| p.archived_at.is_none())
            .map(|project| {
                let id = project.id.clone();
                let hover = theme.background.blend(crate::theme::extra(cx).card.opacity(0.4)).blend(theme.accent.opacity(0.5));
                h_flex()
                    .id(SharedString::from(format!("project-row-{id}")))
                    .px_4()
                    .py_3()
                    .gap_3()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_project(id.clone(), window, cx)
                    }))
                    .child(project_badge(&project.title, 16., cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(project.title.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(project.workspace_root.clone()),
                            ),
                    )
                    .child(
                        lucide(Lucide::ChevronRight)
                            .size(px(16.))
                            .text_color(theme.muted_foreground),
                    )
                    .into_any_element()
            })
            .collect();
        let mut sections = vec![self.render_actions_section(
            crate::ui::details::scripts::DEFAULT_SCRIPTS,
            &scripts,
            cx,
        )];
        if !project_rows.is_empty() {
            sections.push(
                v_flex()
                    .gap(px(10.))
                    .child(
                        div()
                            .px_4()
                            .tw_sm()
                            .text_color(theme.muted_foreground)
                            .child(
                                "Choose a project to manage its name, icon, checkouts and actions.",
                            ),
                    )
                    .child(kit::group(project_rows, cx))
                    .into_any_element(),
            );
        }
        sections
    }

    pub(super) fn render_source_control(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // The open providers' panels, rendered first: they write into Settings' drafts.
        let mut panels: std::collections::HashMap<String, AnyElement> = Default::default();
        if let Some(Ok(result)) = self.discovery.clone() {
            for item in result
                .get("sourceControlProviders")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let kind = str_field(&item, "kind").unwrap_or_default().to_owned();
                if self.integrations.expanded.contains(&kind)
                    && let Some(panel) = self.render_host_panel(&item, window, cx)
                {
                    panels.insert(kind, panel);
                }
            }
        }
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let merge_method = |value: &Value| {
            match value.as_str() {
                Some("merge") => "Merge",
                Some("squash") => "Squash and merge",
                Some("rebase") => "Rebase and merge",
                _ => "Last selected",
            }
            .to_owned()
        };
        let method = self.server("pullRequestMergeMethod", cx);
        let (reset, pick) = (self.stores.clone(), self.stores.clone());
        let merge = kit::row("pull-request-merge-method", "Default merge method")
            .desc("Pull requests start with this method. Last selected reuses whatever you chose most recently on this device.")
            .marker(self.marker("pull-request-merge-method", "pullRequestMergeMethod", &merge_method, cx))
            .reset(!method.is_null(), move |_, _| {
                patch(&reset, json!({"pullRequestMergeMethod": null}))
            })
            .select(kit::select(
                "pull-request-merge-method",
                vec![
                    choice("last", "Last selected"),
                    choice("merge", "Merge"),
                    choice("squash", "Squash and merge"),
                    choice("rebase", "Rebase and merge"),
                ],
                method.as_str().unwrap_or("last").to_owned(),
                move |value, _, _| {
                    let method = if value.as_ref() == "last" {
                        Value::Null
                    } else {
                        json!(value.as_ref())
                    };
                    patch(&pick, json!({"pullRequestMergeMethod": method}));
                },
            ));
        let view = cx.entity().downgrade();
        let rescan =
            kit::ghost_icon_button("rescan-source-control", Lucide::RefreshCw, 24., 14., cx)
                .tooltip(tip("Rescan Git and hosting integrations"))
                .when(self.discovering, |d| d.opacity(0.64))
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if !this.discovering {
                            this.discover(cx);
                            cx.notify();
                        }
                    });
                });
        let mark = |icon: Lucide, dot: Hsla| {
            div()
                .relative()
                .size(px(20.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    lucide(icon)
                        .size(px(18.))
                        .text_color(theme.foreground.opacity(0.8)),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size(px(8.))
                        .rounded_full()
                        .border_2()
                        .border_color(theme.background)
                        .bg(dot),
                )
        };
        let tool_row = |id: String,
                        icon: Lucide,
                        dot: Hsla,
                        item: &Value,
                        badge: Option<AnyElement>,
                        summary: AnyElement,
                        control: Option<AnyElement>,
                        dimmed: bool| {
            h_flex()
                .id(SharedString::from(id))
                .px_4()
                .py_3()
                .gap_8()
                .when(dimmed, |d| d.opacity(0.8))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            h_flex()
                                .gap_2()
                                .child(mark(icon, dot))
                                .child(
                                    div()
                                        .tw_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.foreground)
                                        .child(
                                            str_field(item, "label").unwrap_or_default().to_owned(),
                                        ),
                                )
                                .children(str_field(item, "version").map(|version| {
                                    div()
                                        .truncate()
                                        .font_family(theme.mono_font_family.clone())
                                        .tw_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(version.to_owned())
                                }))
                                .children(badge),
                        )
                        .child(
                            div()
                                .tw_xs()
                                .line_height(px(18.))
                                .text_color(theme.muted_foreground.opacity(0.8))
                                .child(summary),
                        ),
                )
                .children(control)
                .into_any_element()
        };
        let skeleton = || {
            let pill = |w: f32, h: f32| {
                div()
                    .w(px(w))
                    .h(px(h))
                    .rounded_full()
                    .bg(theme.muted_foreground.opacity(0.12))
            };
            (0..2)
                .map(|_| {
                    h_flex()
                        .px_4()
                        .py_3()
                        .gap_8()
                        .child(
                            v_flex()
                                .flex_1()
                                .gap_2()
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .child(pill(18., 18.).rounded(px(4.)))
                                        .child(pill(112., 16.))
                                        .child(pill(56., 20.)),
                                )
                                .child(pill(320., 12.)),
                        )
                        .child(pill(28., 28.).rounded(px(6.)))
                        .child(pill(36., 20.))
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        };
        let offered = self.server("offeredSourceControlProviders", cx);
        let (vcs_rows, provider_rows): (Vec<AnyElement>, Vec<AnyElement>) = match &self.discovery {
            None => (skeleton(), skeleton()),
            Some(Err(error)) => (
                vec![
                    kit::row("scan-failed", "Could not scan the server environment")
                        .desc(error.clone())
                        .into_any_element(),
                ],
                Vec::new(),
            ),
            Some(Ok(result)) => {
                let list = |key: &str| {
                    result
                        .get(key)
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                };
                let vcs = list("versionControlSystems")
                    .iter()
                    .map(|item| {
                        let kind = str_field(item, "kind").unwrap_or_default().to_owned();
                        let available = str_field(item, "status") == Some("available");
                        let implemented =
                            item.get("implemented").and_then(Value::as_bool) != Some(false);
                        let hint = str_field(item, "installHint").unwrap_or_default();
                        if !implemented {
                            return tool_row(
                                format!("vcs-{kind}"),
                                Lucide::GitFork,
                                theme.muted_foreground.opacity(0.35),
                                item,
                                Some(
                                    kit::badge(
                                        "Coming Soon",
                                        10.,
                                        extra.warning_foreground,
                                        extra.warning_foreground.opacity(0.08),
                                    )
                                    .line_height(px(10.))
                                    .py(px(3.))
                                    .into_any_element(),
                                ),
                                format!(
                                    "Support for {} is coming soon.",
                                    str_field(item, "label").unwrap_or_default()
                                )
                                .into_any_element(),
                                None,
                                true,
                            );
                        }
                        tool_row(
                            format!("vcs-{kind}"),
                            Lucide::GitBranch,
                            if available {
                                extra.success_foreground
                            } else {
                                extra.warning_foreground
                            },
                            item,
                            None,
                            if available {
                                "Available".into_any_element()
                            } else {
                                format!("Not available on this server: {hint}").into_any_element()
                            },
                            Some(
                                kit::switch(
                                    format!("vcs-switch-{kind}"),
                                    available,
                                    false,
                                    |_, _, _| {},
                                    cx,
                                )
                                .into_any_element(),
                            ),
                            false,
                        )
                    })
                    .collect();
                let providers = list("sourceControlProviders")
                    .iter()
                    .map(|item| {
                        let kind = str_field(item, "kind").unwrap_or_default().to_owned();
                        let label = str_field(item, "label").unwrap_or_default().to_owned();
                        let available = str_field(item, "status") == Some("available");
                        let auth = item.get("auth").cloned().unwrap_or(Value::Null);
                        let auth_status = str_field(&auth, "status");
                        let hint = str_field(item, "installHint").unwrap_or_default();
                        // `Schema.Option`s on the wire.
                        let detail = super::diagnostics::some(auth.get("detail")).and_then(Value::as_str);
                        let account = super::diagnostics::some(auth.get("account")).and_then(Value::as_str);
                        let executable = str_field(item, "executable").filter(|e| !e.is_empty());
                        let signed_in_elsewhere = auth
                            .get("accounts")
                            .and_then(Value::as_array)
                            .is_some_and(|a| a.iter().any(|e| e.get("authenticated") == Some(&json!(true))));
                        let muted = theme.muted_foreground.opacity(0.8);
                        let summary: AnyElement = if !available {
                            format!("Not available on this server: {hint}").into_any_element()
                        } else if auth_status == Some("authenticated") {
                            let reveal = format!("{kind}-auth-account");
                            let revealed = self.integrations_revealed(&reveal);
                            h_flex()
                                .flex_wrap()
                                .gap_x_1()
                                .child(if account.is_some() { "Authenticated as" } else { "Authenticated" })
                                .children(account.map(|account| {
                                    let view = cx.entity().downgrade();
                                    div()
                                        .id(SharedString::from(reveal.clone()))
                                        .font_family(theme.mono_font_family.clone())
                                        .tw_2xs()
                                        .text_color(theme.muted_foreground)
                                        .cursor_pointer()
                                        .tooltip(tip(if revealed { "Click to hide account" } else { "Click to reveal account" }))
                                        .on_click(move |_, _, cx| {
                                            let reveal = reveal.clone();
                                            let _ = view.update(cx, |this, cx| {
                                                this.toggle_integrations_revealed(reveal);
                                                cx.notify();
                                            });
                                        })
                                        .child(if revealed {
                                            account.to_owned()
                                        } else {
                                            super::integrations::redacted(account)
                                        })
                                }))
                                .children(detail.map(|detail| format!("· {detail}")))
                                .into_any_element()
                        } else if executable.is_none() && auth_status == Some("unauthenticated") {
                            format!("Available. {hint}").into_any_element()
                        } else if auth_status == Some("unauthenticated") && signed_in_elsewhere {
                            detail
                                .map(str::to_owned)
                                .unwrap_or_else(|| format!("Every {label} host is turned off."))
                                .into_any_element()
                        } else if auth_status == Some("unauthenticated") {
                            let tail = " tool on the server host to enable change request features.";
                            let lead = format!("{label} is not authenticated on this server. Sign in or configure credentials using the ");
                            div()
                                .w_full()
                                .child(super::integrations::prose(
                                    &[(&lead, false), (executable.unwrap_or_default(), true), (tail, false)],
                                    muted,
                                    cx,
                                ))
                                .into_any_element()
                        } else {
                            format!("Could not verify {label}. {}", detail.unwrap_or(hint)).into_any_element()
                        };
                        let is_offered = offered
                            .get(&kind)
                            .and_then(Value::as_bool)
                            .unwrap_or(kind == "github");
                        let stores = self.stores.clone();
                        let toggle_kind = kind.clone();
                        let badge = (auth_status == Some("unauthenticated")).then(|| {
                            kit::badge("Not authenticated", 11., theme.secondary_foreground, theme.secondary).into_any_element()
                        });
                        let expandable = super::integrations::has_host_settings(&kind);
                        let expanded = self.integrations.expanded.contains(&kind);
                        let panel = panels.remove(&kind);
                        let view = cx.entity().downgrade();
                        let expand_kind = kind.clone();
                        let chevron = expandable.then(|| {
                            kit::ghost_icon_button(
                                SharedString::from(format!("provider-details-{kind}")),
                                if expanded { Lucide::ChevronUp } else { Lucide::ChevronDown },
                                24.,
                                14.,
                                cx,
                            )
                            .tooltip(tip(format!("Toggle {label} details")))
                            .on_click(move |_, _, cx| {
                                let kind = expand_kind.clone();
                                let _ = view.update(cx, |this, cx| {
                                    let open = &mut this.integrations.expanded;
                                    if !open.remove(&kind) {
                                        open.insert(kind);
                                    }
                                    cx.notify();
                                });
                            })
                        });
                        let row = tool_row(
                            format!("provider-{kind}"),
                            if kind == "github" { Lucide::Github } else { Lucide::GitMerge },
                            if available && auth_status == Some("authenticated") {
                                extra.success_foreground
                            } else {
                                theme.muted_foreground.opacity(0.35)
                            },
                            item,
                            badge,
                            summary,
                            Some(
                                h_flex()
                                    .flex_none()
                                    .gap_2()
                                    .children(chevron)
                                    .child(
                                        kit::switch(
                                            format!("offer-{kind}"),
                                            is_offered,
                                            true,
                                            move |on, _, _| {
                                                patch(&stores, json!({"offeredSourceControlProviders": { toggle_kind.as_str(): on }}))
                                            },
                                            cx,
                                        )
                                        .tooltip(tip("Offer when adding or publishing a project")),
                                    )
                                    .into_any_element(),
                            ),
                            false,
                        );
                        v_flex()
                            .child(row)
                            .children(panel.map(|panel| div().px_4().pb_4().pt_1().child(panel)))
                            .into_any_element()
                    })
                    .collect();
                (vcs, providers)
            }
        };
        let writing_mode = self
            .settings(cx)
            .pointer("/sourceControlWritingStyle/mode")
            .and_then(Value::as_str)
            .unwrap_or("repo_conventions")
            .to_owned();
        let writing_description = match writing_mode.as_str() {
            "conventional_commits" => {
                "Conventional Commit prefixes, with short pull request titles and descriptions."
            }
            "custom" => {
                "Your instructions shape commit messages and pull request titles and descriptions."
            }
            _ => {
                "Commit messages and pull request titles and descriptions match each project's history."
            }
        };
        let custom_mode = writing_mode == "custom";
        let (reset, pick) = (self.stores.clone(), self.stores.clone());
        let writing = kit::row(
            "source-control-writing-style",
            "Commit and pull request writing",
        )
        .desc(writing_description)
        .reset(writing_mode != "repo_conventions", move |_, _| {
            patch(
                &reset,
                json!({"sourceControlWritingStyle": {"mode": "repo_conventions"}}),
            )
        })
        .select(
            kit::select(
                "source-control-writing-style",
                vec![
                    choice("repo_conventions", "Repository conventions"),
                    choice("conventional_commits", "Conventional Commits"),
                    choice("custom", "Custom instructions"),
                ],
                writing_mode,
                move |value, _, _| {
                    patch(
                        &pick,
                        json!({"sourceControlWritingStyle": {"mode": value.as_ref()}}),
                    )
                },
            )
            .width(224.),
        )
        .when(custom_mode, |row| row.child(super::writing::custom_instructions(cx)));
        let follow = self
            .settings(cx)
            .pointer("/sourceControlWritingStyle/followChangeRequestTemplates")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let (reset, toggle) = (self.stores.clone(), self.stores.clone());
        let templates = kit::row(
            "follow-change-request-templates",
            "Follow pull request templates",
        )
        .desc("Use the repository's pull request template when it has one.")
        .reset(!follow, move |_, _| {
            patch(
                &reset,
                json!({"sourceControlWritingStyle": {"followChangeRequestTemplates": true}}),
            )
        })
        .control(kit::switch(
            "follow-change-request-templates",
            follow,
            true,
            move |on, _, _| {
                patch(
                    &toggle,
                    json!({"sourceControlWritingStyle": {"followChangeRequestTemplates": on}}),
                )
            },
            cx,
        ))
        .into_any_element();
        let mut sections = vec![
            kit::section("Repositories")
                .child(self.server_toggle(
                    "automatic-pull",
                    "Automatically pull",
                    "Keeps the default branch current when the checkout has no local changes or commits. Projects can override it.",
                    "defaultAutoPull",
                    cx,
                ))
                .child(self.server_toggle(
                    "remove-agent-credits-on-merge",
                    "Remove agent credits when merging",
                    "Remove recognized agent credit lines from merge and squash messages on hosts that support it, keeping human co-authors. Includes auto-merge. Excludes merge queues, stack merges, and existing commits.",
                    "removeAgentCreditsOnMerge",
                    cx,
                ))
                .child(merge)
                .into_any_element(),
            kit::section("Version Control")
                .header_action(rescan)
                .children(vcs_rows)
                .into_any_element(),
        ];
        if !provider_rows.is_empty() {
            sections.push(
                kit::section("Source control providers")
                    .children(provider_rows)
                    .into_any_element(),
            );
        }
        sections.extend(self.render_issue_trackers(window, cx));
        sections.push(
            kit::section("Commits & pull requests")
                .child(writing)
                .child(self.server_toggle(
                    "review-guides",
                    "Review guides (beta)",
                    "Add a Guide tab to pull requests. An agent explains the changes and points out decisions that need review.",
                    "reviewGuidesEnabled",
                    cx,
                ))
                .children(self.review_guide_rows(cx))
                .child(self.fold(
                    "source-control-writing",
                    vec![templates, self.writer_model_row(cx)],
                    cx,
                ))
                .into_any_element(),
        );
        sections
    }

    pub(super) fn render_worktrees(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let text = |value: &Value| match value.as_str() {
            Some("") | None => "Empty".to_owned(),
            Some(s) => s.to_owned(),
        };
        let location = kit::row("storage-worktrees-location", "Worktree location")
            .desc("Folder where new worktrees are created, on any drive, such as D:\\worktrees or ~/worktrees. Existing worktrees stay where they are. Leave empty to use the T3 home folder.")
            .marker(self.marker("storage-worktrees-location", "worktreesDirectory", &text, cx))
            .control(kit::input_field(&self.worktrees_dir, 232., false, cx));
        let submodules = self.server("worktreeSubmodules", cx);
        let (reset, pick) = (self.stores.clone(), self.stores.clone());
        let submodule_label = |value: &Value| {
            match value.as_str() {
                Some("top-level") => "Top level only",
                Some("none") => "Skip",
                Some("recursive") => "Recursive",
                _ => "Inherit",
            }
            .to_owned()
        };
        let submodule_row = kit::row("worktree-submodules", "Submodules")
            .desc("How new worktrees populate git submodules. Projects and their t3.json can override it.")
            .marker(self.marker("worktree-submodules", "worktreeSubmodules", &submodule_label, cx))
            .reset(!submodules.is_null(), move |_, _| {
                patch(&reset, json!({"worktreeSubmodules": null}))
            })
            .select(kit::select(
                "worktree-submodules",
                vec![
                    choice("recursive", "Recursive"),
                    choice("top-level", "Top level only"),
                    choice("none", "Skip"),
                ],
                submodules.as_str().unwrap_or("recursive").to_owned(),
                move |value, _, _| patch(&pick, json!({"worktreeSubmodules": value.as_ref()})),
            ))
            .into_any_element();
        let naming = self.server("branchNamingMode", cx);
        let mut naming_row = self.server_choice(
            "worktree-branch-naming",
            "Worktree branch naming",
            "Choose how new worktree branches are named from your first message.",
            "branchNamingMode",
            vec![
                choice("static", "Static prefix"),
                choice("semantic", "Semantic prefix"),
                choice("custom", "Custom instructions"),
            ],
            cx,
        );
        if naming == json!("semantic") {
            naming_row = naming_row.status("The model chooses a prefix that describes the work, such as feat/add-search, fix/login-timeout, or refactor/auth.");
        }
        let mut branches = vec![naming_row.into_any_element()];
        if naming == json!("static") {
            branches.push(
                kit::row("branch-prefix", "Branch prefix")
                    .desc(
                        "For example, t3 or t3/ produces t3/add-search. Leave empty for no prefix.",
                    )
                    .marker(self.marker("branch-prefix", "branchNamePrefix", &text, cx))
                    .control(kit::input_field(&self.branch_prefix, 232., false, cx))
                    .into_any_element(),
            );
        }
        let after_days = self.cleanup("worktreeAfterDays", cx);
        let (reset, toggle) = (self.stores.clone(), self.stores.clone());
        let days_stepper = after_days.as_u64().map(|days| {
            let step = |id: &'static str, icon: Lucide, next: u64| {
                let stores = self.stores.clone();
                kit::ghost_icon_button(id, icon, 24., 14., cx).on_click(move |_, _, _| {
                    patch(
                        &stores,
                        json!({"storageCleanup": {"worktreeAfterDays": next}}),
                    )
                })
            };
            h_flex()
                .gap_1()
                .child(step(
                    "inactive-days-less",
                    Lucide::Minus,
                    days.saturating_sub(1).max(1),
                ))
                .child(
                    div()
                        .min_w(px(56.))
                        .text_center()
                        .tw_sm()
                        .text_color(theme.foreground)
                        .child(if days == 1 {
                            "1 day".to_owned()
                        } else {
                            format!("{days} days")
                        }),
                )
                .child(step(
                    "inactive-days-more",
                    Lucide::Plus,
                    (days + 1).min(3650),
                ))
        });
        let inactive = kit::row("storage-worktree-after-days", "Delete inactive worktrees")
            .desc("Remove worktrees after their threads have been inactive for this many days. Branches and thread history are kept.")
            .reset(!after_days.is_null(), move |_, _| {
                patch(&reset, json!({"storageCleanup": {"worktreeAfterDays": null}}))
            })
            .control(
                h_flex()
                    .gap_2()
                    .when(days_stepper.is_none(), |d| {
                        d.child(div().tw_sm().text_color(theme.muted_foreground).child("Off"))
                    })
                    .children(days_stepper)
                    .child(kit::switch(
                        "storage-worktree-after-days",
                        !after_days.is_null(),
                        true,
                        move |on, _, _| {
                            patch(
                                &toggle,
                                json!({"storageCleanup": {"worktreeAfterDays": if on { json!(8) } else { Value::Null }}}),
                            )
                        },
                        cx,
                    )),
            );
        let keep_when = self.cleanup("worktreeKeepWhen", cx);
        let keep_description = match keep_when.as_str() {
            Some("any-local-files") => "Includes ignored files, except node_modules.",
            Some("tracked-changes") => "Deletes untracked and ignored files, including .env.",
            _ => "Keeps edits and untracked files. Deletes ignored files, including .env.",
        };
        let (reset, pick) = (self.stores.clone(), self.stores.clone());
        let keep = kit::row(
            "storage-worktree-keep-when",
            "Keep worktrees with local changes",
        )
        .desc(keep_description)
        .reset(
            keep_when != cleanup_default("worktreeKeepWhen"),
            move |_, _| {
                patch(
                    &reset,
                    json!({"storageCleanup": {"worktreeKeepWhen": "uncommitted-changes"}}),
                )
            },
        )
        .select(kit::select(
            "storage-worktree-keep-when",
            vec![
                choice("any-local-files", "Any local files"),
                choice("uncommitted-changes", "Uncommitted changes"),
                choice("tracked-changes", "Edited tracked files"),
            ],
            keep_when
                .as_str()
                .unwrap_or("uncommitted-changes")
                .to_owned(),
            move |value, _, _| {
                patch(
                    &pick,
                    json!({"storageCleanup": {"worktreeKeepWhen": value.as_ref()}}),
                )
            },
        ))
        .into_any_element();
        let cleanup_advanced = vec![
            self.cleanup_toggle(
                "storage-worktree-unchanged",
                "Delete unchanged worktrees",
                "Remove worktrees with no commits beyond the default branch.",
                "worktreeUnchanged",
                cx,
            )
            .into_any_element(),
            keep,
        ];
        vec![
            kit::section("Creation")
                .child(location)
                .child(self.server_toggle(
                    "start-from-origin",
                    "Start from remote",
                    "Uses the latest commit of the base branch’s tracked remote branch, even if its name differs. Otherwise uses the same-named branch on origin. Uses your local branch if that remote branch is missing.",
                    "newWorktreesStartFromOrigin",
                    cx,
                ))
                .child(self.fold("worktree-creation", vec![submodule_row], cx))
                .into_any_element(),
            kit::section("Branches").children(branches).into_any_element(),
            kit::section("Cleanup")
                .child(self.cleanup_toggle(
                    "storage-worktree-on-delete",
                    "Delete worktrees with deleted threads",
                    "Remove unused worktrees when active or archived threads are deleted. Worktrees with local changes are kept.",
                    "worktreeOnDelete",
                    cx,
                ))
                .child(self.cleanup_toggle(
                    "storage-worktree-on-merge",
                    "Delete merged worktrees",
                    "Remove worktrees whose pull request is merged and whose commits are included in the default branch.",
                    "worktreeOnMerge",
                    cx,
                ))
                .child(inactive)
                .child(self.fold("worktree-cleanup", cleanup_advanced, cx))
                .into_any_element(),
        ]
    }
}
