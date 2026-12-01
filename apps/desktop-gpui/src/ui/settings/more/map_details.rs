//! `FleetDetails` (`EnvironmentsMapDetails.tsx`): the summary, or what is selected on the map
//! with the controls the list keeps on each row; and the map's legend and help.

use super::environments::{EnvironmentsPane, environment_row, status_text, status_title, transport_label};
use super::map::{Scene, access_meter, health_glyph, health_label, health_tone, route_wire};
use crate::environment::fleet::{self, Focus, LinkEdge, NodeKind, OutgoingState, RouteState, Stack, StackKind};
use crate::environment::link_batch::Health;
use crate::environment::store::EnvironmentView;
use crate::environment::Phase;
use crate::i18n::{intl, t, t_ctx, t_ctx_with, t_with};
use crate::model::requests::access_label;
use crate::ui::dialog::Variant;
use crate::ui::popup;
use crate::ui::settings::kit;
use crate::ui::settings::panes::xs_button;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::rc::Rc;

/// `MEMBER_ROW_HEIGHT` and `MEMBER_LIST_ROWS`.
const MEMBER_ROW_HEIGHT: f32 = 28.;
const MEMBER_LIST_ROWS: usize = 9;
/// Tailwind's `lg`, against the window as the web's media query is against the viewport.
const LG: f32 = 1024.;

/// `StackMember`.
#[derive(Clone)]
struct Member {
    id: String,
    label: String,
    detail: String,
    address: Option<String>,
    worst: Option<Health>,
}

fn str_of<'a>(link: &'a Value, key: &str) -> Option<&'a str> {
    link.get(key).and_then(Value::as_str)
}

fn heading(title: impl IntoElement, detail: Option<String>, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .flex_wrap()
        .items_baseline()
        .gap_x_2()
        .gap_y_0p5()
        .mb_2()
        .child(div().tw_sm().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(title))
        .children(detail.map(|d| div().text_color(theme.muted_foreground).child(d)))
}

fn section() -> Div {
    div().px_4().py_3()
}

impl EnvironmentsPane {
    /// `formatAccessTimestamp` on this app's clock setting.
    fn when(&self, iso: &str, cx: &App) -> String {
        let format = intl::TimestampFormat::of(&self.stores.prefs.read(cx).prefs);
        intl::local(iso).map_or_else(|| iso.to_owned(), |at| intl::date_time_timestamp(at, format))
    }

