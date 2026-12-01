//! The Environments map (`EnvironmentsMap.tsx`, `EnvironmentsMapDetails.tsx`): the toolbar with
//! "Find a machine" and the help popover, the canvas with this app, the environments and the
//! routes between them, the legend and zoom controls under it, and the details of what is
//! selected. The scene is laid out by `environment::fleet` and drawn at the view's scale.

use crate::i18n::{t, t_ctx, t_ctx_with, t_with};
use super::environments::{EnvironmentsPane, Fold, diagnosis_of, status_text, status_title, transport_label};
use crate::environment::fleet::{self, EnvironmentInput, Layout, RouteInput, RouteState, Segment};
use crate::environment::routes::route_pill_label;
use crate::environment::store::EnvironmentView;
use crate::environment::{EnvId, Phase};
use crate::ui::popup;
use crate::ui::settings::kit;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

/// `--success`: emerald-500 in both modes.
pub(super) fn success(_: &App) -> Hsla {
    rgb(0x00bc7d).into()
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Picked {
    Client,
    Environment(EnvId),
}

/// The links an environment holds (`peerLinks.list`), for its card and the summary.
#[derive(Clone)]
pub(super) enum Links {
    Loading,
    Loaded(usize),
    Error(String),
}

pub(super) struct MapState {
    pub(super) query: Entity<InputState>,
    pub(super) picked: Option<Picked>,
    /// A view set by hand (zoom, pan, a search); `None` fits the map to the canvas.
    pub(super) held: Option<fleet::View>,
    /// The canvas's width as last laid out; the scene is laid out for it.
    pub(super) width: Rc<Cell<f32>>,
    pub(super) drag: Option<(Point<Pixels>, fleet::View, bool)>,
    pub(super) links: HashMap<EnvId, Links>,
    /// The locale `query`'s placeholder is in.
    query_locale: &'static str,
    _subscriptions: Vec<Subscription>,
}

impl MapState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<EnvironmentsPane>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Find a machine"));
        let subscriptions = vec![cx.subscribe(&query, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.go_to_first_match(cx),
            _ => {}
        })];
        Self {
            query,
            picked: None,
            held: None,
            width: Rc::new(Cell::new(0.)),
            query_locale: "",
            drag: None,
            links: HashMap::new(),
            _subscriptions: subscriptions,
        }
    }
}

/// A route's line as painted: its path, color, width, dash and whether it is in focus.
type Wire = (Vec<Segment>, Hsla, f32, Option<[f32; 2]>, bool);

/// `offersLinkedEnvironments`: the server supports links and its Labs switch is on.
fn offers_links(config: &crate::model::config::ServerConfig) -> bool {
    config.raw.pointer("/environment/capabilities/peerLinks").and_then(Value::as_bool) == Some(true)
        && config.settings.get("linkedEnvironmentsEnabled").and_then(Value::as_bool) == Some(true)
}

/// What the card under a machine's name says (`environmentStatusText`).
fn card_status(view: &EnvironmentView, links: Option<&Links>, offers: bool) -> (String, bool) {
    let refused = !view.routes().is_empty()
        && view
            .routes()
            .iter()
            .all(|r| view.state.refused_routes.iter().any(|id| id == r.id()));
    if view.phase != Phase::Connected {
        if !view.enabled && view.phase != Phase::Unsupported {
            return (t("Off"), false);
        }
        if refused {
            return (t("Sign-in refused"), false);
        }
        let text = match view.phase {
            Phase::Connecting => "Connecting…",
            Phase::Reconnecting if view.state.awaiting_approval() => "Waiting for approval",
            Phase::Reconnecting => "Reconnecting…",
            Phase::Unsupported => "Client not supported",
            Phase::Error => "Connection failed",
            _ => "Not connected",
        };
        return (t(text), false);
    }
    if !offers {
        return (t("Linked environments is off"), false);
    }
    match links {
        None | Some(Links::Loading) => (t("Loading links…"), false),
        Some(Links::Error(_)) => (t("Links could not be loaded"), true),
        Some(Links::Loaded(n)) => (
            t_with(
                "{count, plural, =0 {No links out} one {# link out} other {# links out}}",
                &[("count", &n.to_string())],
            ),
            false,
        ),
    }
}

