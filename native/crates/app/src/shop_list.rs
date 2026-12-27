//! The list of threads beside the website's pictures: a shop's work on two machines, some of it
//! pinned, some in groups. Made-up data, read from the wire as the servers would say it.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::Machine;
use talia_native_client::shell::{ShellFold, ShellView};
use talia_native_client::wire::ShellItem;

use crate::app::{App, Screen};
use crate::panes_scenes::{PROJECTS, config};
use crate::scenes::NOW;
use crate::spread_scenes;

const BUILD: (&str, &str) = ("env-build", "Build server");
const STUDIO: (&str, &str) = ("env-studio", "Studio Mac");

/// The noon at which all scenes play, in seconds of its day.
const NOON: i64 = 12 * 60 * 60;

/// How a thread is doing, with the seconds since that began.
#[derive(Clone, Copy)]
pub(crate) enum Doing {
    Works(i64),
    Asks(i64),
    /// Work it left running is awaited.
    Waits(i64),
    /// Done, and nobody has looked.
    Done(i64),
    Seen(i64),
    Snoozed,
    Settled,
}

/// Where the list has it.
#[derive(Clone, Copy)]
pub(crate) enum Place {
    /// Among the pinned, in the order of the letters.
    Pinned(char),
    Group(&'static str),
    Plain,
}

#[derive(Clone, Copy)]
pub(crate) struct Entry {
    pub id: &'static str,
    pub title: &'static str,
    /// Which of [`PROJECTS`].
    pub project: usize,
    pub branch: &'static str,
    pub agent: &'static str,
    pub model: &'static str,
    pub doing: Doing,
    pub place: Place,
    /// How many pull requests it has, or one with this number from 100 on, and whether all are merged.
    pub pulls: (u64, bool),
    pub agents: u64,
}

const CLAUDE: Entry = Entry {
    id: "",
    title: "",
    project: 0,
    branch: "main",
    agent: "claudeAgent",
    model: "claude-opus-5-5",
    doing: Doing::Seen(60),
    place: Place::Plain,
    pulls: (0, false),
    agents: 0,
};

const SPARE: Entry = Entry {
    agent: "claude_spare",
    ..CLAUDE
};

const REQUESTS: &str = "Customer requests";
const OPEN_SOURCE: &str = "Open source";
const LATER: &str = "After the holidays";

/// On the server.
const ON_BUILD: [Entry; 11] = [
    Entry {
        id: "release",
        title: "Release 2.4 to production",
        doing: Doing::Asks(180),
        place: Place::Pinned('f'),
        pulls: (4, false),
        ..CLAUDE
    },
    Entry {
        id: "postgres",
        title: "Upgrade to Postgres 18",
        project: 1,
        doing: Doing::Waits(75),
        place: Place::Pinned('h'),
        pulls: (12, false),
        agents: 2,
        ..CLAUDE
    },
    Entry {
        id: "safari",
        title: "Fix the login on Safari",
        doing: Doing::Done(660),
        pulls: (161, false),
        ..CLAUDE
    },
    Entry {
        id: "limits",
        title: "Rate limits for the public API",
        project: 1,
        doing: Doing::Seen(1560),
        pulls: (5, true),
        ..SPARE
    },
    Entry {
        id: "tables",
        title: "Tables that sort by themselves",
        doing: Doing::Works(420),
        place: Place::Group(OPEN_SOURCE),
        ..CLAUDE
    },
    Entry {
        id: "sizes",
        title: "Smaller product pictures",
        doing: Doing::Works(510),
        ..SPARE
    },
    Entry {
        id: "spanish",
        title: "Translate the shop into Spanish",
        doing: Doing::Works(1100),
        agent: "codex",
        model: "gpt-6-sol",
        ..CLAUDE
    },
    Entry {
        id: "emails",
        title: "New order emails",
        doing: Doing::Snoozed,
        ..CLAUDE
    },
    Entry {
        id: "logs",
        title: "Keep logs for a month",
        project: 1,
        doing: Doing::Snoozed,
        ..CLAUDE
    },
    Entry {
        id: "wishlist",
        title: "Wish lists to share",
        doing: Doing::Seen(9000),
        place: Place::Group(LATER),
        ..CLAUDE
    },
    Entry {
        id: "stock",
        title: "Tell when it is back in stock",
        project: 1,
        doing: Doing::Seen(9600),
        place: Place::Group(LATER),
        ..CLAUDE
    },
];

/// On the laptop.
const ON_STUDIO: [Entry; 6] = [
    Entry {
        id: "sale",
        title: "Plan the spring sale",
        doing: Doing::Works(1680),
        place: Place::Pinned('g'),
        agents: 8,
        ..CLAUDE
    },
    Entry {
        id: "invoices",
        title: "Invoices as a PDF",
        project: 1,
        doing: Doing::Works(300),
        place: Place::Group(REQUESTS),
        ..SPARE
    },
    Entry {
        id: "gifts",
        title: "Gift cards",
        doing: Doing::Works(840),
        place: Place::Group(REQUESTS),
        ..SPARE
    },
    Entry {
        id: "icons",
        title: "Icons for the design kit",
        doing: Doing::Seen(2400),
        place: Place::Group(OPEN_SOURCE),
        ..SPARE
    },
    Entry {
        id: "reviews",
        title: "Reviews with pictures",
        doing: Doing::Seen(9900),
        place: Place::Group(LATER),
        ..SPARE
    },
    Entry {
        id: "fonts",
        title: "Try another font",
        doing: Doing::Snoozed,
        ..CLAUDE
    },
];

/// How many old threads each of the two has.
const SETTLED: [usize; 2] = [186, 44];

/// Lists `open`, the threads that the panes show, before those of `also` on two machines. What
/// works alone, what is snoozed and what is settled is always there, on the closed shelves.
pub(crate) fn list(app: &mut App, dark: bool, open: &[Entry], also: &[&str]) {
    let of = |entries: &[Entry]| -> Vec<Entry> {
        let shelved = |entry: &Entry| {
            matches!(entry.place, Place::Plain)
                && matches!(entry.doing, Doing::Works(_) | Doing::Snoozed)
        };
        let later = |entry: &Entry| matches!(entry.place, Place::Group(LATER));
        { entries.iter().copied() }
            .filter(|entry| shelved(entry) || later(entry) || also.contains(&entry.id))
            .filter(|entry| open.iter().all(|one| one.id != entry.id))
            .collect()
    };
    let here = [open.to_vec(), of(&ON_BUILD)].concat();
    let (Some(here), Some(there)) = (
        view("build", &here, SETTLED[0]),
        view("studio", &of(&ON_STUDIO), SETTLED[1]),
    ) else {
        return;
    };
    let mine = std::mem::replace(&mut app.screen, Screen::Pairing(Box::default()));
    let mut studio = spread_scenes::tower(app, dark);
    app.screen = mine;
    // By the real clock the work would go on since the day of the scenes.
    app.stop_time(NOW);
    let Some(main) = app.main_mut() else { return };
    for (screen, (id, label), shell, icon) in [
        (main, BUILD, here, "server"),
        (&mut *studio, STUDIO, there, "laptop"),
    ] {
        screen.environment = label.into();
        screen.quotes.environment = id.into();
        screen.origin = known((id, label)).origin;
        screen.view.shell = Arc::new(shell);
        let mut config = config();
        config["environment"] = json!({"label": label});
        config["settings"] = json!({"threadGroupsEnabled": true, "environmentIcon": icon});
        screen.set_config(&config);
    }
    app.machines.known = vec![known(BUILD), known(STUDIO)];
    app.machines.current = Some(BUILD.0.to_owned());
    app.machines.hold_screen(STUDIO.0, studio);
    app.hold_groups_closed(&[LATER]);
}

fn known((id, label): (&str, &str)) -> Machine {
    Machine {
        environment_id: id.to_owned(),
        label: label.to_owned(),
        origin: format!("https://{id}.example.test"),
        current: id == BUILD.0,
    }
}

fn view(server: &str, entries: &[Entry], settled: usize) -> Option<ShellView> {
    let old = (0..settled).map(|at| {
        thread(
            &Entry {
                title: "An older thread",
                doing: Doing::Settled,
                ..CLAUDE
            },
            &format!("{server}-old-{at}"),
        )
    });
    let threads: Vec<Value> = { entries.iter() }
        .map(|entry| thread(entry, entry.id))
        .chain(old)
        .collect();
    let project = |(id, title): (&str, &str)| json!({"id": id, "title": title, "workspaceRoot": format!("/work/{}", title.to_lowercase())});
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 2, "archivedThreads": [],
        "projects": PROJECTS.map(project), "threads": threads,
    }});
    let mut fold = ShellFold::default();
    fold.apply(serde_json::from_value::<ShellItem>(item).ok()?);
    Some(fold.view())
}

