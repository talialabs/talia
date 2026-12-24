//! The list by what threads need, against what the `refurnish` fork's own code makes of the same
//! threads (`tests/upstream/inbox.mjs`): the sections, their order and each one's, why a thread is
//! lifted, its row's mark and its second line.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use serde_json::{Value, json};
use talia_native_client::glance::Link;
use talia_native_client::shell::across::{Placed, merged};
use talia_native_client::shell::inbox::{
    Expiry, How, Kind, Lift, List, Mark, Section, WAITING_STEPS, first_line, first_pinned_groups,
    has_row, has_row_with, lift, line, mark, sections,
};
use talia_native_client::shell::{ShellFold, ShellView, ThreadRow};
use talia_native_client::time::Millis;
use talia_native_client::wire::ShellItem;

static ANSWERS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../upstream/expected/inbox.json")).expect("the answers")
});

fn list<'a>(value: &'a Value, what: &str) -> &'a [Value] {
    value[what].as_array().map(Vec::as_slice).expect("a list")
}

fn text<'a>(value: &'a Value, what: &str) -> &'a str {
    value[what].as_str().expect("words")
}

fn number(value: &Value, what: &str) -> Millis {
    value[what].as_i64().expect("a number")
}

fn snapshot(sequence: usize, threads: &[Value]) -> ShellItem {
    let whole = threads.iter().map(|thread| {
        let mut whole = ANSWERS["base"].clone();
        let (Some(whole_of), Some(rest)) = (whole.as_object_mut(), thread.as_object()) else {
            panic!("a thread is an object");
        };
        whole_of.extend(rest.clone());
        whole
    });
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": sequence, "archivedThreads": [],
        "projects": [{"id": "p", "title": "The project"}],
        "threads": whole.filter(|thread| thread["archivedAt"].is_null()).collect::<Vec<_>>(),
    }});
    serde_json::from_value(item).expect("a snapshot")
}

struct Server {
    fold: ShellFold,
    link: Option<Link>,
    pending: Vec<String>,
}

impl Server {
    fn hear(&mut self, sequence: usize, said: &Value) {
        self.fold.apply(snapshot(sequence, list(said, "threads")));
        self.link = match said["phase"].as_str() {
            Some("connecting") => Some(Link::Connecting),
            Some("reconnecting") => Some(Link::Reconnecting),
            Some("offline") => Some(Link::Offline),
            _ => None,
        };
        self.pending = { list(said, "pending").iter() }
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect();
    }

    fn view(&mut self, at: Millis) -> ShellView {
        while let Some(due) = self.fold.due().filter(|due| *due <= at) {
            self.fold.observe(due);
        }
        self.fold.observe(at);
        let mut view = self.fold.view();
        view.wake(at);
        for row in &mut view.threads {
            if self.pending.contains(&row.id) {
                Arc::make_mut(row).pending = true;
            }
        }
        view
    }
}

fn group_of<'a>(it: &Placed<'a>) -> Option<&'a str> {
    it.row.group.as_deref().map(|member| &*member.group.id)
}

fn key(it: &Placed<'_>) -> String {
    format!("{} {}", it.server, it.row.id)
}

