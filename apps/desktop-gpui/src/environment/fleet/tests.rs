//! `environmentsMap.logic.test.ts`.

use super::*;
use crate::environment::cloud::Availability;
use serde_json::json;

fn now() -> i64 {
    chrono::DateTime::parse_from_rfc3339("2026-11-19T12:00:00Z").unwrap().timestamp_millis()
}

fn node(name: &str) -> String {
    environment_node_id(name)
}

fn link(target: &str) -> Value {
    json!({"environmentId": target, "label": target, "urls": [format!("https://{target}.example.ts.net")],
        "access": "approval-required", "linkedAt": "2026-11-01T00:00:00Z", "expiresAt": "2027-01-01T00:00:00Z",
        "lastReachedAt": null, "lastError": null, "status": "reachable"})
}

fn link_with(target: &str, key: &str, value: &str) -> Value {
    let mut link = link(target);
    link[key] = json!(value);
    link
}

fn full(target: &str) -> Value {
    link_with(target, "access", "full-access")
}

fn vms(count: usize, prefix: &str, access: &str) -> Vec<Value> {
    (1..=count).map(|i| link_with(&format!("{prefix}-{i}"), "access", access)).collect()
}

fn environment(name: &str, outgoing: Outgoing) -> EnvironmentInput {
    EnvironmentInput {
        env: EnvId::new(name),
        environment_id: name.into(),
        label: name.into(),
        machine: "server",
        phase: Phase::Connected,
        enabled: true,
        routes: vec![RouteInput { id: "tailnet".into(), label: "Tailnet".into() }],
        active_route: Some("tailnet".into()),
        refused: Vec::new(),
        outgoing,
        offers_links: true,
        can_write_access: true,
        has_link_address: true,
    }
}

fn loaded(name: &str, links: Vec<Value>) -> EnvironmentInput {
    environment(name, Outgoing::Loaded(links))
}

fn offline(name: &str) -> EnvironmentInput {
    EnvironmentInput { phase: Phase::Error, ..environment(name, Outgoing::Unknown) }
}

fn connect(name: &str) -> ConnectInput {
    ConnectInput { env: EnvId::new(name), label: name.into(), machine: "server", availability: Availability::Online }
}

fn build(environments: Vec<EnvironmentInput>, connect: Vec<ConnectInput>) -> Graph {
    build_graph("This browser", &environments, &connect, now())
}

fn route_states(graph: &Graph, name: &str) -> Vec<(String, RouteState)> {
    graph.routes().filter(|r| r.to == node(name)).map(|r| (r.route_id.clone(), r.state)).collect()
}

fn kinds(graph: &Graph) -> Vec<String> {
    graph
        .nodes
        .iter()
        .map(|n| {
            let kind = match n.kind {
                NodeKind::Client => "client",
                NodeKind::Environment(_) => "environment",
                NodeKind::Connect { .. } => "connect",
                NodeKind::Target { .. } => "target",
            };
            format!("{kind}:{}", n.label)
        })
        .collect()
}

/// Six environments in every state, 45 link targets, 40 of them under one host.
fn large_setup() -> Graph {
    let mut nucbox_links = vms(40, "fs", "full-access");
    nucbox_links.push(link("ci"));
    nucbox_links.push(link_with("cups", "access", "auto"));
    let mut nucbox = loaded("nucbox", nucbox_links);
    nucbox.routes = ["tailnet", "lan", "relay"].iter().map(|id| RouteInput { id: (*id).into(), label: (*id).into() }).collect();
    build(
        vec![
            nucbox,
            loaded("cups", vec![link("nucbox"), link_with("staging", "access", "read-only"), link("ci")]),
            offline("mbp"),
            offline("win"),
            loaded(
                "vps",
                vec![
                    link("db-1"),
                    link("db-2"),
                    link("db-3"),
                    link_with("ci", "access", "read-only"),
                    link_with("staging", "access", "auto"),
                    full("cups"),
                ],
            ),
            EnvironmentInput { enabled: false, phase: Phase::Available, ..environment("old", Outgoing::Unknown) },
        ],
        vec![connect("gpu")],
    )
}

fn shared_setup() -> Graph {
    build(
        vec![
            loaded("nucbox", vec![full("fs-1"), link_with("fs-2", "access", "auto"), link_with("fs-3", "access", "read-only")]),
            EnvironmentInput { phase: Phase::Reconnecting, ..environment("mbp", Outgoing::Unknown) },
            loaded(
                "cups",
                vec![
                    full("fs-1"),
                    full("fs-2"),
                    link_with("fs-3", "access", "auto"),
                    link_with("fs-4", "access", "auto-accept-edits"),
                    link("fs-5"),
                    link_with("fs-6", "access", "read-only"),
                    link_with("nucbox", "access", "auto"),
                ],
            ),
        ],
        Vec::new(),
    )
}