fn thread(entry: &Entry, id: &str) -> Value {
    let mut thread = json!({
        "id": id, "projectId": PROJECTS[entry.project].0, "title": entry.title,
        "modelSelection": {"instanceId": entry.agent, "model": entry.model},
        "runtimeMode": "full-access", "interactionMode": "default",
        "branch": entry.branch, "worktreePath": format!("/work/{}", entry.branch.replace('/', "-")),
        "createdAt": ago(NOON - 60), "updatedAt": ago(60), "status": "idle",
        "pullRequests": pulls(entry), "runningSubagentCount": entry.agents,
    });
    let more = match entry.doing {
        Doing::Works(for_) => running(for_),
        Doing::Asks(for_) => {
            let mut run = running(for_);
            run["pendingRuntimeRequest"] = json!({"id": "q", "kind": "command_approval"});
            // With full access nothing is asked.
            run["runtimeMode"] = json!("approval-required");
            run
        }
        Doing::Waits(for_) => {
            let mut run = ended(for_);
            run["lastVisitedAt"] = json!(ago(0));
            run["pendingBackgroundTasks"] =
                json!([{"taskId": "t", "kind": "background_task", "awaited": true}]);
            run
        }
        Doing::Done(for_) => {
            let mut run = ended(for_);
            run["lastVisitedAt"] = json!(ago(for_ + 240));
            run
        }
        Doing::Seen(for_) => {
            let mut run = ended(for_);
            run["lastVisitedAt"] = json!(ago(0));
            run
        }
        Doing::Snoozed => json!({
            "snoozedAt": ago(3600), "snoozedUntil": "2026-12-28T09:00:00Z",
        }),
        Doing::Settled => json!({"settledOverride": "settled", "settledAt": ago(3600)}),
    };
    let place = match entry.place {
        Place::Pinned(key) => json!({"pinnedAt": ago(3600), "pinOrderKey": key.to_string()}),
        Place::Group(name) => json!({"group": {"id": name, "name": name}}),
        Place::Plain => json!({}),
    };
    if let Some(thread) = thread.as_object_mut() {
        for more in [more, place] {
            if let Value::Object(more) = more {
                thread.extend(more);
            }
        }
    }
    thread
}

