//! Pull request sharing (`PullRequestRoutingSettings.tsx`): which machines may read pull request
//! data, and act on it, through each other's source control access.

use super::super::kit;
use super::super::panes::{self, Folded};
use super::environments::{EnvironmentsPane, environment_row, transport_label};
use crate::environment::Phase;
use crate::environment::pr_routing::{Permission, summarize};
use crate::environment::store::EnvironmentView;
use crate::i18n::t_ctx;
use crate::ui::settings::kit::jsx;
use crate::ui::widgets::Typography;
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

impl EnvironmentsPane {
    pub(super) fn render_pull_request_routing(
        &self,
        views: &[EnvironmentView],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let views: Vec<&EnvironmentView> = views
            .iter()
            .filter(|v| v.enabled && v.phase != Phase::Unsupported)
            .collect();
        if views.len() < 2 {
            return None;
        }
        let theme = cx.theme().clone();
        let routing: Vec<(Permission, bool)> = views
            .iter()
            .map(|view| self.stores.pull_request_routing(&view.id, cx))
            .collect();
        let summary = summarize(
            &views
                .iter()
                .zip(&routing)
                .map(|(view, (permission, _))| (view.label.clone(), *permission))
                .collect::<Vec<_>>(),
        )
        .unwrap_or_else(|| t_ctx("Off", "pull request routing permission"));
        let mut rows = vec![
            div()
                .px_4()
                .py(px(10.))
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(jsx("Machines you trust here can read PR data through each other's source control access. Enable both machines. Read and act may use broader permissions than the machine that owns them. This applies only to this device."))
                .into_any_element(),
        ];
        if self.pull_request_routing_open {
            for (view, (permission, keyed)) in views.iter().zip(routing) {
                let choices = Permission::ALL
                    .iter()
                    .map(|p| kit::choice(p.as_str(), p.label()))
                    .collect();
                let (stores, env) = (self.stores.clone(), view.id.clone());
                let select = kit::select(
                    SharedString::from(format!("pull-request-routing-{}", view.id)),
                    choices,
                    permission.as_str(),
                    move |picked: SharedString, _, cx: &mut App| {
                        if let Some(permission) = Permission::parse(&picked) {
                            stores.set_pull_request_routing(&env, permission, cx);
                        }
                    },
                )
                .xs()
                .width(128.)
                .enabled(keyed);
                rows.push(
                    environment_row(view.machine_icon(), view.label.clone(), false, cx)
                        .subtitle(div().child(transport_label(view)).into_any_element())
                        .controls(vec![select.into_any_element()])
                        .into_any_element(),
                );
            }
        }
        let view = cx.entity().downgrade();
        Some(panes::folded(
            Folded {
                id: "pull-request-routing",
                open: self.pull_request_routing_open,
                title: "Pull request sharing",
                summary: Some(summary),
                control: None,
                collapsed: None,
                rows: if self.pull_request_routing_open { rows } else { Vec::new() },
            },
            move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.pull_request_routing_open ^= true;
                    cx.notify();
                });
            },
            cx,
        ))
    }
}