fn huge_setup() -> Graph {
    let mut nucbox = vms(1000, "vm", "full-access");
    nucbox.push(link("cups"));
    let mut environments = vec![
        loaded("nucbox", nucbox),
        loaded("cups", vms(1000, "vm", "full-access")),
        loaded("mbp", vec![link_with("nucbox", "access", "auto")]),
    ];
    environments.extend((1..=5).map(|i| loaded(&format!("gpu-{i}"), Vec::new())));
    environments.extend((1..=6).map(|i| offline(&format!("lab-{i}"))));
    environments.extend((1..=4).map(|i| EnvironmentInput { enabled: false, phase: Phase::Available, ..environment(&format!("old-{i}"), Outgoing::Unknown) }));
    environments.extend((1..=2).map(|i| EnvironmentInput { phase: Phase::Unsupported, ..environment(&format!("legacy-{i}"), Outgoing::Unknown) }));
    build(environments, Vec::new())
}

/// Points along a path, its curves sampled.
fn sample(path: &Path) -> Vec<(f32, f32)> {
    let mut points = Vec::new();
    let (mut x, mut y) = (0., 0.);
    let bezier = |p: &[(f32, f32)], t: f32| {
        let mut p = p.to_vec();
        while p.len() > 1 {
            p = p.windows(2).map(|w| (w[0].0 * (1. - t) + w[1].0 * t, w[0].1 * (1. - t) + w[1].1 * t)).collect();
        }
        p[0]
    };
    for segment in path {
        let controls: Vec<(f32, f32)> = match *segment {
            Segment::Move(nx, ny) => {
                x = nx;
                y = ny;
                points.push((x, y));
                continue;
            }
            Segment::Line(nx, ny) => vec![(x, y), (nx, ny)],
            Segment::Quad(cx, cy, nx, ny) => vec![(x, y), (cx, cy), (nx, ny)],
            Segment::Cubic(ax, ay, bx, by, nx, ny) => vec![(x, y), (ax, ay), (bx, by), (nx, ny)],
        };
        for step in 1..=24 {
            points.push(bezier(&controls, step as f32 / 24.));
        }
        let last = controls[controls.len() - 1];
        x = last.0;
        y = last.1;
    }
    points
}

/// Every box the layout draws that must not sit on another, none out of bounds.
fn expect_no_overlap(layout: &Layout, members: &HashMap<String, String>) {
    let mut rects: Vec<(String, Rect, Option<String>)> = layout.nodes.iter().map(|(k, r)| (k.clone(), *r, None)).collect();
    rects.extend(layout.routes.iter().map(|(k, g)| (k.clone(), g.pill, None)));
    rects.extend(layout.stacks.iter().map(|(k, g)| (k.clone(), g.rect, Some(k.clone()))));
    for (index, (key, rect, within)) in rects.iter().enumerate() {
        for (other_key, other, other_within) in &rects[index + 1..] {
            let held = members.get(key) == other_within.as_ref() || members.get(other_key) == within.as_ref();
            if held && (within.is_some() || other_within.is_some()) {
                continue;
            }
            assert!(!rect.overlaps(other), "{key} overlaps {other_key}");
        }
        assert!(rect.x >= 0. && rect.y >= 0., "{key} out of bounds");
        assert!(rect.x + rect.width <= layout.width + 0.001, "{key} past the width");
        assert!(rect.y + rect.height <= layout.height + 0.001, "{key} past the height");
    }
}

fn members_of(stacks: &[Stack]) -> HashMap<String, String> {
    stacks.iter().flat_map(|s| s.member_ids.iter().map(move |m| (m.clone(), s.id.clone()))).collect()
}

#[test]
fn draws_each_saved_route_and_reads_its_state_from_what_the_client_knows() {
    let routes = || ["tailnet", "lan", "relay"].iter().map(|id| RouteInput { id: (*id).into(), label: (*id).into() }).collect::<Vec<_>>();
    let with = |name: &str, phase: Phase, enabled: bool| EnvironmentInput {
        routes: routes(),
        phase,
        enabled,
        active_route: Some("lan".into()),
        refused: vec!["relay".into()].into_iter().filter(|_| name == "up").collect(),
        ..environment(name, Outgoing::Unknown)
    };
    let graph = build(
        vec![
            with("up", Phase::Connected, true),
            with("dialling", Phase::Connecting, true),
            with("gone", Phase::Error, true),
            with("off", Phase::Available, false),
            with("old", Phase::Unsupported, true),
        ],
        Vec::new(),
    );
    let states = |name: &str| route_states(&graph, name).into_iter().map(|(_, s)| s).collect::<Vec<_>>();
    assert_eq!(states("up"), [RouteState::Standby, RouteState::InUse, RouteState::Refused]);
    assert_eq!(states("dialling"), [RouteState::Trying; 3]);
    assert_eq!(states("gone"), [RouteState::Down; 3]);
    assert_eq!(states("off"), [RouteState::Idle; 3]);
    assert_eq!(states("old"), [RouteState::Idle; 3]);
}

