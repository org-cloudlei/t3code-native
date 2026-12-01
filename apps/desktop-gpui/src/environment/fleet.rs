//! The Environments map's model and layout (`environmentsMap.logic.ts`): this app's card on the
//! left, one card per environment, the routes between them named in a column beside each card,
//! the links environments hold to each other (left of the cards) and to machines known only
//! through a link (right of them), and stacks that draw many such machines as one.

use super::link_batch::{BackOffer, BackSource, BackTarget, Health, health, link_back_offer};
use super::{EnvId, Phase};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

pub const CLIENT_NODE_ID: &str = "client";

/// `FleetOutgoingLinks`: what this client knows of the links an environment holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Outgoing {
    Loaded(Vec<Value>),
    Loading,
    Error(String),
    /// Connected, but linked environments is off or unsupported there.
    Off,
    /// Not connected, or not allowed to read: it may hold links this client cannot see.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutgoingState {
    Loaded,
    Loading,
    Error,
    Off,
    Unknown,
}

impl Outgoing {
    fn state(&self) -> OutgoingState {
        match self {
            Outgoing::Loaded(_) => OutgoingState::Loaded,
            Outgoing::Loading => OutgoingState::Loading,
            Outgoing::Error(_) => OutgoingState::Error,
            Outgoing::Off => OutgoingState::Off,
            Outgoing::Unknown => OutgoingState::Unknown,
        }
    }
}

pub struct RouteInput {
    pub id: String,
    /// What its name pill says.
    pub label: String,
}

pub struct EnvironmentInput {
    /// Where this client reaches it.
    pub env: EnvId,
    /// Its own id, which links name it by.
    pub environment_id: String,
    pub label: String,
    pub machine: &'static str,
    pub phase: Phase,
    pub enabled: bool,
    pub routes: Vec<RouteInput>,
    pub active_route: Option<String>,
    pub refused: Vec<String>,
    pub outgoing: Outgoing,
    pub offers_links: bool,
    /// This client's session there may create links from it and pairing codes on it.
    pub can_write_access: bool,
    /// An address another machine can reach it at.
    pub has_link_address: bool,
}

/// `FleetConnectMachineInput`: on the T3 Connect account, not saved here.
pub struct ConnectInput {
    pub env: EnvId,
    pub label: String,
    pub machine: &'static str,
    pub availability: super::cloud::Availability,
}

/// `FleetRouteState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteState {
    InUse,
    Standby,
    Trying,
    Down,
    Idle,
    Refused,
    Offered,
}

