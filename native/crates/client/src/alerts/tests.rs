//! The decision when to tell, as `ThreadNotificationCoordinator.logic.ts` and what it stands on
//! make it.

use super::*;
use crate::shell::ThreadState;

const START: &str = "2026-03-01T10:00:00Z";
const END: &str = "2026-03-01T10:05:00Z";
const LATER: &str = "2026-03-01T10:09:00Z";

fn at(time: &str) -> Millis {
    millis(time).expect("a time")
}

/// A thread as the server sends one, from the fields that matter.
fn facts(fields: &Value) -> Facts {
    let mut thread = json!({
        "id": "t1",
        "status": "idle",
        "updatedAt": START,
    });
    for (key, value) in fields.as_object().expect("an object") {
        thread[key] = value.clone();
    }
    let thread: Thread = serde_json::from_value(thread).expect("a thread");
    Facts::of(&thread)
}

fn row(id: &str, fields: &Value) -> Arc<ThreadRow> {
    let mut row = ThreadRow::sample(id, "Fix the flaky test", "atlas", ThreadState::Idle, 0);
    row.facts = facts(fields);
    Arc::new(row)
}

fn running() -> Value {
    json!({"status": "running", "latestRunId": "r1", "activityRunStatus": "running"})
}

fn completed(time: &str) -> Value {
    json!({"status": "completed", "latestRunId": "r1", "latestRunCompletedAt": time})
}

fn asking(kind: &str, request: &str) -> Value {
    let mut fields = running();
    fields["pendingRuntimeRequest"] = json!({"id": request, "kind": kind, "createdAt": START});
    fields
}

fn with(mut fields: Value, more: Value) -> Value {
    for (key, value) in more.as_object().expect("an object") {
        fields[key] = value.clone();
    }
    fields
}

/// One thread after the other, each the list at that moment: what each step told.
fn told(steps: &[Value]) -> Vec<Vec<&'static str>> {
    let mut watch = Watch::default();
    let now = at(LATER);
    steps
        .iter()
        .map(|fields| {
            let alerts = watch.list(&[row("t1", fields)], now);
            alerts.iter().map(Alert::title).collect()
        })
        .collect()
}

const NOTHING: [&str; 0] = [];

#[test]
fn a_turn_that_ends_is_told_once() {
    let steps = told(&[running(), completed(END), completed(END)]);
    assert_eq!(steps, [vec![], vec!["Thread completed"], vec![]]);
}

#[test]
fn what_was_so_when_the_app_started_is_not_told() {
    let waiting = asking("command", "q1");
    assert_eq!(told(&[waiting.clone(), waiting]), [NOTHING, NOTHING]);
    assert_eq!(told(&[completed(END), completed(END)]), [NOTHING, NOTHING]);
}

#[test]
fn each_request_is_told_once() {
    let steps = told(&[
        running(),
        asking("command", "q1"),
        running(),
        asking("command", "q1"),
        asking("user_input", "q2"),
    ]);
    assert_eq!(
        steps,
        [
            vec![],
            vec!["Approval needed"],
            vec![],
            // The thread stopped needing attention, so what comes back is new.
            vec!["Approval needed"],
            vec!["Input needed"],
        ]
    );
}

#[test]
fn a_failure_is_told_and_a_usage_limit_by_its_name() {
    let failed = json!({"status": "failed", "latestRunId": "r1", "latestRunCompletedAt": END});
    let limited = with(failed.clone(), json!({"lastErrorClass": "usage_limit"}));
    let steps = told(&[running(), failed.clone(), failed]);
    assert_eq!(steps, [vec![], vec!["Thread failed"], vec![]]);
    assert_eq!(
        told(&[running(), limited]),
        [vec![], vec!["Usage limit reached"]]
    );
}

#[test]
fn a_guest_and_a_wait_for_the_user_are_told() {
    let guest = with(completed(END), json!({"pendingGuestMessageCount": 1}));
    assert_eq!(told(&[running(), guest]), [vec![], vec!["Guest request"]]);
    let task = json!({"taskId": "w1", "kind": "monitor", "needsUserAction": true});
    let action = with(running(), json!({"pendingBackgroundTasks": [task]}));
    assert_eq!(told(&[running(), action]), [vec![], vec!["Input needed"]]);
    // An expired login is no question of the agent's.
    let login = told(&[running(), asking("auth_refresh", "q1")]);
    assert_eq!(login, [NOTHING, NOTHING]);
}

#[test]
fn a_run_the_user_stopped_or_a_quiet_one_is_not_told() {
    for silent in ["latestRunStopRequested", "latestRunQuiet"] {
        let end = with(completed(END), json!({ silent: true }));
        assert_eq!(told(&[running(), end]), [NOTHING, NOTHING], "{silent}");
    }
}

