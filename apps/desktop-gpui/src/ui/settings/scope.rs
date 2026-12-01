//! Settings across environments (`SettingsScopeSentence.tsx`' environment menu,
//! `settingsScopeAxis.ts`, `scopedSettings.ts`' targets): every environment is a scope, and a
//! page scoped to one reads and writes that environment's settings. Across all of them, a server
//! setting is written to every connected environment.

pub(super) mod search;

use super::SettingsView;
use super::kit;
use crate::environment::EnvId;
use crate::environment::store::EnvironmentView;
use crate::i18n::t;
use crate::state::Stores;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// `settingsScopeEnvironmentAddress`: the host of where it is reached, else its id.
fn address(view: &EnvironmentView) -> String {
    display_url(view)
        .and_then(|url| url::Url::parse(&url).ok().and_then(|u| u.host_str().map(|host| match u.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        })))
        .unwrap_or_else(|| view.id.to_string())
}

/// `EnvironmentPresentation.displayUrl`.
fn display_url(view: &EnvironmentView) -> Option<String> {
    if view.is_primary() {
        return crate::backend::http_base();
    }
    view.routes().iter().find_map(|route| route.http_base_url().map(str::to_owned))
}

/// `settingsScopeEnvironmentLabels`: the name, and what tells it apart from a namesake.
pub(super) fn labels(view: &EnvironmentView, views: &[EnvironmentView]) -> (String, String) {
    let duplicates: Vec<&EnvironmentView> = views.iter().filter(|o| o.id != view.id && o.label == view.label).collect();
    let own = address(view);
    let secondary = if duplicates.iter().any(|o| address(o) == own) {
        display_url(view).unwrap_or_else(|| view.id.to_string())
    } else {
        own
    };
    (view.label.clone(), if duplicates.is_empty() { String::new() } else { secondary })
}

/// `settingsScopeEnvironmentLabel`.
pub(super) fn label(view: &EnvironmentView, views: &[EnvironmentView]) -> String {
    match labels(view, views) {
        (primary, secondary) if secondary.is_empty() => primary,
        (primary, secondary) => format!("{primary} · {secondary}"),
    }
}

/// The app's stores as a page scoped to `env` sees them: that environment's config, and a
/// client that speaks only to it.
pub(super) fn scoped(base: &Stores, env: &EnvId, cx: &App) -> Stores {
    Stores {
        config: base.config_for(env, cx),
        client: base.client.on(env),
        ..base.clone()
    }
}

impl SettingsView {
    /// The environment the scope names, when it names one.
    pub(super) fn scope_environment(&self) -> Option<&EnvId> {
        self.scope_env.as_ref()
    }

    /// `selectEnvironmentAxis`: one environment's settings, or all of them.
    pub(super) fn set_environment_scope(&mut self, env: Option<EnvId>, cx: &mut Context<Self>) {
        self.on_environment = env.is_some();
        self.scope_env = env;
        self.apply_scope(cx);
        cx.notify();
    }

    /// `useAccessEnvironment`: the environment Sharing & access shows, the picked one while it
    /// is listed, else this app's own, else the first connected one.
    pub(super) fn access_environment(&self, cx: &App) -> Option<EnvId> {
        let candidates = self.access_candidates(cx);
        let listed = |env: &EnvId| candidates.iter().any(|v| &v.id == env);
        if let Some(picked) = self.panes.access.environment.as_ref().filter(|e| listed(e)) {
            return Some(picked.clone());
        }
        let primary = EnvId::primary();
        if listed(&primary) {
            return Some(primary);
        }
        candidates
            .iter()
            .find(|v| v.connected())
            .or(candidates.first())
            .map(|v| v.id.clone())
    }

    /// The environments Sharing & access manages: this app's own and the switched-on ones.
    pub(super) fn access_candidates(&self, cx: &App) -> Vec<EnvironmentView> {
        let picked = self.panes.access.environment.clone();
        self.base_stores
            .environment_views(cx)
            .into_iter()
            .filter(|v| v.is_primary() || v.enabled || Some(&v.id) == picked.as_ref())
            .collect()
    }

    /// Points `stores` at what the page shows: a device-only page is the app's own, Sharing &
    /// access shows the environment it picked, and the others the scope's environment.
    pub(super) fn apply_scope(&mut self, cx: &mut Context<Self>) {
        let env = match self.pane {
            super::Pane::Access => self.access_environment(cx).filter(|env| *env != self.base_stores.main_env(cx)),
            pane if pane.device_only() => None,
            _ => self.scope_env.clone(),
        };
        if self.applied_scope.as_ref() == Some(&env) {
            return;
        }
        // A stream follows the environment the page now speaks to.
        if let Some((key, _)) = self.stream.take() {
            self.base_stores.client.unsubscribe(key);
            self.base_stores.streams.update(cx, |store, _| {
                store.items.remove(key);
            });
        }
        self.stores = match &env {
            Some(env) => scoped(&self.base_stores, env, cx),
            None => self.base_stores.clone(),
        };
        self.scope_subscription = env.as_ref().map(|_| cx.observe(&self.stores.config, |_, _, cx| cx.notify()));
        self.applied_scope = Some(env);
        self.sync_streams(cx);
    }