    /// `selectWithin`: choosing inside the panel keeps focus on the panel.
    fn select_within(&mut self, focus: Focus, window: &mut Window, cx: &mut Context<Self>) {
        self.map.picked = Some(focus);
        self.map.found = None;
        self.map.details_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn render_details(&mut self, views: &[EnvironmentView], scene: &Scene, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let graph = &scene.graph;
        let links: Vec<&LinkEdge> = graph.links().collect();
        let label_of = |id: &str| graph.node(id).map(|n| n.label.clone()).unwrap_or_default();
        let lg = f32::from(window.viewport_size().width) >= LG;
        let problem = crate::environment::cloud::available()
            .then(|| {
                let discovery = &self.stores.environments.read(cx).cloud.discovery;
                discovery.error.clone().filter(|_| !discovery.refreshing)
            })
            .flatten()
            .map(|message| {
                let stores = self.stores.clone();
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x_3()
                    .gap_y_1p5()
                    .border_b_1()
                    .border_color(theme.border.opacity(0.6))
                    .px_4()
                    .py_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_color(theme.muted_foreground)
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.danger)
                                    .child(crate::ui::settings::jsx("Could not load T3 Connect environments")),
                            )
                            .child(message),
                    )
                    .child(
                        xs_button("map-connect-retry", None, t("Try again"), Variant::Outline, true, cx)
                            .on_click(move |_, _, cx| stores.refresh_relay_discovery(cx)),
                    )
                    .into_any_element()
            });
        let body: Vec<AnyElement> = match self.map.picked.clone() {
            Some(Focus::Edge(id)) => {
                let pairs = fleet::two_way_links(graph);
                match (pairs.get(&id), links.iter().find(|l| l.id == id)) {
                    (Some(pair), _) => {
                        let forward = links.iter().find(|l| l.id == pair.forward).copied();
                        let back = links.iter().find(|l| l.id == pair.back).copied();
                        vec![
                            section()
                                .child(div().mb_3().text_color(theme.muted_foreground).child(t("Two links, one each way.")))
                                .child(v_flex().gap_4().children([forward, back].into_iter().flatten().map(|edge| {
                                    let back = fleet::link_back_offered(graph, edge);
                                    self.render_link_details(edge, &label_of(&edge.from), &label_of(&edge.to), back, window, cx)
                                })))
                                .into_any_element(),
                        ]
                    }
                    (None, Some(edge)) => {
                        let back = fleet::link_back_offered(graph, edge);
                        vec![
                            section()
                                .child(self.render_link_details(edge, &label_of(&edge.from), &label_of(&edge.to), back, window, cx))
                                .into_any_element(),
                        ]
                    }
                    _ => vec![self.render_summary(graph, &links, cx)],
                }
            }
            Some(Focus::Stack(id)) => match scene.stacks.iter().find(|s| s.id == id) {
                Some(stack) => vec![self.render_stack_details(stack, graph, &links, views, lg, window, cx)],
                None => vec![self.render_summary(graph, &links, cx)],
            },
            Some(Focus::Node(id)) => match graph.node(&id) {
                Some(node) => self.render_node_details(node, graph, &links, views, lg, window, cx),
                None => vec![self.render_summary(graph, &links, cx)],
            },
            None => vec![self.render_summary(graph, &links, cx)],
        };
        div()
            .id("environments-map-details")
            .track_focus(&self.map.details_focus)
            .min_h(px(80.))
            .tw_xs()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key != "escape" || this.map.picked.is_none() {
                    return;
                }
                cx.stop_propagation();
                this.map.picked = None;
                this.map.found = None;
                cx.notify();
            }))
            .children(problem)
            .children(body)
            .into_any_element()
    }

    /// `FleetSummary`.
    fn render_summary(&self, graph: &fleet::Graph, links: &[&LinkEdge], cx: &App) -> AnyElement {
        let (machines, total, loading) = fleet::summary(graph);
        let attention = links.iter().filter(|l| fleet::link_needs_attention(&l.health)).count();
        let detail = if loading {
            Some(t("Loading links…"))
        } else if attention > 0 {
            Some(t_ctx_with(
                "{count, plural, one {# needs attention} other {# need attention}}",
                "after a count of links: how many of those links have a problem",
                &[("count", &attention.to_string())],
            ))
        } else {
            None
        };
        let title = match total {
            Some(total) => t_with(
                "{machines, plural, one {# machine} other {# machines}}, {links, plural, =0 {no links} one {# link} other {# links}}",
                &[("machines", &machines.to_string()), ("links", &total.to_string())],
            ),
            None => t_with("{machines, plural, one {# machine} other {# machines}}", &[("machines", &machines.to_string())]),
        };
        section().child(heading(title, detail, cx)).into_any_element()
    }

    /// `LinkButton`: what a link reaches, its access, where, and how it is doing.
    fn render_link_button(&self, edge: &LinkEdge, label: String, lg: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let attention = fleet::link_needs_attention(&edge.health);
        let id = edge.id.clone();
        let expires = str_of(&edge.link, "expiresAt").map(|iso| self.when(iso, cx)).unwrap_or_default();
        let url = edge
            .link
            .get("urls")
            .and_then(Value::as_array)
            .and_then(|u| u.first())
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let column = |d: Div| if lg { d.w(px(160.)).flex_none() } else { d.flex_1() };
        let accent = theme.accent;
        h_flex()
            .id(SharedString::from(format!("map-link-row-{}", edge.id)))
            .w_full()
            .gap_x_3()
            .rounded(px(6.))
            .px(px(6.))
            .py_1()
            .cursor_pointer()
            .hover(move |s| s.bg(accent))
            .on_click(cx.listener(move |this, _, window, cx| this.select_within(Focus::Edge(id.clone()), window, cx)))
            .child(access_meter(&edge.access, theme.foreground.opacity(0.8)))
            .child(column(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(label)))
            .child(column(div().min_w_0().truncate().text_color(theme.foreground.opacity(0.8)).child(access_label(&edge.access).0)))
            .when(lg, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .tw_2xs()
                        .text_color(theme.muted_foreground)
                        .child(url),
                )
            })
            .child(
                h_flex()
                    .flex_none()
                    .gap_1p5()
                    .text_color(if attention { health_tone(&edge.health, cx) } else { theme.muted_foreground })
                    .child(health_glyph(&edge.health, cx))
                    .child(if attention {
                        health_label(&edge.health)
                    } else {
                        t_ctx_with("Expires {date}", "the date a link between two machines stops working", &[("date", &expires)])
                    }),
            )
            .into_any_element()
    }

    /// `LinkList`.
    fn render_link_list(
        &self,
        title: Option<String>,
        action: Option<AnyElement>,
        edges: &[&LinkEdge],
        label_of: impl Fn(&LinkEdge) -> String,
        lg: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let rows: Vec<AnyElement> = edges.iter().map(|edge| self.render_link_button(edge, label_of(edge), lg, cx)).collect();
        v_flex()
            .child(
                h_flex()
                    .mb_1()
                    .min_h(px(24.))
                    .gap_3()
                    .children(title.map(|title| div().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(title)))
                    .children(action),
            )
            .when(!rows.is_empty(), |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("map-link-list-{}", edges[0].id)))
                        .mx(px(-6.))
                        .max_h(px(192.))
                        .overflow_y_scroll()
                        .children(rows),
                )
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_node_details(
        &mut self,
        node: &fleet::Node,
        graph: &fleet::Graph,
        links: &[&LinkEdge],
        views: &[EnvironmentView],
        lg: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let label_of = |id: &str| graph.node(id).map(|n| n.label.clone()).unwrap_or_default();
        if node.kind == NodeKind::Client {
            let hosts: Vec<&fleet::EnvNode> = graph.nodes.iter().filter_map(fleet::Node::as_environment).collect();
            let connected = hosts.iter().filter(|h| h.phase == Phase::Connected).count();
            return vec![
                section()
                    .child(heading(
                        node.label.clone(),
                        Some(t_with(
                            "{connected} of {total} connected",
                            &[("connected", &crate::i18n::number(connected)), ("total", &crate::i18n::number(hosts.len()))],
                        )),
                        cx,
                    ))
                    .child(div().text_color(theme.muted_foreground).child(t("Each line from here is a saved route to an environment.")))
                    .into_any_element(),
            ];
        }
        let out: Vec<&LinkEdge> = links.iter().filter(|l| l.from == node.id).copied().collect();
        let incoming: Vec<&LinkEdge> = links.iter().filter(|l| l.to == node.id).copied().collect();
        let linked_from = self.render_link_list(
            Some(t_with(
                "{count, plural, =0 {No known machine links here} one {Linked from # machine} other {Linked from # machines}}",
                &[("count", &incoming.len().to_string())],
            )),
            None,
            &incoming,
            |edge| label_of(&edge.from),
            lg,
            cx,
        );
        match &node.kind {
            NodeKind::Connect { env, .. } => {
                let mut rows = self.render_cloud_rows(views, Some(env), false, cx);
                rows.push(
                    section()
                        .border_t_1()
                        .border_color(theme.border.opacity(0.6))
                        .child(
                            v_flex()
                                .gap_3()
                                .child(
                                    div()
                                        .max_w(px(672.))
                                        .text_color(theme.muted_foreground)
                                        .child(t_with("Add {label} to this app to connect to it.", &[("label", &node.label)])),
                                )
                                .when(!incoming.is_empty(), |d| d.child(linked_from)),
                        )
                        .into_any_element(),
                );
                rows
            }
            NodeKind::Target { address, .. } => {
                let stores = self.stores.clone();
                let host = address.clone();
                let details: Vec<AnyElement> =
                    incoming.iter().map(|edge| self.render_link_details(edge, &label_of(&edge.from), &node.label, false, window, cx)).collect();
                vec![
                    section()
                        .child(
                            h_flex()
                                .flex_wrap()
                                .items_start()
                                .justify_between()
                                .gap_2()
                                .child(heading(node.label.clone(), Some(t("Known only through a link")), cx))
                                .child(
                                    xs_button("map-add-target", Some(Lucide::Plus), t("Add environment"), Variant::Outline, true, cx)
                                        .on_click(move |_, window, cx| super::add::open_add_environment_at(&stores, host.as_deref(), window, cx)),
                                ),
                        )
                        .child(v_flex().gap_4().children(details))
                        .child(div().mt_3().max_w(px(672.)).text_color(theme.muted_foreground).child(t("Not connected, so its links are not shown.")))
                        .into_any_element(),
                ]
            }
            NodeKind::Environment(env) => {
                let view = views.iter().find(|v| v.id == env.env);
                let row = view.map(|view| {
                    if view.saved.is_some() {
                        self.render_saved_row(view, true, cx)
                    } else {
                        let mut subtitle = format!("{} · {}", transport_label(view), status_title(view));
                        if let Some(version) = view.version() {
                            subtitle.push_str(&format!(" · {version}"));
                        }
                        environment_row(view.machine_icon(), view.label.clone(), false, cx)
                            .subtitle(div().truncate().child(subtitle).into_any_element())
                            .into_any_element()
                    }
                });
                let reconnect = view.filter(|v| v.saved.is_some() && v.enabled && !matches!(v.phase, Phase::Connected | Phase::Unsupported)).map(|view| {
                    let stores = self.stores.clone();
                    let id = view.id.clone();
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(div().text_color(theme.muted_foreground).child(status_text(view).0))
                        .child(
                            xs_button("map-reconnect", None, t("Reconnect"), Variant::Outline, view.phase != Phase::Connecting, cx)
                                .when(view.phase != Phase::Connecting, |b| b.on_click(move |_, _, _| stores.retry_environment(&id))),
                        )
                });
                let note = links_note(node, env);
                let link_another = (env.linking == fleet::Linking::Ready && self.session_grants(&env.env, "access:write")).then(|| {
                    let source = node.id.clone();
                    xs_button("map-link-from", Some(Lucide::Plus), t_ctx("Link", "verb, links an environment"), Variant::Primary, true, cx)
                        .on_click(cx.listener(move |this, _, window, cx| this.request_link_from(&source, window, cx)))
                        .into_any_element()
                });
                let title = (env.outgoing == OutgoingState::Loaded).then(|| {
                    t_with(
                        "{count, plural, =0 {Links to no one} one {Links to # machine} other {Links to # machines}}",
                        &[("count", &out.len().to_string())],
                    )
                });
                let out_list = self.render_link_list(title, link_another, &out, |edge| label_of(&edge.to), lg, cx);
                let mut rows: Vec<AnyElement> = row.into_iter().collect();
                rows.push(
                    section()
                        .border_t_1()
                        .border_color(theme.border.opacity(0.6))
                        .child(
                            v_flex()
                                .gap_3()
                                .children(reconnect)
                                .children(note.map(|note| div().max_w(px(672.)).text_color(theme.muted_foreground).child(note)))
                                .child(out_list)
                                .child(linked_from),
                        )
                        .into_any_element(),
                );
                rows
            }
            NodeKind::Client => Vec::new(),
        }
    }

    /// `LinkDetails`.
    #[allow(clippy::too_many_arguments)]
    fn render_link_details(
        &self,
        edge: &LinkEdge,
        source_label: &str,
        target_label: &str,
        link_back: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let link = &edge.link;
        let terms = [
            t_ctx("Access", "access level"),
            t_ctx("Status", "state of a link between two machines"),
            t_ctx("Expires", "label before the date a link expires"),
            t("Addresses"),
            t_ctx("Linked", "label before the date a link was made"),
            t("Last reached"),
        ];
        let shown = if str_of(link, "lastReachedAt").is_some() { terms.len() } else { terms.len() - 1 };
        // `grid-cols-[auto_1fr]`: the terms' column is as wide as its widest term.
        let font = window.text_style().font();
        let term_width = terms[..shown]
            .iter()
            .map(|term| f32::from(crate::ui::tracked::width(term, font.clone(), px(12.), 0., window)))
            .fold(0., f32::max)
            .ceil();
        let [access_term, status_term, expires_term, addresses_term, linked_term, reached_term] = terms;
        let (access, description) = access_label(&edge.access);
        let target = str_of(link, "environmentId").unwrap_or_default().to_owned();
        let busy = self.forgetting.as_deref() == Some(target.as_str());
        let can_unlink = self.session_grants(&edge.source, "access:write");
        let endpoint = |id: &'static str, node: String, label: &str, cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("{id}-{}", edge.id)))
                .rounded(px(2.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .cursor_pointer()
                .hover(|s| s.underline())
                .on_click(cx.listener(move |this, _, window, cx| this.select_within(Focus::Node(node.clone()), window, cx)))
                .child(label.to_owned())
        };
        let term = |text: String| div().text_color(theme.muted_foreground).child(text);
        let row = |name: String, value: AnyElement| {
            h_flex().items_start().gap_x_4().child(term(name).w(px(term_width)).flex_none()).child(div().min_w_0().flex_1().child(value))
        };
        let (from, to) = (edge.from.clone(), edge.to.clone());
        let urls: Vec<String> = link
            .get("urls")
            .and_then(Value::as_array)
            .map(|u| u.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        let back_edge = (from.clone(), to.clone());
        let host = edge.source.clone();
        let target_label_owned = target_label.to_owned();
        v_flex()
            .child(
                h_flex()
                    .mb_2()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_wrap()
                            .gap_1p5()
                            .tw_sm()
                            .child(endpoint("map-link-from", from, source_label, cx))
                            .child(lucide(Lucide::ArrowRight).size(px(14.)).text_color(theme.muted_foreground))
                            .child(endpoint("map-link-to", to, target_label, cx)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .when(link_back, |d| {
                                d.child(
                                    xs_button(
                                        SharedString::from(format!("map-link-back-{}", edge.id)),
                                        None,
                                        t_ctx("Link back…", "button: also link the second machine to the first one"),
                                        Variant::Outline,
                                        true,
                                        cx,
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| this.request_one_link(&back_edge.1, &back_edge.0, window, cx))),
                                )
                            })
                            .when(can_unlink, |d| {
                                d.child(
                                    xs_button(
                                        SharedString::from(format!("map-forget-{}", edge.id)),
                                        None,
                                        t(if busy { "Forgetting…" } else { "Forget" }),
                                        Variant::DestructiveOutline,
                                        !busy,
                                        cx,
                                    )
                                    .when(!busy, |b| {
                                        b.on_click(cx.listener(move |this, _, window, cx| {
                                            this.confirm_forget(&host, &target, &target_label_owned, window, cx)
                                        }))
                                    }),
                                )
                            }),
                    ),
            )
            .child(
                v_flex()
                    .max_w(px(672.))
                    .gap_y_1p5()
                    .child(row(
                        access_term,
                        v_flex()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(access_meter(&edge.access, theme.foreground.opacity(0.8)))
                                    .child(access),
                            )
                            .child(div().text_color(theme.muted_foreground).child(description))
                            .into_any_element(),
                    ))
                    .child(row(
                        status_term,
                        h_flex()
                            .gap_1p5()
                            .text_color(if fleet::link_needs_attention(&edge.health) { health_tone(&edge.health, cx) } else { theme.foreground })
                            .child(health_glyph(&edge.health, cx))
                            .child(super::linked::status_text(&edge.health))
                            .into_any_element(),
                    ))
                    .child(row(
                        expires_term,
                        div().text_color(theme.foreground).child(str_of(link, "expiresAt").map(|iso| self.when(iso, cx)).unwrap_or_default()).into_any_element(),
                    ))
                    .child(row(
                        addresses_term,
                        v_flex()
                            .min_w_0()
                            .font_family(theme.mono_font_family.clone())
                            .tw_2xs()
                            .text_color(theme.foreground)
                            .children(urls.into_iter().map(|url| div().child(url)))
                            .into_any_element(),
                    ))
                    .child(row(
                        linked_term,
                        div().text_color(theme.foreground).child(str_of(link, "linkedAt").map(|iso| self.when(iso, cx)).unwrap_or_default()).into_any_element(),
                    ))
                    .children(str_of(link, "lastReachedAt").map(|iso| {
                        row(reached_term.clone(), div().text_color(theme.foreground).child(self.when(iso, cx)).into_any_element())
                    })),
            )
            .into_any_element()
    }

    /// `StackDetails`: every machine a stack stands for, in a list that mounts only the rows in
    /// view, each a click from its own details.
    #[allow(clippy::too_many_arguments)]
    fn render_stack_details(
        &mut self,
        stack: &Stack,
        graph: &fleet::Graph,
        links: &[&LinkEdge],
        views: &[EnvironmentView],
        lg: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let key = format!("{}:{}", stack.id, self.map.found.clone().unwrap_or_default());
        if self.map.stack_key != key {
            self.map.stack_key = key;
            let value = self.map.found.as_ref().and_then(|id| graph.node(id)).map(|n| n.label.clone()).unwrap_or_default();
            self.map.stack_query.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        let members: Vec<Member> = stack
            .member_ids
            .iter()
            .filter_map(|id| {
                let node = graph.node(id)?;
                match &node.kind {
                    NodeKind::Client => None,
                    NodeKind::Target { address, .. } => {
                        let into: Vec<&&LinkEdge> = links.iter().filter(|l| &l.to == id).collect();
                        let worst = into.iter().min_by_key(|l| fleet::link_trouble_rank(&l.health));
                        Some(Member {
                            id: id.clone(),
                            label: node.label.clone(),
                            detail: match (into.len(), worst) {
                                (1, Some(worst)) => access_label(&worst.access).0,
                                _ => t_with("{count, plural, one {# link in} other {# links in}}", &[("count", &into.len().to_string())]),
                            },
                            address: address.clone(),
                            worst: worst.map(|w| w.health.clone()),
                        })
                    }
                    NodeKind::Environment(env) => Some(Member {
                        id: id.clone(),
                        label: node.label.clone(),
                        detail: views.iter().find(|v| v.id == env.env).map_or_else(|| t("Not added"), |v| status_text(v).0),
                        address: None,
                        worst: None,
                    }),
                    NodeKind::Connect { .. } => Some(Member { id: id.clone(), label: node.label.clone(), detail: t("Not added"), address: None, worst: None }),
                }
            })
            .collect();
        let query = self.map.stack_query.read(cx).value().trim().to_lowercase();
        let shown: Vec<Member> = if query.is_empty() {
            members.clone()
        } else {
            members.iter().filter(|m| m.label.to_lowercase().contains(&query)).cloned().collect()
        };
        let range = if stack.first_label == stack.last_label {
            stack.first_label.clone()
        } else {
            format!("{} … {}", stack.first_label, stack.last_label)
        };
        let detail = match stack.kind {
            StackKind::Environments => vec![
                t_with("{count, plural, one {# environment} other {# environments}}", &[("count", &members.len().to_string())]),
                t_ctx("No links", "these environments take part in no link"),
            ],
            StackKind::Targets => {
                let mut parts = vec![
                    t_with("{machines, plural, one {# machine} other {# machines}}", &[("machines", &members.len().to_string())]),
                    stack.sources.iter().map(|(id, _)| graph.node(id).map(|n| n.label.clone()).unwrap_or_default()).collect::<Vec<_>>().join(", "),
                ];
                if let [(_, access)] = stack.sources.as_slice() {
                    parts.push(access_label(access).0);
                }
                parts.push(t_ctx_with(
                    "{reachable, plural, =0 {None reachable} other {# reachable}}",
                    "on a card for a group of linked machines: how many of them answer right now",
                    &[("reachable", &stack.reachable.to_string())],
                ));
                parts
            }
        }
        .join(" · ");
        let toggle = stack.id.clone();
        let filter = (members.len() > MEMBER_LIST_ROWS).then(|| {
            h_flex()
                .mb_1p5()
                .gap_3()
                .child(compact_input(&self.map.stack_query, cx))
                .when(!query.is_empty(), |d| {
                    d.child(div().text_color(theme.muted_foreground).child(t_with(
                        "{shown} of {count}",
                        &[("shown", &shown.len().to_string()), ("count", &members.len().to_string())],
                    )))
                })
        });
        let count = shown.len();
        let shown = Rc::new(shown);
        let pane = cx.entity().downgrade();
        let list = uniform_list("map-stack-members", count, {
            let shown = shown.clone();
            move |range, _, cx| {
                let theme = cx.theme().clone();
                range
                    .map(|index| {
                        let member = shown[index].clone();
                        let attention = member.worst.as_ref().is_some_and(fleet::link_needs_attention);
                        let pane = pane.clone();
                        let id = member.id.clone();
                        let column = |d: Div, max: f32| if lg { d.w(px(max)).flex_none() } else { d.flex_1() };
                        let accent = theme.accent;
                        h_flex()
                            .id(SharedString::from(format!("map-member-{}", member.id)))
                            .h(px(MEMBER_ROW_HEIGHT))
                            .w_full()
                            .gap_x_3()
                            .rounded(px(6.))
                            .px(px(6.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(accent))
                            .on_click(move |_, window, cx| {
                                let _ = pane.update(cx, |this, cx| this.select_within(Focus::Node(id.clone()), window, cx));
                            })
                            .child(column(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(member.label.clone()), 192.))
                            .child(column(div().min_w_0().truncate().text_color(theme.foreground.opacity(0.8)).child(member.detail.clone()), 160.))
                            .when(lg, |d| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(theme.mono_font_family.clone())
                                        .tw_2xs()
                                        .text_color(theme.muted_foreground)
                                        .children(member.address.clone()),
                                )
                            })
                            .children(member.worst.as_ref().map(|health| {
                                h_flex()
                                    .flex_none()
                                    .gap_1p5()
                                    .text_color(if attention { health_tone(health, cx) } else { theme.muted_foreground })
                                    .child(health_glyph(health, cx))
                                    .child(health_label(health))
                            }))
                    })
                    .collect()
            }
        });
        section()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_start()
                    .justify_between()
                    .gap_2()
                    .child(heading(range, Some(detail), cx))
                    .child(
                        xs_button(
                            "map-stack-toggle",
                            None,
                            if stack.expanded {
                                t_ctx("Collapse", "button: folds a group of machines back into one card")
                            } else {
                                t("Show on map")
                            },
                            Variant::Outline,
                            true,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_stack(&toggle, cx))),
                    ),
            )
            .children(filter)
            .child(
                div()
                    .mx(px(-6.))
                    .h(px(count.min(MEMBER_LIST_ROWS) as f32 * MEMBER_ROW_HEIGHT))
                    .child(list.h_full()),
            )
            .into_any_element()
    }
}