#[test]
fn adds_connect_machines_the_client_has_not_saved_and_dedupes_everything() {
    let graph = build(vec![loaded("cups", Vec::new())], vec![connect("cups"), connect("gpu")]);
    assert_eq!(kinds(&graph), ["client:This browser", "environment:cups", "connect:gpu"]);
    assert_eq!(route_states(&graph, "gpu"), [("offer".to_owned(), RouteState::Offered)]);
    let graph = build(
        vec![
            loaded("cups", vec![link("vps"), link("vps"), link("cups"), link("gpu"), link("nucbox")]),
            loaded("cups", vec![link("other")]),
            loaded("nucbox", Vec::new()),
        ],
        vec![connect("gpu")],
    );
    assert_eq!(kinds(&graph), ["client:This browser", "environment:cups", "environment:nucbox", "connect:gpu", "target:vps"]);
    let ids: Vec<String> = graph.links().map(|l| l.id.clone()).collect();
    assert_eq!(
        ids,
        [
            format!("link:{}>{}", node("cups"), node("vps")),
            format!("link:{}>{}", node("cups"), node("gpu")),
            format!("link:{}>{}", node("cups"), node("nucbox")),
        ]
    );
}

#[test]
fn keeps_unknown_off_loading_and_failed_lists_apart_and_reads_health() {
    let graph = build(
        vec![
            loaded("a", Vec::new()),
            environment("b", Outgoing::Loading),
            environment("c", Outgoing::Error("boom".into())),
            EnvironmentInput { offers_links: false, ..environment("d", Outgoing::Off) },
            offline("e"),
            EnvironmentInput { can_write_access: false, ..loaded("f", Vec::new()) },
        ],
        Vec::new(),
    );
    let states: Vec<(OutgoingState, Linking, Option<String>)> = graph
        .nodes
        .iter()
        .filter_map(Node::as_environment)
        .map(|n| (n.outgoing, n.linking, n.outgoing_error.clone()))
        .collect();
    assert_eq!(
        states,
        [
            (OutgoingState::Loaded, Linking::Ready, None),
            (OutgoingState::Loading, Linking::Ready, None),
            (OutgoingState::Error, Linking::Ready, Some("boom".into())),
            (OutgoingState::Off, Linking::Off, None),
            (OutgoingState::Unknown, Linking::Disconnected, None),
            (OutgoingState::Loaded, Linking::Forbidden, None),
        ]
    );
    let graph = build(
        vec![loaded("cups", vec![link_with("soon", "expiresAt", "2026-11-21T12:00:00Z"), link_with("gone", "status", "expired")])],
        Vec::new(),
    );
    let health: Vec<Health> = graph.links().map(|l| l.health.clone()).collect();
    assert_eq!(health, [Health::Reachable { expires_in_days: Some(2) }, Health::Expired]);
}

#[test]
fn counts_links_only_when_every_connected_list_was_read() {
    let total = |environments: Vec<EnvironmentInput>| summary(&build(environments, Vec::new()));
    assert_eq!(total(vec![loaded("a", vec![link("x")]), loaded("b", Vec::new())]), (3, Some(1), false));
    assert_eq!(total(vec![loaded("a", Vec::new()), loaded("b", Vec::new())]).1, Some(0));
    assert_eq!(total(vec![loaded("a", Vec::new()), environment("b", Outgoing::Error("x".into()))]).1, None);
    assert_eq!(total(vec![environment("a", Outgoing::Unknown)]).1, None);
    assert_eq!(total(vec![loaded("a", Vec::new()), environment("b", Outgoing::Loading)]), (2, None, true));
    assert_eq!(total(vec![loaded("a", vec![link("x")]), offline("b")]).1, Some(1));
}

#[test]
fn collapses_many_machines_under_one_host_and_access_and_nothing_smaller() {
    let mut links = vms(40, "fs", "full-access");
    links.extend(vms(4, "few", "approval-required"));
    let mut unreachable = full("fs-41");
    unreachable["status"] = json!("unreachable");
    links.push(unreachable);
    let graph = build(vec![loaded("nucbox", links)], Vec::new());
    let closed = stacks(&graph, &HashSet::new());
    assert_eq!(closed.len(), 1);
    let stack = &closed[0];
    assert_eq!(stack.id, format!("stack:{}:full-access", node("nucbox")));
    assert_eq!((stack.member_ids.len(), stack.reachable), (41, 40));
    assert_eq!((stack.first_label.as_str(), stack.last_label.as_str()), ("fs-1", "fs-41"), "numbers sort by value");
    let open = stacks(&graph, &HashSet::from([stack.id.clone()]));
    assert!(open[0].expanded);
    assert_eq!(open[0].shown_ids, open[0].member_ids[..STACK_SHOWN_MAX]);
}

