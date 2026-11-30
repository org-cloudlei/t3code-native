//! `workflows.test.ts`, `workflowPane.logic.test.ts`, `WorkflowDefinitionEditor.logic.test.ts`
//! and `workflowsRouteSearch.test.ts`.

use super::*;
use serde_json::json;

fn at(minute: u32, second: u32) -> String {
    format!("2026-11-01T00:{minute:02}:{second:02}.000Z")
}

fn run(run_id: &str, fields: Value) -> Run {
    let mut base = json!({
        "runId": run_id, "workflow": "release", "version": 1, "title": run_id, "status": "running",
        "detail": null, "result": null, "pauses": 0, "retired": false, "resumesAt": null,
        "parentRunId": null, "parentStep": null, "startedAt": at(0, 0), "updatedAt": at(0, 0),
        "endedAt": null,
    });
    for (key, value) in fields.as_object().unwrap() {
        base[key] = value.clone();
    }
    serde_json::from_value(base).unwrap()
}

fn step(name: &str, kind: &str, from: &str, to: Option<&str>, fields: Value) -> Step {
    let mut base = json!({
        "name": name, "kind": kind, "status": if to.is_none() { "running" } else { "completed" },
        "attempts": 1, "detail": null, "threadId": null, "environmentId": null, "result": null,
        "said": null, "startedAt": from, "endedAt": to,
    });
    for (key, value) in fields.as_object().unwrap() {
        base[key] = value.clone();
    }
    serde_json::from_value(base).unwrap()
}

fn question(run_id: &str, request: Value) -> Question {
    serde_json::from_value(json!({
        "runId": run_id, "name": "approve", "request": request, "askedAt": at(1, 0), "thread": null,
    }))
    .unwrap()
}

fn ship() -> Value {
    json!({"title": "Ship?"})
}

fn summary(name: &str, triggers: &[&str]) -> Summary {
    Summary {
        name: name.into(),
        triggers: triggers.iter().map(|t| t.to_string()).collect(),
        asks: None,
    }
}

fn ids(nodes: &[&Node]) -> Vec<String> {
    nodes.iter().map(|n| n.run.run_id.clone()).collect()
}

#[test]
fn groups_what_waits_first_then_each_workflow() {
    let registered = [
        summary("release", &["webhook tags"]),
        summary("check", &[]),
        summary("report", &["daily at 09:00"]),
    ];
    let groups = group_runs(
        &registered,
        &[
            run("done", json!({"status": "completed", "endedAt": at(9, 0)})),
            run("busy", json!({})),
            run("parent", json!({"status": "waiting", "detail": "check"})),
            run(
                "child",
                json!({"workflow": "check", "status": "paused", "parentRunId": "parent", "parentStep": "check"}),
            ),
            run(
                "asks",
                json!({"workflow": "old", "status": "waiting", "detail": "approve"}),
            ),
            run(
                "orphan",
                json!({"workflow": "old", "status": "completed", "endedAt": at(8, 0), "parentRunId": "x"}),
            ),
        ],
        &[question("asks", ship())],
    );
    assert_eq!(
        ids(&groups.needs_you.iter().collect::<Vec<_>>()),
        ["parent", "asks"]
    );
    assert_eq!(groups.needs_you[0].children[0].run.run_id, "child");
    let sections: Vec<(String, String, Vec<String>)> = groups
        .workflows
        .iter()
        .map(|s| {
            (
                s.name.clone(),
                trigger_line(s),
                s.active
                    .iter()
                    .chain(&s.finished)
                    .map(|n| n.run.run_id.clone())
                    .collect(),
            )
        })
        .collect();
    let expected: Vec<(String, String, Vec<String>)> = vec![
        (
            "release".into(),
            "Starts on webhook tags".into(),
            vec!["busy".into(), "done".into()],
        ),
        (
            "old".into(),
            "No longer registered on this server".into(),
            vec!["orphan".into()],
        ),
        (
            "check".into(),
            "Runs as part of other workflows".into(),
            vec![],
        ),
        ("report".into(), "Starts on daily at 09:00".into(), vec![]),
    ];
    assert_eq!(sections, expected);
    assert_eq!(
        ids(&all_nodes(&groups)),
        ["parent", "child", "asks", "busy", "done", "orphan"]
    );
    assert_eq!(default_run_id(&groups).as_deref(), Some("child"));
}

#[test]
fn opens_a_run_under_way_else_the_newest() {
    let registered = [summary("release", &[]), summary("report", &[])];
    let quiet = group_runs(
        &registered,
        &[
            run("old", json!({"endedAt": at(2, 0), "updatedAt": at(2, 0)})),
            run("live", json!({"workflow": "report"})),
        ],
        &[],
    );
    assert_eq!(default_run_id(&quiet).as_deref(), Some("live"));
    let over = group_runs(
        &registered,
        &[
            run("first", json!({"endedAt": at(2, 0), "updatedAt": at(2, 0)})),
            run(
                "last",
                json!({"workflow": "report", "endedAt": at(5, 0), "updatedAt": at(5, 0)}),
            ),
        ],
        &[],
    );
    assert_eq!(default_run_id(&over).as_deref(), Some("last"));
    assert_eq!(default_run_id(&group_runs(&registered, &[], &[])), None);
}

