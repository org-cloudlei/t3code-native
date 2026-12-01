//! The Environments map's model and layout (`environmentsMap.logic.ts`): this app's card on the
//! left, one card per environment on the right, and a line per saved route between them, named
//! in a column beside its card. Machines on the T3 Connect account that this app has not added
//! hang off an offered route. Links between environments, link targets and folded stacks are
//! not drawn by this client.

use super::{EnvId, Phase};

/// `FleetRouteState`: how a route is doing, from what the client knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteState {
    InUse,
    Standby,
    Trying,
    Down,
    Idle,
    Refused,
    /// A T3 Connect machine this client could add; no route is saved yet.
    Offered,
}

pub struct RouteInput {
    pub id: String,
    pub label: String,
}

pub struct EnvironmentInput {
    pub env: EnvId,
    pub label: String,
    pub phase: Phase,
    pub enabled: bool,
    pub routes: Vec<RouteInput>,
    pub active_route: Option<String>,
    pub refused: Vec<String>,
    /// On the T3 Connect account and not added here (`kind: "connect"`).
    pub offered: bool,
}

/// `routeState`.
pub fn route_state(environment: &EnvironmentInput, route_id: &str) -> RouteState {
    if environment.offered {
        return RouteState::Offered;
    }
    if environment.refused.iter().any(|id| id == route_id) {
        return RouteState::Refused;
    }
    if !environment.enabled {
        return RouteState::Idle;
    }
    match environment.phase {
        Phase::Connected if environment.active_route.as_deref() == Some(route_id) => {
            RouteState::InUse
        }
        Phase::Connected => RouteState::Standby,
        Phase::Connecting => RouteState::Trying,
        Phase::Unsupported | Phase::Available => RouteState::Idle,
        Phase::Reconnecting | Phase::Error => RouteState::Down,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Move(f32, f32),
    Line(f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
}

pub struct RouteGeometry {
    pub env: EnvId,
    pub label: String,
    pub state: RouteState,
    pub path: Vec<Segment>,
    pub pill: Rect,
}

pub struct Layout {
    pub client: Rect,
    /// Each environment's card, top to bottom.
    pub cards: Vec<(EnvId, Rect)>,
    pub routes: Vec<RouteGeometry>,
    /// The column titles' left edges: this app's, then the environments' when there are any.
    pub columns: Vec<(&'static str, f32)>,
    pub width: f32,
    pub height: f32,
}

const HEADER: f32 = 28.;
const CLIENT_HEIGHT: f32 = 44.;
const PILL_HEIGHT: f32 = 18.;
const ROUTE_PITCH: f32 = 22.;
const PILL_OVERHANG: f32 = 9.;
const CARD_HEIGHT: f32 = 56.;
const CARD_TWO_LINES: f32 = 68.;
const CARD_NAME_LINE: usize = 13;
const ROUTE_ENTRY_PITCH: f32 = 4.;
const ROUTE_ENTRY_SPREAD: f32 = 10.;
const GROUP_GAP: f32 = 28.;

/// `FleetMetrics`: the horizontal measures the map gives up or takes with its width.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Metrics {
    app: f32,
    wire: f32,
    pill: f32,
    pill_gap: f32,
    card: f32,
}

const REGULAR: Metrics = Metrics {
    app: 136.,
    wire: 72.,
    pill: 82.,
    pill_gap: 20.,
    card: 164.,
};
const COMPACT: Metrics = Metrics {
    app: 124.,
    wire: 28.,
    pill: 72.,
    pill_gap: 14.,
    card: 148.,
};
const ROOMY: Metrics = Metrics {
    app: 148.,
    wire: 112.,
    pill: 88.,
    pill_gap: 26.,
    card: 180.,
};

fn mix(from: Metrics, to: Metrics, t: f32) -> Metrics {
    let at = |a: f32, b: f32| (a + (b - a) * t).floor();
    Metrics {
        app: at(from.app, to.app),
        wire: at(from.wire, to.wire),
        pill: at(from.pill, to.pill),
        pill_gap: at(from.pill_gap, to.pill_gap),
        card: at(from.card, to.card),
    }
}

/// `sCurve`: straight to `fan_x`, then a curve that arrives level.
fn s_curve(path: &mut Vec<Segment>, x0: f32, y0: f32, x1: f32, y1: f32) {
    let fan_x = x0;
    let reach = ((x1 - fan_x) * 0.6).min(24.).max((x1 - fan_x) / 2.);
    path.push(Segment::Move(x0, y0));
    path.push(Segment::Cubic(fan_x + reach, y0, x1 - reach, y1, x1, y1));
}

fn card_height(label: &str) -> f32 {
    if label.chars().count() > CARD_NAME_LINE {
        CARD_TWO_LINES
    } else {
        CARD_HEIGHT
    }
}

fn layout_at(client: &str, environments: &[EnvironmentInput], metrics: Metrics) -> Layout {
    let _ = client;
    let pill_x = metrics.app + metrics.wire;
    let card_x = pill_x + metrics.pill + metrics.pill_gap;
    let card_right = card_x + metrics.card;
    let entry_pitch = |n: usize| {
        if n < 2 {
            0.
        } else {
            ROUTE_ENTRY_PITCH.min(ROUTE_ENTRY_SPREAD / (n - 1) as f32)
        }
    };
    let pills_height = |n: usize| (n.max(1) - 1) as f32 * ROUTE_PITCH + PILL_HEIGHT;
    let mut cards = Vec::new();
    let mut centers = Vec::new();
    let mut y = HEADER;
    for environment in environments {
        let own = card_height(&environment.label);
        let rest = own.max(pills_height(environment.routes.len()) - PILL_OVERHANG * 2.);
        let anchor = y + rest / 2.;
        cards.push((
            environment.env.clone(),
            Rect {
                x: card_x,
                y: anchor - own / 2.,
                width: metrics.card,
                height: own,
            },
        ));
        centers.push(anchor);
        y += rest + GROUP_GAP;
    }
    let mut height = (HEADER + CLIENT_HEIGHT).max(y - GROUP_GAP);
    let client_center = match (centers.first(), centers.last()) {
        (Some(first), Some(last)) => (first + last) / 2.,
        _ => HEADER + CLIENT_HEIGHT / 2.,
    };
    let client_rect = Rect {
        x: 0.,
        y: client_center - CLIENT_HEIGHT / 2.,
        width: metrics.app,
        height: CLIENT_HEIGHT,
    };
    struct Wire<'a> {
        environment: &'a EnvironmentInput,
        route: &'a RouteInput,
        port_y: f32,
        entry_y: f32,
    }
    let mut wires = Vec::new();
    for (environment, center) in environments.iter().zip(&centers) {
        let n = environment.routes.len();
        for (index, route) in environment.routes.iter().enumerate() {
            let offset = index as f32 - (n as f32 - 1.) / 2.;
            wires.push(Wire {
                environment,
                route,
                port_y: center + offset * ROUTE_PITCH,
                entry_y: center + offset * entry_pitch(n),
            });
        }
    }
    let pill_right = pill_x + metrics.pill;
    let close_x = pill_right + metrics.pill_gap;
    let fan = (CLIENT_HEIGHT - 20.).min((wires.len().max(1) - 1) as f32 * 4.);
    let count = wires.len();
    let mut routes = Vec::new();
    for (index, wire) in wires.into_iter().enumerate() {
        let start_y = client_center
            + if count < 2 {
                0.
            } else {
                (index as f32 / (count - 1) as f32 - 0.5) * fan
            };
        let mut path = Vec::new();
        s_curve(&mut path, metrics.app, start_y, pill_x, wire.port_y);
        if (wire.entry_y - wire.port_y).abs() > f32::EPSILON {
            path.push(Segment::Line(pill_right, wire.port_y));
            path.push(Segment::Cubic(
                pill_right + metrics.pill_gap / 2.,
                wire.port_y,
                close_x - metrics.pill_gap / 2.,
                wire.entry_y,
                close_x,
                wire.entry_y,
            ));
        }
        path.push(Segment::Line(card_x, wire.entry_y));
        let pill = Rect {
            x: pill_x,
            y: wire.port_y - PILL_HEIGHT / 2.,
            width: metrics.pill,
            height: PILL_HEIGHT,
        };
        height = height.max(pill.y + pill.height);
        routes.push(RouteGeometry {
            env: wire.environment.env.clone(),
            label: wire.route.label.clone(),
            state: route_state(wire.environment, &wire.route.id),
            path,
            pill,
        });
    }
    let mut columns = vec![("This app", 0.)];
    if !cards.is_empty() {
        columns.push(("Environments", card_x));
    }
    Layout {
        client: client_rect,
        cards,
        routes,
        columns,
        width: card_right,
        height,
    }
}

const FIT_MAX_SCALE: f32 = 1.15;
const MIN_SCALE: f32 = 0.3;
const MAX_SCALE: f32 = 2.;
pub const CANVAS_MIN: f32 = 180.;
pub const CANVAS_MAX: f32 = 840.;

/// `fleetFitPadding`.
fn padding(width: f32) -> f32 {
    if width < 720. { 16. } else { 28. }
}

fn fit_scale(available: f32, extent: f32, padding: f32) -> f32 {
    ((available - padding * 2.) / extent.max(1.)).max(0.01)
}

/// `layoutFleetGraph` at a canvas width: gutters, wires and cards give way before the map
/// shrinks, and grow on a wide canvas, up to a point.
pub fn layout(client: &str, environments: &[EnvironmentInput], canvas_width: Option<f32>) -> Layout {
    let regular = layout_at(client, environments, REGULAR);
    let Some(canvas_width) = canvas_width else {
        return regular;
    };
    // `fleetLayoutWidth`: steps, so dragging a window edge relays the map rarely.
    let canvas_width = (canvas_width / 16.).floor() * 16.;
    let room = canvas_width - padding(canvas_width) * 2.;
    let narrow = room < regular.width;
    let wanted = if narrow { room } else { room / FIT_MAX_SCALE };
    if !narrow && wanted <= regular.width {
        return regular;
    }
    let limit = if narrow { COMPACT } else { ROOMY };
    let end = layout_at(client, environments, limit);
    if (narrow && end.width >= wanted) || (!narrow && end.width <= wanted) {
        return end;
    }
    let t = (wanted - regular.width) / (end.width - regular.width);
    layout_at(client, environments, mix(REGULAR, limit, t))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
}

/// `fitFleetLayout`: the whole map centered at the largest scale that shows it.
pub fn fit(layout: &Layout, width: f32, height: f32) -> View {
    let pad = padding(width);
    let scale = FIT_MAX_SCALE
        .min(fit_scale(width, layout.width, pad))
        .min(fit_scale(height, layout.height, pad));
    View {
        scale,
        x: (width - layout.width * scale) / 2.,
        y: (height - layout.height * scale) / 2.,
    }
}

/// `fleetCanvasHeight`: the fitted map plus padding, within bounds.
pub fn canvas_height(layout: &Layout, width: f32) -> f32 {
    let pad = padding(width);
    let scale = FIT_MAX_SCALE.min(fit_scale(width, layout.width, pad));
    (layout.height * scale + pad * 2.)
        .ceil()
        .clamp(CANVAS_MIN, CANVAS_MAX)
}

/// `zoomFleetView`: zooms by `factor` keeping the point under `anchor` in place.
pub fn zoom(view: View, factor: f32, anchor: (f32, f32), fit_scale: f32) -> View {
    let floor = MIN_SCALE.min(fit_scale).min(view.scale);
    let scale = (view.scale * factor).clamp(floor, MAX_SCALE);
    let ratio = scale / view.scale;
    View {
        scale,
        x: anchor.0 - (anchor.0 - view.x) * ratio,
        y: anchor.1 - (anchor.1 - view.y) * ratio,
    }
}

/// `fleetSearch`: the machines whose name holds the query, in name order.
pub fn search<'a>(labels: impl Iterator<Item = (&'a EnvId, &'a str)>, query: &str) -> Vec<EnvId> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(&EnvId, &str)> = labels
        .filter(|(_, label)| label.to_lowercase().contains(&needle))
        .collect();
    found.sort_by_key(|(_, label)| label.to_lowercase());
    found.into_iter().map(|(env, _)| env.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(label: &str, routes: usize, phase: Phase) -> EnvironmentInput {
        EnvironmentInput {
            env: EnvId::new(label),
            label: label.into(),
            phase,
            enabled: true,
            routes: (0..routes)
                .map(|i| RouteInput {
                    id: format!("r{i}"),
                    label: "This device".into(),
                })
                .collect(),
            active_route: Some("r0".into()),
            refused: Vec::new(),
            offered: false,
        }
    }

    #[test]
    fn one_machine_lays_out_like_the_web() {
        let envs = vec![environment("t3-server", 1, Phase::Connected)];
        // The settings card is 716px wide; the canvas fits it at the roomy measures.
        let layout = layout("This device", &envs, Some(716.));
        assert_eq!(layout.width, 554.);
        assert_eq!(layout.height, 84.);
        assert_eq!(layout.client, Rect { x: 0., y: 34., width: 148., height: 44. });
        assert_eq!(layout.cards[0].1, Rect { x: 374., y: 28., width: 180., height: 56. });
        assert_eq!(layout.routes[0].pill, Rect { x: 260., y: 47., width: 88., height: 18. });
        assert_eq!(layout.routes[0].state, RouteState::InUse);
        let height = canvas_height(&layout, 716.);
        assert_eq!(height, 180.);
        let view = fit(&layout, 716., height);
        assert!((view.scale - 1.15).abs() < 1e-6);
        // 312 + 39.45 = 351.45, where the reference's "This app" column starts.
        assert!((view.x - 39.45).abs() < 0.01);
        assert_eq!(layout.columns, vec![("This app", 0.), ("Environments", 374.)]);
    }

    #[test]
    fn several_routes_fan_out_and_long_names_take_two_lines() {
        let envs = vec![
            environment("a very long machine name", 3, Phase::Reconnecting),
            environment("b", 1, Phase::Connected),
        ];
        let layout = layout("This device", &envs, None);
        assert_eq!(layout.cards[0].1.height, CARD_TWO_LINES);
        let pills: Vec<f32> = layout.routes.iter().take(3).map(|r| r.pill.y).collect();
        assert_eq!(pills[1] - pills[0], ROUTE_PITCH);
        assert_eq!(layout.routes[0].state, RouteState::Down);
        assert_eq!(layout.routes[3].state, RouteState::InUse);
        assert!(layout.cards[1].1.y > layout.cards[0].1.y + layout.cards[0].1.height);
    }

    #[test]
    fn a_connect_machine_hangs_off_an_offered_route() {
        let mut offered = environment("Mac mini", 1, Phase::Available);
        offered.offered = true;
        let layout = layout("This device", &[environment("box", 1, Phase::Connected), offered], None);
        assert_eq!(layout.routes[1].state, RouteState::Offered);
        assert_eq!(layout.cards.len(), 2);
    }

    #[test]
    fn zoom_keeps_the_anchor_and_search_sorts_by_name() {
        let view = View { x: 0., y: 0., scale: 1. };
        let zoomed = zoom(view, 1.25, (100., 50.), 1.);
        assert_eq!(zoomed.scale, 1.25);
        assert_eq!(zoomed.x, 100. - 100. * 1.25);
        assert_eq!(zoom(view, 0.01, (0., 0.), 1.).scale, MIN_SCALE);
        let a = EnvId::new("a");
        let b = EnvId::new("b");
        let found = search([(&b, "Mac mini"), (&a, "devbox mini")].into_iter(), "MINI");
        assert_eq!(found, vec![a, b]);
        assert!(search([(&EnvId::new("x"), "x")].into_iter(), "  ").is_empty());
    }
}