#[test]
fn folds_machines_by_their_exact_links_in_and_environments_by_state() {
    let mut cups = vec![{
        let mut first = full("vm-1");
        first["status"] = json!("unreachable");
        first
    }];
    cups.extend(vms(8, "vm", "full-access").into_iter().skip(1));
    cups.extend(vms(6, "ro", "full-access"));
    let mut nucbox = vms(8, "vm", "full-access");
    nucbox.extend(vms(6, "ro", "read-only"));
    nucbox.extend(vms(5, "solo", "approval-required"));
    let graph = build(vec![loaded("nucbox", nucbox), loaded("cups", cups)], Vec::new());
    let found: Vec<(Vec<String>, usize, usize, usize)> = stacks(&graph, &HashSet::new())
        .into_iter()
        .map(|s| (s.sources.iter().map(|(id, a)| format!("{id}:{a}")).collect(), s.member_ids.len(), s.edge_ids.len(), s.reachable))
        .collect();
    assert_eq!(
        found,
        [
            (vec![format!("{}:full-access", node("nucbox")), format!("{}:full-access", node("cups"))], 8, 16, 7),
            (vec![format!("{}:read-only", node("nucbox")), format!("{}:full-access", node("cups"))], 6, 12, 6),
            (vec![format!("{}:approval-required", node("nucbox"))], 5, 5, 5),
        ]
    );
    let few = build((0..FOLD_ENVIRONMENTS_OVER).map(|i| offline(&format!("lab-{i}"))).collect(), Vec::new());
    assert!(stacks(&few, &HashSet::new()).is_empty());
    let mut environments = vec![
        loaded("nucbox", vec![link("linked-offline")]),
        offline("linked-offline"),
        loaded("idle", Vec::new()),
        EnvironmentInput { phase: Phase::Connecting, ..environment("dialling", Outgoing::Unknown) },
    ];
    environments.extend((1..=4).map(|i| offline(&format!("lab-{i}"))));
    environments.extend((1..=3).map(|i| EnvironmentInput { enabled: false, phase: Phase::Available, ..environment(&format!("old-{i}"), Outgoing::Unknown) }));
    environments.extend((1..=2).map(|i| EnvironmentInput { phase: Phase::Unsupported, ..environment(&format!("legacy-{i}"), Outgoing::Unknown) }));
    let graph = build(environments, ["gpu-1", "gpu-2", "gpu-3"].map(connect).into());
    let folds: Vec<(Option<FoldGroup>, Vec<String>)> = stacks(&graph, &HashSet::new()).into_iter().map(|s| (s.group, s.member_ids)).collect();
    assert_eq!(
        folds,
        [
            (Some(FoldGroup::Offline), ["lab-1", "lab-2", "lab-3", "lab-4"].map(node).to_vec()),
            (Some(FoldGroup::Off), ["old-1", "old-2", "old-3"].map(node).to_vec()),
            (Some(FoldGroup::NotAdded), ["gpu-1", "gpu-2", "gpu-3"].map(node).to_vec()),
        ]
    );
    let mut fs = vms(6, "fs", "approval-required");
    fs.push(link("cups"));
    let graph = build(vec![loaded("nucbox", fs), loaded("cups", vec![link("fs-1")])], Vec::new());
    assert_eq!(stacks(&graph, &HashSet::new())[0].member_ids, ["fs-2", "fs-3", "fs-4", "fs-5", "fs-6"].map(node));
}

#[test]
fn offers_links_by_what_the_client_can_do_on_each_end() {
    let graph = build(
        vec![
            loaded("cups", vec![link("vm"), link_with("old", "status", "expired"), link("nucbox")]),
            loaded("nucbox", Vec::new()),
            EnvironmentInput { can_write_access: false, ..loaded("guest", Vec::new()) },
            EnvironmentInput { offers_links: false, ..environment("nolabs", Outgoing::Off) },
            EnvironmentInput { has_link_address: false, ..loaded("ssh-only", Vec::new()) },
            offline("asleep"),
        ],
        vec![connect("gpu")],
    );
    let offer = |source: &str, target: &str| {
        link_offer(&graph, &node(source), &if target == "client" { CLIENT_NODE_ID.to_owned() } else { node(target) })
    };
    assert_eq!(
        offer("nucbox", "cups"),
        LinkOffer::Link { source: EnvId::new("nucbox"), path: LinkPath::CodeLess, renews: false, target: OfferTarget::Machine("cups".into()) }
    );
    assert!(matches!(offer("cups", "nucbox"), LinkOffer::Link { path: LinkPath::CodeLess, renews: true, .. }));
    for target in ["guest", "ssh-only", "asleep", "gpu"] {
        assert!(matches!(offer("cups", target), LinkOffer::Link { path: LinkPath::PairingCode, target: OfferTarget::Machine(ref id), .. } if id == target), "{target}");
    }
    assert_eq!(
        offer("nucbox", "vm"),
        LinkOffer::Link {
            source: EnvId::new("nucbox"),
            path: LinkPath::PairingCode,
            renews: false,
            target: OfferTarget::Address { address: Some("https://vm.example.ts.net".into()), through: None },
        }
    );
    assert!(matches!(offer("cups", "vm"), LinkOffer::Link { renews: true, .. }));
    assert!(matches!(offer("cups", "old"), LinkOffer::Link { renews: false, .. }));
    for (source, target, reason) in [
        ("cups", "cups", "same-machine"),
        ("cups", "client", "not-an-environment"),
        ("gpu", "cups", "not-an-environment"),
        ("vm", "cups", "not-an-environment"),
        ("asleep", "cups", "source-disconnected"),
        ("nolabs", "cups", "source-off"),
        ("guest", "cups", "source-forbidden"),
    ] {
        assert_eq!(offer(source, target), LinkOffer::Unavailable(reason));
    }
    let through = |hosts: Vec<EnvironmentInput>| match link_offer(&build(hosts, Vec::new()), &node("mbp"), &node("vm")) {
        LinkOffer::Link { path, target, .. } => Some((path, target)),
        LinkOffer::Unavailable(_) => None,
    };
    assert_eq!(
        through(vec![loaded("mbp", Vec::new()), loaded("nucbox", vec![full("vm")])]),
        Some((
            LinkPath::ThroughLink,
            OfferTarget::Address { address: Some("https://vm.example.ts.net".into()), through: Some((EnvId::new("nucbox"), "vm".into(), "vm".into())) }
        ))
    );
    let mut expired = full("vm");
    expired["status"] = json!("expired");
    for nucbox in [
        loaded("nucbox", vec![link("vm")]),
        loaded("nucbox", vec![expired]),
        EnvironmentInput { can_write_access: false, ..loaded("nucbox", vec![full("vm")]) },
    ] {
        assert!(matches!(through(vec![loaded("mbp", Vec::new()), nucbox]), Some((LinkPath::PairingCode, _))));
    }
    assert!(matches!(through(vec![loaded("mbp", vec![full("vm")])]), Some((LinkPath::PairingCode, _))), "its own link is no way");
}

