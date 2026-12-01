//! The Environments map (`EnvironmentsMap.tsx`, `EnvironmentsMapDetails.tsx`): the toolbar with
//! "Find a machine", "Link several…" and the help popover, the canvas with this app, the
//! environments, the routes to them, the links they hold to each other and to machines known
//! only through a link, stacks of many such machines, and each environment's link handle to drag
//! onto another machine; the legend and zoom controls under it, and the details of what is
//! selected. The scene is laid out by `environment::fleet` and drawn at the view's scale.

use super::environments::EnvironmentsPane;
use super::map_details::{render_help, render_legend};
use super::linked::{LinkDialog, Prefill, linkable_machines, offers_links};
use crate::environment::fleet::{
    self, ConnectInput, EnvNode, EnvironmentInput, Focus, Layout, LinkAction, LinkEdge, LinkOffer, LinkPath, Linking, Node,
    NodeKind, OfferTarget, Outgoing, OutgoingState, Rect, RouteInput, RouteState, Segment, Stack,
};
use crate::environment::link_batch::Health;
use crate::environment::routes::route_pill_label;
use crate::environment::store::EnvironmentView;
use crate::environment::{EnvId, Phase};
use crate::i18n::{t, t_ctx, t_ctx_with, t_with};
use crate::model::requests::access_label;
use crate::ui::popup;
use crate::ui::settings::kit;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

/// `--success`: emerald-500 in both modes.
pub(super) fn success(_: &App) -> Hsla {
    rgb(0x00bc7d).into()
}

/// `ACCESS_STROKE_WIDTHS` and `ACCESS_STROKE_OPACITIES`: a link's line gets heavier and
/// darker with its access.
const ACCESS_STROKE_WIDTHS: [f32; 5] = [1.25, 1.75, 2.25, 2.75, 3.5];
const ACCESS_STROKE_OPACITIES: [f32; 5] = [0.4, 0.5, 0.62, 0.76, 0.9];
/// `FOUND_MIN_SCALE`: search centres a machine at a scale it can be read at.
const FOUND_MIN_SCALE: f32 = 0.85;

/// A link being dragged from an environment's handle, in scene coordinates.
#[derive(Clone)]
pub(super) struct LinkDrag {
    source_id: String,
    start: Point<Pixels>,
    x: f32,
    y: f32,
    over: Option<String>,
    moved: bool,
}

/// A press on the canvas: a pan, or with Shift held a selection box.
#[derive(Clone, Copy)]
pub(super) struct CanvasDrag {
    start: Point<Pixels>,
    origin: fleet::View,
    boxing: bool,
    moved: bool,
}

pub(super) struct MapState {
    pub(super) query: Entity<InputState>,
    /// What the details show.
    pub(super) picked: Option<Focus>,
    /// Machines ticked for a batch link, apart from what the details show.
    pub(super) ticked: HashSet<String>,
    pub(super) expanded: HashSet<String>,
    /// A view set by hand (zoom, pan, a search, an opened stack); `None` fits the map.
    pub(super) held: Option<fleet::View>,
    /// The canvas's width and window origin as last laid out.
    pub(super) width: Rc<Cell<f32>>,
    pub(super) origin: Rc<Cell<Point<Pixels>>>,
    pub(super) drag: Option<CanvasDrag>,
    pub(super) link_drag: Option<LinkDrag>,
    /// The selection box while Shift is held through a drag, in canvas pixels.
    pub(super) selecting: Option<(Point<Pixels>, Point<Pixels>)>,
    pub(super) hover: Option<Focus>,
    /// A drop on machines that each need a pairing code (`CodeOnlyNotice`).
    pub(super) dropped: Option<(String, Vec<String>)>,
    pub(super) focus: FocusHandle,
    /// The item the arrow keys move from.
    pub(super) roving: String,
    /// The machine a search landed on inside the selected stack.
    pub(super) found: Option<String>,
    /// The stack details' name filter, and the stack and find it was last set for.
    pub(super) stack_query: Entity<InputState>,
    pub(super) stack_key: String,
    pub(super) details_focus: FocusHandle,
    /// The scene as last drawn and its layout, laid out again only when its shape or the
    /// width changes, as the web's.
    pub(super) drawn: RefCell<Option<Rc<Scene>>>,
    layout_cache: RefCell<Option<(String, Rc<Layout>)>>,
    /// The shape a held view belongs to: any other shape fits the map again.
    pub(super) shape: String,
    /// The link whose line a press started on.
    pressed_line: Option<String>,
    /// The link whose line is under the pointer, which names it in a tooltip (`<title>`).
    line: Option<String>,
    /// The link handle under the pointer, and the one whose `hover:scale-110` last changed.
    handle_hover: Option<String>,
    handle_moved: Option<(String, bool)>,
    /// The roving environment's link handle: Tab from the environment reaches it.
    pub(super) handle_focus: FocusHandle,
    /// The locale `query`'s placeholder is in.
    query_locale: &'static str,
    _subscriptions: Vec<Subscription>,
}

impl MapState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<EnvironmentsPane>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Find a machine"));
        let stack_query = cx.new(|cx| InputState::new(window, cx).placeholder("Filter by name"));
        let handle_focus = cx.focus_handle().tab_stop(true);
        let subscriptions = vec![
            cx.on_focus(&handle_focus, window, |this, window, cx| this.handle_focused(window, cx)),
            cx.subscribe(&query, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.go_to_first_match(cx),
                _ => {}
            }),
            cx.subscribe(&stack_query, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        Self {
            query,
            picked: None,
            ticked: HashSet::new(),
            expanded: HashSet::new(),
            held: None,
            width: Rc::new(Cell::new(0.)),
            origin: Rc::new(Cell::new(Point::default())),
            query_locale: "",
            drag: None,
            link_drag: None,
            selecting: None,
            hover: None,
            dropped: None,
            focus: cx.focus_handle().tab_stop(true),
            roving: fleet::CLIENT_NODE_ID.into(),
            found: None,
            stack_query,
            stack_key: String::new(),
            details_focus: cx.focus_handle(),
            drawn: RefCell::new(None),
            layout_cache: RefCell::new(None),
            shape: String::new(),
            pressed_line: None,
            line: None,
            handle_hover: None,
            handle_moved: None,
            handle_focus,
            _subscriptions: subscriptions,
        }
    }
}

/// A line as painted: its path, color, width, dash, and whether it is a filled shape.
struct Stroke {
    path: Vec<Segment>,
    color: Hsla,
    width: f32,
    dash: Option<[f32; 2]>,
    fill: bool,
}

/// `healthDash`: one dash pattern per kind of trouble.
fn health_dash(health: &Health) -> Option<[f32; 2]> {
    match health {
        Health::Expired => Some([1., 5.]),
        Health::Failing(_) => Some([8., 3.]),
        Health::Unreachable(_) => Some([5., 4.]),
        Health::Reachable { .. } => None,
    }
}

/// `healthTone`.
pub(super) fn health_tone(health: &Health, cx: &App) -> Hsla {
    let theme = cx.theme();
    match health {
        Health::Expired | Health::Failing(_) => theme.danger,
        Health::Unreachable(_) => theme.muted_foreground,
        Health::Reachable { expires_in_days: Some(_) } => crate::theme::extra(cx).warning,
        Health::Reachable { expires_in_days: None } => theme.foreground.opacity(0.7),
    }
}

/// `healthLabel`.
pub(super) fn health_label(health: &Health) -> String {
    match health {
        Health::Expired => t_ctx("Expired", "status of a link between two machines"),
        Health::Unreachable(_) => t("Not answering"),
        Health::Failing(_) => t_ctx("Failing", "status of a link between two machines"),
        Health::Reachable { expires_in_days: None } => t("Reachable"),
        Health::Reachable { expires_in_days: Some(days) } => t_with(
            "{days, plural, one {Expires in {days} day} other {Expires in {days} days}}",
            &[("days", &days.to_string())],
        ),
    }
}

/// `AccessMeter`: five rising bars, filled up to the access a link grants.
pub(super) fn access_meter(access: &str, color: Hsla) -> Div {
    let level = fleet::access_index(access);
    h_flex().h(px(12.)).w(px(19.)).flex_none().items_end().gap(px(1.)).children((0..5).map(move |index| {
        div()
            .w(px(3.))
            .h(px(4. + index as f32 * 2.))
            .rounded(px(0.75))
            .bg(if index <= level { color } else { color.opacity(color.a * 0.22) })
    }))
}

/// `HealthGlyph`.
pub(super) fn health_glyph(health: &Health, cx: &App) -> AnyElement {
    let tone = health_tone(health, cx);
    match health {
        Health::Expired => lucide(Lucide::X).size(px(12.)).text_color(tone).into_any_element(),
        Health::Failing(_) => lucide(Lucide::TriangleAlert).size(px(12.)).text_color(tone).into_any_element(),
        Health::Unreachable(_) => div()
            .size(px(8.))
            .rounded_full()
            .border_1()
            .border_color(cx.theme().muted_foreground)
            .into_any_element(),
        Health::Reachable { expires_in_days: None } => div().size(px(8.)).rounded_full().bg(success(cx)).into_any_element(),
        Health::Reachable { .. } => lucide(Lucide::ClockAlert).size(px(12.)).text_color(tone).into_any_element(),
    }
}

/// What the card under a machine's name says (`environmentStatusText`).
fn card_status(view: &EnvironmentView, node: &EnvNode, links_out: usize) -> (String, bool) {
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
    match node.outgoing {
        OutgoingState::Off => (t("Linked environments is off"), false),
        OutgoingState::Loading => (t("Loading links…"), false),
        OutgoingState::Error => (t("Links could not be loaded"), true),
        OutgoingState::Unknown => (t("Links not readable from here"), false),
        OutgoingState::Loaded => (
            t_with(
                "{count, plural, =0 {No links out} one {# link out} other {# links out}}",
                &[("count", &links_out.to_string())],
            ),
            false,
        ),
    }
}