    /// Sharing & access on another environment starts over there, as the web keys the page.
    pub(super) fn set_access_environment(&mut self, env: EnvId, cx: &mut Context<Self>) {
        self.panes.access = super::access::AccessState::for_environment(env);
        self.apply_scope(cx);
        self.load_pane(cx);
        cx.notify();
    }

    /// "Showing access for [environment]" above the page, when there is more than one.
    pub(super) fn access_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let candidates = self.access_candidates(cx);
        let current = self.access_environment(cx)?;
        if candidates.len() < 2 {
            return None;
        }
        let theme = cx.theme().clone();
        let selected = candidates.iter().find(|v| v.id == current)?;
        let trigger = kit::outline_button("access-environment", None, "", true, cx)
            .max_w(px(288.))
            .pl(px(9.))
            .pr(px(7.))
            .gap_1()
            .child(div().min_w_0().truncate().child(label(selected, &candidates)))
            .child(lucide(Lucide::ChevronDown).size(px(14.)).flex_none().text_color(theme.muted_foreground));
        let items: Vec<(EnvId, String, Lucide, bool)> = candidates
            .iter()
            .map(|v| (v.id.clone(), label(v, &candidates), v.machine_icon(), !v.connected()))
            .collect();
        let view = cx.entity().downgrade();
        let items = std::rc::Rc::new(items);
        let picker = Popover::new("access-environment-menu")
            .anchor(Anchor::TopLeft)
            .appearance(false)
            .trigger(crate::ui::popup::trigger(trigger))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let muted = cx.theme().muted_foreground;
                crate::ui::popup::menu(cx).children(items.iter().enumerate().map(|(index, (env, name, icon, offline))| {
                    let (view, popover, env) = (view.clone(), popover.clone(), env.clone());
                    crate::ui::popup::item(SharedString::from(format!("access-environment-{index}")), cx)
                        .child(lucide(*icon).size(px(14.)).flex_none())
                        .child(div().min_w_0().truncate().child(name.clone()))
                        .when(*offline, |d| d.child(div().flex_none().tw_xs().text_color(muted).child(crate::ui::settings::kit::jsx("Offline"))))
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            let _ = view.update(cx, |this, cx| this.set_access_environment(env.clone(), cx));
                        })
                        .into_any_element()
                }))
            });
        Some(
            gpui_kit::component::h_flex()
                .min_w_0()
                .gap(px(6.))
                .px_4()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(div().flex_none().child(crate::ui::settings::kit::jsx("Showing access for")))
                .child(picker)
                .into_any_element(),
        )
    }

    /// `EnvironmentScopeMenu`.
    pub(super) fn environment_scope_menu(&self, on_environment: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let views = self.base_stores.environment_views(cx);
        let single = views.len() <= 1;
        let selected = if on_environment {
            let env = self.scope_env.clone().unwrap_or_else(|| self.base_stores.main_env(cx));
            views.iter().find(|v| v.id == env).cloned()
        } else {
            None
        };
        let trigger_label: SharedString = match &selected {
            Some(view) => label(view, &views).into(),
            None if on_environment => t("Unavailable environment").into(),
            None if single => t("No environments").into(),
            None => t("All environments").into(),
        };
        let trigger = kit::outline_button("scope-environment", None, "", true, cx)
            .min_w_0()
            .max_w(px(288.))
            .pl(px(9.))
            .pr(px(7.))
            .gap_1()
            .children(selected.as_ref().map(|view| {
                lucide(view.machine_icon())
                    .size(px(14.))
                    .ml(px(-2.))
                    .mr_0p5()
                    .flex_none()
                    .text_color(theme.muted_foreground)
            }))
            .child(div().min_w_0().truncate().child(trigger_label))
            .child(lucide(Lucide::ChevronDown).size(px(14.)).flex_none().text_color(theme.muted_foreground));
        let choices: Vec<(Option<EnvId>, String, String, Lucide, bool)> = (!single)
            .then(|| (None, t("All environments"), String::new(), Lucide::Layers, false))
            .into_iter()
            .chain(views.iter().map(|view| {
                let (primary, secondary) = labels(view, &views);
                let secondary = if views.len() <= 1 {
                    String::new()
                } else if secondary.is_empty() {
                    address(view)
                } else {
                    secondary
                };
                (Some(view.id.clone()), primary, secondary, view.machine_icon(), !view.connected())
            }))
            .collect();
        let current = selected.map(|v| v.id);
        let view = cx.entity().downgrade();
        if views.len() > search::SEARCH_AFTER {
            let options: Vec<search::Choice> = choices
                .iter()
                .map(|(env, primary, secondary, icon, offline)| search::Choice {
                    value: env.as_ref().map_or_else(|| "__all__".to_owned(), |env| env.to_string()),
                    label: primary.clone(),
                    secondary: secondary.clone(),
                    glyph: search::Glyph::Icon(*icon),
                    offline: *offline,
                    checked: *env == current,
                })
                .collect();
            let envs: Vec<Option<EnvId>> = choices.into_iter().map(|(env, ..)| env).collect();
            let options = std::rc::Rc::new(options);
            return Popover::new("scope-environment-menu")
                .anchor(Anchor::TopLeft)
                .appearance(false)
                .trigger(crate::ui::popup::trigger(trigger))
                .content(move |_, window, cx| {
                    let (view, envs) = (view.clone(), envs.clone());
                    search::render(
                        "scope-environment-search",
                        t("Search environments"),
                        options.clone(),
                        move |index, _, cx| {
                            let pick = envs.get(index).cloned().flatten();
                            let _ = view.update(cx, |this, cx| this.set_environment_scope(pick, cx));
                        },
                        window,
                        cx,
                    )
                })
                .into_any_element();
        }
        let choices = std::rc::Rc::new(choices);
        Popover::new("scope-environment-menu")
            .anchor(Anchor::TopLeft)
            .appearance(false)
            .trigger(crate::ui::popup::trigger(trigger))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let muted = cx.theme().muted_foreground;
                crate::ui::popup::menu(cx).w(px(288.)).children(choices.iter().enumerate().flat_map(|(index, (env, primary, secondary, icon, offline))| {
                    let (view, popover, pick) = (view.clone(), popover.clone(), env.clone());
                    let checked = *env == current;
                    let item = crate::ui::popup::item(SharedString::from(format!("scope-environment-{index}")), cx)
                        .child(lucide(*icon).size(px(14.)).flex_none())
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().child(primary.clone()))
                                .when(!secondary.is_empty(), |d| d.child(div().truncate().tw_xs().text_color(muted).child(secondary.clone()))),
                        )
                        .when(*offline, |d| d.child(div().flex_none().tw_xs().text_color(muted).child(crate::ui::settings::kit::jsx("Offline"))))
                        .child(div().size(px(16.)).flex_none().when(checked, |d| d.child(lucide(Lucide::Check).size(px(16.)))))
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            let _ = view.update(cx, |this, cx| this.set_environment_scope(pick.clone(), cx));
                        })
                        .into_any_element();
                    let separator = (index == 0 && env.is_none()).then(|| crate::ui::popup::separator(cx).into_any_element());
                    std::iter::once(item).chain(separator)
                }))
            })
            .into_any_element()
    }
}