#[test]
fn a_drop_or_a_press_links_the_selection_a_stack_or_one_machine() {
    let graph = build(
        vec![
            loaded("nucbox", vms(6, "fs", "approval-required")),
            loaded("cups", Vec::new()),
            offline("mbp"),
            EnvironmentInput { can_write_access: false, ..loaded("vps", Vec::new()) },
        ],
        Vec::new(),
    );
    let all = stacks(&graph, &HashSet::new());
    let batch = |source: &str, machines: &[&str]| LinkAction::Batch {
        source: EnvId::new(source),
        machines: machines.iter().map(|m| EnvId::new(m)).collect(),
    };
    let selected: HashSet<String> = [node("cups"), node("mbp"), node("nucbox"), CLIENT_NODE_ID.to_owned()].into();
    assert_eq!(link_action(&graph, &all, &selected, &node("nucbox"), Some(&node("cups"))), Some(batch("nucbox", &["cups", "mbp"])));
    assert_eq!(link_action(&graph, &all, &selected, &node("nucbox"), None), Some(batch("nucbox", &["cups", "mbp"])));
    let only_mbp: HashSet<String> = [node("mbp")].into();
    assert!(matches!(
        link_action(&graph, &all, &only_mbp, &node("nucbox"), Some(&node("cups"))),
        Some(LinkAction::Single { offer: Some(LinkOffer::Link { path: LinkPath::CodeLess, .. }), .. })
    ));
    assert_eq!(link_action(&graph, &all, &HashSet::new(), &node("nucbox"), None), Some(LinkAction::Single { source: EnvId::new("nucbox"), offer: None }));
    let members = ["fs-1", "fs-2", "fs-3", "fs-4", "fs-5", "fs-6"].map(node).to_vec();
    assert_eq!(
        link_action(&graph, &all, &HashSet::new(), &node("cups"), Some(&all[0].id)),
        Some(LinkAction::CodeOnly { source_id: node("cups"), source: EnvId::new("cups"), machine_ids: members })
    );
    let mixed: HashSet<String> = [node("fs-1"), node("fs-2"), node("mbp")].into();
    assert_eq!(link_action(&graph, &all, &mixed, &node("cups"), Some(&node("mbp"))), Some(batch("cups", &["fs-1", "fs-2", "mbp"])));
    for source in ["mbp", "vps"] {
        assert_eq!(link_action(&graph, &all, &HashSet::new(), &node(source), Some(&all[0].id)), None);
        assert_eq!(link_action(&graph, &all, &HashSet::new(), &node(source), None), None);
    }
    assert_eq!(link_action(&graph, &all, &HashSet::new(), &node("nucbox"), Some(&node("nucbox"))), None);
}

