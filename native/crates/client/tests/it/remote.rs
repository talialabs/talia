//! What a row says of the work it gave to other servers, against the `refurnish` fork's own code
//! (`tests/upstream/remote.mjs`).

use std::collections::BTreeMap;

use serde_json::{Value, json};
use talia_native_client::glance::{Link, Mark, shown};
use talia_native_client::shell::inbox::{Kind, Line, List, line, section_of};
use talia_native_client::shell::remote::{Server, rows};
use talia_native_client::shell::{ShellFold, ShellView};
use talia_native_client::time::Millis;

/// The scripts' `NOW`.
const NOW: Millis = 1_798_027_200_000;

fn view(base: &Value, threads: &Value) -> ShellView {
    let whole: Vec<Value> = { threads.as_array().into_iter().flatten() }
        .map(|thread| {
            let mut whole = base.clone();
            let (Some(all), Some(own)) = (whole.as_object_mut(), thread.as_object()) else {
                panic!("a thread is an object");
            };
            all.extend(own.clone());
            whole
        })
        .collect();
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": [{"id": "p", "title": "The project"}], "threads": whole,
    }});
    let mut fold = ShellFold::default();
    fold.apply(serde_json::from_value(item).expect("a snapshot"));
    fold.observe(NOW);
    let mut view = fold.view();
    view.wake(NOW);
    view
}

fn status(mark: Option<Mark>) -> &'static str {
    match mark {
        None | Some(Mark::Done | Mark::Woke) => "ready",
        Some(Mark::Working | Mark::Goal) => "working",
        Some(Mark::Waiting) => "waiting",
        Some(Mark::Approval) => "approval",
        Some(Mark::Input) => "input",
        Some(Mark::NeedsYou) => "action",
        Some(Mark::Request) => "request",
        Some(Mark::Failed) => "failed",
        Some(Mark::Offline) => "offline",
        Some(Mark::Reconnecting) => "reconnecting",
        Some(other) => panic!("no story has {other:?}"),
    }
}

#[test]
fn a_row_works_and_asks_with_its_tasks_on_other_servers() {
    let answers: Value =
        serde_json::from_str(include_str!("../upstream/expected/remote.json")).expect("answers");
    let mut looked = 0;
    let mut wrong = Vec::new();
    for story in answers["stories"].as_array().expect("stories") {
        let name = &story["name"];
        let servers: BTreeMap<&str, (ShellView, Option<Link>)> =
            { story["servers"].as_object().expect("servers").iter() }
                .map(|(id, server)| {
                    let link = match server["phase"].as_str() {
                        Some("connected") => None,
                        Some("offline") => Some(Link::Offline),
                        _ => Some(Link::Reconnecting),
                    };
                    (
                        id.as_str(),
                        (view(&answers["base"], &server["threads"]), link),
                    )
                })
                .collect();
        let list: Vec<Server<'_>> = { servers.iter() }
            .map(|(id, (view, link))| Server {
                id,
                view,
                connected: link.is_none(),
            })
            .collect();
        let changed = rows(&list);
        for (key, expected) in story["rows"].as_object().expect("rows") {
            let (server, id) = key.split_once(' ').expect("a key");
            let (view, link) = &servers[server];
            let row = changed.get(&(server.to_owned(), id.to_owned()));
            let row = row.or_else(|| view.thread(id)).expect("a row");
            let asks = row.asking.as_ref().map(|asking| {
                if asking.approval {
                    "approval"
                } else {
                    "user_input"
                }
            });
            let list = List::Sections { working: true };
            // What is settled is in no other section, whatever it does.
            let works = !row.settled && section_of(row, false, list, 0, NOW) == Kind::Working;
            let mut found = json!({
                "asks": asks,
                "status": status(shown(row, *link).mark),
                "works": works,
            });
            let mut wanted = expected.clone();
            if row.settled {
                wanted["works"] = json!(false);
            }
            let newest = wanted.as_object_mut().and_then(|one| one.remove("newest"));
            // The row of one that asks itself says that.
            if let Line::Asks {
                server: on,
                thread,
                child: Some(child),
                ..
            } = line(row, *link, 0, NOW)
            {
                found["newest"] = json!([on.as_deref().unwrap_or(server), thread, child]);
                wanted["newest"] = newest.unwrap_or_default();
            }
            looked += 1;
            if found != wanted {
                wrong.push(format!("{name} {key}: {found}, not {wanted}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {looked}:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert!(looked > 200, "{looked} rows");
}

#[test]
fn servers_that_gave_each_other_nothing_change_no_row() {
    let empty = ShellView::default();
    let server = Server {
        id: "a",
        view: &empty,
        connected: true,
    };
    assert!(rows(&[server]).is_empty());
}