fn only(fields: Value, questions: &[Question]) -> Node {
    let groups = group_runs(&[], &[run("a", fields)], questions);
    all_nodes(&groups)[0].clone()
}

#[test]
fn gives_a_run_its_word_and_what_it_is_at() {
    let told = |fields: Value, questions: &[Question]| {
        let node = only(fields, questions);
        format!("{}: {}", run_state(&node).0, run_now(&node))
    };
    assert_eq!(
        told(json!({"status": "waiting", "detail": "agent review"}), &[]),
        "Working: review is working"
    );
    assert_eq!(
        told(json!({"status": "waiting", "detail": "sleep night"}), &[]),
        "Sleeping: Sleeping at night"
    );
    assert_eq!(
        told(json!({"status": "waiting", "detail": "ci"}), &[]),
        "Waiting: Waiting for ci"
    );
    assert_eq!(
        told(
            json!({"status": "waiting", "detail": "approve"}),
            &[question("a", ship())]
        ),
        "Needs you: Asks: Ship?"
    );
    assert_eq!(
        told(
            json!({"status": "paused", "detail": "build: exit 1\n  at build.ts"}),
            &[]
        ),
        "Paused: build: exit 1"
    );
    assert_eq!(
        told(
            json!({"status": "completed", "endedAt": at(1, 0), "result": {"merged": "ba6ac73"}}),
            &[]
        ),
        "Done: merged: ba6ac73"
    );
    assert_eq!(
        told(
            json!({"status": "cancelled", "endedAt": at(1, 0), "detail": "superseded"}),
            &[]
        ),
        "Cancelled: superseded"
    );
}

#[test]
fn a_waiting_parent_says_what_its_child_waits_on() {
    let groups = group_runs(
        &[],
        &[
            run(
                "child",
                json!({"parentRunId": "parent", "status": "waiting", "title": "Check web"}),
            ),
            run("parent", json!({"status": "waiting", "detail": "check"})),
        ],
        &[question("child", ship())],
    );
    let parent = all_nodes(&groups)[0];
    assert_eq!(run_state(parent).0, "Needs you");
    assert_eq!(run_now(parent), "Check web: Asks: Ship?");
}

#[test]
fn sorts_runs_into_the_three_lists() {
    let groups = group_runs(
        &[],
        &[
            run(
                "old",
                json!({"status": "completed", "endedAt": at(1, 0), "updatedAt": at(1, 0)}),
            ),
            run("busy", json!({"updatedAt": at(2, 0)})),
            run("stuck", json!({"status": "paused", "updatedAt": at(3, 0)})),
            run(
                "new",
                json!({"status": "completed", "endedAt": at(4, 0), "updatedAt": at(4, 0)}),
            ),
        ],
        &[],
    );
    let lists = run_lists(&groups);
    assert_eq!(ids(lists.get(ListTab::NeedsYou)), ["stuck"]);
    assert_eq!(ids(lists.get(ListTab::Running)), ["busy"]);
    assert_eq!(
        ids(lists.get(ListTab::All)),
        ["stuck", "busy", "new", "old"]
    );
    assert_eq!(default_list_tab(&groups), ListTab::NeedsYou);
    assert_eq!(
        default_list_tab(&group_runs(&[], &[run("busy", json!({}))], &[])),
        ListTab::Running
    );
    assert_eq!(
        default_list_tab(&group_runs(
            &[],
            &[run(
                "old",
                json!({"status": "completed", "endedAt": at(1, 0)})
            )],
            &[]
        )),
        ListTab::All
    );
    let invoked = group_runs(
        &[],
        &[
            run("parent", json!({})),
            run(
                "child",
                json!({"workflow": "check", "parentRunId": "parent"}),
            ),
            run("other", json!({})),
        ],
        &[],
    );
    let lists = run_lists(&invoked);
    let involved: Vec<&Node> = lists
        .all
        .iter()
        .copied()
        .filter(|n| run_involves(n, "check"))
        .collect();
    assert_eq!(ids(&involved), ["parent"]);
}