#[test]
fn two_links_at_the_same_access_are_one_line_lit_and_offered_back_as_one() {
    let mut back = link("a");
    back["status"] = json!("unreachable");
    let graph = build(
        vec![
            loaded("a", vec![link("b"), full("c"), link("d")]),
            loaded("b", vec![back]),
            loaded("c", vec![link_with("a", "access", "auto")]),
            loaded("d", Vec::new()),
        ],
        Vec::new(),
    );
    let pairs = two_way_links(&graph);
    let edge = |from: &str, to: &str| format!("link:{}>{}", node(from), node(to));
    let mut keys: Vec<&String> = pairs.keys().collect();
    keys.sort();
    assert_eq!(keys, [&edge("a", "b"), &edge("b", "a")]);
    assert_eq!(drawn_link_id(&pairs, &edge("b", "a")), edge("a", "b"));
    assert_eq!(drawn_link_id(&pairs, &edge("c", "a")), edge("c", "a"));
    assert_eq!(summary(&graph).1, Some(5));
    let (_, lit) = neighborhood(&graph, &[], &Focus::Edge(edge("a", "b")));
    assert!(lit.contains(&edge("a", "b")) && lit.contains(&edge("b", "a")));
    assert!(lit.contains(&format!("route:{}:tailnet", node("a"))) && lit.contains(&format!("route:{}:tailnet", node("b"))));
    assert!(!lit.contains(&edge("a", "d")));
    let find = |g: &Graph, from: &str, to: &str| g.links().find(|l| l.id == edge(from, to)).cloned().unwrap();
    assert!(link_back_offered(&graph, &find(&graph, "a", "d")));
    assert!(!link_back_offered(&graph, &find(&graph, "a", "c")), "already linked back");
    for target in [
        offline("d"),
        EnvironmentInput { offers_links: false, ..environment("d", Outgoing::Off) },
        EnvironmentInput { can_write_access: false, ..loaded("d", Vec::new()) },
        environment("d", Outgoing::Loading),
    ] {
        let other = build(vec![loaded("a", vec![link("d")]), target], Vec::new());
        assert!(!link_back_offered(&other, &find(&other, "a", "d")));
    }
    let unknown = build(vec![loaded("a", vec![link("x")])], Vec::new());
    assert!(!link_back_offered(&unknown, &find(&unknown, "a", "x")));
}

#[test]
fn lights_one_hop_and_finds_machines_by_name() {
    let mut a = vec![link("b")];
    a.extend(vms(5, "vm", "approval-required"));
    let graph = build(vec![loaded("a", a), loaded("b", vec![link("c")]), loaded("c", Vec::new())], Vec::new());
    let all = stacks(&graph, &HashSet::new());
    let (nodes, edges) = neighborhood(&graph, &all, &Focus::Node(node("b")));
    let mut nodes: Vec<String> = nodes.into_iter().collect();
    nodes.sort();
    let mut expected = vec![CLIENT_NODE_ID.to_owned(), node("a"), node("b"), node("c")];
    expected.sort();
    assert_eq!(nodes, expected);
    assert!(!edges.contains(&format!("link:{}>{}", node("a"), node("vm-1"))));
    assert!(edges.contains(&format!("route:{}:tailnet", node("a"))));
    assert!(!edges.contains(&format!("route:{}:tailnet", node("c"))));
    let (nodes, edges) = neighborhood(&graph, &all, &Focus::Stack(all[0].id.clone()));
    assert!(nodes.contains(&node("vm-3")) && !nodes.contains(&node("b")));
    assert!(edges.contains(&format!("route:{}:tailnet", node("a"))));
    let large = large_setup();
    assert_eq!(search(&large, " FS-1 ")[..3], ["fs-1", "fs-10", "fs-11"].map(node));
    assert!(search(&large, "").is_empty());
    assert!(search(&large, "this browser").is_empty());
    let layout = layout(&large, &stacks(&large, &HashSet::new()), None);
    let everything = Rect { x: 0., y: 0., width: layout.width, height: layout.height };
    let mut drawn: Vec<String> = layout.nodes.keys().filter(|k| k.as_str() != CLIENT_NODE_ID).cloned().collect();
    drawn.sort();
    assert_eq!(nodes_in_box(&layout, everything), drawn);
    let cups = layout.nodes[&node("cups")];
    assert_eq!(nodes_in_box(&layout, Rect { x: cups.x + 4., y: cups.y + 4., width: 2., height: 2. }), [node("cups")]);
}