#[test]
fn a_snooze_silences_a_completion_and_not_what_asks() {
    let asleep = json!({"snoozedUntil": "2026-03-02T10:00:00Z", "snoozedAt": START});
    let done = with(completed(END), asleep.clone());
    assert_eq!(told(&[running(), done]), [NOTHING, NOTHING]);
    let asks = with(asking("command", "q1"), asleep);
    assert_eq!(told(&[running(), asks]), [vec![], vec!["Approval needed"]]);
    // A completion that landed while it slept stays quiet when it is heard of after waking.
    let woken = with(
        completed(END),
        json!({"snoozedUntil": "2026-03-01T10:07:00Z", "snoozedAt": START}),
    );
    assert_eq!(told(&[running(), woken]), [NOTHING, NOTHING]);
}

#[test]
fn background_work_holds_the_completion_until_it_ends() {
    let task = json!({"taskId": "s1", "kind": "subagent"});
    let held = with(completed(END), json!({"pendingBackgroundTasks": [task]}));
    let steps = told(&[running(), held, completed(END)]);
    assert_eq!(steps, [vec![], vec![], vec!["Thread completed"]]);
}

#[test]
fn a_progress_wake_of_a_monitor_is_not_told_but_a_watched_pull_request_is() {
    let wake = |task: &str| {
        let task = json!({"taskId": task, "kind": "monitor"});
        with(
            completed(END),
            json!({"latestRunBackgroundWake": true, "pendingBackgroundTasks": [task]}),
        )
    };
    let mut watch = Watch::default();
    let now = at(LATER);
    watch.list(&[row("t1", &running())], now);
    assert_eq!(watch.list(&[row("t1", &wake("m1"))], now), []);
    assert_eq!(watch.next_due(), None);
    assert_eq!(
        watch.list(&[row("t1", &wake("pull-request-watch:7"))], now),
        []
    );
    assert_eq!(watch.next_due(), Some(now + GRACE));
}

#[test]
fn a_completion_by_a_wake_waits_out_its_grace() {
    let woke = with(completed(END), json!({"latestRunBackgroundWake": true}));
    let mut watch = Watch::default();
    let now = at(LATER);
    watch.list(&[row("t1", &running())], now);
    assert_eq!(watch.list(&[row("t1", &woke)], now), []);
    // More of the same completion keeps the grace running from when it began.
    assert_eq!(watch.list(&[row("t1", &woke)], now + 1_000), []);
    assert_eq!(watch.due(now + GRACE - 1), []);
    let told: Vec<_> = watch.due(now + GRACE).iter().map(Alert::title).collect();
    assert_eq!(told, ["Thread completed"]);
    assert_eq!(watch.due(now + 2 * GRACE), []);
    assert_eq!(watch.list(&[row("t1", &woke)], now + 2 * GRACE), []);
}

#[test]
fn a_new_run_inside_the_grace_ends_it() {
    let woke = with(completed(END), json!({"latestRunBackgroundWake": true}));
    let mut watch = Watch::default();
    let now = at(LATER);
    watch.list(&[row("t1", &running())], now);
    watch.list(&[row("t1", &woke)], now);
    watch.list(&[row("t1", &running())], now + 1_000);
    assert_eq!(watch.next_due(), None);
    assert_eq!(watch.due(now + GRACE), []);
}

#[test]
fn while_the_list_is_stale_the_grace_waits_for_it() {
    let woke = with(completed(END), json!({"latestRunBackgroundWake": true}));
    let mut watch = Watch::default();
    let now = at(LATER);
    let rows = [row("t1", &woke)];
    watch.list(&[row("t1", &running())], now);
    watch.list(&rows, now);
    watch.pause();
    assert_eq!(watch.next_due(), None);
    assert_eq!(watch.due(now + 60_000), []);
    // The same list again, live: the grace starts over.
    assert_eq!(watch.list(&rows, now + 60_000), []);
    assert_eq!(watch.next_due(), Some(now + 60_000 + GRACE));
}

fn child(relationship: &str, fields: Value) -> Value {
    let lineage = json!({"parentThreadId": "p", "relationshipToParent": relationship});
    with(fields, json!({"lineage": lineage}))
}

/// What a parent and its child tell when the child goes from `before` to `after`.
fn family(parent: &Value, before: &Value, after: &Value) -> Vec<(String, &'static str)> {
    let mut watch = Watch::default();
    let now = at(LATER);
    watch.list(&[row("p", parent), row("c", before)], now);
    let alerts = watch.list(&[row("p", parent), row("c", after)], now);
    let titles = alerts.iter().map(|one| (one.thread.clone(), one.title()));
    titles.collect()
}