fn running(for_: i64) -> Value {
    json!({"status": "running", "latestRunId": "r", "activeRunId": "r",
        "latestRunStartedAt": ago(for_)})
}

fn ended(for_: i64) -> Value {
    json!({"status": "completed", "latestRunId": "r",
        "latestRunStartedAt": ago(for_ + 240), "latestRunCompletedAt": ago(for_)})
}

fn pulls(entry: &Entry) -> Vec<Value> {
    let (count, merged) = entry.pulls;
    let numbers = if count < 100 {
        140..140 + count
    } else {
        count..count + 1
    };
    let one = |number: u64| {
        json!({
            "host": "example.com", "repository": "example/shop", "number": number,
            "url": format!("https://example.com/example/shop/pull/{number}"),
            "source": "agent", "linkedAt": ago(7200), "stack": null,
            "snapshot": {
                "title": entry.title, "state": if merged { "merged" } else { "open" },
                "isDraft": false, "headBranch": format!("part-{number}"), "baseBranch": "main",
            },
        })
    };
    numbers.map(one).collect()
}

/// So many seconds before noon.
fn ago(seconds: i64) -> String {
    let at = NOON - seconds;
    let (hours, minutes, seconds) = (at / 3600, at / 60 % 60, at % 60);
    format!("2026-12-21T{hours:02}:{minutes:02}:{seconds:02}Z")
}