/// `Input size="compact"` at `w-56`.
fn compact_input(state: &Entity<InputState>, cx: &App) -> Div {
    let theme = cx.theme();
    let frame = div()
        .w(px(224.))
        .flex_none()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(crate::ui::dialog::control_fill(cx))
        .shadow(kit::shadow_xs());
    crate::ui::widgets::input_focus_ring(frame, &state.read(cx).focus_handle(cx), cx).child(
        Input::new(state).appearance(false).h(px(28.)).px(px(9.)).py_0().text_size(px(12.)),
    )
}

/// `linksNote`.
fn links_note(node: &fleet::Node, env: &fleet::EnvNode) -> Option<String> {
    if env.phase != Phase::Connected {
        return Some(t("Not connected, so its links are not shown."));
    }
    let label = &[("label", node.label.as_str())];
    match env.outgoing {
        OutgoingState::Off => Some(t_with("To link from {label}, turn on Linked environments in its Labs settings.", label)),
        OutgoingState::Unknown => Some(t_with("This app may not read the links {label} holds.", label)),
        OutgoingState::Error => Some(t_with(
            "Could not load the links {label} holds: {error}",
            &[("label", &node.label), ("error", env.outgoing_error.as_deref().unwrap_or_default())],
        )),
        OutgoingState::Loading => Some(t("Loading linked environments…")),
        OutgoingState::Loaded => None,
    }
}