fn written(found: &[Section<'_>]) -> Value {
    let keys = |rows: &[Placed<'_>]| rows.iter().map(key).collect::<Vec<_>>();
    let sections = found.iter().map(|section| {
        let groups: Vec<Value> = { section.groups.iter() }
            .map(|one| json!({"name": one.group.name, "rows": keys(&one.rows)}))
            .collect();
        json!({"kind": format!("{:?}", section.kind), "groups": groups, "rows": keys(&section.rows)})
    });
    sections.collect()
}

/// Every step of every story: its name and the time, the servers, and what is expected.
fn each(
    mut look: impl FnMut(
        &str,
        &Value,
        &Value,
        &BTreeMap<String, ShellView>,
        &dyn Fn(&str) -> Option<Link>,
    ),
) {
    for story in list(&ANSWERS, "stories") {
        let mut servers: BTreeMap<String, Server> = BTreeMap::new();
        for (index, step) in list(story, "steps").iter().enumerate() {
            let at = number(step, "at");
            for (name, said) in step["servers"].as_object().into_iter().flatten() {
                let server = servers.entry(name.clone()).or_insert_with(|| Server {
                    fold: ShellFold::default(),
                    link: None,
                    pending: Vec::new(),
                });
                // What it waits for is over before it says something new.
                while let Some(due) = server.fold.due().filter(|due| *due <= at) {
                    server.fold.observe(due);
                }
                server.hear(index + 1, said);
            }
            let views = { servers.iter_mut() }
                .map(|(name, server)| (name.clone(), server.view(at)))
                .collect();
            let name = format!("{}, step {index}", text(story, "name"));
            look(&name, story, step, &views, &|server| servers[server].link);
        }
    }
}

fn placed(views: &BTreeMap<String, ShellView>) -> Vec<Placed<'_>> {
    // The other way round than they were asked for: the order is the list's own.
    let lists = views.iter().rev();
    merged(
        lists.map(|(server, view)| (server.as_str(), &view.threads[..])),
        |_, _| true,
    )
}

fn how(story: &Value) -> List {
    match text(story, "mode") {
        "folders" => List::Folders,
        mode => List::Sections {
            working: mode == "working",
        },
    }
}

#[test]
fn the_sections_and_their_order_are_refurnishs() {
    let mut wrong = Vec::new();
    let mut seen = 0;
    each(|name, story, step, views, _| {
        let pinned: Vec<String> = { list(story, "pinnedGroups").iter() }
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect();
        let visible = placed(views);
        let how = How {
            list: how(story),
            pinned_groups: &pinned,
            before: number(story, "expiredBefore"),
            drafts: false,
            older_settled: false,
            now: number(step, "at"),
        };
        let found = json!({
            "sections": written(&sections(&visible, group_of, &how)),
            "firstPinned": first_pinned_groups(&visible, group_of),
        });
        let expected = json!({
            "sections": step["sections"],
            "firstPinned": step["firstPinned"],
        });
        if found != expected {
            wrong.push(format!("{name}:\n  {found}\nnot\n  {expected}"));
        }
        seen += 1;
    });
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    assert!(seen > 20, "{seen}");
}

#[test]
fn a_rows_lift_mark_and_second_line_are_refurnishs() {
    let mut wrong = Vec::new();
    let mut seen = 0;
    each(|name, story, step, views, link| {
        let (before, now) = (number(story, "expiredBefore"), number(step, "at"));
        let visible = placed(views);
        assert_eq!(
            visible.len(),
            step["rows"].as_object().map_or(0, |rows| rows.len()),
            "{name}"
        );
        for it in &visible {
            let link = link(it.server);
            let lifted = lift(it.row, before, now).map(|(why, at)| match why {
                Lift::Needs => json!(["needs", at]),
                Lift::Unread => json!(["unread", at]),
            });
            let mark = mark(it.row, link, before, now).map(|mark| match mark {
                Mark::Needs => "needs",
                Mark::Failed => "failed",
                Mark::Unread => "unread",
                Mark::Working => "working",
                Mark::Waiting => "waiting",
                Mark::NoWifi => "disconnected",
            });
            let line = line(it.row, link, before, now);
            let project = Some("The project");
            let found = json!([
                lifted,
                mark,
                line.words(None, project),
                line.words(Some("The words"), project),
            ]);
            let expected = &step["rows"][key(it)];
            if found != *expected {
                wrong.push(format!("{name}: {}: {found}, not {expected}", key(it)));
            }
            seen += 1;
        }
    });
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    assert!(seen > 500, "{seen}");
}

#[test]
fn the_first_line_of_an_error_is_refurnishs() {
    for case in list(&ANSWERS, "lines") {
        let given = case[0].as_str().expect("a text");
        assert_eq!(json!(first_line(given)), case[1], "{given:?}");
    }
}

#[test]
fn what_is_unread_expires_after_six_hours_without_use() {
    let mut kept = None;
    for step in list(&ANSWERS, "used") {
        let at = number(step, "at");
        kept = Expiry::used(kept, at).or(kept);
        let expected = Expiry {
            last_used: number(step, "lastActiveAt"),
            before: number(step, "expiredBefore"),
        };
        assert_eq!(kept, Some(expected), "{at}");
    }
}

/// What has no thread is there all the same, at its place.
#[test]
fn drafts_and_settled_threads_not_sent_yet_have_their_sections() {
    let how = |list| How {
        list,
        pinned_groups: &[],
        before: 0,
        drafts: true,
        older_settled: true,
        now: 0,
    };
    for list in [List::Folders, List::Sections { working: true }] {
        let found = sections(&[], group_of, &how(list));
        let kinds: Vec<Kind> = found.iter().map(|section| section.kind).collect();
        assert_eq!(kinds, [Kind::Drafts, Kind::Settled]);
    }
    let row = Arc::new(talia_native_client::shell::ThreadRow::sample(
        "a",
        "A",
        "p",
        talia_native_client::shell::ThreadState::Idle,
        1,
    ));
    let runs = Arc::new(talia_native_client::shell::ThreadRow::sample(
        "b",
        "B",
        "p",
        talia_native_client::shell::ThreadState::Working,
        1,
    ));
    let visible = [&row, &runs].map(|row| Placed {
        server: "here",
        row,
    });
    let found = sections(&visible, group_of, &how(List::Sections { working: true }));
    let kinds: Vec<Kind> = found.iter().map(|section| section.kind).collect();
    let expected = [Kind::Idle, Kind::Drafts, Kind::Working, Kind::Settled];
    assert_eq!(kinds, expected);
}

/// Both answers to whether a waiting step is listed, and the one that is in use.
#[test]
fn a_workflows_step_has_a_row_only_while_it_waits() {
    let step = |waits: bool| {
        let mut said = json!({"id": "step", "lineage": {"workflowStep": true}});
        if waits {
            said["pendingRuntimeRequest"] = json!({"kind": "command"});
        }
        let mut fold = ShellFold::default();
        fold.apply(snapshot(1, &[said, json!({"id": "plain"})]));
        fold.view()
    };
    let rows = |view: &ShellView, has: &dyn Fn(&ThreadRow) -> bool| -> Vec<String> {
        { view.threads.iter() }
            .filter(|row| has(row))
            .map(|row| row.id.clone())
            .collect()
    };
    let (quiet, waiting) = (step(false), step(true));
    for answer in [true, false] {
        let has = |row: &ThreadRow| has_row_with(row, answer);
        assert_eq!(rows(&quiet, &has), ["plain"]);
        assert_eq!(
            rows(&waiting, &has).contains(&"step".to_owned()),
            answer,
            "with waiting steps: {answer}"
        );
        assert!(rows(&waiting, &has).contains(&"plain".to_owned()));
    }
    assert_eq!(
        rows(&waiting, &has_row),
        rows(&waiting, &|row| has_row_with(row, WAITING_STEPS))
    );
}