/// Where an unscoped server-settings write goes: every environment with a live session, or the
/// one the handle names (`planScopedSettingsPatch`'s targets).
pub(super) fn write_targets(stores: &Stores) -> Vec<EnvId> {
    if stores.client.is_pinned() {
        return vec![stores.client.route(None)];
    }
    stores.client.live_envs()
}

#[cfg(test)]
mod tests {
    use super::labels;
    use crate::environment::catalog::{SavedEnvironment, SavedRoute};
    use crate::environment::store::EnvironmentView;
    use crate::environment::{EnvId, Phase};

    fn view(id: &str, label: &str, url: &str) -> EnvironmentView {
        EnvironmentView {
            id: EnvId::new(id),
            label: label.into(),
            saved: Some(SavedEnvironment {
                environment_id: id.into(),
                label: label.into(),
                routes: vec![SavedRoute::bearer(id.into(), url.into(), url.replace("http", "ws"), String::new())],
                enabled: true,
                descriptor: None,
            }),
            enabled: true,
            state: Default::default(),
            phase: Phase::Connected,
            environment: None,
            machine: "server",
            relay_health: None,
        }
    }

    #[test]
    fn namesakes_are_told_apart_by_address() {
        let views = vec![
            view("a", "Box", "http://10.0.0.1:3773/"),
            view("b", "Box", "https://box.example.com/"),
            view("c", "Mac", "http://10.0.0.2:3773/"),
        ];
        assert_eq!(labels(&views[0], &views), ("Box".into(), "10.0.0.1:3773".into()));
        assert_eq!(labels(&views[1], &views), ("Box".into(), "box.example.com".into()));
        assert_eq!(labels(&views[2], &views), ("Mac".into(), String::new()));
        let same = vec![view("a", "Box", "http://10.0.0.1:3773/"), view("b", "Box", "http://10.0.0.1:3773/")];
        assert_eq!(labels(&same[0], &same).1, "http://10.0.0.1:3773/", "the whole URL when hosts match");
    }
}