#[test]
fn lays_out_with_nothing_overlapping_and_opens_a_stack_in_place() {
    expect_no_overlap(&layout(&build(vec![loaded("cups", Vec::new())], Vec::new()), &[], None), &HashMap::new());
    let large = large_setup();
    let closed = stacks(&large, &HashSet::new());
    let map = layout(&large, &closed, None);
    expect_no_overlap(&map, &members_of(&closed));
    assert_eq!(map.nodes.len(), 13);
    assert_eq!(map.stacks.len(), 1);
    assert_eq!(map.routes.len(), 9);
    assert_eq!(map.columns.iter().map(|(c, _)| *c).collect::<Vec<_>>(), [Column::Client, Column::Environments, Column::Targets]);
    let stack_id = closed[0].id.clone();
    let open = stacks(&large, &HashSet::from([stack_id.clone()]));
    for width in [None, Some(560.), Some(900.), Some(1400.)] {
        let before = layout(&large, &closed, width);
        let opened = layout(&large, &open, width);
        expect_no_overlap(&opened, &members_of(&open));
        assert_eq!(opened.nodes.len(), 13 + STACK_SHOWN_MAX);
        let geometry = &opened.stacks[&stack_id];
        let tray = geometry.tray.unwrap();
        let more = focus_rects(&opened)[&more_node_id(&stack_id)];
        for rect in std::iter::once(more).chain(open[0].shown_ids.iter().map(|m| opened.nodes[m])) {
            assert!(rect.x >= tray.x && rect.y >= tray.y);
            assert!(rect.x + rect.width <= tray.x + tray.width + 0.001 && rect.y + rect.height <= tray.y + tray.height + 0.001);
        }
        assert_eq!(geometry.face, before.stacks[&stack_id].face, "the card stays put");
        assert_eq!(opened.columns, before.columns);
        for (id, route) in &before.routes {
            assert_eq!(opened.routes[id].pill, route.pill);
        }
        for (id, rect) in &before.nodes {
            let now = opened.nodes[id];
            if rect.x == geometry.face.x && rect.y > geometry.face.y {
                assert!(now.y >= tray.y + tray.height, "{id} moves below the tray");
            } else {
                assert_eq!(now, *rect, "{id}");
            }
        }
    }
}

#[test]
fn links_run_left_between_environments_and_right_to_other_machines_clear_of_every_box() {
    for graph in [shared_setup(), large_setup(), huge_setup()] {
        for expanded in [false, true] {
            let closed = stacks(&graph, &HashSet::new());
            let all = if expanded { stacks(&graph, &closed.iter().map(|s| s.id.clone()).collect()) } else { closed };
            let map = layout(&graph, &all, None);
            expect_no_overlap(&map, &members_of(&all));
            let mut boxes: Vec<(String, Rect)> = map.nodes.iter().map(|(k, r)| (k.clone(), *r)).collect();
            boxes.extend(map.routes.iter().map(|(k, g)| (k.clone(), g.pill)));
            boxes.extend(map.stacks.iter().map(|(k, g)| (k.clone(), g.rect)));
            let mut drawn: Vec<(String, &Path)> = map.links.iter().map(|(k, g)| (k.clone(), &g.path)).collect();
            drawn.extend(map.stacks.iter().flat_map(|(k, g)| g.lines.iter().map(move |l| (k.clone(), &l.path))));
            for (key, path) in drawn {
                for (x, y) in sample(path) {
                    let hit = boxes
                        .iter()
                        .find(|(_, r)| x > r.x + 0.5 && x < r.x + r.width - 0.5 && y > r.y + 0.5 && y < r.y + r.height - 0.5);
                    assert!(hit.is_none(), "{key} passes through {:?}", hit.map(|h| &h.0));
                }
            }
            let card = map.nodes[&node("nucbox")];
            for link in graph.links() {
                let Some(geometry) = map.links.get(&link.id) else { continue };
                let between = map.nodes[&link.to].x == card.x;
                let points = sample(&geometry.path);
                for (x, _) in &points {
                    if between {
                        assert!(*x <= card.x + 0.001, "{}", link.id);
                    } else {
                        assert!(*x >= card.x + card.width - 0.001, "{}", link.id);
                    }
                }
                let last = points[points.len() - 1];
                assert!((points[points.len() - 2].1 - geometry.arrow.y).abs() < 1., "{} arrives level", link.id);
                assert_eq!(last.1, geometry.arrow.y);
            }
        }
    }
}

#[test]
fn a_thousand_shared_machines_are_a_few_stacks_and_the_order_links_arrive_in_does_not_matter() {
    let graph = huge_setup();
    let closed = stacks(&graph, &HashSet::new());
    assert_eq!(
        closed.iter().map(|s| (s.kind, s.member_ids.len())).collect::<Vec<_>>(),
        [(StackKind::Targets, 1000), (StackKind::Environments, 6), (StackKind::Environments, 4)]
    );
    let map = layout(&graph, &closed, None);
    expect_no_overlap(&map, &members_of(&closed));
    assert_eq!(map.nodes.len(), 11);
    assert_eq!(map.links.len(), 2);
    assert_eq!(map.routes.len(), 10);
    assert_eq!(
        map.stacks[&closed[0].id].lines.iter().map(|l| l.source_id.clone()).collect::<Vec<_>>(),
        [Some(node("nucbox")), Some(node("cups"))]
    );
    let open = stacks(&graph, &closed.iter().map(|s| s.id.clone()).collect());
    let opened = layout(&graph, &open, None);
    expect_no_overlap(&opened, &members_of(&open));
    assert_eq!(opened.nodes.len(), 11 + STACK_SHOWN_MAX + 6 + 4);
    let mut forward = vms(7, "vm", "approval-required");
    forward.extend([link("x"), link("y")]);
    let mut backward = vec![link("y"), link("x")];
    backward.extend(vms(7, "vm", "approval-required").into_iter().rev());
    let lay = |links: Vec<Value>| {
        let graph = build(vec![loaded("a", links)], Vec::new());
        let map = layout(&graph, &stacks(&graph, &HashSet::new()), None);
        let mut nodes: Vec<(String, Rect)> = map.nodes.into_iter().collect();
        nodes.sort_by(|a, b| a.0.cmp(&b.0));
        nodes
    };
    assert_eq!(lay(backward), lay(forward));
}