#[test]
fn counts_open_questions_by_kind() {
    let registered = [Summary {
        name: "release".into(),
        triggers: vec![],
        asks: Some(vec![
            Asks {
                kind: "feature".into(),
                label: "Feature wanted?".into(),
            },
            Asks {
                kind: "intended".into(),
                label: "Bug or intended?".into(),
            },
            Asks {
                kind: "partly".into(),
                label: "Partly fixed".into(),
            },
        ]),
    }];
    let asked = |run_id: &str, kind: Option<&str>| Question {
        kind: kind.map(str::to_owned),
        ..question(run_id, ship())
    };
    let groups = group_runs(
        &registered,
        &[
            run("a", json!({"status": "waiting"})),
            run("b", json!({"status": "waiting"})),
            run("child", json!({"status": "waiting", "parentRunId": "b"})),
            run("c", json!({"status": "waiting"})),
            run("stuck", json!({"status": "paused"})),
        ],
        &[
            asked("a", Some("intended")),
            asked("a", Some("feature")),
            asked("child", Some("intended")),
            asked("b", Some("retired")),
            asked("c", None),
        ],
    );
    let lists = run_lists(&groups);
    let needs_you = lists.get(ListTab::NeedsYou);
    let kinds = question_kinds(&[(&registered, needs_you)], None);
    let kind = |kind: &str, label: Option<&str>, count: usize| QuestionKind {
        kind: kind.into(),
        label: label.map(str::to_owned),
        count,
    };
    assert_eq!(
        kinds,
        [
            kind("feature", Some("Feature wanted?"), 1),
            kind("intended", Some("Bug or intended?"), 2),
            kind(OTHER_KIND, None, 2)
        ]
    );
    let asking = |k: &str| {
        let mut found = ids(&needs_you
            .iter()
            .copied()
            .filter(|n| run_asks_kind(&registered, n, k))
            .collect::<Vec<_>>());
        found.sort();
        found
    };
    assert_eq!(asking("intended"), ["a", "b"]);
    assert_eq!(asking("feature"), ["a"]);
    assert_eq!(asking(OTHER_KIND), ["b", "c"]);
    assert!(asking("retired").is_empty());
    let retired = group_runs(
        &[],
        &[run("b", json!({"status": "waiting"}))],
        &[asked("b", Some("retired"))],
    );
    assert!(question_kinds(&[(&[], run_lists(&retired).get(ListTab::NeedsYou))], None).is_empty());
    let plain_groups = group_runs(
        &[],
        &[run("c", json!({"status": "waiting"}))],
        &[asked("c", None)],
    );
    let plain_lists = run_lists(&plain_groups);
    let plain: (&[Summary], &[&Node]) = (&[], plain_lists.get(ListTab::NeedsYou));
    assert!(question_kinds(&[plain], None).is_empty());
    let typed_groups = group_runs(
        &registered,
        &[run("a", json!({"status": "waiting"}))],
        &[asked("a", Some("feature"))],
    );
    let typed_lists = run_lists(&typed_groups);
    let typed: (&[Summary], &[&Node]) = (&registered, typed_lists.get(ListTab::NeedsYou));
    assert_eq!(
        question_kinds(&[typed, plain], None),
        [
            kind("feature", Some("Feature wanted?"), 1),
            kind(OTHER_KIND, None, 1)
        ]
    );
    assert_eq!(
        question_kinds(&[typed, plain], Some("intended")),
        [
            kind("feature", Some("Feature wanted?"), 1),
            kind("intended", Some("Bug or intended?"), 0),
            kind(OTHER_KIND, None, 1)
        ]
    );
    assert_eq!(
        question_kinds(&[plain], Some("intended")),
        [
            kind("intended", Some("intended"), 0),
            kind(OTHER_KIND, None, 1)
        ]
    );
    assert_eq!(
        question_kinds(&[typed], Some(OTHER_KIND)),
        [
            kind("feature", Some("Feature wanted?"), 1),
            kind(OTHER_KIND, None, 0)
        ]
    );
}

#[test]
fn leaves_out_what_a_workflow_skipped() {
    let runs = [
        run("ignored", json!({"status": "skipped", "endedAt": at(1, 0)})),
        run("parent", json!({})),
        run(
            "child",
            json!({"status": "skipped", "endedAt": at(1, 0), "parentRunId": "parent"}),
        ),
    ];
    assert_eq!(
        listed_runs(&runs, false),
        (vec![runs[1].clone(), runs[2].clone()], 1)
    );
    assert_eq!(listed_runs(&runs, true), (runs.to_vec(), 1));
}

#[test]
fn marks_a_workflow_with_the_same_letters_every_time() {
    assert_eq!(chip("nightly-report").0, "NR");
    assert_eq!(chip("issue").0, "IS");
    assert_eq!(chip("issue"), chip("issue"));
    assert_eq!(chip("𠮷野-report").0, "𠮷R");
    assert_eq!(chip("a𝒜b").0, "A𝒜");
}

#[test]
fn applies_a_change_as_a_fresh_snapshot_would_show_it() {
    let value = |r: &Run| {
        serde_json::to_value(json!({
            "runId": r.run_id, "workflow": r.workflow, "title": r.title,
            "status": match r.status { RunStatus::Completed => "completed", _ => "running" },
            "startedAt": r.started_at, "updatedAt": r.updated_at, "endedAt": r.ended_at,
        }))
        .unwrap()
    };
    let q = |q: &Question| json!({"runId": q.run_id, "name": q.name, "request": q.request, "askedAt": q.asked_at, "thread": null});
    let first = apply_update(
        None,
        &json!({
            "workflows": [],
            "runs": [value(&run("c", json!({"startedAt": at(3, 0)}))), value(&run("b", json!({"startedAt": at(2, 0)}))), value(&run("a", json!({})))],
            "questions": [q(&question("b", ship())), q(&question("c", ship()))],
        }),
    );
    let later = Question {
        asked_at: at(2, 0),
        ..question("d", ship())
    };
    let next = apply_update(
        Some(&first),
        &json!({
            "_tag": "changed",
            "runs": [value(&run("b", json!({"startedAt": at(2, 0), "status": "completed"}))), value(&run("d", json!({"startedAt": at(4, 0)})))],
            "removed": ["a"],
            "questions": [q(&later), q(&question("c", json!({"title": "Ship now?"})))],
            "closed": [{"runId": "b", "name": "approve"}],
        }),
    );
    let runs: Vec<(&str, RunStatus)> = next
        .runs
        .iter()
        .map(|r| (r.run_id.as_str(), r.status))
        .collect();
    assert_eq!(
        runs,
        [
            ("d", RunStatus::Running),
            ("c", RunStatus::Running),
            ("b", RunStatus::Completed)
        ]
    );
    assert_eq!(
        next.questions,
        [question("c", json!({"title": "Ship now?"})), later]
    );
}