/// `FleetLinking`: whether an environment can be the source of a new link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Linking {
    Ready,
    Disconnected,
    Off,
    Forbidden,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnvNode {
    pub env: EnvId,
    pub environment_id: String,
    pub machine: &'static str,
    pub phase: Phase,
    pub enabled: bool,
    pub route_count: usize,
    pub outgoing: OutgoingState,
    pub outgoing_error: Option<String>,
    pub linking: Linking,
    /// The client can mint a pairing code there itself, so linking to it asks for none.
    pub mintable: bool,
    pub can_write_access: bool,
    pub has_link_address: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    Client,
    Environment(EnvNode),
    Connect {
        env: EnvId,
        machine: &'static str,
        availability: super::cloud::Availability,
    },
    /// Seen only as another environment's link target.
    Target {
        environment_id: String,
        /// Where the first environment linking to it reaches it.
        address: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub kind: NodeKind,
}

impl Node {
    /// The machine's own id, for every node but the client.
    pub fn environment_id(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Client => None,
            NodeKind::Environment(node) => Some(&node.environment_id),
            NodeKind::Connect { env, .. } => Some(env.as_str()),
            NodeKind::Target { environment_id, .. } => Some(environment_id),
        }
    }

    fn is_host(&self) -> bool {
        matches!(self.kind, NodeKind::Environment(_) | NodeKind::Connect { .. })
    }

    pub fn as_environment(&self) -> Option<&EnvNode> {
        match &self.kind {
            NodeKind::Environment(node) => Some(node),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RouteEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub route_id: String,
    pub label: String,
    pub state: RouteState,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinkEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub source: EnvId,
    pub link: Value,
    pub access: String,
    pub health: Health,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Edge {
    Route(RouteEdge),
    Link(LinkEdge),
}

impl Edge {
    pub fn id(&self) -> &str {
        match self {
            Edge::Route(edge) => &edge.id,
            Edge::Link(edge) => &edge.id,
        }
    }

    fn ends(&self) -> (&str, &str) {
        match self {
            Edge::Route(edge) => (&edge.from, &edge.to),
            Edge::Link(edge) => (&edge.from, &edge.to),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl Graph {
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn links(&self) -> impl Iterator<Item = &LinkEdge> {
        self.edges.iter().filter_map(|edge| match edge {
            Edge::Link(link) => Some(link),
            Edge::Route(_) => None,
        })
    }

    pub fn routes(&self) -> impl Iterator<Item = &RouteEdge> {
        self.edges.iter().filter_map(|edge| match edge {
            Edge::Route(route) => Some(route),
            Edge::Link(_) => None,
        })
    }
}

/// `fleetEnvironmentNodeId`.
pub fn environment_node_id(environment_id: &str) -> String {
    format!("env:{environment_id}")
}

fn route_state(environment: &EnvironmentInput, route_id: &str) -> RouteState {
    if environment.refused.iter().any(|id| id == route_id) {
        return RouteState::Refused;
    }
    if !environment.enabled {
        return RouteState::Idle;
    }
    match environment.phase {
        Phase::Connected if environment.active_route.as_deref() == Some(route_id) => RouteState::InUse,
        Phase::Connected => RouteState::Standby,
        Phase::Connecting => RouteState::Trying,
        Phase::Unsupported | Phase::Available => RouteState::Idle,
        Phase::Reconnecting | Phase::Error => RouteState::Down,
    }
}

fn linking(environment: &EnvironmentInput) -> Linking {
    if environment.phase != Phase::Connected {
        Linking::Disconnected
    } else if !environment.offers_links {
        Linking::Off
    } else if environment.can_write_access {
        Linking::Ready
    } else {
        Linking::Forbidden
    }
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// `buildFleetGraph`: one node per machine however often it is named, one edge per saved route
/// from the client, and one per link.
pub fn build_graph(client_label: &str, environments: &[EnvironmentInput], connect: &[ConnectInput], now_ms: i64) -> Graph {
    let mut nodes: Vec<Node> = vec![Node {
        id: CLIENT_NODE_ID.into(),
        label: client_label.into(),
        kind: NodeKind::Client,
    }];
    let mut edges: Vec<Edge> = Vec::new();
    let mut seen_edges: HashSet<String> = HashSet::new();
    let mut unique: Vec<&EnvironmentInput> = Vec::new();
    for environment in environments {
        if !unique.iter().any(|e| e.environment_id == environment.environment_id) {
            unique.push(environment);
        }
    }
    for environment in &unique {
        let id = environment_node_id(&environment.environment_id);
        nodes.push(Node {
            id: id.clone(),
            label: environment.label.clone(),
            kind: NodeKind::Environment(EnvNode {
                env: environment.env.clone(),
                environment_id: environment.environment_id.clone(),
                machine: environment.machine,
                phase: environment.phase,
                enabled: environment.enabled,
                route_count: environment.routes.len(),
                outgoing: environment.outgoing.state(),
                outgoing_error: match &environment.outgoing {
                    Outgoing::Error(message) => Some(message.clone()),
                    _ => None,
                },
                linking: linking(environment),
                mintable: environment.phase == Phase::Connected && environment.can_write_access && environment.has_link_address,
                can_write_access: environment.can_write_access,
                has_link_address: environment.has_link_address,
            }),
        });
        for route in &environment.routes {
            let edge_id = format!("route:{id}:{}", route.id);
            if !seen_edges.insert(edge_id.clone()) {
                continue;
            }
            edges.push(Edge::Route(RouteEdge {
                id: edge_id,
                from: CLIENT_NODE_ID.into(),
                to: id.clone(),
                route_id: route.id.clone(),
                label: route.label.clone(),
                state: route_state(environment, &route.id),
            }));
        }
    }
    for machine in connect {
        let id = environment_node_id(machine.env.as_str());
        if nodes.iter().any(|n| n.id == id) {
            continue;
        }
        nodes.push(Node {
            id: id.clone(),
            label: machine.label.clone(),
            kind: NodeKind::Connect {
                env: machine.env.clone(),
                machine: machine.machine,
                availability: machine.availability,
            },
        });
        let edge_id = format!("route:{id}:offer");
        seen_edges.insert(edge_id.clone());
        edges.push(Edge::Route(RouteEdge {
            id: edge_id,
            from: CLIENT_NODE_ID.into(),
            to: id,
            route_id: "offer".into(),
            label: "T3 Connect".into(),
            state: RouteState::Offered,
        }));
    }
    for environment in &unique {
        let Outgoing::Loaded(links) = &environment.outgoing else { continue };
        let from = environment_node_id(&environment.environment_id);
        for link in links {
            let target = text(link, "environmentId");
            let to = environment_node_id(&target);
            let id = format!("link:{from}>{to}");
            if to == from || seen_edges.contains(&id) {
                continue;
            }
            seen_edges.insert(id.clone());
            if !nodes.iter().any(|n| n.id == to) {
                nodes.push(Node {
                    id: to.clone(),
                    label: text(link, "label"),
                    kind: NodeKind::Target {
                        environment_id: target.clone(),
                        address: link
                            .get("urls")
                            .and_then(Value::as_array)
                            .and_then(|urls| urls.first())
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    },
                });
            }
            edges.push(Edge::Link(LinkEdge {
                id,
                from: from.clone(),
                to,
                source: environment.env.clone(),
                access: link.get("access").and_then(Value::as_str).unwrap_or("approval-required").to_owned(),
                health: health(link, now_ms),
                link: link.clone(),
            }));
        }
    }
    Graph { nodes, edges }
}

/// `FleetTwoWayLink`: two links between the same machines at the same access, drawn as one.
#[derive(Clone, Debug, PartialEq)]
pub struct TwoWay {
    pub forward: String,
    pub back: String,
}

/// `fleetTwoWayLinks`: every two-way link, under the id of each of its two links.
pub fn two_way_links(graph: &Graph) -> HashMap<String, TwoWay> {
    let links: HashMap<&str, &LinkEdge> = graph.links().map(|l| (l.id.as_str(), l)).collect();
    let mut pairs = HashMap::new();
    for forward in graph.links() {
        let Some(back) = links.get(format!("link:{}>{}", forward.to, forward.from).as_str()) else {
            continue;
        };
        if back.access != forward.access || pairs.contains_key(&forward.id) {
            continue;
        }
        let pair = TwoWay {
            forward: forward.id.clone(),
            back: back.id.clone(),
        };
        pairs.insert(forward.id.clone(), pair.clone());
        pairs.insert(back.id.clone(), pair);
    }
    pairs
}

/// `fleetDrawnLinkId`.
pub fn drawn_link_id(pairs: &HashMap<String, TwoWay>, edge_id: &str) -> String {
    pairs.get(edge_id).map_or_else(|| edge_id.to_owned(), |pair| pair.forward.clone())
}

/// `linkTroubleRank`: worst first.
pub fn link_trouble_rank(health: &Health) -> u8 {
    match health {
        Health::Expired => 0,
        Health::Failing(_) => 1,
        Health::Unreachable(_) => 2,
        Health::Reachable { expires_in_days: Some(_) } => 3,
        Health::Reachable { expires_in_days: None } => 4,
    }
}

/// `worseLinkHealth`.
pub fn worse_health<'a>(left: &'a Health, right: &'a Health) -> &'a Health {
    if link_trouble_rank(right) < link_trouble_rank(left) { right } else { left }
}

/// `linkNeedsAttention`.
pub fn link_needs_attention(health: &Health) -> bool {
    !matches!(health, Health::Reachable { expires_in_days: None })
}

/// `fleetLinkBackOffered`: whether the map offers to link a one-way link's target back.
pub fn link_back_offered(graph: &Graph, edge: &LinkEdge) -> bool {
    let (Some(source), Some(target)) = (
        graph.node(&edge.from).and_then(Node::as_environment),
        graph.node(&edge.to).and_then(Node::as_environment),
    ) else {
        return false;
    };
    let links: Vec<Value> = graph.links().filter(|other| other.from == edge.to).map(|other| other.link.clone()).collect();
    let urls = if source.has_link_address { vec![String::new()] } else { Vec::new() };
    link_back_offer(
        Some(BackTarget {
            connected: target.phase == Phase::Connected,
            offers_links: target.linking != Linking::Off,
            writable: target.can_write_access,
            links: (target.outgoing == OutgoingState::Loaded).then_some(links.as_slice()),
        }),
        BackSource {
            id: &source.environment_id,
            connected: source.phase == Phase::Connected,
            writable: source.can_write_access,
            urls: &urls,
        },
    ) == BackOffer::Offered
}

/// `fleetSummary`: `links` is none while not every connected list is known.
pub fn summary(graph: &Graph) -> (usize, Option<usize>, bool) {
    let connected: Vec<&EnvNode> = graph
        .nodes
        .iter()
        .filter_map(Node::as_environment)
        .filter(|node| node.phase == Phase::Connected)
        .collect();
    let loading = connected.iter().any(|n| n.outgoing == OutgoingState::Loading);
    let known = !loading
        && connected.iter().any(|n| n.outgoing == OutgoingState::Loaded)
        && !connected.iter().any(|n| n.outgoing == OutgoingState::Error);
    (graph.nodes.len() - 1, known.then(|| graph.links().count()), loading)
}

/// `AuthMcpClientAccess.literals`, least first.
const ACCESS_ORDER: [&str; 5] = ["read-only", "approval-required", "auto-accept-edits", "auto", "full-access"];

pub fn access_index(access: &str) -> usize {
    ACCESS_ORDER.iter().position(|a| *a == access).unwrap_or(1)
}

/// `FLEET_LANE_PITCH`.
pub const LANE_PITCH: f32 = 12.;

/// `Intl.Collator("en", { numeric: true, sensitivity: "base" })`: case-blind, numbers by value.
pub fn label_order(left: &str, right: &str) -> Ordering {
    let (mut a, mut b) = (left.chars().peekable(), right.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        digits.push(c);
                        it.next();
                    }
                    digits.trim_start_matches('0').to_owned()
                };
                let (left, right) = (take(&mut a), take(&mut b));
                let order = left.len().cmp(&right.len()).then_with(|| left.cmp(&right));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// `FleetFoldGroup`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FoldGroup {
    Offline,
    Off,
    Update,
    NotAdded,
}

impl FoldGroup {
    pub fn key(self) -> &'static str {
        match self {
            FoldGroup::Offline => "offline",
            FoldGroup::Off => "off",
            FoldGroup::Update => "update",
            FoldGroup::NotAdded => "not-added",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackKind {
    Targets,
    Environments,
}

/// `FleetStack`: machines drawn as one node, each still listed in the details.
#[derive(Clone, Debug, PartialEq)]
pub struct Stack {
    pub id: String,
    pub kind: StackKind,
    /// The environments linking to every member, uppermost first, with their access.
    pub sources: Vec<(String, String)>,
    pub group: Option<FoldGroup>,
    pub member_ids: Vec<String>,
    pub edge_ids: Vec<String>,
    pub reachable: usize,
    pub first_label: String,
    pub last_label: String,
    pub expanded: bool,
    pub shown_ids: Vec<String>,
}

const STACK_MIN: usize = 5;
/// Machines linked to by exactly the same sources at the same access: the sources' key, and
/// each machine with its links in.
type SourceGroup<'a> = (String, Vec<(String, Vec<&'a LinkEdge>)>);

pub const FOLD_ENVIRONMENTS_OVER: usize = 12;
const FOLD_MIN: usize = 3;
pub const STACK_SHOWN_MAX: usize = 24;

/// `fleetMoreNodeId`.
pub fn more_node_id(stack_id: &str) -> String {
    format!("more:{stack_id}")
}

fn fold_group(node: &Node) -> Option<FoldGroup> {
    match &node.kind {
        NodeKind::Connect { .. } => Some(FoldGroup::NotAdded),
        NodeKind::Environment(env) if env.phase == Phase::Unsupported => Some(FoldGroup::Update),
        NodeKind::Environment(env) if !env.enabled => Some(FoldGroup::Off),
        // One still dialling stays a card: it is about to change, and the user is watching it.
        NodeKind::Environment(env) if matches!(env.phase, Phase::Error | Phase::Available) => Some(FoldGroup::Offline),
        _ => None,
    }
}

/// `fleetStacks`.
pub fn stacks(graph: &Graph, expanded: &HashSet<String>) -> Vec<Stack> {
    let order: HashMap<&str, usize> = graph.nodes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
    let label = |id: &str| graph.node(id).map(|n| n.label.clone()).unwrap_or_default();
    let by_label = |left: &String, right: &String| label_order(&label(left), &label(right)).then_with(|| left.cmp(right));
    let mut incoming: Vec<(String, Vec<&LinkEdge>)> = Vec::new();
    for link in graph.links() {
        if !matches!(graph.node(&link.to).map(|n| &n.kind), Some(NodeKind::Target { .. })) {
            continue;
        }
        match incoming.iter_mut().find(|(id, _)| *id == link.to) {
            Some((_, list)) => list.push(link),
            None => incoming.push((link.to.clone(), vec![link])),
        }
    }
    let mut groups: Vec<SourceGroup> = Vec::new();
    for (id, mut into) in incoming {
        into.sort_by_key(|link| order.get(link.from.as_str()).copied().unwrap_or(0));
        let key = format!(
            "stack:{}",
            into.iter().map(|link| format!("{}:{}", link.from, link.access)).collect::<Vec<_>>().join("|")
        );
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, group)) => group.push((id, into)),
            None => groups.push((key, vec![(id, into)])),
        }
    }
    let make = |id: String, kind: StackKind, member_ids: Vec<String>, sources: Vec<(String, String)>, group: Option<FoldGroup>, edge_ids: Vec<String>, reachable: usize| Stack {
        first_label: member_ids.first().map(|id| label(id)).unwrap_or_default(),
        last_label: member_ids.last().map(|id| label(id)).unwrap_or_default(),
        expanded: expanded.contains(&id),
        shown_ids: member_ids.iter().take(STACK_SHOWN_MAX).cloned().collect(),
        id,
        kind,
        sources,
        group,
        member_ids,
        edge_ids,
        reachable,
    };
    let mut result = Vec::new();
    for (id, mut members) in groups {
        if members.len() < STACK_MIN {
            continue;
        }
        members.sort_by(|left, right| by_label(&left.0, &right.0));
        let sources = members[0].1.iter().map(|link| (link.from.clone(), link.access.clone())).collect();
        let edge_ids = members.iter().flat_map(|(_, links)| links.iter().map(|l| l.id.clone())).collect();
        let reachable = members
            .iter()
            .filter(|(_, links)| links.iter().all(|l| matches!(l.health, Health::Reachable { .. })))
            .count();
        result.push(make(id, StackKind::Targets, members.into_iter().map(|(id, _)| id).collect(), sources, None, edge_ids, reachable));
    }
    let hosts: Vec<&Node> = graph.nodes.iter().filter(|n| n.is_host()).collect();
    if hosts.len() <= FOLD_ENVIRONMENTS_OVER {
        return result;
    }
    let linked: HashSet<&str> = graph.links().flat_map(|l| [l.from.as_str(), l.to.as_str()]).collect();
    for group in [FoldGroup::Offline, FoldGroup::Off, FoldGroup::Update, FoldGroup::NotAdded] {
        let mut member_ids: Vec<String> = hosts
            .iter()
            .filter(|host| !linked.contains(host.id.as_str()) && fold_group(host) == Some(group))
            .map(|host| host.id.clone())
            .collect();
        if member_ids.len() < FOLD_MIN {
            continue;
        }
        member_ids.sort_by(&by_label);
        let edge_ids = member_ids
            .iter()
            .flat_map(|id| graph.routes().filter(move |r| &r.to == id).map(|r| r.id.clone()))
            .collect();
        result.push(make(format!("fold:{}", group.key()), StackKind::Environments, member_ids, Vec::new(), Some(group), edge_ids, 0));
    }
    result
}

/// `FleetFocus`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Focus {
    Node(String),
    Edge(String),
    Stack(String),
}

/// `fleetNeighborhood`: one hop from the focus, plus how this client gets there. A link does
/// not chain, so following links further would lie.
pub fn neighborhood(graph: &Graph, stacks: &[Stack], focus: &Focus) -> (HashSet<String>, HashSet<String>) {
    let mut nodes = HashSet::new();
    let mut edges = HashSet::new();
    let mut sources = HashSet::new();
    let stack_edges: HashSet<&str> = match focus {
        Focus::Stack(id) => stacks
            .iter()
            .find(|s| &s.id == id)
            .map(|s| s.edge_ids.iter().map(String::as_str).collect())
            .unwrap_or_default(),
        _ => HashSet::new(),
    };
    let pair = match focus {
        Focus::Edge(id) => two_way_links(graph).get(id).cloned(),
        _ => None,
    };
    for edge in &graph.edges {
        let (from, to) = edge.ends();
        let touches = match focus {
            Focus::Stack(_) => stack_edges.contains(edge.id()),
            Focus::Edge(id) => {
                edge.id() == id || pair.as_ref().is_some_and(|p| p.forward == edge.id() || p.back == edge.id())
            }
            Focus::Node(id) => from == id || to == id,
        };
        if !touches {
            continue;
        }
        edges.insert(edge.id().to_owned());
        nodes.insert(from.to_owned());
        nodes.insert(to.to_owned());
        if let Edge::Link(_) = edge
            && (!matches!(focus, Focus::Node(_)) || matches!(focus, Focus::Node(id) if to == id))
        {
            sources.insert(from.to_owned());
        }
    }
    for route in graph.routes() {
        if sources.contains(&route.to) {
            edges.insert(route.id.clone());
            nodes.insert(route.from.clone());
        }
    }
    if let Focus::Node(id) = focus
        && graph.node(id).is_some()
    {
        nodes.insert(id.clone());
    }
    (nodes, edges)
}

/// `FleetLinkOffer`'s path: what linking would take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkPath {
    CodeLess,
    PairingCode,
    ThroughLink,
}

#[derive(Clone, Debug, PartialEq)]
pub enum OfferTarget {
    Machine(String),
    Address {
        address: Option<String>,
        /// The machine holding a full-access link there, the linked machine and its name.
        through: Option<(EnvId, String, String)>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum LinkOffer {
    Unavailable(&'static str),
    Link {
        source: EnvId,
        path: LinkPath,
        renews: bool,
        target: OfferTarget,
    },
}

/// `fleetLinkOffer`.
pub fn link_offer(graph: &Graph, source_id: &str, target_id: &str) -> LinkOffer {
    let (Some(source), Some(target)) = (graph.node(source_id), graph.node(target_id)) else {
        return LinkOffer::Unavailable("not-an-environment");
    };
    let Some(source_env) = source.as_environment() else {
        return LinkOffer::Unavailable("not-an-environment");
    };
    if matches!(target.kind, NodeKind::Client) {
        return LinkOffer::Unavailable("not-an-environment");
    }
    if source.id == target.id {
        return LinkOffer::Unavailable("same-machine");
    }
    match source_env.linking {
        Linking::Ready => {}
        Linking::Disconnected => return LinkOffer::Unavailable("source-disconnected"),
        Linking::Off => return LinkOffer::Unavailable("source-off"),
        Linking::Forbidden => return LinkOffer::Unavailable("source-forbidden"),
    }
    let renews = graph
        .links()
        .any(|l| l.from == source.id && l.to == target.id && l.health != Health::Expired);
    if let NodeKind::Target { environment_id, address } = &target.kind {
        // Only a full-access link may mint a code there, and only a session that manages access
        // on the machine holding that link may ask it to.
        let via = graph.links().find(|l| {
            l.to == target.id
                && l.from != source.id
                && l.access == "full-access"
                && matches!(l.health, Health::Reachable { .. })
                && graph
                    .node(&l.from)
                    .and_then(Node::as_environment)
                    .is_some_and(|n| n.phase == Phase::Connected && n.can_write_access)
        });
        return LinkOffer::Link {
            source: source_env.env.clone(),
            path: if via.is_some() { LinkPath::ThroughLink } else { LinkPath::PairingCode },
            renews,
            target: OfferTarget::Address {
                address: address.clone(),
                through: via.map(|l| (l.source.clone(), environment_id.clone(), target.label.clone())),
            },
        };
    }
    let mintable = target.as_environment().is_some_and(|n| n.mintable);
    LinkOffer::Link {
        source: source_env.env.clone(),
        path: if mintable { LinkPath::CodeLess } else { LinkPath::PairingCode },
        renews,
        target: OfferTarget::Machine(target.environment_id().unwrap_or_default().to_owned()),
    }
}

/// `fleetStackPartial`.
pub fn stack_partial(stack: &Stack) -> bool {
    stack.kind == StackKind::Targets && stack.reachable < stack.member_ids.len()
}

/// `fleetShapeKey`: changes exactly when the layout would.
pub fn shape_key(graph: &Graph, stacks: &[Stack]) -> String {
    let mut parts: Vec<String> = graph
        .nodes
        .iter()
        .map(|n| {
            let kind = match n.kind {
                NodeKind::Client => "client",
                NodeKind::Environment(_) => "environment",
                NodeKind::Connect { .. } => "connect",
                NodeKind::Target { .. } => "target",
            };
            format!("{kind}\u{0}{}\u{0}{}", n.id, n.label)
        })
        .collect();
    parts.extend(graph.edges.iter().map(|e| match e {
        Edge::Link(l) => format!("{}\u{0}{}", l.id, l.access),
        Edge::Route(r) => r.id.clone(),
    }));
    parts.extend(stacks.iter().map(|s| {
        format!(
            "{}\u{0}{}\u{0}{}\u{0}{}",
            s.id,
            s.expanded,
            stack_partial(s),
            if s.kind == StackKind::Environments { s.member_ids.join(",") } else { String::new() }
        )
    }));
    parts.join("\n")
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    fn overlaps(&self, other: &Rect) -> bool {
        self.x < other.x + other.width && other.x < self.x + self.width && self.y < other.y + other.height && other.y < self.y + self.height
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Move(f32, f32),
    Line(f32, f32),
    /// A quadratic curve: its control point, then where it ends.
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
}

pub type Path = Vec<Segment>;

pub struct RouteGeometry {
    pub path: Path,
    pub pill: Rect,
}

/// `FleetLinkBadge`: room for a link's access in words; `on_demand` only while it is in focus.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Badge {
    pub rect: Rect,
    pub side: f32,
    pub on_demand: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arrow {
    pub x: f32,
    pub y: f32,
    pub dir: f32,
}

pub struct LinkGeometry {
    pub path: Path,
    pub arrow: Arrow,
    /// A two-way link: the arrowhead into the machine it leaves, and its two halves.
    pub two_way: Option<(Arrow, Path, Path)>,
    pub badge: Option<Badge>,
}

/// `FleetStackLine`: one environment's links into the stack, or the client's routes.
pub struct StackLine {
    pub source_id: Option<String>,
    pub access: Option<String>,
    pub path: Path,
    pub arrow: Option<(f32, f32)>,
}

pub struct StackGeometry {
    pub rect: Rect,
    pub face: Rect,
    pub lines: Vec<StackLine>,
    pub tray: Option<Rect>,
    pub more: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Client,
    Environments,
    Targets,
}

pub struct Layout {
    pub nodes: HashMap<String, Rect>,
    pub stacks: HashMap<String, StackGeometry>,
    pub routes: HashMap<String, RouteGeometry>,
    pub links: HashMap<String, LinkGeometry>,
    /// Where an environment's links leave it and its link handle sits.
    pub handles: HashMap<String, (f32, f32)>,
    pub columns: Vec<(Column, f32)>,
    pub width: f32,
    pub height: f32,
}

const HEADER: f32 = 28.;
const CLIENT_HEIGHT: f32 = 44.;
const PILL_HEIGHT: f32 = 18.;
/// `FLEET_ROUTE_PITCH`.
pub const ROUTE_PITCH: f32 = 22.;
const PILL_OVERHANG: f32 = 9.;
const CARD_HEIGHT: f32 = 56.;
const CARD_TWO_LINES: f32 = 68.;
const CARD_NAME_LINE: usize = 13;
const ROUTE_ENTRY_PITCH: f32 = 4.;
const ROUTE_ENTRY_SPREAD: f32 = 10.;
const OFFER_HEIGHT: f32 = 44.;
const TARGET_HEIGHT: f32 = 44.;
const STACK_HEIGHT: f32 = 50.;
const STACK_PARTIAL: f32 = 20.;
const STACK_LIFT: f32 = 8.;

/// `FleetMetrics`: every horizontal measure the map can give up or take.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Metrics {
    app: f32,
    wire: f32,
    pill: f32,
    pill_gap: f32,
    card: f32,
    target: f32,
    link_run: f32,
    lane_first: f32,
    between_first: f32,
    between_last: f32,
}

const REGULAR: Metrics = Metrics {
    app: 136.,
    wire: 72.,
    pill: 82.,
    pill_gap: 20.,
    card: 164.,
    target: 188.,
    link_run: 92.,
    lane_first: 24.,
    between_first: 16.,
    between_last: 6.,
};
const COMPACT: Metrics = Metrics {
    app: 124.,
    wire: 28.,
    pill: 72.,
    pill_gap: 14.,
    card: 148.,
    target: 146.,
    link_run: 36.,
    lane_first: 18.,
    between_first: 14.,
    between_last: 4.,
};
const ROOMY: Metrics = Metrics {
    app: 148.,
    wire: 112.,
    pill: 88.,
    pill_gap: 26.,
    card: 180.,
    target: 220.,
    link_run: 132.,
    lane_first: 24.,
    between_first: 16.,
    between_last: 6.,
};

fn mix(from: Metrics, to: Metrics, t: f32) -> Metrics {
    let at = |a: f32, b: f32| (a + (b - a) * t).floor();
    Metrics {
        app: at(from.app, to.app),
        wire: at(from.wire, to.wire),
        pill: at(from.pill, to.pill),
        pill_gap: at(from.pill_gap, to.pill_gap),
        card: at(from.card, to.card),
        target: at(from.target, to.target),
        link_run: at(from.link_run, to.link_run),
        lane_first: at(from.lane_first, to.lane_first),
        between_first: at(from.between_first, to.between_first),
        between_last: at(from.between_last, to.between_last),
    }
}

const CHIP_WIDTH: f32 = 124.;
const CHIP_HEIGHT: f32 = 26.;
const CHIP_GAP: f32 = 6.;
const FRAME_PAD: f32 = 8.;
const TRAY_GAP: f32 = 4.;
const CHIP_MIN_WIDTH: f32 = 60.;
const GROUP_GAP: f32 = 28.;
const BAY_GAP: f32 = 12.;
const LANE_STEP: f32 = 14.;
const LANE_CLEARANCE: f32 = 10.;
const ARROW_LENGTH: f32 = 6.;
const LINK_RUN_MIN: f32 = 20.;
const ENTRY_PITCH: f32 = 14.;
const BETWEEN_STEP: f32 = 14.;
const LINK_PORT_FIRST: f32 = 10.;
const LINK_PORT_MARGIN: f32 = 4.;
const CORNER: f32 = 8.;
const BADGE_WIDTH: f32 = 120.;
const BADGE_HEIGHT: f32 = 20.;
const BADGE_OVERHANG: f32 = 5.;
const BADGE_GAP: f32 = 4.;

fn sign(value: f32) -> f32 {
    if value > 0. {
        1.
    } else if value < 0. {
        -1.
    } else {
        0.
    }
}

/// `elbowPath`: across, down a run at `via_x`, then across again, with rounded turns.
fn elbow_path(x0: f32, y0: f32, via_x: f32, x1: f32, y1: f32) -> Path {
    let dy = y1 - y0;
    if dy.abs() < 1. {
        return vec![Segment::Move(x0, y0), Segment::Line(x1, y0)];
    }
    let r = CORNER.min(dy.abs() / 2.).min((via_x - x0).abs()).min((x1 - via_x).abs());
    let (sy, in_x, out_x) = (sign(dy), sign(via_x - x0), sign(x1 - via_x));
    vec![
        Segment::Move(x0, y0),
        Segment::Line(via_x - in_x * r, y0),
        Segment::Quad(via_x, y0, via_x, y0 + sy * r),
        Segment::Line(via_x, y1 - sy * r),
        Segment::Quad(via_x, y1, via_x + out_x * r, y1),
        Segment::Line(x1, y1),
    ]
}

/// `elbowHalves`: `elbow_path` cut halfway along its vertical run.
fn elbow_halves(x0: f32, y0: f32, via_x: f32, x1: f32, y1: f32) -> (Path, Path) {
    let dy = y1 - y0;
    let mid = (y0 + y1) / 2.;
    let r = CORNER.min(dy.abs() / 2.).min((via_x - x0).abs()).min((x1 - via_x).abs());
    let (sy, in_x, out_x) = (sign(dy), sign(via_x - x0), sign(x1 - via_x));
    (
        vec![
            Segment::Move(x0, y0),
            Segment::Line(via_x - in_x * r, y0),
            Segment::Quad(via_x, y0, via_x, y0 + sy * r),
            Segment::Line(via_x, mid),
        ],
        vec![
            Segment::Move(via_x, mid),
            Segment::Line(via_x, y1 - sy * r),
            Segment::Quad(via_x, y1, via_x + out_x * r, y1),
            Segment::Line(x1, y1),
        ],
    )
}

/// `sCurve`: straight to `fan_x`, across any lanes so they only ever meet it square, then a curve.
fn s_curve(x0: f32, y0: f32, x1: f32, y1: f32, fan_x: f32) -> Path {
    let reach = (24f32.min((x1 - fan_x) * 0.6)).max((x1 - fan_x) / 2.);
    let mut path = vec![Segment::Move(x0, y0)];
    if fan_x > x0 {
        path.push(Segment::Line(fan_x, y0));
    }
    path.push(Segment::Cubic(fan_x + reach, y0, x1 - reach, y1, x1, y1));
    path
}

fn frame_columns(count: usize) -> usize {
    ((count as f32 / 2.2).sqrt().ceil() as usize).clamp(2, 4)
}

fn frame_cells(stack: &Stack) -> usize {
    stack.shown_ids.len() + usize::from(stack.member_ids.len() > stack.shown_ids.len())
}

fn tray_width(columns: usize) -> f32 {
    FRAME_PAD * 2. + columns as f32 * (CHIP_WIDTH + CHIP_GAP) - CHIP_GAP
}

fn tray_height(stack: &Stack, columns: usize) -> f32 {
    TRAY_GAP + FRAME_PAD * 2. + (frame_cells(stack).div_ceil(columns.max(1))) as f32 * (CHIP_HEIGHT + CHIP_GAP) - CHIP_GAP
}

/// `FleetTrayRoom`: what an open stack of link targets has to stay within.
#[derive(Clone, Copy)]
struct TrayRoom {
    width: f32,
    bay_x: Option<f32>,
}

fn closed_stacks(stacks: &[Stack]) -> Vec<Stack> {
    stacks.iter().map(|s| Stack { expanded: false, ..s.clone() }).collect()
}

#[derive(Clone)]
struct BayEntry {
    key: String,
    from: String,
}

#[derive(Clone)]
enum BayKind {
    Target(String),
    Stack(usize),
}

#[derive(Clone)]
struct BayItem {
    kind: BayKind,
    label: String,
    access: String,
    entries: Vec<BayEntry>,
}

#[derive(Clone)]
enum ColumnEntry {
    Host(String),
    Fold(usize),
}

impl ColumnEntry {
    fn id<'a>(&'a self, stacks: &'a [Stack]) -> &'a str {
        match self {
            ColumnEntry::Host(id) => id,
            ColumnEntry::Fold(index) => &stacks[*index].id,
        }
    }
}

struct Row {
    entries: Vec<ColumnEntry>,
    items: Vec<BayItem>,
}

struct Lane {
    id: String,
    from: f32,
    to: f32,
    branches: Vec<f32>,
    index: usize,
}

fn stack_line_key(stack_id: &str, source_id: &str) -> String {
    format!("{stack_id}<{source_id}")
}

/// `fleetFitPadding`.
fn padding(width: f32) -> f32 {
    if width < 720. { 16. } else { 28. }
}

const FIT_MAX_SCALE: f32 = 1.15;
const MIN_SCALE: f32 = 0.3;
const MAX_SCALE: f32 = 2.;
pub const CANVAS_MIN: f32 = 180.;
pub const CANVAS_MAX: f32 = 840.;

fn fit_scale(available: f32, extent: f32, padding: f32) -> f32 {
    ((available - padding * 2.) / extent.max(1.)).max(0.01)
}

/// `layoutFleetGraph`: gutters, wires and cards give way before the map shrinks, and grow on a
/// wide canvas, up to a point. The measures follow the map with every stack closed, so opening
/// one moves no column.
pub fn layout(graph: &Graph, stacks: &[Stack], canvas_width: Option<f32>) -> Layout {
    let any_open = stacks.iter().any(|s| s.expanded);
    let closed = if any_open { closed_stacks(stacks) } else { stacks.to_vec() };
    let canvas_width = canvas_width.map(|w| (w / 16.).floor() * 16.);
    let (metrics, layout) = fit_metrics(graph, &closed, canvas_width);
    if !any_open {
        return layout;
    }
    let bay_x = layout.columns.iter().find(|(c, _)| *c == Column::Targets).map(|(_, x)| *x);
    let Some(canvas_width) = canvas_width else {
        return layout_at(graph, stacks, metrics, TrayRoom { width: f32::INFINITY, bay_x });
    };
    // How much of the map the closed fit shows across: the room a tray has at that same scale.
    let room = canvas_width - padding(canvas_width) * 2.;
    let shown = room / FIT_MAX_SCALE.min(room / layout.width);
    layout_at(graph, stacks, metrics, TrayRoom { width: shown - bay_x.unwrap_or(0.), bay_x })
}

fn fit_metrics(graph: &Graph, stacks: &[Stack], canvas_width: Option<f32>) -> (Metrics, Layout) {
    let unbounded = TrayRoom { width: f32::INFINITY, bay_x: None };
    let regular = layout_at(graph, stacks, REGULAR, unbounded);
    let Some(canvas_width) = canvas_width else {
        return (REGULAR, regular);
    };
    let room = canvas_width - padding(canvas_width) * 2.;
    let narrow = room < regular.width;
    let wanted = if narrow { room } else { room / FIT_MAX_SCALE };
    if !narrow && wanted <= regular.width {
        return (REGULAR, regular);
    }
    let limit = if narrow { COMPACT } else { ROOMY };
    let end = layout_at(graph, stacks, limit, unbounded);
    if (narrow && end.width >= wanted) || (!narrow && end.width <= wanted) {
        return (limit, end);
    }
    let t = (wanted - regular.width) / (end.width - regular.width);
    let metrics = mix(REGULAR, limit, t);
    (metrics, layout_at(graph, stacks, metrics, unbounded))
}

/// `layoutFleetGraphAt`: links to machines seen only through a link run right of the
/// environments, links between environments left of them, each on its own lane.
fn layout_at(graph: &Graph, stacks: &[Stack], metrics: Metrics, room: TrayRoom) -> Layout {
    let mut nodes: HashMap<String, Rect> = HashMap::new();
    let mut stack_geometry: HashMap<String, StackGeometry> = HashMap::new();
    let mut routes: HashMap<String, RouteGeometry> = HashMap::new();
    let mut link_geometry: HashMap<String, LinkGeometry> = HashMap::new();
    let mut handles: HashMap<String, (f32, f32)> = HashMap::new();
    let links: Vec<&LinkEdge> = graph.links().collect();
    let by_id: HashMap<&str, &Node> = graph.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let folds: Vec<usize> = stacks.iter().enumerate().filter(|(_, s)| s.kind == StackKind::Environments).map(|(i, _)| i).collect();
    let folded: HashSet<&str> = folds.iter().flat_map(|i| stacks[*i].member_ids.iter().map(String::as_str)).collect();
    let hosts: Vec<&Node> = graph.nodes.iter().filter(|n| n.is_host() && !folded.contains(n.id.as_str())).collect();
    let host_index: HashMap<&str, usize> = hosts.iter().enumerate().map(|(i, h)| (h.id.as_str(), i)).collect();
    let index_of = |id: &str| host_index.get(id).copied().unwrap_or(0) as f32;
    let mut routes_of: HashMap<&str, Vec<&RouteEdge>> = HashMap::new();
    for route in graph.routes() {
        routes_of.entry(route.to.as_str()).or_default().push(route);
    }
    let access_rank = |access: &str| -(access_index(access) as i32);
    let label_of = |id: &str| by_id.get(id).map(|n| n.label.clone()).unwrap_or_default();

    let stacked: HashSet<&str> = stacks.iter().flat_map(|s| s.edge_ids.iter().map(String::as_str)).collect();
    let mut incoming_of: Vec<(String, Vec<&LinkEdge>)> = Vec::new();
    for link in &links {
        if !matches!(by_id.get(link.to.as_str()).map(|n| &n.kind), Some(NodeKind::Target { .. })) || stacked.contains(link.id.as_str()) {
            continue;
        }
        match incoming_of.iter_mut().find(|(id, _)| *id == link.to) {
            Some((_, list)) => list.push(link),
            None => incoming_of.push((link.to.clone(), vec![link])),
        }
    }
    let mut items: Vec<BayItem> = Vec::new();
    for (index, stack) in stacks.iter().enumerate() {
        if stack.kind != StackKind::Targets {
            continue;
        }
        items.push(BayItem {
            kind: BayKind::Stack(index),
            label: stack.first_label.clone(),
            access: stack.sources.first().map(|s| s.1.clone()).unwrap_or_default(),
            entries: stack
                .sources
                .iter()
                .map(|(source, _)| BayEntry {
                    key: stack_line_key(&stack.id, source),
                    from: source.clone(),
                })
                .collect(),
        });
    }
    for (target_id, mut incoming) in incoming_of {
        // Top to bottom in the order of the hosts, so the upper line is the upper host's.
        incoming.sort_by(|a, b| index_of(&a.from).total_cmp(&index_of(&b.from)));
        items.push(BayItem {
            kind: BayKind::Target(target_id.clone()),
            label: label_of(&target_id),
            access: incoming[0].access.clone(),
            entries: incoming.iter().map(|l| BayEntry { key: l.id.clone(), from: l.from.clone() }).collect(),
        });
    }
    let item_id = |item: &BayItem| match &item.kind {
        BayKind::Stack(index) => stacks[*index].id.clone(),
        BayKind::Target(id) => id.clone(),
    };
    let by_name = |left: &BayItem, right: &BayItem| label_order(&left.label, &right.label).then_with(|| item_id(left).cmp(&item_id(right)));
    let mut bay_of: HashMap<String, Vec<BayItem>> = HashMap::new();
    let mut single: Vec<BayItem> = items.iter().filter(|i| i.entries.len() == 1).cloned().collect();
    single.sort_by(|left, right| {
        let stack = |i: &BayItem| matches!(i.kind, BayKind::Stack(_)) as i32;
        (stack(right) - stack(left))
            .cmp(&0)
            .then((access_rank(&left.access) - access_rank(&right.access)).cmp(&0))
            .then_with(|| by_name(left, right))
    });
    for item in single {
        bay_of.entry(item.entries[0].from.clone()).or_default().push(item);
    }
    // Below the middle host of those linking to it: the shortest total reach, with ties going up.
    let mean_source = |item: &BayItem| item.entries.iter().map(|e| index_of(&e.from)).sum::<f32>() / item.entries.len() as f32;
    let mut shared_items: Vec<BayItem> = items.iter().filter(|i| i.entries.len() > 1).cloned().collect();
    shared_items.sort_by(|left, right| mean_source(left).total_cmp(&mean_source(right)).then_with(|| by_name(left, right)));
    let mut band_of: Vec<(String, Vec<BayItem>)> = Vec::new();
    for item in shared_items {
        let anchor = item.entries[(item.entries.len() - 1) / 2].from.clone();
        match band_of.iter_mut().find(|(a, _)| *a == anchor) {
            Some((_, band)) => band.push(item),
            None => band_of.push((anchor, vec![item])),
        }
    }

    // A machine with no links rides beside a shared row instead of pushing the hosts apart.
    let linked: HashSet<&str> = links.iter().flat_map(|l| [l.from.as_str(), l.to.as_str()]).collect();
    let mut rows: Vec<Row> = Vec::new();
    let mut shared: Option<usize> = None;
    for host in &hosts {
        let entry = ColumnEntry::Host(host.id.clone());
        if let Some(index) = shared
            && !linked.contains(host.id.as_str())
        {
            rows[index].entries.push(entry);
            continue;
        }
        rows.push(Row {
            entries: vec![entry],
            items: bay_of.get(&host.id).cloned().unwrap_or_default(),
        });
        shared = band_of.iter().find(|(a, _)| *a == host.id).map(|(_, band)| {
            rows.push(Row { entries: Vec::new(), items: band.clone() });
            rows.len() - 1
        });
    }
    for index in &folds {
        let entry = ColumnEntry::Fold(*index);
        match shared {
            Some(row) => rows[row].entries.push(entry),
            None => rows.push(Row { entries: vec![entry], items: Vec::new() }),
        }
    }

    // Links between environments: shorter ones take the lanes nearer the cards, and two share a
    // lane when no host lies between both pairs, so a chain of links reads as one line.
    let reach = |l: &LinkEdge| (index_of(&l.to) - index_of(&l.from)).abs();
    let low = |l: &LinkEdge| index_of(&l.from).min(index_of(&l.to));
    let high = |l: &LinkEdge| index_of(&l.from).max(index_of(&l.to));
    let pairs = two_way_links(graph);
    let two_way = |l: &LinkEdge| pairs.contains_key(&l.id);
    let mut between: Vec<&LinkEdge> = links
        .iter()
        .copied()
        .filter(|l| host_index.contains_key(l.from.as_str()) && host_index.contains_key(l.to.as_str()) && drawn_link_id(&pairs, &l.id) == l.id)
        .collect();
    between.sort_by(|a, b| reach(a).total_cmp(&reach(b)).then_with(|| a.id.cmp(&b.id)));
    let mut between_lanes: Vec<Vec<&LinkEdge>> = Vec::new();
    let mut between_lane: HashMap<&str, usize> = HashMap::new();
    for link in &between {
        let mut index = 0;
        while between_lanes
            .get(index)
            .is_some_and(|lane| lane.iter().any(|other| low(other).max(low(link)) < high(other).min(high(link))))
        {
            index += 1;
        }
        between_lane.insert(link.id.as_str(), index);
        if between_lanes.len() <= index {
            between_lanes.push(Vec::new());
        }
        between_lanes[index].push(link);
    }
    // Such a link meets a card's left edge above its routes when the other machine is above,
    // below them when it is below. Each arrowhead has its own port.
    let mut leaves: HashSet<String> = HashSet::new();
    let mut arrivals_of: HashMap<String, Vec<&LinkEdge>> = HashMap::new();
    for link in &between {
        let down = sign(index_of(&link.to) - index_of(&link.from));
        if two_way(link) {
            arrivals_of.entry(format!("{}:{}", link.from, down)).or_default().push(link);
        } else {
            leaves.insert(format!("{}:{}", link.from, down));
        }
        arrivals_of.entry(format!("{}:{}", link.to, -down)).or_default().push(link);
    }
    for ports in arrivals_of.values_mut() {
        ports.sort_by(|a, b| between_lane[b.id.as_str()].cmp(&between_lane[a.id.as_str()]));
    }
    let routes_into = |id: &str| routes_of.get(id).map_or(0, Vec::len);
    // A card's size follows its name alone, measured in characters against the narrowest card.
    let card_height = |host: &Node| {
        if matches!(host.kind, NodeKind::Connect { .. }) {
            OFFER_HEIGHT
        } else if host.label.chars().count() > CARD_NAME_LINE {
            CARD_TWO_LINES
        } else {
            CARD_HEIGHT
        }
    };
    let route_entry_pitch = |id: &str| {
        let n = routes_into(id);
        if n < 2 { 0. } else { ROUTE_ENTRY_PITCH.min(ROUTE_ENTRY_SPREAD / (n - 1) as f32) }
    };
    let routes_extent = |id: &str| (routes_into(id).max(1) - 1) as f32 * route_entry_pitch(id) * 0.5;
    let link_port_pitch = |host: &Node, side: f32| {
        let key = format!("{}:{}", host.id, side);
        let ports = usize::from(leaves.contains(&key)) + arrivals_of.get(&key).map_or(0, Vec::len);
        let room = card_height(host) / 2. - LINK_PORT_MARGIN - routes_extent(&host.id) - LINK_PORT_FIRST;
        if ports < 2 { 0. } else { LANE_PITCH.min(room / (ports - 1) as f32) }
    };
    let pills_height = |id: &str| (routes_into(id).max(1) - 1) as f32 * ROUTE_PITCH + PILL_HEIGHT;
    let fold_face = (metrics.card - STACK_LIFT, STACK_HEIGHT);
    let closed_width = metrics.target + STACK_LIFT;
    let tray_shape = |stack: &Stack| -> (usize, f32) {
        if stack.kind == StackKind::Environments {
            return (1, metrics.card);
        }
        let wanted = frame_columns(frame_cells(stack));
        let fitting = ((room.width - FRAME_PAD * 2. + CHIP_GAP) / (CHIP_WIDTH + CHIP_GAP)).floor();
        if fitting >= 2. {
            let columns = wanted.min(fitting as usize);
            return (columns, closed_width.max(tray_width(columns)));
        }
        let width = closed_width.max(room.width.min(tray_width(2)));
        (if (width - FRAME_PAD * 2. - CHIP_GAP) / 2. < CHIP_MIN_WIDTH { 1 } else { 2 }, width)
    };
    let entry_height = |entry: &ColumnEntry, open: bool| match entry {
        ColumnEntry::Host(id) => card_height(by_id[id.as_str()]).max(pills_height(id) - PILL_OVERHANG * 2.),
        ColumnEntry::Fold(index) => {
            let stack = &stacks[*index];
            STACK_HEIGHT
                + STACK_LIFT
                + if open && stack.expanded { tray_height(stack, tray_shape(stack).0) } else { 0. }
        }
    };
    let face_height = |item: &BayItem, least: f32| least.max(20. + (item.entries.len() as f32 - 1.) * ENTRY_PITCH);
    let item_size = |item: &BayItem, open: bool| -> (f32, f32) {
        match &item.kind {
            BayKind::Target(_) => (metrics.target, face_height(item, TARGET_HEIGHT)),
            BayKind::Stack(index) => {
                let stack = &stacks[*index];
                let closed = (
                    closed_width,
                    face_height(item, STACK_HEIGHT + if stack_partial(stack) { STACK_PARTIAL } else { 0. }) + STACK_LIFT,
                );
                if !open || !stack.expanded {
                    return closed;
                }
                let (columns, width) = tray_shape(stack);
                (width, closed.1 + tray_height(stack, columns))
            }
        }
    };
    let fill_tray = |nodes: &mut HashMap<String, Rect>, stack: &Stack, face: Rect| -> Option<Rect> {
        let (columns, width) = tray_shape(stack);
        let chip_width = (width - FRAME_PAD * 2. - (columns as f32 - 1.) * CHIP_GAP) / columns as f32;
        let cell = |index: usize| Rect {
            x: face.x + FRAME_PAD + (index % columns) as f32 * (chip_width + CHIP_GAP),
            y: face.y + face.height + TRAY_GAP + FRAME_PAD + (index / columns) as f32 * (CHIP_HEIGHT + CHIP_GAP),
            width: chip_width,
            height: CHIP_HEIGHT,
        };
        for (index, member) in stack.shown_ids.iter().enumerate() {
            nodes.insert(member.clone(), cell(index));
        }
        (stack.member_ids.len() > stack.shown_ids.len()).then(|| cell(stack.shown_ids.len()))
    };
    let open_rects = |stack: &Stack, face: Rect| -> (Rect, Rect) {
        let (columns, width) = tray_shape(stack);
        let height = tray_height(stack, columns);
        (
            Rect { x: face.x, y: face.y, width, height: face.height + height },
            Rect { x: face.x, y: face.y + face.height + TRAY_GAP, width, height: height - TRAY_GAP },
        )
    };

    let pill_x = metrics.app + metrics.wire;
    let card_x = pill_x
        + metrics.pill
        + metrics.pill_gap
        + if between_lanes.is_empty() {
            0.
        } else {
            metrics.between_last + (between_lanes.len() as f32 - 1.) * BETWEEN_STEP + metrics.between_first
        };
    let card_right = card_x + metrics.card;

    // Rows are spaced as if every stack were closed, so an open one grows down from its card.
    struct Placed {
        item: BayItem,
        y: f32,
        size: (f32, f32),
        closed_height: f32,
    }
    let mut placed: Vec<Placed> = Vec::new();
    let mut column: Vec<(ColumnEntry, f32)> = Vec::new();
    let mut rest_centers: Vec<f32> = Vec::new();
    let mut anchors: HashMap<String, f32> = HashMap::new();
    let mut y = HEADER;
    let mut card_floor = f32::NEG_INFINITY;
    let mut bay_floor = f32::NEG_INFINITY;
    for row in &rows {
        let heights: Vec<f32> = row.entries.iter().map(|e| entry_height(e, false)).collect();
        let cards_height = heights.iter().map(|h| h + GROUP_GAP).sum::<f32>() - GROUP_GAP;
        let sizes: Vec<(f32, f32)> = row.items.iter().map(|i| item_size(i, false)).collect();
        let bay_height = sizes.iter().map(|s| s.1 + BAY_GAP).sum::<f32>() - BAY_GAP;
        let row_height = cards_height.max(bay_height);
        let mut rest_y = y + (row_height - cards_height) / 2.;
        for (index, entry) in row.entries.iter().enumerate() {
            let rest = heights[index];
            let card_y = rest_y.max(card_floor);
            match entry {
                ColumnEntry::Host(id) => {
                    let host = by_id[id.as_str()];
                    let anchor = card_y + rest / 2.;
                    let own = card_height(host);
                    nodes.insert(id.clone(), Rect { x: card_x, y: anchor - own / 2., width: metrics.card, height: own });
                    anchors.insert(id.clone(), anchor);
                    if matches!(host.kind, NodeKind::Environment(_)) {
                        handles.insert(id.clone(), (card_right, anchor));
                    }
                    column.push((entry.clone(), anchor));
                    rest_centers.push(rest_y + rest / 2.);
                }
                ColumnEntry::Fold(stack_index) => {
                    let stack = &stacks[*stack_index];
                    let face = Rect { x: card_x, y: card_y + STACK_LIFT, width: fold_face.0, height: fold_face.1 };
                    let (rect, tray) = if stack.expanded {
                        let (rect, tray) = open_rects(stack, face);
                        (rect, Some(tray))
                    } else {
                        (Rect { x: card_x, y: card_y, width: metrics.card, height: rest }, None)
                    };
                    let more = if stack.expanded { fill_tray(&mut nodes, stack, face) } else { None };
                    stack_geometry.insert(stack.id.clone(), StackGeometry { rect, face, lines: Vec::new(), tray, more });
                    column.push((entry.clone(), face.y + face.height / 2.));
                    rest_centers.push(rest_y + STACK_LIFT + face.height / 2.);
                }
            }
            card_floor = card_y + entry_height(entry, true) + GROUP_GAP;
            rest_y += rest + GROUP_GAP;
        }
        let mut rest_item_y = y + (row_height - bay_height) / 2.;
        for (index, item) in row.items.iter().enumerate() {
            let item_y = rest_item_y.max(bay_floor);
            let size = item_size(item, true);
            placed.push(Placed { item: item.clone(), y: item_y, size, closed_height: sizes[index].1 });
            bay_floor = item_y + size.1 + BAY_GAP;
            rest_item_y += sizes[index].1 + BAY_GAP;
        }
        y += row_height + GROUP_GAP;
    }
    let mut height = (HEADER + CLIENT_HEIGHT).max(y - GROUP_GAP).max(card_floor - GROUP_GAP).max(bay_floor - BAY_GAP);
    let center_of = |id: &str| anchors.get(id).copied().unwrap_or(0.);
    let face_of = |item: &BayItem, item_y: f32, closed_height: f32| match item.kind {
        BayKind::Target(_) => (item_y, closed_height),
        BayKind::Stack(_) => (item_y + STACK_LIFT, closed_height - STACK_LIFT),
    };
    let mut entry_y: HashMap<String, f32> = HashMap::new();
    for p in &placed {
        let (top, face_h) = face_of(&p.item, p.y, p.closed_height);
        let n = p.item.entries.len() as f32;
        for (index, entry) in p.item.entries.iter().enumerate() {
            entry_y.insert(entry.key.clone(), top + face_h / 2. + (index as f32 - (n - 1.) / 2.) * ENTRY_PITCH);
        }
    }
    let port_y = |link: &LinkEdge, host_id: &str| {
        let other = if link.from == host_id { &link.to } else { &link.from };
        let side = sign(index_of(other) - index_of(host_id));
        let key = format!("{host_id}:{side}");
        let port = if link.from == host_id && !two_way(link) {
            0.
        } else {
            usize::from(leaves.contains(&key)) as f32
                + arrivals_of.get(&key).and_then(|list| list.iter().position(|l| l.id == link.id)).unwrap_or(0) as f32
        };
        center_of(host_id) + side * (routes_extent(host_id) + LINK_PORT_FIRST + port * link_port_pitch(by_id[host_id], side))
    };

    // One lane per host for each shared row it reaches.
    let mut trunk_of: HashMap<String, usize> = HashMap::new();
    let mut lanes: Vec<Lane> = Vec::new();
    for (anchor, band) in &band_of {
        let mut by_host: Vec<(String, Vec<&BayEntry>)> = Vec::new();
        for item in band {
            for entry in &item.entries {
                match by_host.iter_mut().find(|(h, _)| *h == entry.from) {
                    Some((_, list)) => list.push(entry),
                    None => by_host.push((entry.from.clone(), vec![entry])),
                }
            }
        }
        for (host_id, mine) in by_host {
            let from = center_of(&host_id);
            let branches: Vec<f32> = mine.iter().map(|e| entry_y[&e.key]).collect();
            let to = branches.iter().copied().fold(branches[0], |far, at| if (at - from).abs() > (far - from).abs() { at } else { far });
            for entry in &mine {
                trunk_of.insert(entry.key.clone(), lanes.len());
            }
            lanes.push(Lane { id: format!("{host_id}>{anchor}"), from, to, branches, index: 0 });
        }
    }
    let span = |lane: &Lane| (lane.to - lane.from).abs();
    let passes = |lane: &Lane, at: f32| at > lane.from.min(lane.to) && at < lane.from.max(lane.to);
    let crossings = |inner: &Lane, outer: &Lane| {
        inner.branches.iter().filter(|at| passes(outer, **at)).count() as i32 + i32::from(passes(inner, outer.from))
    };
    let mut order: Vec<usize> = (0..lanes.len()).collect();
    order.sort_by(|a, b| lanes[*a].id.cmp(&lanes[*b].id));
    order.sort_by(|a, b| {
        let (l, r) = (&lanes[*a], &lanes[*b]);
        (crossings(l, r) - crossings(r, l)).cmp(&0).then(span(l).total_cmp(&span(r)))
    });
    let mut taken: Vec<Vec<usize>> = Vec::new();
    for lane_index in order {
        let lane = &lanes[lane_index];
        let top = lane.from.min(lane.to) - LANE_CLEARANCE;
        let bottom = lane.from.max(lane.to) + LANE_CLEARANCE;
        let mut index = 0;
        while taken.get(index).is_some_and(|row| {
            row.iter().any(|other| {
                let other = &lanes[*other];
                other.from.min(other.to) < bottom && top < other.from.max(other.to)
            })
        }) {
            index += 1;
        }
        lanes[lane_index].index = index;
        if taken.len() <= index {
            taken.push(Vec::new());
        }
        taken[index].push(lane_index);
    }
    let lane_x = |lane: &Lane| card_right + metrics.lane_first + lane.index as f32 * LANE_STEP;
    let fan_x = if taken.is_empty() { card_right } else { card_right + metrics.lane_first + taken.len() as f32 * LANE_STEP };
    let bay_x = match room.bay_x {
        None => fan_x + metrics.link_run,
        Some(stood) => stood.max(fan_x + metrics.link_run.min(LINK_RUN_MIN)),
    };
    let end_x = bay_x - ARROW_LENGTH;
    let line_into = |entry: &BayEntry| -> (Path, (f32, f32)) {
        let target_y = entry_y[&entry.key];
        let path = match trunk_of.get(&entry.key) {
            None => s_curve(card_right, center_of(&entry.from), end_x, target_y, fan_x),
            Some(lane) => elbow_path(card_right, lanes[*lane].from, lane_x(&lanes[*lane]), end_x, target_y),
        };
        (path, (bay_x, target_y))
    };

    let mut width = fan_x;
    for p in &placed {
        width = width.max(bay_x + p.size.0);
        match &p.item.kind {
            BayKind::Target(target_id) => {
                nodes.insert(target_id.clone(), Rect { x: bay_x, y: p.y, width: p.size.0, height: p.size.1 });
                for entry in &p.item.entries {
                    let (path, (x, y)) = line_into(entry);
                    link_geometry.insert(entry.key.clone(), LinkGeometry { path, arrow: Arrow { x, y, dir: 1. }, two_way: None, badge: None });
                }
            }
            BayKind::Stack(index) => {
                let stack = &stacks[*index];
                let (top, face_h) = face_of(&p.item, p.y, p.closed_height);
                let face = Rect { x: bay_x, y: top, width: metrics.target, height: face_h };
                let (rect, tray) = if stack.expanded {
                    let (rect, tray) = open_rects(stack, face);
                    (rect, Some(tray))
                } else {
                    (Rect { x: bay_x, y: p.y, width: p.size.0, height: p.size.1 }, None)
                };
                let lines = p
                    .item
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(i, entry)| {
                        let (path, arrow) = line_into(entry);
                        StackLine {
                            source_id: Some(entry.from.clone()),
                            access: stack.sources.get(i).map(|s| s.1.clone()),
                            path,
                            arrow: Some(arrow),
                        }
                    })
                    .collect();
                let more = if stack.expanded { fill_tray(&mut nodes, stack, face) } else { None };
                stack_geometry.insert(stack.id.clone(), StackGeometry { rect, face, lines, tray, more });
            }
        }
    }

    let client_center = match (rest_centers.first(), rest_centers.last()) {
        (Some(first), Some(last)) => (first + last) / 2.,
        _ => HEADER + CLIENT_HEIGHT / 2.,
    };
    nodes.insert(
        CLIENT_NODE_ID.into(),
        Rect { x: 0., y: client_center - CLIENT_HEIGHT / 2., width: metrics.app, height: CLIENT_HEIGHT },
    );

    // Wires leave the client a little apart, in the order they arrive, so they never cross. A
    // folded group of environments gets one wire, whatever its machines' routes are.
    struct Wire<'a> {
        entry: &'a ColumnEntry,
        edge: Option<&'a RouteEdge>,
        port_y: f32,
        entry_y: f32,
    }
    let mut wires: Vec<Wire> = Vec::new();
    for (entry, center) in &column {
        match entry {
            ColumnEntry::Fold(_) => wires.push(Wire { entry, edge: None, port_y: *center, entry_y: *center }),
            ColumnEntry::Host(id) => {
                let host_routes = routes_of.get(id.as_str()).cloned().unwrap_or_default();
                let n = host_routes.len() as f32;
                for (index, edge) in host_routes.into_iter().enumerate() {
                    let offset = index as f32 - (n - 1.) / 2.;
                    wires.push(Wire {
                        entry,
                        edge: Some(edge),
                        port_y: center + offset * ROUTE_PITCH,
                        entry_y: center + offset * route_entry_pitch(id),
                    });
                }
            }
        }
    }
    let pill_right = pill_x + metrics.pill;
    let close_x = pill_right + metrics.pill_gap;
    let mut pill_columns: Vec<Rect> = Vec::new();
    let fan = (CLIENT_HEIGHT - 20.).min((wires.len().max(1) - 1) as f32 * 4.);
    let count = wires.len();
    for (index, wire) in wires.iter().enumerate() {
        let start_y = client_center + if count < 2 { 0. } else { (index as f32 / (count - 1) as f32 - 0.5) * fan };
        let mut path = s_curve(metrics.app, start_y, pill_x, wire.port_y, metrics.app);
        if wire.entry_y != wire.port_y {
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
        match wire.edge {
            None => {
                if let Some(geometry) = stack_geometry.get_mut(wire.entry.id(stacks)) {
                    geometry.lines = vec![StackLine { source_id: None, access: None, path, arrow: None }];
                }
            }
            Some(edge) => {
                let pill = Rect { x: pill_x, y: wire.port_y - PILL_HEIGHT / 2., width: metrics.pill, height: PILL_HEIGHT };
                routes.insert(edge.id.clone(), RouteGeometry { path, pill });
                pill_columns.push(pill);
                height = height.max(pill.y + pill.height);
            }
        }
    }

    // A link between environments names its access on its own lane, in a gap between two cards.
    // Where no place is clear of every lane and every other name, it shows only while in focus.
    struct Run<'a> {
        link: &'a LinkEdge,
        x: f32,
        from: f32,
        to: f32,
    }
    let runs: Vec<Run> = between
        .iter()
        .map(|link| Run {
            link,
            x: card_x - metrics.between_first - between_lane[link.id.as_str()] as f32 * BETWEEN_STEP,
            from: port_y(link, &link.from),
            to: port_y(link, &link.to),
        })
        .collect();
    let mut badges: Vec<Badge> = Vec::new();
    for (run_index, run) in runs.iter().enumerate() {
        let link = run.link;
        let x = run.x;
        let down = index_of(&link.to) > index_of(&link.from);
        let mut gaps: Vec<f32> = Vec::new();
        let (lo, hi) = (low(link) as usize, high(link) as usize);
        for index in lo..hi {
            let above = nodes[&hosts[index].id];
            let below = nodes[&hosts[index + 1].id];
            gaps.push(above.y + above.height + GROUP_GAP / 2.);
            gaps.push(below.y - GROUP_GAP / 2.);
        }
        if !down {
            gaps.reverse();
        }
        let place = |at: f32, side: f32| Badge {
            rect: Rect {
                x: if side == 1. { x - BADGE_OVERHANG } else { x + BADGE_OVERHANG - BADGE_WIDTH },
                y: at - BADGE_HEIGHT / 2.,
                width: BADGE_WIDTH,
                height: BADGE_HEIGHT,
            },
            side,
            on_demand: false,
        };
        let clear_of_lanes = |badge: &Badge| {
            !runs.iter().enumerate().any(|(other_index, other)| {
                other_index != run_index
                    && other.x > badge.rect.x
                    && other.x < badge.rect.x + badge.rect.width
                    && other.from.min(other.to) < badge.rect.y + badge.rect.height
                    && other.from.max(other.to) > badge.rect.y
            })
        };
        let clear_of_names = |badge: &Badge| {
            !badges.iter().any(|other| {
                other.rect.x < badge.rect.x + badge.rect.width + BADGE_GAP
                    && badge.rect.x < other.rect.x + other.rect.width + BADGE_GAP
                    && other.rect.y < badge.rect.y + badge.rect.height + BADGE_GAP
                    && badge.rect.y < other.rect.y + other.rect.height + BADGE_GAP
            })
        };
        let clear_of_routes = |badge: &Badge| !pill_columns.iter().any(|pill| pill.overlaps(&badge.rect));
        let options: Vec<Badge> = gaps.iter().flat_map(|at| [place(*at, 1.), place(*at, -1.)]).collect();
        let clear = options.iter().copied().find(|o| clear_of_names(o) && clear_of_lanes(o) && clear_of_routes(o));
        if let Some(badge) = clear {
            badges.push(badge);
        }
        let start_x = if two_way(link) { card_x - ARROW_LENGTH } else { card_x };
        let (back, forward) = elbow_halves(start_x, run.from, x, card_x - ARROW_LENGTH, run.to);
        link_geometry.insert(
            link.id.clone(),
            LinkGeometry {
                path: elbow_path(start_x, run.from, x, card_x - ARROW_LENGTH, run.to),
                arrow: Arrow { x: card_x, y: run.to, dir: 1. },
                two_way: two_way(link).then_some((Arrow { x: card_x, y: run.from, dir: 1. }, forward, back)),
                badge: clear.or_else(|| options.first().map(|o| Badge { on_demand: true, ..*o })),
            },
        );
    }

    let mut columns = vec![(Column::Client, 0.)];
    if !column.is_empty() {
        columns.push((Column::Environments, card_x));
    }
    if !placed.is_empty() {
        columns.push((Column::Targets, bay_x));
    }
    Layout {
        nodes,
        stacks: stack_geometry,
        routes,
        links: link_geometry,
        handles,
        columns,
        width,
        height,
    }
}

/// `fleetFocusRects`: what the arrow keys move between.
pub fn focus_rects(layout: &Layout) -> HashMap<String, Rect> {
    let mut rects = layout.nodes.clone();
    for (id, geometry) in &layout.stacks {
        rects.insert(id.clone(), geometry.face);
        if let Some(more) = geometry.more {
            rects.insert(more_node_id(id), more);
        }
    }
    rects
}

/// `fleetNodesInBox`: the machines drawn on their own that a selection box touches.
pub fn nodes_in_box(layout: &Layout, area: Rect) -> Vec<String> {
    let mut inside: Vec<String> = layout
        .nodes
        .iter()
        .filter(|(id, rect)| id.as_str() != CLIENT_NODE_ID && rect.overlaps(&area))
        .map(|(id, _)| id.clone())
        .collect();
    inside.sort();
    inside
}

/// `FleetLinkAction`: what pressing or dropping an environment's link handle starts.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkAction {
    /// The batch flow on these machines (by `EnvId`), which says itself what it can link.
    Batch { source: EnvId, machines: Vec<EnvId> },
    /// None of the dropped-on machines can be linked from here in one go.
    CodeOnly { source_id: String, source: EnvId, machine_ids: Vec<String> },
    /// The single link flow; no offer when no machine was named.
    Single { source: EnvId, offer: Option<LinkOffer> },
}

/// `fleetLinkAction`: a drop on a stack links its machines; on a selected machine, or a press
/// with others selected, links the selection; anything else is one link.
pub fn link_action(graph: &Graph, stacks: &[Stack], selected: &HashSet<String>, source_id: &str, target_id: Option<&str>) -> Option<LinkAction> {
    let source = graph.node(source_id)?;
    let source_env = source.as_environment().filter(|n| n.linking == Linking::Ready)?;
    let env_of = |node: &Node| -> Option<EnvId> {
        match &node.kind {
            NodeKind::Client => None,
            NodeKind::Environment(n) => Some(n.env.clone()),
            NodeKind::Connect { env, .. } => Some(env.clone()),
            NodeKind::Target { environment_id, .. } => Some(EnvId::new(environment_id)),
        }
    };
    let batch = |picked: &mut dyn Iterator<Item = &String>| -> Option<LinkAction> {
        let mut machines: Vec<EnvId> = Vec::new();
        let mut machine_ids: Vec<String> = Vec::new();
        let mut known = false;
        for id in picked {
            let Some(node) = graph.node(id) else { continue };
            if node.id == source.id {
                continue;
            }
            let Some(env) = env_of(node) else { continue };
            if !machines.contains(&env) {
                machine_ids.push(node.id.clone());
                machines.push(env);
            }
            known |= !matches!(node.kind, NodeKind::Target { .. });
        }
        if machines.is_empty() {
            return None;
        }
        if known {
            return Some(LinkAction::Batch { source: source_env.env.clone(), machines });
        }
        if machine_ids.len() > 1 {
            return Some(LinkAction::CodeOnly { source_id: source.id.clone(), source: source_env.env.clone(), machine_ids });
        }
        // One such machine is the single flow's, which asks for its code.
        match link_offer(graph, source_id, &machine_ids[0]) {
            offer @ LinkOffer::Link { .. } => Some(LinkAction::Single { source: source_env.env.clone(), offer: Some(offer) }),
            LinkOffer::Unavailable(_) => None,
        }
    };
    if let Some(stack) = target_id.and_then(|id| stacks.iter().find(|s| s.id == id)) {
        return batch(&mut stack.member_ids.iter());
    }
    if target_id.is_none_or(|id| selected.contains(id)) {
        let mut picked: Vec<&String> = selected.iter().collect();
        picked.sort();
        if let Some(action) = batch(&mut picked.into_iter()) {
            return Some(action);
        }
    }
    let Some(target_id) = target_id else {
        return Some(LinkAction::Single { source: source_env.env.clone(), offer: None });
    };
    match link_offer(graph, source_id, target_id) {
        offer @ LinkOffer::Link { .. } => Some(LinkAction::Single { source: source_env.env.clone(), offer: Some(offer) }),
        LinkOffer::Unavailable(_) => None,
    }
}

/// `fleetSearch`: machines whose name holds the query, drawn or folded, in name order.
pub fn search(graph: &Graph, query: &str) -> Vec<String> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<&Node> = graph
        .nodes
        .iter()
        .filter(|n| !matches!(n.kind, NodeKind::Client) && n.label.to_lowercase().contains(&needle))
        .collect();
    found.sort_by(|a, b| label_order(&a.label, &b.label));
    found.into_iter().map(|n| n.id.clone()).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

/// `nextFleetNode`: the nearest item that way; sideways distance counts double.
pub fn next_node(rects: &HashMap<String, Rect>, from_id: &str, direction: Direction) -> Option<String> {
    let from = rects.get(from_id)?;
    let horizontal = matches!(direction, Direction::Left | Direction::Right);
    let sign = if matches!(direction, Direction::Left | Direction::Up) { -1. } else { 1. };
    let center = |r: &Rect| (r.x + r.width / 2., r.y + r.height / 2.);
    let origin = center(from);
    let mut best: Option<(String, f32)> = None;
    let mut ids: Vec<&String> = rects.keys().collect();
    ids.sort();
    for id in ids {
        if id == from_id {
            continue;
        }
        let point = center(&rects[id]);
        let along = sign * if horizontal { point.0 - origin.0 } else { point.1 - origin.1 };
        let across = if horizontal { point.1 - origin.1 } else { point.0 - origin.0 }.abs();
        if along < 1. {
            continue;
        }
        let score = along + across * 2.;
        if best.as_ref().is_none_or(|(_, s)| score < *s) {
            best = Some((id.clone(), score));
        }
    }
    best.map(|(id, _)| id)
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
    let scale = FIT_MAX_SCALE.min(fit_scale(width, layout.width, pad)).min(fit_scale(height, layout.height, pad));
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
    (layout.height * scale + pad * 2.).ceil().clamp(CANVAS_MIN, CANVAS_MAX)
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

/// `anchorFleetView`: after a stack opens or closes, its card stays where it was on screen and
/// the scale holds; only a stack wider than the canvas shrinks the view, to its width.
pub fn anchor_view(from: View, from_face: Rect, stack_rect: Rect, stack_face: Rect, canvas_width: f32) -> View {
    let pad = padding(canvas_width);
    let top = from_face.y * from.scale + from.y;
    let scale = from.scale.min(fit_scale(canvas_width, stack_rect.width, pad));
    if scale < from.scale {
        View { scale, x: pad - stack_face.x * scale, y: top - stack_face.y * scale }
    } else {
        View {
            scale,
            x: from.x + (from_face.x - stack_face.x) * scale,
            y: from.y + (from_face.y - stack_face.y) * scale,
        }
    }
}

#[cfg(test)]
mod tests;