fn route_wire(state: RouteState, cx: &App) -> (Hsla, f32, Option<[f32; 2]>) {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    match state {
        RouteState::InUse => (success(cx), 1.75, None),
        RouteState::Standby => (muted.opacity(0.6), 1., None),
        RouteState::Trying => (crate::theme::extra(cx).warning, 1., Some([1., 4.])),
        RouteState::Down => (muted.opacity(0.6), 1., Some([4., 4.])),
        RouteState::Idle => (muted.opacity(0.4), 1., Some([4., 4.])),
        RouteState::Refused => (theme.danger.opacity(0.8), 1., Some([4., 4.])),
        RouteState::Offered => (muted.opacity(0.5), 1., Some([1., 4.])),
    }
}

fn dot(phase: Phase, enabled: bool, cx: &App) -> Hsla {
    if !enabled {
        return cx.theme().muted_foreground.opacity(0.4);
    }
    match phase {
        Phase::Connected => success(cx),
        Phase::Connecting | Phase::Reconnecting => crate::theme::extra(cx).warning,
        Phase::Error => cx.theme().danger,
        _ => cx.theme().muted_foreground.opacity(0.4),
    }
}

impl EnvironmentsPane {
    fn inputs(&self, views: &[EnvironmentView], cx: &App) -> Vec<EnvironmentInput> {
        views
            .iter()
            .map(|view| EnvironmentInput {
                env: view.id.clone(),
                label: view.label.clone(),
                phase: view.phase,
                enabled: view.enabled,
                routes: if view.is_primary() {
                    // `PrimaryConnectionTarget` on loopback: "This device".
                    vec![RouteInput {
                        id: "primary".into(),
                        label: t("This device"),
                    }]
                } else {
                    view.routes()
                        .iter()
                        .map(|route| RouteInput {
                            id: route.id().to_owned(),
                            label: route_pill_label(route),
                        })
                        .collect()
                },
                active_route: view.state.active_route.clone(),
                refused: view.state.refused_routes.clone(),
                offered: false,
            })
            .chain(self.connect_machines(views, cx).into_iter().map(|(env, label)| EnvironmentInput {
                env,
                label,
                phase: Phase::Available,
                enabled: true,
                routes: vec![RouteInput {
                    id: "offer".into(),
                    label: "T3 Connect".into(),
                }],
                active_route: None,
                refused: Vec::new(),
                offered: true,
            }))
            .collect()
    }

    /// The machines on the T3 Connect account this app has not added (`connectOnly`).
    pub(super) fn connect_machines(&self, views: &[EnvironmentView], cx: &App) -> Vec<(EnvId, String)> {
        if !crate::environment::cloud::available() {
            return Vec::new();
        }
        let store = self.stores.environments.read(cx);
        store
            .cloud
            .discovery
            .environments
            .iter()
            .map(|d| (d.environment.environment_id.clone(), d.environment.label.clone()))
            .filter(|(id, _)| {
                store.primary_id.as_deref() != Some(id.as_str()) && !views.iter().any(|v| v.id.as_str() == id)
            })
            .map(|(id, label)| (EnvId::new(&id), label))
            .collect()
    }

    fn current_view(&self, layout: &Layout, width: f32, height: f32) -> fleet::View {
        self.map.held.unwrap_or_else(|| fleet::fit(layout, width, height))
    }

    fn matches(&self, views: &[EnvironmentView], cx: &App) -> Option<Vec<EnvId>> {
        let query = self.map.query.read(cx).value().to_string();
        if query.trim().is_empty() {
            return None;
        }
        Some(fleet::search(
            views.iter().map(|v| (&v.id, v.label.as_str())),
            &query,
        ))
    }

    fn go_to_first_match(&mut self, cx: &mut Context<Self>) {
        let views = self.stores.environment_views(cx);
        let Some(first) = self.matches(&views, cx).and_then(|m| m.into_iter().next()) else {
            return;
        };
        let width = self.map.width.get();
        let inputs = self.inputs(&views, cx);
        let layout = fleet::layout(&t("This device"), &inputs, Some(width));
        let height = fleet::canvas_height(&layout, width);
        if let Some((_, rect)) = layout.cards.iter().find(|(env, _)| *env == first) {
            let view = self.current_view(&layout, width, height);
            let scale = view.scale.max(0.85);
            self.map.held = Some(fleet::View {
                scale,
                x: width / 2. - (rect.x + rect.width / 2.) * scale,
                y: height / 2. - (rect.y + rect.height / 2.) * scale,
            });
        }
        self.map.picked = Some(Picked::Environment(first));
        cx.notify();
    }