#[test]
fn cards_are_sized_by_their_names_and_links_between_them_name_their_access_in_the_clear() {
    let names = ["a", "b", "c", "d", "e"];
    let mesh = build(
        names
            .iter()
            .enumerate()
            .map(|(index, name)| EnvironmentInput {
                routes: (0..index * 2 + 1).map(|i| RouteInput { id: format!("r{i}"), label: "Tailnet".into() }).collect(),
                ..loaded(name, names.iter().filter(|o| *o != name).map(|o| link(o)).collect())
            })
            .collect(),
        Vec::new(),
    );
    let map = layout(&mesh, &[], None);
    expect_no_overlap(&map, &HashMap::new());
    let plain = layout(&build(vec![loaded("a", Vec::new())], Vec::new()), &[], None).nodes[&node("a")];
    for name in names {
        assert_eq!(map.nodes[&node(name)].height, plain.height);
        let card = map.nodes[&node(name)];
        let pills: Vec<&RouteGeometry> = mesh.routes().filter(|r| r.to == node(name)).map(|r| &map.routes[&r.id]).collect();
        let centers: Vec<f32> = pills.iter().map(|g| g.pill.y + g.pill.height / 2.).collect();
        assert!(((centers[0] + centers[centers.len() - 1]) / 2. - (card.y + card.height / 2.)).abs() < 1e-3);
        for pair in centers.windows(2) {
            assert_eq!(pair[1] - pair[0], ROUTE_PITCH);
        }
        let entries: Vec<f32> = pills.iter().map(|g| sample(&g.path).last().unwrap().1).collect();
        let spread = entries.iter().copied().fold(f32::MIN, f32::max) - entries.iter().copied().fold(f32::MAX, f32::min);
        assert!(spread <= 10.);
        assert!(entries.iter().all(|y| *y > card.y && *y < card.y + card.height));
    }
    let long = layout(&build(vec![loaded("Julius's MacBook Pro", Vec::new())], Vec::new()), &[], None);
    assert!(long.nodes[&node("Julius's MacBook Pro")].height > plain.height);
    let graph = build(
        vec![
            loaded("a", vec![link("b"), link("c"), link("x")]),
            loaded("b", vec![link_with("a", "access", "auto"), link("x")]),
            loaded("c", vec![link_with("a", "access", "auto")]),
        ],
        Vec::new(),
    );
    let map = layout(&graph, &[], None);
    let geometry = |from: &str, to: &str| &map.links[&format!("link:{}>{}", node(from), node(to))];
    assert!(geometry("a", "x").badge.is_none());
    for (from, to) in [("a", "b"), ("a", "c"), ("b", "a"), ("c", "a")] {
        let g = geometry(from, to);
        let badge = g.badge.unwrap().rect;
        let run: Vec<(f32, f32)> = sample(&g.path).into_iter().filter(|(_, y)| *y > badge.y && *y < badge.y + badge.height).collect();
        assert!(!run.is_empty(), "{from}>{to} passes its name");
        assert!(run.iter().all(|(x, _)| *x > badge.x && *x < badge.x + badge.width));
        assert!(badge.x >= 0. && badge.x + badge.width <= map.width);
    }
}

#[test]
fn arrow_keys_step_between_items_and_the_view_fits_and_zooms() {
    let mut rects = HashMap::new();
    rects.insert("a".to_owned(), Rect { x: 0., y: 0., width: 10., height: 10. });
    rects.insert("b".to_owned(), Rect { x: 100., y: 0., width: 10., height: 10. });
    rects.insert("c".to_owned(), Rect { x: 0., y: 100., width: 10., height: 10. });
    assert_eq!(next_node(&rects, "a", Direction::Right).as_deref(), Some("b"));
    assert_eq!(next_node(&rects, "a", Direction::Down).as_deref(), Some("c"));
    assert_eq!(next_node(&rects, "a", Direction::Left), None);
    let small = layout(&build(vec![loaded("cups", Vec::new())], Vec::new()), &[], None);
    assert!((fit(&small, 1000., 600.).scale - 1.15).abs() < 1e-6, "a small map is capped");
    assert_eq!(canvas_height(&small, 1000.), CANVAS_MIN);
    let view = View { x: 0., y: 0., scale: 1. };
    let zoomed = zoom(view, 1.25, (100., 50.), 1.);
    assert_eq!((zoomed.scale, zoomed.x), (1.25, -25.));
    assert_eq!(zoom(view, 0.01, (0., 0.), 1.).scale, MIN_SCALE);
    assert_eq!(label_order("vm-2", "VM-10"), Ordering::Less);
}