#[test]
fn reads_an_ended_run_again_only_when_it_changes() {
    let ended = run("old", json!({"endedAt": at(5, 0), "updatedAt": at(5, 0)}));
    let before = Snapshot {
        runs: vec![ended.clone(), run("busy", json!({"updatedAt": at(6, 0)}))],
        ..Default::default()
    };
    let after = Snapshot {
        runs: vec![ended, run("busy", json!({"updatedAt": at(7, 0)}))],
        ..Default::default()
    };
    assert_eq!(
        run_refresh_key(&before, 1, "old"),
        run_refresh_key(&after, 2, "old")
    );
    assert_ne!(
        run_refresh_key(&before, 1, "busy"),
        run_refresh_key(&after, 2, "busy")
    );
}

#[test]
fn tells_an_agents_words_apart_from_its_facts() {
    assert_eq!(
        agent_summary(&json!("Fixed in one line."), None),
        (Some("Fixed in one line.".into()), vec![])
    );
    let fact = |label: &str, value: &str| Fact {
        label: label.into(),
        value: value.into(),
    };
    assert_eq!(
        agent_summary(
            &json!({"kind": "bug", "reproduced": true, "surfaces": ["web", "desktop"], "prUrl": null}),
            Some("Reproduced on main."),
        ),
        (
            Some("Reproduced on main.".into()),
            vec![
                fact("kind", "bug"),
                fact("reproduced", "yes"),
                fact("surfaces", "web, desktop")
            ]
        )
    );
    let summary = "The draft is stored per thread id, and a reload before the thread exists drops it for good.";
    assert_eq!(
        agent_summary(&json!({"verdict": "merge", "summary": summary}), None),
        (Some(summary.into()), vec![fact("verdict", "merge")])
    );
    assert_eq!(words("prUrl"), "pr url");
    assert_eq!(words("checks_passed"), "checks passed");
}

#[test]
fn cuts_a_long_reply_where_a_paragraph_ends() {
    let said = "It is a real bug.\n\n**Where:** line 5.\n\n**Reproduced:** yes, with 3660 seconds.";
    assert_eq!(said_start(said, 200), None);
    assert_eq!(
        said_start(said, 40).as_deref(),
        Some("It is a real bug.\n\n**Where:** line 5.")
    );
    assert_eq!(said_start(said, 10).as_deref(), Some("It is a real bug."));
    let unspaced = "这个问题出现在解析器中。".repeat(60);
    assert_eq!(
        said_start(&unspaced, 10).as_deref(),
        Some("这个问题出现在解析器…")
    );
    assert_eq!(
        said_start(&"😀".repeat(30), 9),
        Some(format!("{}…", "😀".repeat(4)))
    );
}