    /// Asks each connected environment that offers links for them, once per map visit.
    fn load_links(&mut self, views: &[EnvironmentView], cx: &mut Context<Self>) {
        for view in views {
            let offers = offers_links(&self.stores.config_for(&view.id, cx).read(cx).config);
            if !view.connected() || !offers || self.map.links.contains_key(&view.id) {
                continue;
            }
            self.map.links.insert(view.id.clone(), Links::Loading);
            let reply = self
                .stores
                .client
                .on(&view.id)
                .call_with_reply("peerLinks.list", serde_json::json!({}));
            let env = view.id.clone();
            cx.spawn(async move |this, cx| {
                let result = reply.recv().await;
                let _ = this.update(cx, |this, cx| {
                    let links = match result {
                        Ok(Ok(value)) => Links::Loaded(
                            value
                                .get("links")
                                .and_then(Value::as_array)
                                .map_or(0, Vec::len),
                        ),
                        Ok(Err(error)) => Links::Error(error),
                        Err(_) => Links::Error("Not connected".into()),
                    };
                    this.map.links.insert(env, links);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(super) fn render_map(
        &mut self,
        views: &[EnvironmentView],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.load_links(views, cx);
        if self.map.query_locale != crate::i18n::locale() {
            self.map.query_locale = crate::i18n::locale();
            kit::placeholder(&self.map.query, t("Find a machine"), window, cx);
        }
        let theme = cx.theme().clone();
        let matches = self.matches(views, cx);
        let status = matches.as_ref().map(|m| match m.len() {
            0 => t("No machine by that name"),
            n => t_ctx_with(
                "{count, plural, one {# match} other {# matches}}",
                "how many machines a search by name found",
                &[("count", &n.to_string())],
            ),
        });
        let toolbar = h_flex()
            .flex_wrap()
            .items_center()
            .gap_x_3()
            .gap_y_1p5()
            .rounded_t(px(11.))
            .border_b_1()
            .border_color(theme.border.opacity(0.6))
            .bg(theme.background.opacity(0.5))
            .px_3()
            .py(px(6.))
            .child(self.render_search(cx))
            .child(
                div()
                    .min_w_0()
                    .tw_2xs()
                    .text_color(theme.muted_foreground)
                    .children(status),
            )
            .child(h_flex().ml_auto().gap_2().child(render_help(cx)));
        let width = self.map.width.get().max(1.);
        let inputs = self.inputs(views, cx);
        let layout = fleet::layout(&t("This device"), &inputs, (width > 1.).then_some(width));
        let height = fleet::canvas_height(&layout, width);
        let view = self.current_view(&layout, width, height);
        let canvas = self.render_canvas(views, &layout, view, height, matches.as_deref(), window, cx);
        let legend = h_flex()
            .justify_between()
            .gap_3()
            .bg(theme.background.opacity(0.5))
            .px_3()
            .py_1()
            .child(render_legend(cx))
            .child(self.render_zoom(&layout, width, height, cx));
        // Separate rows of the section's card, which rules a line between each, as the web's.
        vec![
            toolbar.into_any_element(),
            canvas,
            legend.into_any_element(),
            self.render_details(views, cx),
        ]
    }

    fn render_search(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let focus = self.map.query.read(cx).focus_handle(cx);
        let frame = h_flex()
            .w(px(192.))
            .h(px(28.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.input)
            .bg(crate::ui::dialog::control_fill(cx))
            .shadow(kit::shadow_xs())
            .child(
                lucide(Lucide::Search)
                    .size(px(16.))
                    .ml(px(9.))
                    .flex_none()
                    .text_color(theme.foreground),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.map.query)
                        .appearance(false)
                        .h(px(26.))
                        .pl(px(6.))
                        .pr(px(9.))
                        .py_0()
                        .text_size(px(14.)),
                ),
            );
        crate::ui::widgets::input_focus_ring(frame, &focus, cx)
            .capture_action(cx.listener(|this, _: &gpui_kit::component::input::Escape, window, cx| {
                if !this.map.query.read(cx).value().is_empty() {
                    cx.stop_propagation();
                    this.map
                        .query
                        .update(cx, |state, cx| state.set_value("", window, cx));
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_canvas(
        &mut self,
        views: &[EnvironmentView],
        layout: &Layout,
        view: fleet::View,
        height: f32,
        matches: Option<&[EnvId]>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let s = view.scale;
        let at = move |x: f32, y: f32| (x * s + view.x, y * s + view.y);
        let lit_env = match &self.map.picked {
            Some(Picked::Environment(env)) => Some(Some(env.clone())),
            Some(Picked::Client) => Some(None),
            None => None,
        };
        let route_lit = |env: &EnvId| match &lit_env {
            None | Some(None) => true,
            Some(Some(picked)) => picked == env,
        };
        let node_dimmed = |env: Option<&EnvId>| {
            let off_search = matches.is_some_and(|m| env.is_none_or(|e| !m.contains(e)));
            let off_focus = match (&lit_env, env) {
                (Some(Some(picked)), Some(env)) => picked != env,
                _ => false,
            };
            off_search || off_focus
        };
        // Wires, painted under the nodes; the lit ones last so they lie over the rest.
        let mut wires: Vec<Wire> = layout
            .routes
            .iter()
            .map(|route| {
                let (color, width, dash) = route_wire(route.state, cx);
                let lit = route_lit(&route.env);
                (
                    route.path.clone(),
                    if lit { color } else { color.opacity(color.a * 0.25) },
                    width,
                    dash,
                    lit,
                )
            })
            .collect();
        wires.sort_by_key(|w| w.4);
        let border = theme.border;
        let measured = self.map.width.clone();
        let pane = cx.entity().downgrade();
        let scene_paint = canvas(
            move |bounds, _, cx| {
                let width = f32::from(bounds.size.width);
                if (measured.get() - width).abs() > 0.5 {
                    measured.set(width);
                    let _ = pane.update(cx, |_, cx| cx.notify());
                }
            },
            move |bounds, _, window, _| {
                let origin = bounds.origin;
                // `radial-gradient(circle, var(--border) 1px, transparent 1.5px)` tiled at 24px.
                let tile = 24. * s;
                if tile >= 4. {
                    let start_x = (view.x + tile / 2.).rem_euclid(tile);
                    let start_y = (view.y + tile / 2.).rem_euclid(tile);
                    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    let mut y = start_y;
                    while y < h {
                        let mut x = start_x;
                        while x < w {
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(origin.x + px(x - 1.25), origin.y + px(y - 1.25)),
                                    size(px(2.5), px(2.5)),
                                ),
                                border,
                            ).corner_radii(px(1.25)));
                            x += tile;
                        }
                        y += tile;
                    }
                }
                for (path, color, width, dash, _) in &wires {
                    let style = PathStyle::Stroke(StrokeOptions {
                        line_width: width * s,
                        line_cap: LineCap::Round,
                        ..Default::default()
                    });
                    let mut builder = PathBuilder::stroke(px(width * s)).with_style(style);
                    if let Some([on, off]) = dash {
                        builder = builder.dash_array(&[px(on * s), px(off * s)]);
                    }
                    let point_at = |x: f32, y: f32| {
                        let (x, y) = at(x, y);
                        point(origin.x + px(x), origin.y + px(y))
                    };
                    for segment in path {
                        match *segment {
                            Segment::Move(x, y) => builder.move_to(point_at(x, y)),
                            Segment::Line(x, y) => builder.line_to(point_at(x, y)),
                            Segment::Cubic(ax, ay, bx, by, x, y) => {
                                builder.cubic_bezier_to(point_at(x, y), point_at(ax, ay), point_at(bx, by))
                            }
                        }
                    }
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, *color);
                    }
                }
            },
        )
        .absolute()
        .inset_0();
        let rect_style = |x: f32, y: f32, w: f32, h: f32| {
            let (left, top) = at(x, y);
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(w * s))
                .h(px(h * s))
        };
        let mut children: Vec<AnyElement> = vec![scene_paint.into_any_element()];
        for (title, x) in &layout.columns {
            let (left, top) = at(*x, 0.);
            children.push(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .whitespace_nowrap()
                    .tw(11. * s, 16. * s)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child(t(title))
                    .into_any_element(),
            );
        }
        for route in &layout.routes {
            let lit = route_lit(&route.env);
            let p = route.pill;
            let (border_color, weight, text, dashed) = match (lit, route.state) {
                (false, _) => (theme.border.opacity(0.5), FontWeight::NORMAL, theme.muted_foreground.opacity(0.45), false),
                (true, RouteState::InUse) => (success(cx).opacity(0.7), FontWeight::MEDIUM, theme.foreground, false),
                (true, RouteState::Standby) => (theme.border, FontWeight::NORMAL, theme.muted_foreground, false),
                (true, RouteState::Trying) => (extra.warning.opacity(0.6), FontWeight::NORMAL, theme.muted_foreground, false),
                (true, RouteState::Down | RouteState::Idle) => (theme.border, FontWeight::NORMAL, theme.muted_foreground, true),
                (true, RouteState::Refused) => (theme.danger.opacity(0.6), FontWeight::NORMAL, theme.danger, true),
                (true, RouteState::Offered) => (theme.border, FontWeight::NORMAL, theme.muted_foreground, true),
            };
            children.push(
                rect_style(p.x, p.y, p.width, p.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border(px(s))
                    .border_color(border_color)
                    .when(dashed, |d| d.border_dashed())
                    .bg(theme.background)
                    .px(px(6. * s))
                    .text_size(px(11. * s))
                    .line_height(px(11. * s))
                    .font_weight(weight)
                    .text_color(text)
                    .child(div().truncate().child(route.label.clone()))
                    .into_any_element(),
            );
        }
        let primary = theme.primary;
        let ring = move |d: Stateful<Div>, picked: bool, radius: Pixels| {
            d.when(picked, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(radius)
                        .border(px(2.))
                        .border_color(primary),
                )
            })
        };
        // This app's card.
        let c = layout.client;
        let picked = self.map.picked == Some(Picked::Client);
        let hover_border = theme.foreground.opacity(0.5);
        children.push(
            ring(
                rect_style(c.x, c.y, c.width, c.height)
                    .id("map-client")
                    .flex()
                    .items_center()
                    .gap(px(8. * s))
                    .rounded_full()
                    .border(px(s))
                    .border_color(theme.foreground.opacity(0.25))
                    .bg(extra.card)
                    .px(px(14. * s))
                    .text_color(theme.foreground)
                    .cursor_pointer()
                    .hover(move |st| st.border_color(hover_border))
                    .when(node_dimmed(None) && matches.is_none(), |d| d.opacity(0.4))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.map.picked = if this.map.picked == Some(Picked::Client) {
                            None
                        } else {
                            Some(Picked::Client)
                        };
                        cx.notify();
                    }))
                    .child(
                        lucide(Lucide::AppWindow)
                            .size(px(16. * s))
                            .flex_none()
                            .text_color(theme.muted_foreground),
                    )
                    .child(
                        div()
                            .truncate()
                            .tw(12. * s, 16. * s)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("This device")),
                    ),
                picked,
                px(c.height * s / 2.),
            )
            .into_any_element(),
        );
        // The environments' cards.
        let connect_machines = self.connect_machines(views, cx);
        for (env, rect) in &layout.cards {
            let Some(view) = views.iter().find(|v| &v.id == env) else {
                // A machine on the T3 Connect account, not added to this app.
                let Some((_, label)) = connect_machines.iter().find(|(id, _)| id == env) else {
                    continue;
                };
                let availability = self
                    .stores
                    .environments
                    .read(cx)
                    .cloud
                    .discovery
                    .get(env.as_str())
                    .map(|d| d.availability)
                    .unwrap_or(crate::environment::cloud::Availability::Checking);
                let picked = self.map.picked == Some(Picked::Environment(env.clone()));
                let hover_border = theme.foreground.opacity(0.55);
                let env_id = env.clone();
                children.push(
                    ring(
                        rect_style(rect.x, rect.y, rect.width, rect.height)
                            .id(SharedString::from(format!("map-connect-{env}")))
                            .flex()
                            .items_center()
                            .gap(px(8. * s))
                            .rounded(px(8. * s))
                            .border(px(s))
                            .border_dashed()
                            .border_color(theme.foreground.opacity(0.3))
                            .bg(extra.card.opacity(0.6))
                            .px(px(10. * s))
                            .cursor_pointer()
                            .hover(move |st| st.border_color(hover_border))
                            .when(node_dimmed(Some(env)), |d| d.opacity(0.4))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let picked = Picked::Environment(env_id.clone());
                                this.map.picked = if this.map.picked.as_ref() == Some(&picked) {
                                    None
                                } else {
                                    Some(picked)
                                };
                                cx.notify();
                            }))
                            .child(
                                lucide(Lucide::Cloud)
                                    .size(px(16. * s))
                                    .flex_none()
                                    .text_color(theme.muted_foreground),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .tw(12. * s, 16. * s)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.foreground)
                                            .child(label.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .tw(11. * s, 16. * s)
                                            .text_color(theme.muted_foreground)
                                            .child(format!(
                                                "{} · {}",
                                                t("Not added"),
                                                super::connect::availability_text(availability)
                                            )),
                                    ),
                            ),
                        picked,
                        px(8. * s),
                    )
                    .into_any_element(),
                );
                continue;
            };
            let offers = offers_links(&self.stores.config_for(env, cx).read(cx).config);
            let (status, error) = card_status(view, self.map.links.get(env), offers);
            let dimmed_card = !view.enabled || view.phase == Phase::Unsupported;
            let picked = self.map.picked == Some(Picked::Environment(env.clone()));
            let hover_border = theme.foreground.opacity(0.45);
            let env_id = env.clone();
            let shadow = BoxShadow {
                color: hsla(0., 0., 0., 0.05),
                offset: point(px(0.), px(1. * s)),
                blur_radius: px(3. * s),
                spread_radius: px(0.),
                inset: false,
            };
            children.push(
                ring(
                    rect_style(rect.x, rect.y, rect.width, rect.height)
                        .id(SharedString::from(format!("map-env-{env}")))
                        .flex()
                        .items_center()
                        .gap(px(8. * s))
                        .rounded(px(8. * s))
                        .border(px(s))
                        .map(|d| {
                            if dimmed_card {
                                d.border_dashed().border_color(theme.foreground.opacity(0.25))
                            } else {
                                d.border_color(theme.foreground.opacity(0.2))
                            }
                        })
                        .bg(extra.card)
                        .shadow(vec![shadow])
                        .px(px(10. * s))
                        .text_color(theme.foreground)
                        .cursor_pointer()
                        .hover(move |st| st.border_color(hover_border))
                        .when(node_dimmed(Some(env)), |d| d.opacity(0.4))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let picked = Picked::Environment(env_id.clone());
                            this.map.picked = if this.map.picked.as_ref() == Some(&picked) {
                                None
                            } else {
                                Some(picked)
                            };
                            cx.notify();
                        }))
                        .child(
                            div()
                                .relative()
                                .flex_none()
                                .size(px(24. * s))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6. * s))
                                .bg(theme.muted)
                                .when(dimmed_card, |d| d.opacity(0.6))
                                .child(
                                    lucide(view.machine_icon())
                                        .size(px(14. * s))
                                        .text_color(theme.foreground.opacity(0.8)),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .right(px(-4. * s))
                                        .bottom(px(-4. * s))
                                        .size(px(10. * s))
                                        .rounded_full()
                                        .border(px(2. * s))
                                        .border_color(extra.card)
                                        .bg(dot(view.phase, view.enabled, cx)),
                                ),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .pr(px(6. * s))
                                .when(dimmed_card, |d| d.opacity(0.7))
                                .child(
                                    div()
                                        .tw(12. * s, 16. * s)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .line_clamp(2)
                                        .child(view.label.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .tw(11. * s, 16. * s)
                                        .text_color(if error {
                                            theme.danger
                                        } else {
                                            theme.muted_foreground
                                        })
                                        .child(status),
                                ),
                        ),
                    picked,
                    px(8. * s),
                )
                .into_any_element(),
            );
        }
        div()
            .id("environments-canvas")
            .relative()
            .w_full()
            .h(px(height))
            .overflow_hidden()
            .bg(theme.background.opacity(0.5))
            .cursor(if self.map.drag.is_some() {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.map.drag = Some((event.position, view, false));
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let Some((start, origin, moved)) = this.map.drag else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    this.map.drag = None;
                    cx.notify();
                    return;
                }
                let dx = f32::from(event.position.x - start.x);
                let dy = f32::from(event.position.y - start.y);
                if !moved && dx.hypot(dy) < 4. {
                    return;
                }
                this.map.drag = Some((start, origin, true));
                this.map.held = Some(fleet::View {
                    x: origin.x + dx,
                    y: origin.y + dy,
                    scale: origin.scale,
                });
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if let Some((_, _, moved)) = this.map.drag.take() {
                        let _ = moved;
                        cx.notify();
                    }
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                if !(event.modifiers.control || event.modifiers.platform) {
                    return;
                }
                let dy = f32::from(event.delta.pixel_delta(window.line_height()).y);
                let width = this.map.width.get();
                let views = this.stores.environment_views(cx);
                let layout = fleet::layout(&t("This device"), &this.inputs(&views, cx), Some(width));
                let height = fleet::canvas_height(&layout, width);
                let fit = fleet::fit(&layout, width, height);
                let current = this.map.held.unwrap_or(fit);
                // The pointer's place on the canvas; the canvas spans the card's width.
                let anchor = (width / 2., height / 2.);
                this.map.held = Some(fleet::zoom(current, (dy * 0.01).exp(), anchor, fit.scale));
                cx.stop_propagation();
                cx.notify();
            }))
            .children(children)
            .into_any_element()
    }

    fn render_zoom(&self, layout: &Layout, width: f32, height: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let fit = fleet::fit(layout, width, height);
        let held = self.map.held.is_some();
        let zoom = move |factor: f32| {
            move |this: &mut EnvironmentsPane, _: &ClickEvent, _: &mut Window, cx: &mut Context<EnvironmentsPane>| {
                let current = this.map.held.unwrap_or(fit);
                this.map.held = Some(fleet::zoom(current, factor, (width / 2., height / 2.), fit.scale));
                cx.notify();
            }
        };
        let button = |id: &'static str, icon: Lucide, label: String, enabled: bool, cx: &mut Context<Self>| {
            kit::ghost_icon_button(id, icon, 24., 14., cx)
                .rounded(px(6.))
                .tooltip(tip(label))
                .when(!enabled, |b| b.opacity(0.64))
        };
        h_flex()
            .flex_none()
            .items_center()
            .gap_1()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border.opacity(0.6))
            .bg(theme.popover.opacity(0.9))
            .p_0p5()
            .shadow(kit::shadow_xs())
            .child(button("map-zoom-out", Lucide::Minus, t("Zoom out"), true, cx).on_click(cx.listener(zoom(0.8))))
            .child(button("map-zoom-in", Lucide::Plus, t("Zoom in"), true, cx).on_click(cx.listener(zoom(1.25))))
            .child(
                button("map-fit", Lucide::Maximize, t("Fit the map to view"), held, cx).when(held, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| {
                        this.map.held = None;
                        cx.notify();
                    }))
                }),
            )
            .into_any_element()
    }

    /// `FleetDetails`: the summary, or what is selected.
    fn render_details(&self, views: &[EnvironmentView], cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let heading = |title: String, detail: Option<String>| {
            h_flex()
                .flex_wrap()
                .items_baseline()
                .gap_x_2()
                .mb_2()
                .child(
                    div()
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(title),
                )
                .children(detail.map(|d| div().text_color(theme.muted_foreground).child(d)))
        };
        let section = || div().px_4().py_3();
        let body: Vec<AnyElement> = match &self.map.picked {
            None => {
                let machines = views.len();
                let connected: Vec<&EnvironmentView> = views.iter().filter(|v| v.connected()).collect();
                let loading = connected
                    .iter()
                    .any(|v| matches!(self.map.links.get(&v.id), Some(Links::Loading)));
                let loaded = connected
                    .iter()
                    .any(|v| matches!(self.map.links.get(&v.id), Some(Links::Loaded(_))));
                let failed = connected
                    .iter()
                    .any(|v| matches!(self.map.links.get(&v.id), Some(Links::Error(_))));
                let links: usize = self
                    .map
                    .links
                    .values()
                    .map(|l| if let Links::Loaded(n) = l { *n } else { 0 })
                    .sum();
                let title = if !loading && loaded && !failed {
                    t_with(
                        "{machines, plural, one {# machine} other {# machines}}, {links, plural, =0 {no links} one {# link} other {# links}}",
                        &[("machines", &machines.to_string()), ("links", &links.to_string())],
                    )
                } else {
                    t_with(
                        "{machines, plural, one {# machine} other {# machines}}",
                        &[("machines", &machines.to_string())],
                    )
                };
                vec![
                    section()
                        .child(heading(title, loading.then(|| t("Loading links…"))))
                        .into_any_element(),
                ]
            }
            Some(Picked::Client) => {
                let total = views.len();
                let connected = views.iter().filter(|v| v.connected()).count();
                vec![
                    section()
                        .child(heading(
                            t("This device"),
                            Some(t_with(
                                "{connected} of {total} connected",
                                &[("connected", &crate::i18n::number(connected)), ("total", &crate::i18n::number(total))],
                            )),
                        ))
                        .child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(t("Each line from here is a saved route to an environment.")),
                        )
                        .into_any_element(),
                ]
            }
            Some(Picked::Environment(env)) => {
                let Some(view) = views.iter().find(|v| &v.id == env) else {
                    // `renderConnectMachine`: the machine's row with its Add button.
                    return v_flex()
                        .children(self.render_cloud_rows(views, Some(env), false, cx))
                        .into_any_element();
                };
                let row = if view.saved.is_some() {
                    self.render_saved_row(view, true, cx)
                } else {
                    let mut subtitle = format!("{} · {}", transport_label(view), status_title(view));
                    if let Some(version) = view.version() {
                        subtitle.push_str(&format!(" · {version}"));
                    }
                    super::environments::environment_row(view.machine_icon(), view.label.clone(), false, cx)
                        .subtitle(div().truncate().child(subtitle).into_any_element())
                        .into_any_element()
                };
                let offers = offers_links(&self.stores.config_for(env, cx).read(cx).config);
                let links = self.map.links.get(env).cloned();
                let note = if !view.connected() {
                    Some(t("Not connected, so its links are not shown."))
                } else if !offers {
                    Some(t_with(
                        "To link from {label}, turn on Linked environments in its Labs settings.",
                        &[("label", &view.label)],
                    ))
                } else {
                    match &links {
                        None | Some(Links::Loading) => Some(t("Loading linked environments…")),
                        Some(Links::Error(error)) => Some(t_with(
                            "Could not load the links {label} holds: {error}",
                            &[("label", &view.label), ("error", error)],
                        )),
                        Some(Links::Loaded(_)) => None,
                    }
                };
                let reconnect = (view.saved.is_some()
                    && view.enabled
                    && !matches!(view.phase, Phase::Connected | Phase::Unsupported))
                .then(|| {
                    let stores = self.stores.clone();
                    let env = env.clone();
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(div().text_color(theme.muted_foreground).child(status_text(view).0))
                        .child(
                            kit::outline_button_xs(
                                "map-reconnect",
                                None,
                                t("Reconnect"),
                                view.phase != Phase::Connecting,
                                cx,
                            )
                            .on_click(move |_, _, _| stores.retry_environment(&env)),
                        )
                });
                let links_title = match links {
                    Some(Links::Loaded(n)) if view.connected() => Some(t_with(
                        "{count, plural, =0 {Links to no one} one {Links to # machine} other {Links to # machines}}",
                        &[("count", &n.to_string())],
                    )),
                    _ => None,
                };
                let _ = diagnosis_of;
                let _ = Fold::Routes;
                vec![
                    row,
                    section()
                        .border_t_1()
                        .border_color(theme.border.opacity(0.6))
                        .child(
                            v_flex()
                                .gap_3()
                                .children(reconnect)
                                .children(note.map(|note| {
                                    div().max_w(px(672.)).text_color(theme.muted_foreground).child(note)
                                }))
                                .children(links_title.map(|title| {
                                    div()
                                        .min_h(px(24.))
                                        .flex()
                                        .items_center()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.foreground)
                                        .child(title)
                                }))
                                .child(
                                    div()
                                        .min_h(px(24.))
                                        .flex()
                                        .items_center()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.foreground)
                                        .child(t_with(
                                            "{count, plural, =0 {No known machine links here} one {Linked from # machine} other {Linked from # machines}}",
                                            &[("count", "0")],
                                        )),
                                ),
                        )
                        .into_any_element(),
                ]
            }
        };
        v_flex()
            .min_h(px(80.))
            .border_t_1()
            .border_color(theme.border.opacity(0.6))
            .tw_xs()
            .children(body)
            .into_any_element()
    }
}

/// `FleetLegend`: routes by state, links by weight.
fn render_legend(cx: &App) -> AnyElement {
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
    let item = |sample: AnyElement, label: String| {
        h_flex().gap_1p5().child(sample).child(label)
    };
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
        .child(item(
            link.into_any_element(),
            t_ctx("Link", "noun, in a map legend: a line joining two linked machines"),
        ))
        .into_any_element()
}

/// "How to use the map".
fn render_help(cx: &App) -> AnyElement {
    Popover::new("environments-map-help")
        .appearance(false)
        .anchor(Anchor::TopRight)
        .trigger(popup::trigger(
            kit::ghost_icon_button("environments-map-help-button", Lucide::CircleQuestionMark, 24., 14., cx)
                .rounded(px(6.)),
        ).tooltip(t("How to use the map")))
        .content(|_, _, cx| {
            let theme = cx.theme().clone();
            let bullet = |text: String| {
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(div().flex_none().child("•"))
                    .child(div().flex_1().child(text))
            };
            popup::surface(cx)
                .w(px(256.))
                .p_3()
                .gap_1()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(bullet(t("Select a machine to manage it.")))
                .child(bullet(t("A link reaches one machine and stops there.")))
        })
        .into_any_element()
}