/// `FleetLegend`: routes by state, links by weight, and two-way links when there are any.
pub(super) fn render_legend(two_way: bool, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let sample = |state: RouteState, cx: &App| {
        let (color, width, dash) = route_wire(state, cx);
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let y = bounds.origin.y + bounds.size.height / 2.;
                let mut builder = PathBuilder::stroke(px(width + 0.25)).with_style(PathStyle::Stroke(StrokeOptions {
                    line_width: width + 0.25,
                    line_cap: LineCap::Round,
                    ..Default::default()
                }));
                if let Some([on, off]) = dash {
                    builder = builder.dash_array(&[px(on), px(off)]);
                }
                builder.move_to(point(bounds.origin.x, y));
                builder.line_to(point(bounds.origin.x + bounds.size.width, y));
                if let Ok(path) = builder.build() {
                    window.paint_path(path, color);
                }
            },
        )
        .w(px(18.))
        .h(px(4.))
        .flex_none()
    };
    let link_color = theme.foreground.opacity(0.7);
    let link = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let o = bounds.origin;
            let mut builder = PathBuilder::fill();
            builder.move_to(point(o.x, o.y + px(3.)));
            builder.line_to(point(o.x + px(22.), o.y + px(0.5)));
            builder.line_to(point(o.x + px(22.), o.y + px(5.5)));
            builder.close();
            if let Ok(path) = builder.build() {
                window.paint_path(path, link_color);
            }
        },
    )
    .w(px(22.))
    .h(px(6.))
    .flex_none();
    let both = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let o = bounds.origin;
            let mut line = PathBuilder::stroke(px(1.75));
            line.move_to(point(o.x + px(5.), o.y + px(4.)));
            line.line_to(point(o.x + px(17.), o.y + px(4.)));
            if let Ok(path) = line.build() {
                window.paint_path(path, link_color);
            }
            for (tip, base) in [(0., 6.), (22., 16.)] {
                let mut head = PathBuilder::fill();
                head.move_to(point(o.x + px(tip), o.y + px(4.)));
                head.line_to(point(o.x + px(base), o.y + px(0.5)));
                head.line_to(point(o.x + px(base), o.y + px(7.5)));
                head.close();
                if let Ok(path) = head.build() {
                    window.paint_path(path, link_color);
                }
            }
        },
    )
    .w(px(22.))
    .h(px(8.))
    .flex_none();
    let item = |sample: AnyElement, label: String| h_flex().gap_1p5().child(sample).child(label);
    h_flex()
        .min_w_0()
        .items_center()
        .gap_x_3()
        .overflow_hidden()
        .whitespace_nowrap()
        .tw_2xs()
        .text_color(theme.muted_foreground)
        .child(item(sample(RouteState::InUse, cx).into_any_element(), t("In use")))
        .child(item(
            sample(RouteState::Standby, cx).into_any_element(),
            t_ctx("Standby", "a network route that is saved but not carrying traffic"),
        ))
        .child(item(sample(RouteState::Down, cx).into_any_element(), t("Offline")))
        .child(item(link.into_any_element(), t_ctx("Link", "noun, in a map legend: a line joining two linked machines")))
        .when(two_way, |d| {
            d.child(item(both.into_any_element(), t_ctx("Two-way", "in a map legend: a link that goes both ways")))
        })
        .into_any_element()
}

/// "How to use the map".
pub(super) fn render_help(can_link: bool, cx: &App) -> AnyElement {
    Popover::new("environments-map-help")
        .appearance(false)
        .anchor(Anchor::TopRight)
        .trigger(
            popup::trigger(kit::ghost_icon_button("environments-map-help-button", Lucide::CircleQuestionMark, 24., 14., cx).rounded(px(6.)))
                .tooltip(t("How to use the map")),
        )
        .content(move |_, _, cx| {
            let theme = cx.theme().clone();
            let bullet = |text: String| h_flex().items_start().gap_2().child(div().flex_none().child("•")).child(div().flex_1().child(text));
            popup::surface(cx)
                .w(px(256.))
                .p_3()
                .gap_1()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(bullet(t("Select a machine to manage it.")))
                .when(can_link, |d| {
                    d.child(bullet(t("Drag a plus onto a machine to link them.")))
                        .child(bullet(t("Shift-click or Shift-drag to select several")))
                })
                .child(bullet(t("A link reaches one machine and stops there.")))
        })
        .into_any_element()
}