fn render_rows(rows: &[TimelineRow]) -> Vec<String> {
    rows.iter()
        .map(|row| match row {
            TimelineRow::Quick(q) => format!(
                "quick:{}",
                q.steps
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            TimelineRow::Beat(b) => format!(
                "{}:{}{}",
                format!("{:?}", b.kind).to_lowercase(),
                b.name,
                if b.parallel { ":parallel" } else { "" }
            ),
        })
        .collect()
}

#[test]
fn keeps_the_beats_and_folds_the_bookkeeping() {
    let parent = run("r", json!({"startedAt": at(0, 0), "endedAt": at(10, 0)}));
    let child = run(
        "c",
        json!({"parentRunId": "r", "parentStep": "check", "title": "Check web"}),
    );
    let none = json!({});
    let timeline = build_timeline(
        &parent,
        &[
            step("load", "step", &at(0, 0), Some(&at(0, 0)), none.clone()),
            step("switch", "step", &at(0, 0), Some(&at(0, 0)), none.clone()),
            step(
                "triage",
                "agent",
                &at(0, 0),
                Some(&at(3, 0)),
                json!({"threadId": "t1"}),
            ),
            step(
                "review-a",
                "agent",
                &at(3, 0),
                Some(&at(5, 0)),
                none.clone(),
            ),
            step(
                "review-b",
                "agent",
                &at(3, 0),
                Some(&at(6, 0)),
                none.clone(),
            ),
            step("record", "step", &at(6, 0), Some(&at(6, 0)), none.clone()),
            step(
                "check/start",
                "step",
                &at(6, 0),
                Some(&at(6, 0)),
                none.clone(),
            ),
            step("check", "wait", &at(6, 0), Some(&at(8, 0)), none.clone()),
            step("build", "step", &at(8, 0), Some(&at(9, 0)), none.clone()),
            step(
                "publish",
                "step",
                &at(9, 0),
                Some(&at(9, 0)),
                json!({"status": "failed", "detail": "503"}),
            ),
        ],
        &[&child],
        ms(&at(10, 0)).unwrap(),
    );
    assert_eq!(
        render_rows(&timeline.rows),
        [
            "quick:load,switch",
            "agent:triage",
            "agent:review-a:parallel",
            "agent:review-b:parallel",
            "quick:record",
            "run:check",
            "step:build",
            "step:publish",
        ]
    );
    let invoked = timeline.rows.iter().find_map(|row| match row {
        TimelineRow::Beat(b) if b.kind == Kind::Run => {
            b.child_run.as_ref().map(|r| r.title.clone())
        }
        _ => None,
    });
    assert_eq!(invoked.as_deref(), Some("Check web"));
    let feed = build_feed(timeline);
    let names: Vec<String> = feed
        .iter()
        .map(|row| match row {
            FeedRow::Together(beats) => beats
                .iter()
                .map(|b| b.name.as_str())
                .collect::<Vec<_>>()
                .join("+"),
            FeedRow::Quick(_) => "quick".into(),
            FeedRow::Beat(b) => b.name.clone(),
        })
        .collect();
    assert_eq!(
        names,
        [
            "quick",
            "triage",
            "review-a+review-b",
            "quick",
            "check",
            "build",
            "publish"
        ]
    );
    let focus = |status: RunStatus, questions: &[&str]| {
        flow_focus(&feed, status, status == RunStatus::Completed, questions)
    };
    assert_eq!(
        focus(RunStatus::Waiting, &["approve"]).as_deref(),
        Some("question:approve")
    );
    assert_eq!(
        focus(RunStatus::Paused, &[]).as_deref(),
        Some("step:publish")
    );
    assert_eq!(focus(RunStatus::Completed, &[]).as_deref(), Some("end"));
    assert_eq!(
        focus(RunStatus::Running, &[]).as_deref(),
        Some("step:publish")
    );
    assert_eq!(
        paused_beat(&feed, RunStatus::Paused).map(|b| b.name.as_str()),
        Some("publish")
    );
    let caught = build_feed(build_timeline(
        &run("r", json!({"startedAt": at(0, 0)})),
        &[
            step(
                "lint",
                "agent",
                &at(0, 0),
                Some(&at(2, 0)),
                json!({"status": "failed", "detail": "timed out"}),
            ),
            step("build", "agent", &at(2, 0), Some(&at(4, 0)), none),
        ],
        &[],
        ms(&at(10, 0)).unwrap(),
    ));
    assert!(paused_beat(&caught, RunStatus::Paused).is_none());
    assert_eq!(
        flow_focus(&caught, RunStatus::Paused, false, &[]).as_deref(),
        Some("pause")
    );
}

#[test]
fn measures_a_step_under_way_up_to_now() {
    let timeline = build_timeline(
        &run("r", json!({"startedAt": at(0, 0)})),
        &[step("fix", "agent", &at(1, 0), None, json!({}))],
        &[],
        ms(&at(4, 0)).unwrap(),
    );
    let TimelineRow::Beat(fix) = &timeline.rows[0] else {
        panic!()
    };
    assert_eq!(
        (fix.end_ms - fix.start_ms, timeline.end_ms),
        (180_000, ms(&at(4, 0)).unwrap())
    );
    let mut steps = vec![step("a", "sleep", &at(1, 0), Some(&at(2, 0)), json!({}))];
    for name in ["b", "c", "d", "e", "f"] {
        steps.push(step(name, "sleep", &at(1, 0), None, json!({})));
    }
    let wide = build_timeline(
        &run("r", json!({"startedAt": at(1, 0)})),
        &steps,
        &[],
        ms(&at(0, 0)).unwrap(),
    );
    let lengths: Vec<usize> = build_feed(wide.clone())
        .iter()
        .map(|row| match row {
            FeedRow::Together(beats) => beats.len(),
            _ => 1,
        })
        .collect();
    assert_eq!(lengths, [6]);
    assert!(wide.rows.iter().all(|row| match row {
        TimelineRow::Beat(b) => b.end_ms >= b.start_ms,
        TimelineRow::Quick(q) => q.end_ms >= q.start_ms,
    }));
}

#[test]
fn reads_a_result_as_a_sentence_or_its_fields() {
    let line = |label: Option<&str>, value: &str| Line {
        label: label.map(str::to_owned),
        value: value.into(),
    };
    assert_eq!(
        result_lines(&json!("merged as ba6ac7")),
        [line(None, "merged as ba6ac7")]
    );
    assert_eq!(
        result_lines(&json!({"sent": true, "to": "everyone"})),
        [line(Some("sent"), "true"), line(Some("to"), "everyone")]
    );
    assert!(result_lines(&Value::Null).is_empty());
}

#[test]
fn reads_a_questions_title_choices_and_body() {
    let choice = |value: &str, description: Option<&str>, require_reason: bool| Choice {
        value: value.into(),
        description: description.map(str::to_owned),
        require_reason,
    };
    assert_eq!(
        read_question(&question(
            "r",
            json!({"title": "Ship it?", "choices": ["yes", 2], "data": {"body": "Diff is small."}})
        )),
        QuestionView {
            title: "Ship it?".into(),
            choices: vec![choice("yes", None, false)],
            body: Some("Diff is small.".into()),
            links: vec![]
        }
    );
    assert_eq!(
        read_question(&question("r", Value::Null)),
        QuestionView {
            title: "approve".into(),
            choices: vec![],
            body: None,
            links: vec![]
        }
    );
    assert_eq!(
        read_question(&question(
            "r",
            json!({
                "title": "Build this?",
                "choices": ["Yes", "No"],
                "choiceDetails": [{"value": "No", "description": "It is closed", "requireReason": true}],
                "links": [
                    {"label": "The request", "url": "https://example.com/1"},
                    {"label": "Script", "url": "javascript:alert(1)"},
                    {"label": "Broken", "url": "not a url"},
                    {"label": " ", "url": "https://example.com/2"},
                ],
            }),
        )),
        QuestionView {
            title: "Build this?".into(),
            choices: vec![
                choice("Yes", None, false),
                choice("No", Some("It is closed"), true)
            ],
            body: None,
            links: vec![QuestionLink {
                label: "The request".into(),
                url: "https://example.com/1".into()
            }],
        }
    );
}

#[test]
fn reads_and_owns_an_answer() {
    assert_eq!(
        answer(&json!({"choice": "Ship", "reason": " "})),
        Some(Answer {
            choice: "Ship".into(),
            reason: None,
            answered_by: None,
            answered_by_session: None,
            answered_at: None
        })
    );
    assert_eq!(
        answer(
            &json!({"choice": "Hold", "reason": "Too risky", "answeredBy": "t3 workflow signal", "answeredAt": "2026-11-24T10:00:00.000Z"})
        ),
        Some(Answer {
            choice: "Hold".into(),
            reason: Some("Too risky".into()),
            answered_by: Some("t3 workflow signal".into()),
            answered_by_session: None,
            answered_at: Some("2026-11-24T10:00:00.000Z".into()),
        })
    );
    assert_eq!(answer(&json!("done")), None);
    assert_eq!(answer(&Value::Null), None);
    let own = |result: Value, session: Option<&str>| {
        let mut fields = json!({"choice": "Yes"});
        for (k, v) in result.as_object().unwrap() {
            fields[k] = v.clone();
        }
        is_own_answer(&answer(&fields).unwrap(), session)
    };
    let browser = json!({"answeredBy": "Chrome on Linux", "answeredBySession": "session-a"});
    assert!(own(browser.clone(), Some("session-a")));
    assert!(!own(browser.clone(), Some("session-b")));
    assert!(!own(
        json!({"answeredBy": "Fix the login bug"}),
        Some("session-a")
    ));
    assert!(!own(
        json!({"answeredBy": "Chrome on Linux"}),
        Some("session-a")
    ));
    assert!(!own(json!({}), None));
    assert!(!own(browser, None));
}

fn reference(fields: Value) -> Reference {
    let mut base = json!({"kind": "issue", "key": "k", "address": {}, "title": "", "url": null, "state": null, "steps": [], "origin": "step"});
    for (key, value) in fields.as_object().unwrap() {
        base[key] = value.clone();
    }
    serde_json::from_value(base).unwrap()
}

#[test]
fn names_references_by_what_their_kind_calls_them() {
    let issue = |key: &str| {
        reference(
            json!({"key": key, "address": {"projectId": "p1", "tracker": "github", "scope": "me/app", "key": key}, "steps": ["triage"]}),
        )
    };
    let pull_request = reference(json!({
        "kind": "pullRequest", "key": "pr",
        "address": {"projectId": "p1", "host": "github.com", "repository": "me/app", "number": 418},
        "steps": ["fix", "checks"],
    }));
    let machine = reference(json!({"kind": "machine", "address": {"id": 1}, "title": "box-1"}));
    let labels: Vec<String> = [
        issue("412"),
        issue("ENG-12"),
        pull_request.clone(),
        machine.clone(),
    ]
    .iter()
    .map(reference_label)
    .collect();
    assert_eq!(labels, ["#412", "ENG-12", "#418", "box-1"]);
    assert_eq!(
        reference_label(&reference(json!({"kind": "machine"}))),
        "machine"
    );
    assert_eq!(
        reference_pull_request(&pull_request.kind, &pull_request.address).map(|p| p.number),
        Some(418)
    );
    assert!(reference_issue(&pull_request.kind, &pull_request.address).is_none());
    assert!(reference_issue("issue", &json!({"key": 1})).is_none());
    assert!(reference_issue(&machine.kind, &machine.address).is_none());
    assert_eq!(
        reference_thread_id("thread", &json!({"threadId": "t1"})).as_deref(),
        Some("t1")
    );
    let i412 = issue("412");
    assert!(reference_thread_id(&i412.kind, &i412.address).is_none());
    assert_eq!(
        reference_label(&reference(
            json!({"kind": "url", "key": "u", "url": "https://status.example.com/incidents/9"})
        )),
        "status.example.com"
    );
    assert_eq!(
        reference_label(&reference(json!({"kind": "url", "url": "not a url"}))),
        "url"
    );
    let all = [i412, pull_request.clone(), machine];
    assert_eq!(step_references(&all, "checks"), [&pull_request]);
    assert!(step_references(&all, "merge").is_empty());
}

#[test]
fn keeps_one_time_shape_down_the_column() {
    for (ms, text) in [
        (9, "0.1s"),
        (342, "0.3s"),
        (9_700, "9.7s"),
        (9_949, "9.9s"),
        (9_950, "10s"),
        (4_000, "4s"),
        (12_400, "12s"),
        (59_499, "59s"),
        (59_500, "1m 0s"),
    ] {
        assert_eq!(step_time(ms), text, "{ms}");
    }
    assert_eq!(nth_try(3), "3rd try");
    assert_eq!(nth_try(11), "11th try");
    assert_eq!(nth_try(22), "22nd try");
}

#[test]
fn formats_model_slugs_as_names() {
    assert_eq!(model_slug_name("gpt-5-codex"), "GPT-5-Codex");
    assert_eq!(model_slug_name("claude-opus-4-1"), "Claude Opus 4.1");
    assert_eq!(
        model_slug_name("claude-sonnet-4-5-20250929"),
        "Claude Sonnet 4.5 20250929"
    );
    assert_eq!(
        model_slug_name("openrouter/claude-haiku-4-5"),
        "openrouter/Claude Haiku 4.5"
    );
    assert_eq!(model_slug_name("my-model"), "my-model");
}

#[test]
fn reads_a_replys_first_sentence_as_plain_words() {
    for (input, expected) in [
        (
            "## Done\n\nI added `clamp` next to **sum**. Tests pass.",
            "I added clamp next to sum.",
        ),
        (
            "- See [the issue](https://x.test/2) first",
            "See the issue first",
        ),
        (
            "See [the issue](https://example.com/file(test)). Fixed.",
            "See the issue.",
        ),
        (
            "Check [docs](<https://example.com/a(b)>) and [fn](https://example.com/foo(bar(1)) \"title\"). Next.",
            "Check docs and fn.",
        ),
        (
            "_italic_ __bold__ *italic* **bold** (_nested_) **yes**_now_.",
            "italic bold italic bold (nested) yesnow.",
        ),
        (
            "Fixed **`foo_bar`** and _see `x`_ now.",
            "Fixed foo_bar and see x now.",
        ),
        ("#4512 is merged.\nTests pass.", "#4512 is merged."),
        ("> ## Summary\n\nAll good.", "All good."),
        ("####### Seven hashes.\nok.", "####### Seven hashes."),
        (
            "Set MY_API_KEY in src/__tests__/my_module.test.ts and a__b__c.",
            "Set MY_API_KEY in src/__tests__/my_module.test.ts and a__b__c.",
        ),
        (
            "Run `__init__`, ``*glob*`` and `[api](url)` now.",
            "Run __init__, *glob* and [api](url) now.",
        ),
        (
            "See [A [B [C]]](one) and [D [E]](two). Next.",
            "See A [B [C]] and D [E].",
        ),
        ("See [A [`x]`]](one).", "See A [x]]."),
        (
            r"See [Review \[draft\] \\ notes](one).",
            r"See Review [draft] \ notes.",
        ),
        (
            "See [Review ![draft](draft.png) notes](one).",
            "See Review draft notes.",
        ),
        (r"See [Review \![draft]](one).", "See Review ![draft]."),
        ("See ![Review [draft](one)](badge).", "See Review draft."),
        (
            "See [before ![foo [bar](one)](badge) after](outer).",
            "See [before foo bar after](outer).",
        ),
        ("```json\n{\"ok\": true}\n```\nAll good. Next.", "All good."),
        ("~~~\nconst x = 1;\n~~~\nDone.", "Done."),
        (
            "> ```sh\n> printf sample\n> ```\n\nBuild passed.",
            "Build passed.",
        ),
        (
            "> > ~~~sh\n> > > ~~~\n> > printf sample\n> > ~~~\n\nBuild passed.",
            "Build passed.",
        ),
        ("> ```sh\n> printf sample\n\nBuild passed.", "Build passed."),
        (
            "> ```sh\n> printf sample\n> ```\n>\n>     code\n> Build passed.",
            "Build passed.",
        ),
        (
            "> ```sh\n> printf sample\n> ```\n>Build passed.",
            "Build passed.",
        ),
        ("> #123 is fixed.\nTests pass.", "#123 is fixed."),
        (
            "> |x| is the absolute value of x.\nFallback.",
            "|x| is the absolute value of x.",
        ),
        ("````md\n```ts\nconst x = 1;\n```\n````\nDone.", "Done."),
        ("```ts\nconst a = 1;\nStill inside an unclosed fence.", ""),
        (
            "```foo``` is an inline code span. Next.",
            "foo is an inline code span.",
        ),
        (
            "## Report\n\n    ```\n\nDeployment succeeded.",
            "Deployment succeeded.",
        ),
        (
            "````\ncode\n    ````\nmore\n````\nDeployment succeeded.",
            "Deployment succeeded.",
        ),
        (
            "   ```ts\r\ncode\r\n   ``` \t\r\n   Deployment succeeded.",
            "Deployment succeeded.",
        ),
        (
            "## Summary\n\n    - Nested bullet item.",
            "Nested bullet item.",
        ),
    ] {
        assert_eq!(one_line(input), expected, "{input:?}");
    }
    for eol in ["\n", "\r\n", "\r"] {
        assert_eq!(
            one_line(&format!("## Report{eol}{eol}Deployment succeeded.")),
            "Deployment succeeded."
        );
        assert_eq!(
            one_line(&format!("```ts{eol}code{eol}```{eol}Build passed.")),
            "Build passed."
        );
    }
}

#[test]
fn reads_who_withdrew_a_question() {
    assert_eq!(
        withdrawal(&json!({"withdrawn": {"by": "t3 CLI", "reason": "settled elsewhere"}})),
        Some(Withdrawal {
            by: "t3 CLI".into(),
            reason: Some("settled elsewhere".into())
        })
    );
    assert_eq!(
        withdrawal(&json!({"withdrawn": {"by": "run r1", "reason": null}})),
        Some(Withdrawal {
            by: "run r1".into(),
            reason: None
        })
    );
    assert_eq!(withdrawal(&json!({"choice": "Ship"})), None);
    assert_eq!(withdrawal(&Value::Null), None);
}

fn issue_tab() -> PaneTab {
    PaneTab::Reference {
        kind: "issue".into(),
        key: "i412".into(),
    }
}

fn pull_request_tab() -> PaneTab {
    PaneTab::Reference {
        kind: "pullRequest".into(),
        key: "p418".into(),
    }
}

fn transcript_tab() -> PaneTab {
    PaneTab::Thread {
        thread: "workflow:ab".into(),
        env: Some("env-2".into()),
    }
}

#[test]
fn opens_a_tab_once_and_closing_one_shows_its_neighbour() {
    let mut state = PaneState::default();
    state = state.open(issue_tab());
    state = state.open(pull_request_tab());
    state = state.open(transcript_tab());
    assert_eq!(
        state,
        PaneState {
            tabs: vec![issue_tab(), pull_request_tab(), transcript_tab()],
            tab: None
        }
    );
    state = state.open(issue_tab());
    assert_eq!(
        state,
        PaneState {
            tabs: vec![issue_tab(), pull_request_tab(), transcript_tab()],
            tab: Some(0)
        }
    );
    state = state.close(0);
    assert_eq!(state.active(), Some(&pull_request_tab()));
    state = state.close(1);
    assert_eq!(
        state,
        PaneState {
            tabs: vec![pull_request_tab()],
            tab: None
        }
    );
    assert_eq!(state.close(0), PaneState::default());
}

#[test]
fn asking_for_the_tab_that_shows_closes_it() {
    let open = PaneState {
        tabs: vec![issue_tab(), transcript_tab()],
        tab: None,
    };
    assert_eq!(
        open.toggle(transcript_tab()),
        PaneState {
            tabs: vec![issue_tab()],
            tab: None
        }
    );
    assert_eq!(
        open.toggle(issue_tab()),
        PaneState {
            tabs: vec![issue_tab(), transcript_tab()],
            tab: Some(0)
        }
    );
}

#[test]
fn tells_a_change_on_disk_from_the_editors_own() {
    use DiskChange::*;
    assert_eq!(disk_change("B", "A", false, None), Follow);
    assert_eq!(disk_change("B", "A", true, None), Stale);
    assert_eq!(disk_change("A", "A", false, None), Ignore);
    assert_eq!(disk_change("A", "A", true, None), Settle);
    assert_eq!(disk_change("C", "A", true, Some("C")), Ignore);
    assert_eq!(disk_change("A", "A", true, Some("C")), Stale);
    let b = StaleChange {
        source: "B".into(),
        seen: 1,
    };
    assert_eq!(stale_after_save(Some(b.clone()), Some(&b)), None);
    let a = StaleChange {
        source: "A".into(),
        seen: 2,
    };
    assert_eq!(stale_after_save(Some(a.clone()), Some(&b)), Some(a.clone()));
    assert_eq!(stale_after_save(Some(a.clone()), None), Some(a));
    let b_again = StaleChange {
        source: "B".into(),
        seen: 3,
    };
    assert_eq!(
        stale_after_save(Some(b_again.clone()), Some(&b)),
        Some(b_again)
    );
}

#[test]
fn cuts_a_long_env_and_run_before_an_emoji_the_limit_would_split() {
    let env = "a".repeat(199);
    let run = "b".repeat(199);
    let search = Search::of_run(Some(&format!("{env}😀")), &format!("{run}🐛"));
    assert_eq!(search.env.as_deref(), Some(env.as_str()));
    assert_eq!(search.run.as_deref(), Some(run.as_str()));
    assert_eq!(slice_param(" "), None);
    assert_eq!(slice_param(&format!("{}x", " ".repeat(200))), None);
    assert!(std::ptr::eq(
        Search::of_run(None, "r").intern(),
        Search::of_run(None, "r").intern()
    ));
}