#[test]
fn a_subagents_approval_is_told_on_the_thread_that_started_it() {
    let quiet = child("subagent", running());
    let asks = child("subagent", asking("command", "q1"));
    let told = family(&running(), &quiet, &asks);
    assert_eq!(told, [("p".to_owned(), "Approval needed")]);
    // A provider's own subagent asks on its parent itself.
    let native = with(asks, json!({"creationSource": "provider"}));
    assert_eq!(family(&running(), &quiet, &native), []);
}

#[test]
fn a_subagents_question_is_the_running_coordinators_to_answer() {
    let quiet = child("subagent", running());
    let asks = child("subagent", asking("user_input", "q1"));
    assert_eq!(family(&running(), &quiet, &asks), []);
    // One that stopped without taking it up leaves it to the user.
    let stopped = json!({
        "status": "idle", "latestRunId": "r0", "latestRunRequestedAt": LATER,
        "latestRunCompletedAt": LATER,
    });
    let told = family(&stopped, &quiet, &asks);
    assert_eq!(told, [("p".to_owned(), "Input needed")]);
}

#[test]
fn a_side_chats_question_is_told_on_its_thread_and_it_has_none_of_its_own() {
    let side = |fields: Value| {
        let lineage = json!({"parentThreadId": "p", "sideChat": true});
        with(fields, json!({"lineage": lineage}))
    };
    let told = family(
        &completed(END),
        &side(running()),
        &side(asking("user_input", "q1")),
    );
    assert_eq!(told, [("p".to_owned(), "Input needed")]);
    let done = family(&running(), &side(running()), &side(completed(END)));
    assert_eq!(done, []);
}

#[test]
fn the_devices_choice_is_kept_and_off_until_made() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().join("app"));
    assert_eq!(store.alerts(), Preferences::default());
    assert!(!store.alerts().posts(Kind::Input));
    let chosen = Preferences {
        mode: Mode::WithSound,
        only_when_needed: true,
        in_app: true,
        join_requests: true,
    };
    let before = store.alerts();
    store.change_alerts(before, chosen).expect("kept");
    assert_eq!(store.alerts(), chosen);
    assert!(chosen.posts(Kind::Input));
    assert!(!chosen.posts(Kind::Completion));
}

/// Lists of threads as they change, and what the web app's own coordinator tells of them
/// (`tests/upstream/alerts.mjs`).
#[test]
fn what_is_told_is_what_the_web_app_tells() {
    let cases = include_str!("../../tests/upstream/expected/alerts.json");
    let cases: Vec<Vec<Value>> = serde_json::from_str(cases).expect("the cases");
    let mut wrong = Vec::new();
    for (case, steps) in cases.iter().enumerate() {
        let mut watch = Watch::default();
        let mut now = at("2026-03-01T10:30:00.000Z");
        let mut rows: HashMap<String, Arc<ThreadRow>> = HashMap::new();
        for (index, step) in steps.iter().enumerate() {
            let alerts = if step["pause"] == true {
                watch.pause();
                Vec::new()
            } else if let Some(wait) = step["wait"].as_i64() {
                now += wait;
                watch.due(now)
            } else {
                for (id, fields) in step["set"].as_object().expect("threads") {
                    rows.insert(id.clone(), row(id, fields));
                }
                let listed: Vec<_> = step["ids"]
                    .as_array()
                    .expect("ids")
                    .iter()
                    .map(|id| Arc::clone(&rows[id.as_str().expect("an id")]))
                    .collect();
                watch.list(&listed, now)
            };
            let mut told: Vec<String> = alerts
                .iter()
                .map(|one| format!("{}: {}", one.thread, one.title()))
                .collect();
            told.sort();
            if json!(told) != step["told"] {
                wrong.push(format!(
                    "case {case} step {index}: {told:?}, not {}",
                    step["told"]
                ));
                break;
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} cases differ:\n{}",
        wrong.len(),
        cases.len(),
        wrong[..wrong.len().min(10)].join("\n")
    );
}

/// The thread of a report is in no list, and its box says how far it is.
#[test]
fn the_thread_of_a_report_is_told_by_its_box() {
    let mut watch = Watch::default();
    let row = |fields: &Value| {
        row(
            "report-box:1",
            &with(fields.clone(), json!({"id": "report-box:1"})),
        )
    };
    assert!(watch.list(&[row(&running())], at(LATER)).is_empty());
    assert!(watch.list(&[row(&completed(END))], at(LATER)).is_empty());
    assert!(spoken(&[row(&running())], at(LATER)).is_empty());
}