pub(super) fn route_wire(state: RouteState, cx: &App) -> (Hsla, f32, Option<[f32; 2]>) {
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

/// `foldGroupLabel`.
fn fold_group_label(group: fleet::FoldGroup) -> String {
    match group {
        fleet::FoldGroup::Offline => t("Offline"),
        fleet::FoldGroup::Off => t_ctx("Switched off", "environments the user has switched off in this app"),
        fleet::FoldGroup::Update => t_ctx("Need an update", "environments running a version this app cannot talk to"),
        fleet::FoldGroup::NotAdded => t("Not added"),
    }
}

/// `needsCodeText`.
fn needs_code_text(count: usize) -> String {
    t_with(
        "{count, plural, one {# machine needs a pairing code} other {# machines each need a pairing code}}",
        &[("count", &count.to_string())],
    )
}

/// `actionText`: what letting go over a machine would do.
fn action_text(action: Option<&LinkAction>, target: &str) -> String {
    let target = &[("target", target)];
    match action {
        None => t("Cannot link to this"),
        Some(LinkAction::CodeOnly { machine_ids, .. }) => needs_code_text(machine_ids.len()),
        Some(LinkAction::Batch { machines, .. }) => t_with(
            "{count, plural, one {Link to # machine} other {Link to # machines}}",
            &[("count", &machines.len().to_string())],
        ),
        Some(LinkAction::Single { offer: None, .. }) => t("Cannot link to this"),
        Some(LinkAction::Single { offer: Some(LinkOffer::Link { path, renews, .. }), .. }) => match (path, renews) {
            (LinkPath::PairingCode, true) => t_with("Renew link to {target} with a pairing code", target),
            (LinkPath::PairingCode, false) => t_with("Link to {target} with a pairing code", target),
            (_, true) => t_with("Renew link to {target}", target),
            (_, false) => t_with("Link to {target}", target),
        },
        Some(LinkAction::Single { offer: Some(LinkOffer::Unavailable(_)), .. }) => t("Cannot link to this"),
    }
}

/// The map's model as the pane sees it.
pub(super) struct Scene {
    pub graph: fleet::Graph,
    pub stacks: Vec<Stack>,
}

fn paint_path(builder: &mut PathBuilder, path: &[Segment], at: &dyn Fn(f32, f32) -> Point<Pixels>) {
    for segment in path {
        match *segment {
            Segment::Move(x, y) => builder.move_to(at(x, y)),
            Segment::Line(x, y) => builder.line_to(at(x, y)),
            Segment::Quad(cx, cy, x, y) => builder.curve_to(at(x, y), at(cx, cy)),
            Segment::Cubic(ax, ay, bx, by, x, y) => builder.cubic_bezier_to(at(x, y), at(ax, ay), at(bx, by)),
        }
    }
}

fn inside(rect: &Rect, at: (f32, f32)) -> bool {
    at.0 >= rect.x && at.0 <= rect.x + rect.width && at.1 >= rect.y && at.1 <= rect.y + rect.height
}

/// Whether a press at `at` lands on something of its own (`[data-fleet-item]`), which neither
/// pans the map nor selects a line.
fn over_item(layout: &Layout, hover: &Option<Focus>, at: (f32, f32)) -> bool {
    let handle = 9.;
    layout.nodes.values().any(|r| inside(r, at))
        || layout.stacks.values().any(|g| inside(&g.face, at) || g.more.is_some_and(|m| inside(&m, at)))
        || layout.handles.values().any(|(x, y)| (at.0 - x).hypot(at.1 - y) <= handle)
        || layout.links.iter().any(|(id, g)| {
            g.badge.is_some_and(|b| (!b.on_demand || matches!(hover, Some(Focus::Edge(h)) if h == id)) && inside(&b.rect, at))
        })
}

/// The path flattened to points, curves in 16 steps.
fn polyline(path: &[Segment]) -> Vec<(f32, f32)> {
    let mut points: Vec<(f32, f32)> = Vec::new();
    let mut at = (0., 0.);
    for segment in path {
        match *segment {
            Segment::Move(x, y) | Segment::Line(x, y) => {
                at = (x, y);
                points.push(at);
            }
            Segment::Quad(cx, cy, x, y) => {
                for step in 1..=16 {
                    let t = step as f32 / 16.;
                    let u = 1. - t;
                    points.push((u * u * at.0 + 2. * u * t * cx + t * t * x, u * u * at.1 + 2. * u * t * cy + t * t * y));
                }
                at = (x, y);
            }
            Segment::Cubic(ax, ay, bx, by, x, y) => {
                for step in 1..=16 {
                    let t = step as f32 / 16.;
                    let u = 1. - t;
                    let (a, b, c, d) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
                    points.push((a * at.0 + b * ax + c * bx + d * x, a * at.1 + b * ay + c * by + d * y));
                }
                at = (x, y);
            }
        }
    }
    points
}

fn distance_to(points: &[(f32, f32)], at: (f32, f32)) -> f32 {
    points
        .windows(2)
        .map(|pair| {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
            let (dx, dy) = (x1 - x0, y1 - y0);
            let length = dx * dx + dy * dy;
            let t = if length == 0. { 0. } else { (((at.0 - x0) * dx + (at.1 - y0) * dy) / length).clamp(0., 1.) };
            (at.0 - (x0 + t * dx)).hypot(at.1 - (y0 + t * dy))
        })
        .fold(f32::INFINITY, f32::min)
}

/// `linkName`: a link in words, each direction of a two-way one.
fn link_name(graph: &fleet::Graph, edge: &LinkEdge, back: Option<&LinkEdge>) -> String {
    let label = |id: &str| graph.node(id).map(|node| node.label.clone()).unwrap_or_default();
    let (source, target) = (label(&edge.from), label(&edge.to));
    let access = access_label(&edge.access).0;
    match back {
        None => t_with(
            "Link from {source} to {target}: {summary}",
            &[
                ("source", &source),
                ("target", &target),
                ("summary", &format!("{access}, {}", health_label(&edge.health))),
            ],
        ),
        Some(back) => t_with(
            "Two-way link between {source} and {target}, {access}. {source} to {target}: {forward}. {target} to {source}: {back}",
            &[
                ("source", &source),
                ("target", &target),
                ("access", &access),
                ("forward", &health_label(&edge.health)),
                ("back", &health_label(&back.health)),
            ],
        ),
    }
}

/// The link whose line passes within the web's 14px hit stroke of `at`.
fn line_at(scene: &Scene, layout: &Layout, at: (f32, f32)) -> Option<String> {
    scene
        .graph
        .links()
        .filter_map(|edge| {
            let geometry = layout.links.get(&edge.id)?;
            let distance = distance_to(&polyline(&geometry.path), at);
            (distance <= 7.).then(|| (distance, edge.id.clone()))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, id)| id)
}

impl EnvironmentsPane {
    /// `useFleetGraph`: the environments, what this client knows of their links, and the
    /// account's machines this app has not added.
    pub(super) fn scene(&mut self, views: &[EnvironmentView], cx: &mut Context<Self>) -> Scene {
        let hosts: Vec<EnvId> = self.peer_link_hosts(views, cx).iter().map(|v| v.id.clone()).collect();
        self.ensure_sessions(&views.iter().filter(|v| v.connected()).map(|v| v.id.clone()).collect::<Vec<_>>(), cx);
        let readable: Vec<EnvId> = hosts.into_iter().filter(|h| self.session_grants(h, "access:read")).collect();
        self.load_peer_links(&readable, cx);
        let machines = linkable_machines(&self.stores, None, &[], views, cx);
        let inputs: Vec<EnvironmentInput> = views
            .iter()
            .map(|view| {
                let offers = offers_links(&self.stores.config_for(&view.id, cx).read(cx).config);
                let outgoing = if readable.contains(&view.id) {
                    match self.peer_links.get(&view.id) {
                        Some(super::linked::PeerLinks::Loaded(links)) => Outgoing::Loaded(links.clone()),
                        Some(super::linked::PeerLinks::Failed(error)) => Outgoing::Error(error.clone()),
                        _ => Outgoing::Loading,
                    }
                } else if view.connected() && !offers {
                    Outgoing::Off
                } else {
                    Outgoing::Unknown
                };
                EnvironmentInput {
                    env: view.id.clone(),
                    environment_id: self.environment_id_of(&view.id, cx),
                    label: view.label.clone(),
                    machine: view.machine,
                    phase: view.phase,
                    enabled: view.enabled,
                    routes: if view.is_primary() {
                        // `PrimaryConnectionTarget` on loopback: "This device".
                        vec![RouteInput { id: "primary".into(), label: t("This device") }]
                    } else {
                        view.routes()
                            .iter()
                            .map(|route| RouteInput { id: route.id().to_owned(), label: route_pill_label(route) })
                            .collect()
                    },
                    active_route: view.state.active_route.clone(),
                    refused: view.state.refused_routes.clone(),
                    outgoing,
                    offers_links: offers,
                    can_write_access: self.session_grants(&view.id, "access:write"),
                    has_link_address: machines.iter().any(|m| m.env == view.id && !m.urls.is_empty()),
                }
            })
            .collect();
        let store = self.stores.environments.read(cx);
        let connect: Vec<ConnectInput> = if crate::environment::cloud::available() {
            store
                .cloud
                .discovery
                .environments
                .iter()
                .filter(|d| {
                    let id = d.environment.environment_id.as_str();
                    store.primary_id.as_deref() != Some(id) && !views.iter().any(|v| v.id.as_str() == id)
                })
                .map(|d| ConnectInput {
                    env: EnvId::new(&d.environment.environment_id),
                    label: d.environment.label.clone(),
                    machine: crate::environment::machine_kind(d.status.as_ref().and_then(|s| s.descriptor.as_ref()), None),
                    availability: d.availability,
                })
                .collect()
        } else {
            Vec::new()
        };
        let graph = fleet::build_graph(&t("This device"), &inputs, &connect, chrono::Utc::now().timestamp_millis());
        let stacks = fleet::stacks(&graph, &self.map.expanded);
        Scene { graph, stacks }
    }

    fn scene_layout(&self, scene: &Scene) -> (Rc<Layout>, f32, f32) {
        let width = self.map.width.get().max(1.);
        let key = format!("{}\n{width}", fleet::shape_key(&scene.graph, &scene.stacks));
        let cached = self.map.layout_cache.borrow().as_ref().filter(|(k, _)| *k == key).map(|(_, l)| l.clone());
        let layout = cached.unwrap_or_else(|| {
            let layout = Rc::new(fleet::layout(&scene.graph, &scene.stacks, (width > 1.).then_some(width)));
            *self.map.layout_cache.borrow_mut() = Some((key, layout.clone()));
            layout
        });
        let height = fleet::canvas_height(&layout, width);
        (layout, width, height)
    }

    /// The scene and layout as last drawn, for pointer events between frames.
    fn drawn(&self) -> Option<(Rc<Scene>, Rc<Layout>, f32, f32)> {
        let scene = self.map.drawn.borrow().clone()?;
        let (layout, width, height) = self.scene_layout(&scene);
        Some((scene, layout, width, height))
    }

    fn current_view(&self, layout: &Layout, width: f32, height: f32) -> fleet::View {
        self.map.held.unwrap_or_else(|| fleet::fit(layout, width, height))
    }

    fn matches(&self, scene: &Scene, cx: &App) -> Option<Vec<String>> {
        let query = self.map.query.read(cx).value().to_string();
        if query.trim().is_empty() {
            return None;
        }
        Some(fleet::search(&scene.graph, &query))
    }

    /// Centres `rect`; `centre` also brings it to a scale it can be read at.
    fn reveal(&mut self, rect: Rect, layout: &Layout, width: f32, height: f32, centre: bool) {
        let view = self.current_view(layout, width, height);
        let scale = if centre { view.scale.max(FOUND_MIN_SCALE) } else { view.scale };
        self.map.held = Some(fleet::View {
            scale,
            x: width / 2. - (rect.x + rect.width / 2.) * scale,
            y: height / 2. - (rect.y + rect.height / 2.) * scale,
        });
    }

    fn go_to_first_match(&mut self, cx: &mut Context<Self>) {
        let views = self.stores.environment_views(cx);
        let mut scene = self.scene(&views, cx);
        let Some(first) = self.matches(&scene, cx).and_then(|m| m.into_iter().next()) else {
            return;
        };
        // A machine drawn only inside a stack opens the stack.
        if let Some(stack) = scene.stacks.iter().find(|s| s.member_ids.contains(&first) && !s.shown_ids.contains(&first)).cloned() {
            self.map.picked = Some(Focus::Stack(stack.id.clone()));
            self.map.found = Some(first);
            let (layout, width, height) = self.scene_layout(&scene);
            if let Some(geometry) = layout.stacks.get(&stack.id) {
                self.reveal(geometry.face, &layout, width, height, true);
            }
            cx.notify();
            return;
        }
        if let Some(stack) = scene.stacks.iter().find(|s| s.member_ids.contains(&first) && !s.expanded).cloned() {
            self.map.expanded.insert(stack.id.clone());
            scene.stacks = fleet::stacks(&scene.graph, &self.map.expanded);
            self.map.shape = fleet::shape_key(&scene.graph, &scene.stacks);
        }
        let (layout, width, height) = self.scene_layout(&scene);
        if let Some(rect) = layout.nodes.get(&first).copied() {
            self.reveal(rect, &layout, width, height, true);
        }
        self.map.picked = Some(Focus::Node(first));
        self.map.found = None;
        cx.notify();
    }

    /// `toggleStack`, keeping the stack's card where it is on screen.
    pub(super) fn toggle_stack(&mut self, stack_id: &str, cx: &mut Context<Self>) {
        let views = self.stores.environment_views(cx);
        let scene = self.scene(&views, cx);
        let (before, width, height) = self.scene_layout(&scene);
        let view = self.current_view(&before, width, height);
        if !self.map.expanded.remove(stack_id) {
            self.map.expanded.insert(stack_id.to_owned());
        }
        let after = self.scene(&views, cx);
        self.map.shape = fleet::shape_key(&after.graph, &after.stacks);
        let (layout, ..) = self.scene_layout(&after);
        if let (Some(from), Some(to)) = (before.stacks.get(stack_id), layout.stacks.get(stack_id)) {
            self.map.held = Some(fleet::anchor_view(view, from.face, to.rect, to.face, width));
        }
        cx.notify();
    }

    fn open_link_dialog(&mut self, source: &EnvId, offer: Option<LinkOffer>, window: &mut Window, cx: &mut Context<Self>) {
        self.map.dropped = None;
        let prefill = match offer {
            Some(LinkOffer::Link { target: OfferTarget::Machine(environment_id), .. }) => {
                let env = if self.stores.environments.read(cx).primary_id.as_deref() == Some(environment_id.as_str()) {
                    EnvId::primary()
                } else {
                    EnvId::new(&environment_id)
                };
                Prefill { choice: Some(env.to_string()), ..Default::default() }
            }
            Some(LinkOffer::Link { target: OfferTarget::Address { address, through }, .. }) => Prefill {
                choice: Some(super::linked::ANOTHER_ADDRESS.into()),
                address: Some(address.unwrap_or_default()),
                through: through.map(|(via, environment_id, label)| crate::environment::link_batch::ThroughRoute {
                    via,
                    environment_id,
                    label,
                    urls: Vec::new(),
                }),
            },
            _ => Prefill::default(),
        };
        LinkDialog::open(&self.stores, cx.entity().downgrade(), source, prefill, window, cx);
    }

    /// The handle took focus from the keyboard: it comes into view on its own, since it
    /// straddles the card's edge.
    fn handle_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.last_input_was_keyboard() {
            return;
        }
        let Some((_, layout, width, height)) = self.drawn() else { return };
        let Some(&(x, y)) = layout.handles.get(&self.map.roving) else { return };
        let view = self.current_view(&layout, width, height);
        let rect = Rect { x: x - 9., y: y - 9., width: 18., height: 18. };
        let (left, top) = (rect.x * view.scale + view.x, rect.y * view.scale + view.y);
        let shown = left >= 0. && top >= 0. && left + 18. * view.scale <= width && top + 18. * view.scale <= height;
        if !shown {
            self.reveal(rect, &layout, width, height, false);
        }
        cx.notify();
    }

    /// `requestLink`: one way in for every gesture, the handle, a drop, the details and the toolbar.
    fn request_link(&mut self, source_id: &str, target_id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let views = self.stores.environment_views(cx);
        let scene = self.scene(&views, cx);
        let Some(action) = fleet::link_action(&scene.graph, &scene.stacks, &self.map.ticked, source_id, target_id) else {
            return;
        };
        match action {
            LinkAction::CodeOnly { source_id, machine_ids, .. } => {
                self.map.dropped = Some((source_id, machine_ids));
                cx.notify();
            }
            LinkAction::Batch { source, machines } => {
                self.map.dropped = None;
                let preset = self.native_envs(&machines, cx);
                super::link_several::LinkSeveralDialog::open(&self.stores, cx.entity().downgrade(), &source, Some(preset), true, window, cx);
            }
            LinkAction::Single { source, offer } => self.open_link_dialog(&source, offer, window, cx),
        }
    }

    /// The primary's own id names it as `EnvId::primary()` here.
    fn native_envs(&self, machines: &[EnvId], cx: &App) -> Vec<EnvId> {
        let primary = self.stores.environments.read(cx).primary_id.clone();
        machines
            .iter()
            .map(|env| if primary.as_deref() == Some(env.as_str()) { EnvId::primary() } else { env.clone() })
            .collect()
    }

    /// `requestBatch`: "Link several…" from an environment, with what is ticked.
    fn request_batch(&mut self, source_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let views = self.stores.environment_views(cx);
        let scene = self.scene(&views, cx);
        let Some(source) = scene.graph.node(source_id).and_then(Node::as_environment).filter(|n| n.linking == Linking::Ready).cloned() else {
            return;
        };
        let preset = match fleet::link_action(&scene.graph, &scene.stacks, &self.map.ticked, source_id, None) {
            Some(LinkAction::Batch { machines, .. }) => self.native_envs(&machines, cx),
            _ => Vec::new(),
        };
        self.map.dropped = None;
        super::link_several::LinkSeveralDialog::open(&self.stores, cx.entity().downgrade(), &source.env, Some(preset), false, window, cx);
    }

    fn select(&mut self, focus: Option<Focus>, cx: &mut Context<Self>) {
        self.map.picked = if self.map.picked == focus { None } else { focus };
        self.map.found = None;
        cx.notify();
    }

    /// `onLinkFrom`: the link flow from an environment, with no target picked yet.
    pub(super) fn request_link_from(&mut self, source_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.request_link(source_id, None, window, cx);
    }

    /// `requestOneLink`: one link from `source_id` to `target_id`, as the link back offers.
    pub(super) fn request_one_link(&mut self, source_id: &str, target_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let views = self.stores.environment_views(cx);
        let scene = self.scene(&views, cx);
        if let offer @ LinkOffer::Link { .. } = fleet::link_offer(&scene.graph, source_id, target_id)
            && let LinkOffer::Link { source, .. } = &offer
        {
            let source = source.clone();
            self.open_link_dialog(&source, Some(offer), window, cx);
        }
    }

    fn tick(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.map.ticked.remove(id) {
            self.map.ticked.insert(id.to_owned());
        }
        cx.notify();
    }

    /// The scene point under a window position.
    fn scene_point(&self, position: Point<Pixels>, view: fleet::View) -> (f32, f32) {
        let origin = self.map.origin.get();
        (
            (f32::from(position.x - origin.x) - view.x) / view.scale,
            (f32::from(position.y - origin.y) - view.y) / view.scale,
        )
    }

    /// `dropTargetAt`: the machine or stack under the point that a drop would link.
    fn drop_target(&self, scene: &Scene, layout: &Layout, source_id: &str, at: (f32, f32)) -> Option<String> {
        let inside = |r: &Rect| at.0 >= r.x && at.0 <= r.x + r.width && at.1 >= r.y && at.1 <= r.y + r.height;
        let hit = layout
            .stacks
            .iter()
            .find(|(_, g)| inside(&g.face))
            .map(|(id, _)| id.clone())
            .or_else(|| layout.nodes.iter().find(|(_, r)| inside(r)).map(|(id, _)| id.clone()))?;
        fleet::link_action(&scene.graph, &scene.stacks, &self.map.ticked, source_id, Some(&hit)).map(|_| hit)
    }

    pub(super) fn render_map(&mut self, views: &[EnvironmentView], window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.map.query_locale != crate::i18n::locale() {
            self.map.query_locale = crate::i18n::locale();
            kit::placeholder(&self.map.query, t("Find a machine"), window, cx);
            kit::placeholder(&self.map.stack_query, t("Filter by name"), window, cx);
        }
        let scene = self.scene(views, cx);
        let shape = fleet::shape_key(&scene.graph, &scene.stacks);
        if shape != self.map.shape {
            self.map.shape = shape;
            self.map.held = None;
        }
        // A machine that left the map leaves the selection with it.
        self.map.ticked.retain(|id| scene.graph.node(id).is_some());
        if let Some(Focus::Edge(id)) = &self.map.picked {
            let drawn = fleet::drawn_link_id(&fleet::two_way_links(&scene.graph), id);
            self.map.picked = Some(Focus::Edge(drawn));
        }
        let present = match &self.map.picked {
            Some(Focus::Node(id)) => scene.graph.node(id).is_some(),
            Some(Focus::Edge(id)) => scene.graph.edges.iter().any(|e| e.id() == id),
            Some(Focus::Stack(id)) => scene.stacks.iter().any(|s| &s.id == id),
            None => true,
        };
        if !present {
            self.map.picked = None;
        }
        let theme = cx.theme().clone();
        let matches = self.matches(&scene, cx);
        let status = matches.as_ref().map(|m| match m.len() {
            0 => t("No machine by that name"),
            n => t_ctx_with(
                "{count, plural, one {# match} other {# matches}}",
                "how many machines a search by name found",
                &[("count", &n.to_string())],
            ),
        });
        let sources: Vec<(String, String)> = scene
            .graph
            .nodes
            .iter()
            .filter(|n| n.as_environment().is_some_and(|e| e.linking == Linking::Ready))
            .map(|n| (n.id.clone(), n.label.clone()))
            .collect();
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
            .child(div().min_w_0().tw_2xs().text_color(theme.muted_foreground).children(status))
            .child(
                h_flex()
                    .ml_auto()
                    .gap_2()
                    .children(self.render_ticked(cx))
                    .children(self.render_link_several(&sources, cx))
                    .child(render_help(!sources.is_empty(), cx)),
            );
        let (layout, width, height) = self.scene_layout(&scene);
        let view = self.current_view(&layout, width, height);
        let notice = self.render_code_only(&scene, cx);
        let canvas = self.render_canvas(&scene, &layout, view, height, matches.as_deref(), window, cx);
        let two_way = !fleet::two_way_links(&scene.graph).is_empty();
        let legend = h_flex()
            .justify_between()
            .gap_3()
            .bg(theme.background.opacity(0.5))
            .px_3()
            .py_1()
            .child(render_legend(two_way, cx))
            .child(self.render_zoom(&layout, width, height, cx));
        // Separate rows of the section's card, which rules a line between each, as the web's.
        let mut rows = vec![toolbar.into_any_element()];
        rows.extend(notice);
        rows.push(canvas);
        rows.push(legend.into_any_element());
        rows.push(self.render_details(views, &scene, window, cx));
        *self.map.drawn.borrow_mut() = Some(Rc::new(scene));
        rows
    }

    fn render_ticked(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = self.map.ticked.len();
        (count > 0).then(|| {
            h_flex()
                .gap_1()
                .tw_2xs()
                .text_color(cx.theme().foreground)
                .child(t_ctx_with(
                    "{count, plural, one {# selected} other {# selected}}",
                    "how many machines are selected on a map",
                    &[("count", &count.to_string())],
                ))
                .child(
                    super::super::panes::xs_button(
                        "map-clear-ticked",
                        None,
                        t_ctx("Clear", "clears the selection of machines"),
                        crate::ui::dialog::Variant::GhostMuted,
                        true,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.map.ticked.clear();
                        cx.notify();
                    })),
                )
                .into_any_element()
        })
    }

    /// "Link several…": from the environment in the details, a lone one, or a menu of them.
    fn render_link_several(&self, sources: &[(String, String)], cx: &mut Context<Self>) -> Option<AnyElement> {
        if sources.is_empty() {
            return None;
        }
        let picked = match &self.map.picked {
            Some(Focus::Node(id)) => sources.iter().find(|(s, _)| s == id),
            _ => None,
        }
        .or((sources.len() == 1).then(|| &sources[0]))
        .cloned();
        let button = super::super::panes::xs_button(
            "map-link-several",
            None,
            t("Link several…"),
            crate::ui::dialog::Variant::Outline,
            true,
            cx,
        )
        .tooltip(tip(t("Shift-click or Shift-drag to select several")));
        if let Some((source, _)) = picked {
            return Some(
                button
                    .on_click(cx.listener(move |this, _, window, cx| this.request_batch(&source, window, cx)))
                    .into_any_element(),
            );
        }
        let pane = cx.entity().downgrade();
        let sources = Rc::new(sources.to_vec());
        Some(
            Popover::new("map-link-several-menu")
                .appearance(false)
                .anchor(Anchor::TopRight)
                .trigger(popup::trigger(button))
                .content(move |_, _, cx| {
                    let popover = cx.entity();
                    popup::menu(cx).children(sources.iter().enumerate().map(|(index, (id, label))| {
                        let (pane, popover, id) = (pane.clone(), popover.clone(), id.clone());
                        popup::item(SharedString::from(format!("link-several-from-{index}")), cx)
                            .child(t_ctx_with(
                                "From {source}",
                                "menu item: link several machines from this environment",
                                &[("source", label)],
                            ))
                            .on_click(move |_, window, cx| {
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                                let _ = pane.update(cx, |this, cx| this.request_batch(&id, window, cx));
                            })
                    }))
                })
                .into_any_element(),
        )
    }

    /// `CodeOnlyNotice`: the machines dropped on each need a pairing code.
    fn render_code_only(&self, scene: &Scene, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (source_id, machine_ids) = self.map.dropped.clone()?;
        let machines: Vec<(String, String)> = machine_ids
            .iter()
            .filter_map(|id| scene.graph.node(id).map(|n| (n.id.clone(), n.label.clone())))
            .collect();
        if scene.graph.node(&source_id).is_none() || machines.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let pane = cx.entity().downgrade();
        let machines_rc = Rc::new(machines.clone());
        let menu = Popover::new("map-link-one-menu")
            .appearance(false)
            .anchor(Anchor::TopRight)
            .trigger(popup::trigger(super::super::panes::xs_button(
                "map-link-one",
                None,
                t("Link one with a code…"),
                crate::ui::dialog::Variant::Outline,
                true,
                cx,
            )))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                popup::menu(cx).children(machines_rc.iter().enumerate().map(|(index, (id, label))| {
                    let (pane, popover, id, source) = (pane.clone(), popover.clone(), id.clone(), source_id.clone());
                    popup::item(SharedString::from(format!("link-one-{index}")), cx)
                        .child(label.clone())
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            let _ = pane.update(cx, |this, cx| this.request_one_link(&source, &id, window, cx));
                        })
                }))
            });
        Some(
            h_flex()
                .flex_wrap()
                .items_center()
                .gap_x_3()
                .gap_y_1p5()
                .border_b_1()
                .border_color(theme.border.opacity(0.6))
                .bg(theme.background.opacity(0.5))
                .px_3()
                .py_2()
                .tw_xs()
                .child(div().min_w_0().flex_1().text_color(theme.muted_foreground).child(needs_code_text(machines.len())))
                .child(menu)
                .child(
                    kit::ghost_icon_button("map-dismiss-dropped", Lucide::X, 24., 14., cx)
                        .rounded(px(6.))
                        .tooltip(tip(t("Dismiss")))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.map.dropped = None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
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
            .child(lucide(Lucide::Search).size(px(16.)).ml(px(9.)).flex_none().text_color(theme.foreground))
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
                    this.map.query.update(cx, |state, cx| state.set_value("", window, cx));
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_canvas(&mut self, scene: &Scene, layout: &Layout, view: fleet::View, height: f32, matches: Option<&[String]>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let s = view.scale;
        let at = move |x: f32, y: f32| (x * s + view.x, y * s + view.y);
        let graph = &scene.graph;
        let stacks = &scene.stacks;
        let pairs = fleet::two_way_links(graph);
        let canvas_width = self.map.width.get();
        let dragging = self.map.link_drag.as_ref().filter(|d| d.moved).cloned();
        let focus = if dragging.is_some() { None } else { self.map.hover.clone().or(self.map.picked.clone()) };
        let lit = focus.as_ref().map(|f| fleet::neighborhood(graph, stacks, f));
        let is_picked = |focus: Focus| self.map.picked.as_ref() == Some(&focus);
        let route_lit = |id: &str| lit.as_ref().is_none_or(|(_, edges)| edges.contains(id));
        let link_lit = |id: &str| is_picked(Focus::Edge(id.to_owned())) || lit.as_ref().is_some_and(|(_, edges)| edges.contains(id));
        let drag_action = |target: &str| {
            dragging
                .as_ref()
                .and_then(|d| fleet::link_action(graph, stacks, &self.map.ticked, &d.source_id, Some(target)))
        };
        let node_dimmed = |id: &str| -> bool {
            if layout.stacks.contains_key(id) {
                return false;
            }
            match &dragging {
                Some(d) => id != d.source_id && drag_action(id).is_none(),
                None => {
                    lit.as_ref().is_some_and(|(nodes, _)| !nodes.contains(id)) || matches.is_some_and(|m| !m.iter().any(|x| x == id))
                }
            }
        };
        let stack_lit = |stack: &Stack| lit.as_ref().is_none_or(|(_, edges)| stack.edge_ids.iter().any(|id| edges.contains(id)));
        let stack_dimmed = |stack: &Stack| {
            dragging.is_none() && (!stack_lit(stack) || matches.is_some_and(|m| !stack.member_ids.iter().any(|id| m.contains(id))))
        };
        let fade_line = |dimmed: bool, color: Hsla| if dimmed { color.opacity(color.a * 0.25) } else { color };

        // Lines, painted under the nodes: routes, a stack's lines, then links, each lit one last.
        let mut strokes: Vec<(bool, Stroke)> = Vec::new();
        for route in graph.routes() {
            let Some(geometry) = layout.routes.get(&route.id) else { continue };
            let (color, width, dash) = route_wire(route.state, cx);
            let lit_here = route_lit(&route.id);
            strokes.push((lit_here, Stroke { path: geometry.path.clone(), color: fade_line(!lit_here, color), width, dash, fill: false }));
        }
        for stack in stacks {
            let Some(geometry) = layout.stacks.get(&stack.id) else { continue };
            let on_path = stack_lit(stack);
            for line in &geometry.lines {
                match (&line.access, &line.source_id) {
                    (None, _) => {
                        let (color, width, dash) = route_wire(RouteState::Idle, cx);
                        strokes.push((on_path, Stroke {
                            path: line.path.clone(),
                            color: fade_line(lit.is_some() && !on_path, color),
                            width,
                            dash,
                            fill: false,
                        }));
                    }
                    (Some(access), source) => {
                        let level = fleet::access_index(access);
                        let mine = lit.as_ref().is_none_or(|(nodes, _)| source.as_ref().is_some_and(|s| nodes.contains(s)));
                        let bright = lit.is_some() && on_path && mine;
                        let base = theme.foreground.opacity(if bright { 1. } else { ACCESS_STROKE_OPACITIES[level] });
                        let color = fade_line(lit.is_some() && !(on_path && mine), base);
                        strokes.push((bright, Stroke { path: line.path.clone(), color, width: ACCESS_STROKE_WIDTHS[level], dash: None, fill: false }));
                        if let Some((x, y)) = line.arrow {
                            strokes.push((bright, Stroke {
                                path: vec![Segment::Move(x - 8., y - 4.5), Segment::Line(x, y), Segment::Line(x - 8., y + 4.5)],
                                color,
                                width: 0.,
                                dash: None,
                                fill: true,
                            }));
                        }
                    }
                }
            }
        }
        for edge in graph.links() {
            let Some(geometry) = layout.links.get(&edge.id) else { continue };
            let selected = is_picked(Focus::Edge(edge.id.clone()));
            let level = fleet::access_index(&edge.access);
            let back = pairs.get(&edge.id).and_then(|p| graph.links().find(|l| l.id == p.back));
            let parts: Vec<(Vec<Segment>, fleet::Arrow, &Health)> = match (&geometry.two_way, back) {
                (Some((back_arrow, forward, back_path)), Some(back)) => {
                    vec![(forward.clone(), geometry.arrow, &edge.health), (back_path.clone(), *back_arrow, &back.health)]
                }
                _ => vec![(geometry.path.clone(), geometry.arrow, &edge.health)],
            };
            let bright = link_lit(&edge.id);
            for (path, arrow, health) in parts {
                let tone = if selected {
                    theme.primary
                } else if fleet::link_needs_attention(health) {
                    health_tone(health, cx)
                } else {
                    theme.foreground
                };
                let group = if bright { 1. } else { ACCESS_STROKE_OPACITIES[level] };
                let color = fade_line(lit.is_some() && !bright, tone.opacity(tone.a * group));
                strokes.push((bright, Stroke {
                    path,
                    color,
                    width: ACCESS_STROKE_WIDTHS[level] + if selected { 1. } else { 0. },
                    dash: health_dash(health),
                    fill: false,
                }));
                strokes.push((bright, Stroke {
                    path: vec![
                        Segment::Move(arrow.x - arrow.dir * 7., arrow.y - 4.),
                        Segment::Line(arrow.x, arrow.y),
                        Segment::Line(arrow.x - arrow.dir * 7., arrow.y + 4.),
                    ],
                    color,
                    width: 0.,
                    dash: None,
                    fill: true,
                }));
            }
        }
        if let Some(drag) = &dragging
            && let Some((sx, sy)) = layout.handles.get(&drag.source_id)
        {
            strokes.push((true, Stroke {
                path: vec![Segment::Move(*sx, *sy), Segment::Cubic(sx + 48., *sy, drag.x - 48., drag.y, drag.x, drag.y)],
                color: theme.primary,
                width: 1.75,
                dash: Some([5., 4.]),
                fill: false,
            }));
        }
        strokes.sort_by_key(|(bright, _)| *bright);
        let strokes: Vec<Stroke> = strokes.into_iter().map(|(_, s)| s).collect();
        let border = theme.border;
        let measured = self.map.width.clone();
        let origin_cell = self.map.origin.clone();
        let pane = cx.entity().downgrade();
        let scene_paint = canvas(
            move |bounds, _, cx| {
                origin_cell.set(bounds.origin);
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
                            window.paint_quad(
                                fill(Bounds::new(point(origin.x + px(x - 1.25), origin.y + px(y - 1.25)), size(px(2.5), px(2.5))), border)
                                    .corner_radii(px(1.25)),
                            );
                            x += tile;
                        }
                        y += tile;
                    }
                }
                let point_at = |x: f32, y: f32| {
                    let (x, y) = at(x, y);
                    point(origin.x + px(x), origin.y + px(y))
                };
                for stroke in &strokes {
                    let mut builder = if stroke.fill {
                        PathBuilder::fill()
                    } else {
                        let style = PathStyle::Stroke(StrokeOptions {
                            line_width: stroke.width * s,
                            line_cap: LineCap::Round,
                            ..Default::default()
                        });
                        let mut builder = PathBuilder::stroke(px(stroke.width * s)).with_style(style);
                        if let Some([on, off]) = stroke.dash {
                            builder = builder.dash_array(&[px(on * s), px(off * s)]);
                        }
                        builder
                    };
                    paint_path(&mut builder, &stroke.path, &point_at);
                    if stroke.fill {
                        builder.close();
                    }
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, stroke.color);
                    }
                }
            },
        )
        .absolute()
        .inset_0();
        let rect_style = |x: f32, y: f32, w: f32, h: f32| {
            let (left, top) = at(x, y);
            div().absolute().left(px(left)).top(px(top)).w(px(w * s)).h(px(h * s))
        };
        let mut children: Vec<AnyElement> = vec![scene_paint.into_any_element()];
        for (column, x) in &layout.columns {
            let (left, top) = at(*x, 0.);
            let title = match column {
                fleet::Column::Client => t("This app"),
                fleet::Column::Environments => t("Environments"),
                fleet::Column::Targets => t("Linked machines"),
            };
            children.push(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .whitespace_nowrap()
                    .tw(11. * s, 16. * s)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child(title)
                    .into_any_element(),
            );
        }
        for route in graph.routes() {
            let Some(geometry) = layout.routes.get(&route.id) else { continue };
            let lit_here = route_lit(&route.id);
            let p = geometry.pill;
            let (border_color, weight, text, dashed) = match (lit_here, route.state) {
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
        // Each link between environments names its access on its own lane.
        for edge in graph.links() {
            let Some(badge) = layout.links.get(&edge.id).and_then(|g| g.badge) else { continue };
            let back = pairs.get(&edge.id).and_then(|p| graph.links().find(|l| l.id == p.back));
            let health = match back {
                Some(back) => fleet::worse_health(&edge.health, &back.health).clone(),
                None => edge.health.clone(),
            };
            let selected = is_picked(Focus::Edge(edge.id.clone()));
            let in_focus = matches!(&focus, Some(Focus::Edge(id)) if *id == edge.id);
            if badge.on_demand && !selected && !in_focus {
                continue;
            }
            let lit_here = lit.as_ref().is_none_or(|(_, edges)| edges.contains(&edge.id));
            let tone = if selected {
                theme.primary
            } else if lit_here {
                health_tone(&health, cx)
            } else {
                theme.muted_foreground.opacity(0.45)
            };
            let r = badge.rect;
            let (left, top) = at(r.x, r.y);
            let id = edge.id.clone();
            let hover_id = edge.id.clone();
            children.push(
                div()
                    .id(SharedString::from(format!("map-badge-{}", edge.id)))
                    .absolute()
                    .top(px(top))
                    .h(px(r.height * s))
                    .max_w(px(r.width * s))
                    .map(|d| if badge.side == 1. { d.left(px(left)) } else { d.right(px(canvas_width - left - r.width * s)) })
                    .flex()
                    .items_center()
                    .gap(px(6. * s))
                    .rounded_full()
                    .border(px(s))
                    .border_color(if selected { theme.primary } else if lit_here { theme.border } else { theme.border.opacity(0.5) })
                    .bg(extra.card)
                    .px(px(6. * s))
                    .text_size(px(10. * s))
                    .line_height(px(10. * s))
                    .text_color(tone)
                    .cursor_pointer()
                    .when(badge.on_demand, |d| d.shadow(kit::shadow_xs()))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.map.hover = hovered.then(|| Focus::Edge(hover_id.clone()));
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.select(Some(Focus::Edge(id.clone())), cx)))
                    .when(back.is_some(), |d| d.child(lucide(Lucide::ArrowUpDown).size(px(12. * s)).flex_none()))
                    .child(access_meter(&edge.access, tone))
                    .child(div().truncate().child(access_label(&edge.access).0))
                    .into_any_element(),
            );
        }
        for stack in stacks {
            let Some(geometry) = layout.stacks.get(&stack.id) else { continue };
            children.extend(self.render_stack(stack, geometry, graph, at, s, stack_dimmed(stack), cx));
        }
        let primary = theme.primary;
        let ring = move |d: Stateful<Div>, picked: bool, radius: Pixels| {
            d.when(picked, |d| {
                d.child(div().absolute().inset_0().rounded(radius).border(px(2. * s)).border_color(primary))
            })
        };
        let views = self.stores.environment_views(cx);
        for node in &graph.nodes {
            let Some(rect) = layout.nodes.get(&node.id).copied() else { continue };
            let picked = is_picked(Focus::Node(node.id.clone()));
            let dimmed = node_dimmed(&node.id);
            let over = dragging.as_ref().and_then(|d| d.over.as_ref()) == Some(&node.id);
            let id = node.id.clone();
            let tick_id = node.id.clone();
            let hover_id = node.id.clone();
            let base = rect_style(rect.x, rect.y, rect.width, rect.height)
                .id(SharedString::from(format!("map-node-{}", node.id)))
                .cursor_pointer()
                .when(dimmed, |d| d.opacity(0.4))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    let focus = Focus::Node(hover_id.clone());
                    if *hovered {
                        this.map.hover = Some(focus);
                    } else if this.map.hover.as_ref() == Some(&focus) {
                        this.map.hover = None;
                    }
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let modifiers = event.modifiers();
                    if (modifiers.shift || modifiers.platform || modifiers.control) && tick_id != fleet::CLIENT_NODE_ID {
                        this.tick(&tick_id, cx);
                        return;
                    }
                    this.map.roving = id.clone();
                    this.select(Some(Focus::Node(id.clone())), cx);
                }));
            let element = match &node.kind {
                NodeKind::Client => ring(
                    base.flex()
                        .items_center()
                        .gap(px(8. * s))
                        .rounded_full()
                        .border(px(s))
                        .border_color(theme.foreground.opacity(0.25))
                        .bg(extra.card)
                        .px(px(14. * s))
                        .text_color(theme.foreground)
                        .child(lucide(Lucide::AppWindow).size(px(16. * s)).flex_none().text_color(theme.muted_foreground))
                        .child(div().truncate().tw(12. * s, 16. * s).font_weight(FontWeight::SEMIBOLD).child(node.label.clone())),
                    picked || over,
                    px(rect.height * s / 2.),
                )
                .into_any_element(),
                NodeKind::Target { .. } => {
                    let incoming: Vec<&LinkEdge> = graph.links().filter(|l| l.to == node.id).collect();
                    let focused: Vec<&&LinkEdge> = incoming.iter().filter(|l| lit.as_ref().is_some_and(|(_, e)| e.contains(&l.id))).collect();
                    let shown = if incoming.len() == 1 { Some(incoming[0]) } else if focused.len() == 1 { Some(*focused[0]) } else { None };
                    let first = shown.or_else(|| incoming.iter().min_by_key(|l| fleet::link_trouble_rank(&l.health)).copied());
                    let compact = rect.height < 32.;
                    let border_color = match first.map(|l| &l.health) {
                        Some(Health::Expired | Health::Failing(_)) => theme.danger.opacity(0.7),
                        Some(Health::Unreachable(_)) => theme.foreground.opacity(0.35),
                        Some(Health::Reachable { expires_in_days: Some(_) }) => extra.warning.opacity(0.7),
                        _ => theme.border,
                    };
                    let second = first.filter(|_| !compact).map(|first| match shown {
                        None => t_ctx_with(
                            "{count, plural, one {# link in} other {# links in}}",
                            "how many machines hold a link to this machine; pairs with '# links out'",
                            &[("count", &incoming.len().to_string())],
                        ),
                        Some(_) if !fleet::link_needs_attention(&first.health) => access_label(&first.access).0,
                        Some(_) => format!("{} · {}", access_label(&first.access).0, health_label(&first.health)),
                    });
                    let second_tone = first.map_or(theme.muted_foreground, |f| {
                        if fleet::link_needs_attention(&f.health) { health_tone(&f.health, cx) } else { theme.muted_foreground }
                    });
                    ring(
                        base.flex()
                            .items_center()
                            .gap(px(8. * s))
                            .rounded(px(if compact { 6. } else { 8. } * s))
                            .border(px(s))
                            .map(|d| match first.map(|l| &l.health) {
                                Some(Health::Expired) => d.border_dashed(),
                                Some(Health::Unreachable(_)) => d.border_dashed(),
                                _ => d,
                            })
                            .border_color(if over { theme.primary } else { border_color })
                            .bg(extra.card)
                            .px(px(if compact { 8. } else { 10. } * s))
                            .text_color(theme.foreground.opacity(0.9))
                            .child(div().w(px(12. * s)).flex_none().flex().justify_center().children(first.map(|f| health_glyph(&f.health, cx))))
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .truncate()
                                            .map(|d| if compact { d.tw(10. * s, 10. * s) } else { d.tw(12. * s, 16. * s).font_weight(FontWeight::MEDIUM) })
                                            .child(node.label.clone()),
                                    )
                                    .children(second.map(|text| div().truncate().tw(10. * s, 16. * s).text_color(second_tone).child(text))),
                            )
                            .children(shown.filter(|_| !compact).map(|l| access_meter(&l.access, theme.foreground.opacity(0.7)))),
                        picked || over,
                        px(8. * s),
                    )
                    .into_any_element()
                }
                _ if rect.height < 32. => {
                    // Inside an open group of environments: its name and state.
                    let dot_color = match &node.kind {
                        NodeKind::Environment(env) if env.enabled => dot(env.phase, true, cx),
                        _ => theme.muted_foreground.opacity(0.4),
                    };
                    ring(
                        base.flex()
                            .items_center()
                            .gap(px(6. * s))
                            .rounded(px(6. * s))
                            .border(px(s))
                            .border_dashed()
                            .border_color(theme.foreground.opacity(0.25))
                            .bg(extra.card)
                            .px(px(8. * s))
                            .text_color(theme.foreground.opacity(0.9))
                            .child(div().size(px(8. * s)).flex_none().rounded_full().bg(dot_color))
                            .child(div().truncate().tw(10. * s, 10. * s).child(node.label.clone())),
                        picked || over,
                        px(6. * s),
                    )
                    .into_any_element()
                }
                NodeKind::Connect { availability, .. } => ring(
                    base.flex()
                        .items_center()
                        .gap(px(8. * s))
                        .rounded(px(8. * s))
                        .border(px(s))
                        .border_dashed()
                        .border_color(theme.foreground.opacity(0.3))
                        .bg(extra.card.opacity(0.6))
                        .px(px(10. * s))
                        .child(lucide(Lucide::Cloud).size(px(16. * s)).flex_none().text_color(theme.muted_foreground))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().tw(12. * s, 16. * s).font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(node.label.clone()))
                                .child(div().truncate().tw(11. * s, 16. * s).text_color(theme.muted_foreground).child(format!(
                                    "{} · {}",
                                    t("Not added"),
                                    super::connect::availability_text(*availability)
                                ))),
                        ),
                    picked || over,
                    px(8. * s),
                )
                .into_any_element(),
                NodeKind::Environment(env) => {
                    let Some(view) = views.iter().find(|v| v.id == env.env) else { continue };
                    let links_out = graph.links().filter(|l| l.from == node.id).count();
                    let (status, error) = card_status(view, env, links_out);
                    let dimmed_card = !view.enabled || view.phase == Phase::Unsupported;
                    let shadow = BoxShadow {
                        color: hsla(0., 0., 0., 0.05),
                        offset: point(px(0.), px(1. * s)),
                        blur_radius: px(3. * s),
                        spread_radius: px(0.),
                        inset: false,
                    };
                    ring(
                        base.flex()
                            .items_center()
                            .gap(px(8. * s))
                            .rounded(px(8. * s))
                            .border(px(s))
                            .map(|d| {
                                if over {
                                    d.border_color(theme.primary)
                                } else if dimmed_card {
                                    d.border_dashed().border_color(theme.foreground.opacity(0.25))
                                } else {
                                    d.border_color(theme.foreground.opacity(0.2))
                                }
                            })
                            .bg(extra.card)
                            .shadow(vec![shadow])
                            .px(px(10. * s))
                            .text_color(theme.foreground)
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
                                    .child(lucide(view.machine_icon()).size(px(14. * s)).text_color(theme.foreground.opacity(0.8)))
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
                                    .child(div().tw(12. * s, 16. * s).font_weight(FontWeight::SEMIBOLD).line_clamp(2).child(view.label.clone()))
                                    .child(
                                        div()
                                            .truncate()
                                            .tw(11. * s, 16. * s)
                                            .text_color(if error { theme.danger } else { theme.muted_foreground })
                                            .child(status),
                                    ),
                            ),
                        picked || over,
                        px(8. * s),
                    )
                    .into_any_element()
                }
            };
            children.push(element);
            // The link handle on the card's right edge: press to link, drag onto a machine.
            if let (NodeKind::Environment(env), Some(&(hx, hy))) = (&node.kind, layout.handles.get(&node.id))
                && env.linking == Linking::Ready
            {
                let source = node.id.clone();
                let hover_id = node.id.clone();
                // `hover:scale-110`, eased over 150ms when motion is allowed.
                let hovered = self.map.handle_hover.as_deref() == Some(node.id.as_str());
                let scale = |hovered: bool| if hovered { 1.1 } else { 1. };
                let place = move |d: Stateful<Div>, k: f32| {
                    let (left, top) = at(hx - 9. * k, hy - 9. * k);
                    d.left(px(left)).top(px(top)).size(px(18. * k * s))
                };
                let moved = self
                    .map
                    .handle_moved
                    .as_ref()
                    .filter(|(id, now)| *id == node.id && *now == hovered && !cx.reduce_motion())
                    .is_some();
                let focused = node.id == self.map.roving;
                let ring = focused && self.map.handle_focus.is_focused(window) && window.last_input_was_keyboard();
                let foreground = theme.foreground;
                let icon = lucide(Lucide::Plus).size(px(12. * s * scale(hovered)));
                let handle = div()
                    .id(SharedString::from(format!("map-handle-{}", node.id)))
                    .absolute()
                    .map(|d| place(d, scale(hovered)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(theme.primary)
                    .text_color(theme.primary_foreground)
                    .cursor(CursorStyle::Crosshair)
                    .when(focused, |d| d.track_focus(&self.map.handle_focus))
                    .when(ring, |d| {
                        d.child(div().absolute().inset_0().rounded_full().border_2().border_color(foreground))
                    })
                    .when(node_dimmed(&node.id), |d| d.opacity(0.4))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        let now = hovered.then(|| hover_id.clone());
                        if now != this.map.handle_hover {
                            this.map.handle_hover = now;
                            this.map.handle_moved = Some((hover_id.clone(), *hovered));
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.map.link_drag = Some(LinkDrag {
                                source_id: source.clone(),
                                start: event.position,
                                x: 0.,
                                y: 0.,
                                over: None,
                                moved: false,
                            });
                        }),
                    );
                let handle = if moved {
                    let (from, to) = (scale(!hovered), scale(hovered));
                    handle
                        .child(icon.with_animation(
                            SharedString::from(format!("map-handle-icon-{}-{hovered}", node.id)),
                            Animation::new(std::time::Duration::from_millis(150)).with_easing(ease_in_out),
                            move |icon, delta| icon.size(px(12. * s * (from + (to - from) * delta))),
                        ))
                        .with_animation(
                            SharedString::from(format!("map-handle-scale-{}-{hovered}", node.id)),
                            Animation::new(std::time::Duration::from_millis(150)).with_easing(ease_in_out),
                            move |d, delta| place(d, from + (to - from) * delta),
                        )
                        .into_any_element()
                } else {
                    handle.child(icon).into_any_element()
                };
                children.push(handle);
            }
        }
        // Machines ticked for a batch link.
        for id in &self.map.ticked {
            let Some(rect) = layout.nodes.get(id) else { continue };
            let (left, top) = at(rect.x - 3., rect.y - 3.);
            children.push(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px((rect.width + 6.) * s))
                    .h(px((rect.height + 6.) * s))
                    .rounded(px(12. * s))
                    .border(px(2. * s))
                    .border_color(theme.primary)
                    .bg(theme.primary.opacity(0.06))
                    .child(
                        div()
                            .absolute()
                            .top(px(-8. * s))
                            .left(px(-8. * s))
                            .size(px(16. * s))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(theme.primary)
                            .text_color(theme.primary_foreground)
                            .child(lucide(Lucide::Check).size(px(10. * s))),
                    )
                    .into_any_element(),
            );
        }
        if let Some(drag) = &dragging {
            let (left, top) = at(drag.x + 14., drag.y + 14.);
            let text = match &drag.over {
                Some(over) => action_text(drag_action(over).as_ref(), &graph.node(over).map(|n| n.label.clone()).unwrap_or_default()),
                None => t("Drop on a machine to link"),
            };
            children.push(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .rounded(px(6. * s))
                    .border(px(s))
                    .border_color(theme.border)
                    .bg(theme.popover)
                    .px(px(8. * s))
                    .py(px(4. * s))
                    .tw(11. * s, 16. * s)
                    .whitespace_nowrap()
                    .text_color(theme.popover_foreground)
                    .shadow(kit::shadow_xs())
                    .child(text)
                    .into_any_element(),
            );
        }
        if let Some((start, end)) = self.map.selecting {
            let origin = self.map.origin.get();
            let (x0, y0) = (f32::from(start.x.min(end.x) - origin.x), f32::from(start.y.min(end.y) - origin.y));
            let (w, h) = (f32::from((start.x - end.x).abs()), f32::from((start.y - end.y).abs()));
            children.push(
                div()
                    .absolute()
                    .left(px(x0))
                    .top(px(y0))
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(theme.primary)
                    .bg(theme.primary.opacity(0.1))
                    .into_any_element(),
            );
        }
        // `<title>` on the line under the pointer: the canvas-wide layer it hangs off goes when
        // the pointer leaves the line, which takes the tooltip with it.
        if let Some(edge) = self.map.line.as_ref().and_then(|id| graph.links().find(|edge| edge.id == *id)) {
            let back = pairs.get(&edge.id).and_then(|p| graph.links().find(|l| l.id == p.back));
            children.insert(
                1,
                div()
                    .id(SharedString::from(format!("map-line-{}", edge.id)))
                    .absolute()
                    .inset_0()
                    .tooltip(tip(link_name(graph, edge, back)))
                    .into_any_element(),
            );
        }
        let focus_handle = self.map.focus.clone();
        div()
            .id("environments-canvas")
            .track_focus(&focus_handle)
            .relative()
            .w_full()
            .h(px(height))
            .overflow_hidden()
            .bg(theme.background.opacity(0.5))
            .cursor(if self.map.drag.is_some_and(|d| d.moved && !d.boxing) { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| this.canvas_key(event, view, window, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.map.focus.focus(window, cx);
                    if this.map.link_drag.is_some() || this.map.drag.is_some() {
                        return;
                    }
                    let at = this.scene_point(event.position, view);
                    this.map.pressed_line = None;
                    if let Some((scene, layout, ..)) = this.drawn() {
                        if over_item(&layout, &this.map.hover, at) {
                            return;
                        }
                        if let Some(line) = line_at(&scene, &layout, at) {
                            this.map.pressed_line = Some(line);
                            return;
                        }
                    }
                    this.map.drag = Some(CanvasDrag { start: event.position, origin: view, boxing: event.modifiers.shift, moved: false });
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| this.canvas_move(event, view, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(move |this, event: &MouseUpEvent, window, cx| this.canvas_up(event, view, window, cx)))
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                if !(event.modifiers.control || event.modifiers.platform) {
                    return;
                }
                let dy = f32::from(event.delta.pixel_delta(window.line_height()).y);
                let Some((_, layout, width, height)) = this.drawn() else { return };
                let fit = fleet::fit(&layout, width, height);
                let current = this.map.held.unwrap_or(fit);
                let origin = this.map.origin.get();
                let anchor = (f32::from(event.position.x - origin.x), f32::from(event.position.y - origin.y));
                this.map.held = Some(fleet::zoom(current, (dy * 0.01).exp(), anchor, fit.scale));
                cx.stop_propagation();
                cx.notify();
            }))
            .children(children)
            .into_any_element()
    }

    /// A stack: its sheets, its tray, its card with the toggle, and the card for the rest.
    #[allow(clippy::too_many_arguments)]
    fn render_stack(
        &self,
        stack: &Stack,
        geometry: &fleet::StackGeometry,
        graph: &fleet::Graph,
        at: impl Fn(f32, f32) -> (f32, f32),
        s: f32,
        dimmed: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let face = geometry.face;
        let count = stack.member_ids.len();
        let range = if stack.first_label == stack.last_label {
            stack.first_label.clone()
        } else {
            format!("{} … {}", stack.first_label, stack.last_label)
        };
        let group = stack.group.map(fold_group_label);
        let only = (stack.sources.len() == 1).then(|| stack.sources[0].clone());
        let partial = fleet::stack_partial(stack);
        let band = if partial { 20. } else { 0. };
        let hidden = count - stack.shown_ids.len();
        let rect_style = |x: f32, y: f32, w: f32, h: f32| {
            let (left, top) = at(x, y);
            div().absolute().left(px(left)).top(px(top)).w(px(w * s)).h(px(h * s))
        };
        let fade = |d: Div| if dimmed { d.opacity(0.4) } else { d };
        let mut out = Vec::new();
        if !stack.expanded {
            for lift in [8., 4.] {
                out.push(
                    fade(
                        rect_style(face.x + lift, face.y - lift, face.width, face.height)
                            .rounded(px(8. * s))
                            .border(px(s))
                            .border_color(theme.border)
                            .when(group.is_some(), |d| d.border_dashed())
                            .bg(extra.card),
                    )
                    .into_any_element(),
                );
            }
        }
        if let Some(tray) = geometry.tray {
            out.push(
                fade(
                    rect_style(tray.x, tray.y, tray.width, tray.height)
                        .rounded(px(12. * s))
                        .border(px(s))
                        .border_color(theme.border.opacity(0.7))
                        .bg(theme.foreground.opacity(0.03)),
                )
                .into_any_element(),
            );
        }
        let selected = self.map.picked == Some(Focus::Stack(stack.id.clone()));
        let holds = matches!(&self.map.picked, Some(Focus::Node(id)) if stack.member_ids.contains(id) && !stack.shown_ids.contains(id));
        let id = stack.id.clone();
        let hover_id = stack.id.clone();
        let second: AnyElement = match &group {
            Some(_) => div().truncate().tw(10. * s, 16. * s).text_color(theme.muted_foreground).child(range.clone()).into_any_element(),
            None => h_flex()
                .gap(px(6. * s))
                .tw(10. * s, 16. * s)
                .text_color(theme.muted_foreground)
                .children(only.as_ref().map(|(_, access)| access_meter(access, theme.foreground.opacity(0.7))))
                .child(div().whitespace_nowrap().child(t_with(
                    "{machines, plural, one {# machine} other {# machines}}",
                    &[("machines", &count.to_string())],
                )))
                .into_any_element(),
        };
        let card = rect_style(face.x, face.y, face.width, face.height)
            .id(SharedString::from(format!("map-stack-{}", stack.id)))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(8. * s))
            .border(px(s))
            .border_color(if partial { extra.warning.opacity(0.6) } else { theme.foreground.opacity(0.25) })
            .when(group.is_some(), |d| d.border_dashed())
            .bg(extra.card)
            .cursor_pointer()
            .when(dimmed, |d| d.opacity(0.4))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                let focus = Focus::Stack(hover_id.clone());
                if *hovered {
                    this.map.hover = Some(focus);
                } else if this.map.hover.as_ref() == Some(&focus) {
                    this.map.hover = None;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.select(Some(Focus::Stack(id.clone())), cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .justify_center()
                    .px(px(10. * s))
                    .pr(px(32. * s))
                    .child(
                        h_flex()
                            .gap(px(6. * s))
                            .child(div().truncate().tw(12. * s, 16. * s).font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(group.clone().unwrap_or(range.clone())))
                            .when(group.is_some(), |d| {
                                d.child(div().flex_none().rounded_full().bg(theme.muted).px(px(6. * s)).tw(10. * s, 16. * s).text_color(theme.muted_foreground).child(count.to_string()))
                            }),
                    )
                    .child(second),
            )
            .when(partial, |d| {
                let share = stack.reachable as f32 / count.max(1) as f32;
                d.child(
                    h_flex()
                        .h(px(band * s))
                        .flex_none()
                        .gap(px(6. * s))
                        .border_t(px(s))
                        .border_color(extra.warning.opacity(0.3))
                        .bg(extra.warning.opacity(0.16))
                        .px(px(10. * s))
                        .tw(10. * s, 10. * s)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(extra.warning_foreground)
                        .child(lucide(Lucide::TriangleAlert).size(px(12. * s)).flex_none().text_color(extra.warning))
                        .child(div().flex_none().whitespace_nowrap().child(t_ctx_with(
                            "{reachable, plural, =0 {None reachable} other {# reachable}}",
                            "on a card for a group of linked machines: how many of them answer right now",
                            &[("reachable", &stack.reachable.to_string())],
                        )))
                        .child(
                            div()
                                .h(px(4. * s))
                                .min_w_0()
                                .flex_1()
                                .overflow_hidden()
                                .rounded_full()
                                .bg(extra.warning.opacity(0.25))
                                .child(div().h_full().rounded_full().bg(extra.warning).w(relative(share))),
                        ),
                )
            });
        let card = if selected || holds {
            card.child(div().absolute().inset_0().rounded(px(8. * s)).border(px(2.)).border_color(theme.primary))
        } else {
            card
        };
        out.push(card.into_any_element());
        let toggle_id = stack.id.clone();
        let (tl, tt) = at(face.x + face.width - 28., face.y + (face.height - band) / 2. - 11.);
        let accent = theme.accent;
        out.push(
            div()
                .id(SharedString::from(format!("map-stack-toggle-{}", stack.id)))
                .absolute()
                .left(px(tl))
                .top(px(tt))
                .size(px(22. * s))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6. * s))
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(move |st| st.bg(accent))
                .tooltip(tip(if stack.expanded {
                    t("Collapse these machines")
                } else if hidden > 0 {
                    t_with("Show the first {shown} machines on the map", &[("shown", &stack.shown_ids.len().to_string())])
                } else {
                    t("Show each machine on the map")
                }))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_stack(&toggle_id, cx)))
                .child(lucide(if stack.expanded { Lucide::FoldVertical } else { Lucide::UnfoldVertical }).size(px(14. * s)))
                .into_any_element(),
        );
        if let Some(more) = geometry.more {
            let id = stack.id.clone();
            let hover_border = theme.foreground.opacity(0.55);
            out.push(
                rect_style(more.x, more.y, more.width, more.height)
                    .id(SharedString::from(format!("map-stack-more-{}", stack.id)))
                    .flex()
                    .items_center()
                    .rounded(px(6. * s))
                    .border(px(s))
                    .border_dashed()
                    .border_color(theme.foreground.opacity(0.3))
                    .px(px(8. * s))
                    .tw(10. * s, 10. * s)
                    .text_color(theme.muted_foreground)
                    .cursor_pointer()
                    .hover(move |st| st.border_color(hover_border))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.map.picked = Some(Focus::Stack(id.clone()));
                        cx.notify();
                    }))
                    .child(div().truncate().child(t_ctx_with(
                        "and {count} more",
                        "a card standing for the machines of a group that are not drawn",
                        &[("count", &hidden.to_string())],
                    )))
                    .into_any_element(),
            );
        }
        let _ = graph;
        out
    }

    /// A line under the pointer lights its link as hovering its badge does.
    fn hover_line(&mut self, event: &MouseMoveEvent, view: fleet::View, cx: &mut Context<Self>) {
        let at = self.scene_point(event.position, view);
        let Some((scene, layout, ..)) = self.drawn() else { return };
        let over = over_item(&layout, &self.map.hover, at);
        let line = (!over).then(|| line_at(&scene, &layout, at)).flatten();
        if line != self.map.line {
            self.map.line = line;
            cx.notify();
        }
        if over && !matches!(self.map.hover, Some(Focus::Edge(_))) {
            return;
        }
        let next = line_at(&scene, &layout, at).map(Focus::Edge);
        let lit_by_line = matches!(&self.map.hover, Some(Focus::Edge(id)) if layout.links.get(id).and_then(|g| g.badge).is_none_or(|b| !inside(&b.rect, at)));
        if next.is_some() && next != self.map.hover {
            self.map.hover = next;
            cx.notify();
        } else if next.is_none() && lit_by_line {
            self.map.hover = None;
            cx.notify();
        }
    }

    fn canvas_move(&mut self, event: &MouseMoveEvent, view: fleet::View, cx: &mut Context<Self>) {
        if let Some(mut drag) = self.map.link_drag.clone() {
            if event.pressed_button != Some(MouseButton::Left) {
                self.map.link_drag = None;
                cx.notify();
                return;
            }
            let dx = f32::from(event.position.x - drag.start.x);
            let dy = f32::from(event.position.y - drag.start.y);
            if !drag.moved && dx.hypot(dy) < 4. {
                return;
            }
            drag.moved = true;
            let (x, y) = self.scene_point(event.position, view);
            let Some((scene, layout, ..)) = self.drawn() else { return };
            drag.over = self.drop_target(&scene, &layout, &drag.source_id, (x, y));
            drag.x = x;
            drag.y = y;
            self.map.link_drag = Some(drag);
            cx.notify();
            return;
        }
        let Some(mut drag) = self.map.drag else {
            if event.pressed_button.is_none() {
                self.hover_line(event, view, cx);
            }
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.map.drag = None;
            self.map.selecting = None;
            cx.notify();
            return;
        }
        let dx = f32::from(event.position.x - drag.start.x);
        let dy = f32::from(event.position.y - drag.start.y);
        if !drag.moved && dx.hypot(dy) < 4. {
            return;
        }
        drag.moved = true;
        self.map.drag = Some(drag);
        if drag.boxing {
            self.map.selecting = Some((drag.start, event.position));
        } else {
            self.map.held = Some(fleet::View { x: drag.origin.x + dx, y: drag.origin.y + dy, scale: drag.origin.scale });
        }
        cx.notify();
    }

    fn canvas_up(&mut self, event: &MouseUpEvent, view: fleet::View, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(drag) = self.map.link_drag.take() {
            cx.notify();
            if !drag.moved {
                self.request_link(&drag.source_id, None, window, cx);
                return;
            }
            // Asked again at release: the map can move under a pointer that has stopped.
            let views = self.stores.environment_views(cx);
            let scene = self.scene(&views, cx);
            let (layout, ..) = self.scene_layout(&scene);
            let at = self.scene_point(event.position, view);
            if let Some(over) = self.drop_target(&scene, &layout, &drag.source_id, at) {
                self.request_link(&drag.source_id, Some(&over), window, cx);
            }
            return;
        }
        if let Some(pressed) = self.map.pressed_line.take() {
            let at = self.scene_point(event.position, view);
            if let Some((scene, layout, ..)) = self.drawn()
                && line_at(&scene, &layout, at).as_ref() == Some(&pressed)
            {
                let drawn = fleet::drawn_link_id(&fleet::two_way_links(&scene.graph), &pressed);
                self.select(Some(Focus::Edge(drawn)), cx);
            }
            return;
        }
        let Some(drag) = self.map.drag.take() else { return };
        if !drag.moved {
            self.map.selecting = None;
            if !drag.boxing {
                self.map.picked = None;
                self.map.found = None;
            }
            cx.notify();
            return;
        }
        if let (true, Some((start, end))) = (drag.boxing, self.map.selecting.take()) {
            let a = self.scene_point(start, view);
            let b = self.scene_point(end, view);
            let views = self.stores.environment_views(cx);
            let scene = self.scene(&views, cx);
            let (layout, ..) = self.scene_layout(&scene);
            let area = Rect { x: a.0.min(b.0), y: a.1.min(b.1), width: (a.0 - b.0).abs(), height: (a.1 - b.1).abs() };
            self.map.ticked.extend(fleet::nodes_in_box(&layout, area));
        }
        cx.notify();
    }

    /// Arrow keys move between items, Enter opens one's details, Space ticks it, plus and
    /// minus zoom, and zero fits the map.
    fn canvas_key(&mut self, event: &KeyDownEvent, view: fleet::View, window: &mut Window, cx: &mut Context<Self>) {
        // On the link handle only Enter and Space act: they press it.
        if self.map.handle_focus.is_focused(window) {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") && !event.keystroke.modifiers.modified() {
                let source = self.map.roving.clone();
                cx.stop_propagation();
                self.request_link(&source, None, window, cx);
            }
            return;
        }
        let views = self.stores.environment_views(cx);
        let scene = self.scene(&views, cx);
        let (layout, width, height) = self.scene_layout(&scene);
        let fit = fleet::fit(&layout, width, height);
        let key = event.keystroke.key.as_str();
        let direction = match key {
            "up" => Some(fleet::Direction::Up),
            "down" => Some(fleet::Direction::Down),
            "left" => Some(fleet::Direction::Left),
            "right" => Some(fleet::Direction::Right),
            _ => None,
        };
        let rects = fleet::focus_rects(&layout);
        if !rects.contains_key(&self.map.roving) {
            self.map.roving = fleet::CLIENT_NODE_ID.into();
        }
        match (key, direction) {
            (_, Some(direction)) => {
                if let Some(next) = fleet::next_node(&rects, &self.map.roving, direction) {
                    let rect = rects[&next];
                    self.map.roving = next.clone();
                    self.map.hover = Some(if layout.stacks.contains_key(&next) { Focus::Stack(next) } else { Focus::Node(next) });
                    let shown = {
                        let (x, y) = (rect.x * view.scale + view.x, rect.y * view.scale + view.y);
                        x >= 0. && y >= 0. && x + rect.width * view.scale <= width && y + rect.height * view.scale <= height
                    };
                    if !shown {
                        self.reveal(rect, &layout, width, height, false);
                    }
                }
            }
            ("enter", None) => {
                let id = self.map.roving.clone();
                let focus = if layout.stacks.contains_key(&id) { Focus::Stack(id) } else { Focus::Node(id) };
                self.select(Some(focus), cx);
            }
            ("space", None) => {
                let id = self.map.roving.clone();
                if id != fleet::CLIENT_NODE_ID && layout.nodes.contains_key(&id) {
                    self.tick(&id, cx);
                }
            }
            ("+" | "=", None) => self.map.held = Some(fleet::zoom(view, 1.25, (width / 2., height / 2.), fit.scale)),
            ("-", None) => self.map.held = Some(fleet::zoom(view, 0.8, (width / 2., height / 2.), fit.scale)),
            ("0", None) => self.map.held = None,
            ("escape", None) if self.map.picked.is_some() => {
                self.map.picked = None;
                self.map.found = None;
            }
            _ => return,
        }
        let _ = window;
        cx.stop_propagation();
        cx.notify();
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
            .child(button("map-fit", Lucide::Maximize, t("Fit the map to view"), held, cx).when(held, |b| {
                b.on_click(cx.listener(|this, _, _, cx| {
                    this.map.held = None;
                    cx.notify();
                }))
            }))
            .into_any_element()
    }
}
