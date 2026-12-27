//! Agents at work side by side on a shop and its API: made-up data for the website's pictures.
//! The tasks are ones that a visitor of the page knows from their own work.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::Beside;
use talia_native_client::catalog::Catalog;
use talia_native_client::requests::Reply;
use talia_native_client::tabs::Direction;
use talia_native_client::thread::{Item, Kind, RunStatus, Status, ThreadView, Tool, ToolKind};
use talia_native_client::time::Millis;

use crate::app::App;
use crate::first_run_scenes;
use crate::scenes::{self, NOW, Scene, answer, item, thread_of, tool, user};
use crate::shop_list::{self, Doing, Entry, Place};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("four-agents", |app| four(app, false)),
    ("four-agents-dark", |app| four(app, true)),
    ("claude-agents", |app| claude(app, false)),
    ("claude-agents-dark", |app| claude(app, true)),
    ("two-agents", |app| two(app, false)),
    ("two-agents-dark", |app| two(app, true)),
    ("antigravity-agents", |app| pair(app, false, &antigravity())),
    ("antigravity-agents-dark", |app| {
        pair(app, true, &antigravity())
    }),
    ("opencode-agents", |app| pair(app, false, &opencode())),
    ("opencode-agents-dark", |app| pair(app, true, &opencode())),
    ("kiro-agents", |app| pair(app, false, &kiro())),
    ("kiro-agents-dark", |app| pair(app, true, &kiro())),
    ("shop", |app| shop(app, false)),
    ("shop-dark", |app| shop(app, true)),
    ("shop-sessions", |app| sessions(app, false)),
    ("shop-sessions-dark", |app| sessions(app, true)),
];

const SECOND: Millis = 1_000;

/// The projects of the list, by the ids that the scenes give them.
pub(crate) const PROJECTS: [(&str, &str); 2] = [("p1", "Storefront"), ("p2", "API")];

/// One agent's thread: how long it is at work, and what it did.
#[derive(Clone, Copy)]
struct Work {
    id: &'static str,
    title: &'static str,
    project: usize,
    branch: &'static str,
    agent: &'static str,
    called: &'static str,
    model: &'static str,
    model_called: &'static str,
    seconds: Millis,
    /// It asks before it goes on.
    asks: bool,
    items: fn() -> Vec<Arc<Item>>,
}

const WORK: [Work; 4] = [
    Work {
        id: "t1",
        title: "Customers are charged twice",
        project: 0,
        branch: "fix/double-charge",
        agent: "claudeAgent",
        called: "Claude",
        model: "claude-opus-5-5",
        model_called: "Claude Opus 5.5",
        seconds: 134,
        asks: false,
        items: charge,
    },
    Work {
        id: "search",
        title: "Make product search faster",
        project: 1,
        branch: "perf/search",
        agent: "codex",
        called: "Codex",
        model: "gpt-6-sol",
        model_called: "GPT-6 Sol",
        seconds: 201,
        asks: false,
        items: search,
    },
    Work {
        id: "vitest",
        title: "Move the tests to Vitest",
        project: 1,
        branch: "chore/vitest",
        agent: "opencode",
        called: "OpenCode",
        model: "glm-5",
        model_called: "GLM-5",
        seconds: 372,
        asks: false,
        items: vitest,
    },
    Work {
        id: "dark",
        title: "Dark mode for the account page",
        project: 0,
        branch: "feat/dark-mode",
        agent: "kiro",
        called: "Kiro",
        model: "auto",
        model_called: "Auto",
        seconds: 48,
        asks: false,
        items: dark_mode,
    },
];

const CLAUDE: Work = Work {
    id: "t1",
    title: "",
    project: 0,
    branch: "",
    agent: "claudeAgent",
    called: "Claude",
    model: "claude-opus-5-5",
    model_called: "Claude Opus 5.5",
    seconds: 0,
    asks: false,
    items: charge,
};

/// Three sessions of Claude Code; the second one asks before it runs a command.
const SESSIONS: [Work; 3] = [
    Work {
        title: "Customers are charged twice",
        branch: "fix/double-charge",
        seconds: 134,
        ..CLAUDE
    },
    Work {
        id: "release",
        title: "Release 2.4 to production",
        branch: "release/2.4",
        seconds: 95,
        asks: true,
        items: release,
        ..CLAUDE
    },
    Work {
        id: "safari",
        title: "Fix the login on Safari",
        branch: "fix/safari-login",
        seconds: 51,
        items: safari,
        ..CLAUDE
    },
];

/// One task, given to two agents. Each has a worktree of its own.
const SAME: [Work; 2] = [
    Work {
        title: "Make product search faster",
        project: 1,
        branch: "perf/search-codex",
        agent: "codex",
        called: "Codex",
        model: "gpt-6-sol",
        model_called: "GPT-6 Sol",
        seconds: 201,
        items: search,
        ..CLAUDE
    },
    Work {
        id: "same",
        title: "Make product search faster",
        project: 1,
        branch: "perf/search-claude",
        seconds: 188,
        items: search_too,
        ..CLAUDE
    },
];

const PRICES: Work = Work {
    title: "Import the new price list",
    project: 1,
    branch: "feat/price-import",
    agent: "antigravity",
    called: "Antigravity",
    model: "gemini-3-pro",
    model_called: "Gemini 3 Pro",
    seconds: 167,
    items: prices,
    ..CLAUDE
};

/// The first of two is the open thread, which has this id in the scenes.
fn first(work: Work) -> Work {
    Work { id: "t1", ..work }
}

fn antigravity() -> [Work; 2] {
    let [_, _, safari] = SESSIONS;
    [PRICES, safari]
}

fn opencode() -> [Work; 2] {
    let [_, search, vitest, _] = WORK;
    [first(vitest), search]
}

/// Beside Kiro one of Claude Code's that asks.
fn kiro() -> [Work; 2] {
    let ([_, _, _, dark], [_, release, _]) = (WORK, SESSIONS);
    [first(dark), release]
}

/// A thread in each quarter of the window, all of them at work, and in the list one that waits for
/// the person and two that are done.
fn four(app: &mut App, dark: bool) {
    scenes::streaming(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.set_config(&config());
    let left = main.pane();
    main.open_beside("search", Direction::Right);
    main.open_beside("vitest", Direction::Down);
    main.focus_pane(left);
    main.open_beside("dark", Direction::Down);
    main.focus_pane(left);
    let also = ["release", "invoices", "gifts", "safari", "limits"];
    fill(app, dark, &WORK, &also);
}

/// One session on the left, and two on the right, of which the upper one asks.
fn claude(app: &mut App, dark: bool) {
    scenes::streaming(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.set_config(&config());
    let left = main.pane();
    main.open_beside("release", Direction::Right);
    main.open_beside("safari", Direction::Down);
    main.focus_pane(left);
    let also = ["sale", "invoices", "gifts", "tables", "icons"];
    fill(app, dark, &SESSIONS, &also);
}

/// Two agents beside each other, at the same task.
fn two(app: &mut App, dark: bool) {
    pair(app, dark, &SAME);
}

/// Two agents beside each other.
fn pair(app: &mut App, dark: bool, works: &[Work; 2]) {
    scenes::streaming(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.set_config(&config());
    let left = main.pane();
    main.open_beside(works[1].id, Direction::Right);
    main.focus_pane(left);
    fill(app, dark, works, &["release", "sale", "invoices", "gifts"]);
}

/// One thread that is done, and the list with all that goes on beside it.
fn shop(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.set_config(&config());
    let mut view = main.view.clone();
    view.catalog = Arc::new(Catalog::read(&config()));
    if let Some(changes) = &mut view.changes {
        changes.branch = Some("perf/search".into());
        (changes.insertions, changes.deletions) = (6, 0);
    }
    let items = vec![
        user(
            "ask",
            "r1",
            "Product search takes almost two seconds. Get it under 100 ms.",
        ),
        ran("explain", "psql -f explain-search.sql", Status::Done),
        edited("index", "migrations/0042_search_index.sql", (6, 0)),
        ran("test", "pnpm test search", Status::Done),
        answer("answer", "r1", FASTER),
    ];
    view.thread = Some(Arc::new(thread_of(items, &[("r1", RunStatus::Completed)])));
    main.show_at_once(view);
    let open = Entry {
        doing: Doing::Seen(60),
        place: Place::Plain,
        pulls: (3, true),
        ..entry(0, &first(WORK[1]))
    };
    let also = ["release", "sale", "postgres", "invoices", "gifts", "safari"];
    shop_list::list(app, dark, &[open], &also);
}

const FASTER: &str = "Search answers in under 50 ms now. The query read all 480,000 products each \
time. With an index on the search words it reads only the matches:

```sql
alter table products
  add column search tsvector
  generated always as (to_tsvector('english', name)) stored;

create index products_search on products using gin (search);
```

| Search | Before | Now |
| --- | --- | --- |
| shoes | 1,840 ms | 31 ms |
| red shoes 42 | 1,910 ms | 44 ms |
| gift card | 1,790 ms | 12 ms |

All 412 tests pass, and the column stays right by itself when a name changes.";

/// Earlier sessions of Claude Code and Codex, to choose which ones come.
fn sessions(app: &mut App, dark: bool) {
    let session = |id: &str, source: &str, title: &str, first: &str, at: &str, state: &str| {
        json!({"id": id, "source": source, "providerInstanceId": source, "title": title,
            "firstMessage": first, "lastActiveAt": at, "bytes": 20_000, "state": state})
    };
    let (claude, codex) = ("claudeAgent", "codex");
    let folder = |name: &str, sessions: Value| {
        json!({"path": format!("/home/keeper/{name}"), "title": name, "projectId": null,
            "git": {"remoteKey": format!("example.com/{name}"),
                "repository": format!("example/{name}")},
            "sessions": sessions})
    };
    let history = json!({
        "projects": [
            folder("storefront", json!([
                session("1", claude, "Checkout with one page",
                    "Put the address, the delivery and the payment on one page.",
                    "2026-12-21T07:10:00Z", "new"),
                session("2", codex, "Pictures load slowly",
                    "The product pictures take seconds on a phone. Find out why.",
                    "2026-12-20T16:00:00Z", "new"),
                session("3", claude, "Translate the shop into Spanish",
                    "Move all texts into files, then translate them.",
                    "2026-12-18T09:30:00Z", "changed"),
            ])),
            folder("api", json!([
                session("4", codex, "Upgrade to Postgres 18",
                    "Write down what breaks before you change anything.",
                    "2026-12-19T21:00:00Z", "new"),
                session("5", claude, "Orders without a customer",
                    "Eleven orders have no customer. Where do they come from?",
                    "2026-12-17T12:00:00Z", "new"),
            ])),
        ],
        "folderGone": 0, "noProject": 0, "truncated": false,
        "scannedAt": "2026-12-21T12:00:00Z",
    });
    first_run_scenes::listed_of(app, &history);
    app.dark = Some(dark);
}

/// Puts these threads into the panes that are open, and those of `also` beside them into the list.
fn fill(app: &mut App, dark: bool, works: &[Work], also: &[&str]) {
    let Some(main) = app.main_mut() else { return };
    let mut view = main.view.clone();
    view.catalog = Arc::new(Catalog::read(&config()));
    if let Some(changes) = &mut view.changes {
        changes.branch = works.first().map(|work| work.branch.into());
    }
    let mut shown = HashMap::new();
    for work in works {
        let thread = Arc::new(thread(work));
        if work.id == "t1" {
            view.thread = Some(thread);
            continue;
        }
        let one = Beside {
            thread,
            changes: None,
            no_repository: false,
            details: Arc::default(),
        };
        shown.insert(work.id.to_owned(), one);
    }
    view.beside = Arc::new(shown);
    main.show_at_once(view);
    let open: Vec<Entry> = { works.iter().enumerate() }
        .map(|(at, work)| entry(at, work))
        .collect();
    shop_list::list(app, dark, &open, also);
}

/// What the list says of the thread in pane `at`: the open ones are pinned, in their order.
fn entry(at: usize, work: &Work) -> Entry {
    let seconds = work.seconds;
    Entry {
        id: work.id,
        title: work.title,
        project: work.project,
        branch: work.branch,
        agent: work.agent,
        model: work.model,
        doing: if work.asks {
            Doing::Asks(seconds)
        } else {
            Doing::Works(seconds)
        },
        place: Place::Pinned(['a', 'b', 'c', 'd'][at % 4]),
        pulls: ([3, 0, 2, 0][at % 4], false),
        agents: [0, 2, 0, 0][at % 4],
    }
}

fn thread(work: &Work) -> ThreadView {
    let mut thread = thread_of((work.items)(), &[("r1", RunStatus::Running)]);
    thread.id = work.id.into();
    let mut runs = thread.runs.to_vec();
    for run in &mut runs {
        run.started = Some(NOW - work.seconds * SECOND);
    }
    thread.runs = runs.into();
    thread
}

fn edited(id: &str, file: &str, lines: (i64, i64)) -> Arc<Item> {
    let edit = Tool {
        lines: Some(lines),
        ..tool(ToolKind::Edit, "Edited", file)
    };
    item(id, "r1", Status::Done, Kind::Tool(edit))
}

fn ran(id: &str, command: &str, status: Status) -> Arc<Item> {
    let tool = tool(ToolKind::Command, "Ran command", command);
    item(id, "r1", status, Kind::Tool(tool))
}

fn writes(text: &str) -> Arc<Item> {
    let kind = Kind::Assistant {
        text: text.into(),
        streaming: true,
    };
    item("writes", "r1", Status::Running, kind)
}

fn charge() -> Vec<Arc<Item>> {
    vec![
        user(
            "ask",
            "r1",
            "Some customers are charged twice when their connection is slow. Find out why and fix it.",
        ),
        ran("logs", "grep -c retry logs/checkout.log", Status::Done),
        edited("edit", "src/checkout/pay.ts", (14, 5)),
        writes(
            "Found it. When the first request takes over 10 seconds, the button sends a second one, \
and both are charged. Now every order has one key, and the payment service ignores a repeat:

```ts
await payments.charge({
  amount: order.total,
  idempotencyKey: order.id,
});
```

I'm adding a test that",
        ),
    ]
}

fn search() -> Vec<Arc<Item>> {
    vec![
        user(
            "ask",
            "r1",
            "Product search takes almost two seconds. Get it under 100 ms.",
        ),
        ran("explain", "psql -f explain-search.sql", Status::Done),
        edited("index", "migrations/0042_search_index.sql", (6, 0)),
        writes(
            "The query read all 480,000 products each time. With an index on the search words it \
reads only the matches:

| Search | Before | Now |
| --- | --- | --- |
| shoes | 1,840 ms | 31 ms |
| red shoes 42 | 1,910 ms | 44 ms |
| gift card | 1,790 ms | 12 ms |

All three are under 100 ms. Next I check",
        ),
    ]
}

fn search_too() -> Vec<Arc<Item>> {
    vec![
        user(
            "ask",
            "r1",
            "Product search takes almost two seconds. Get it under 100 ms.",
        ),
        ran("plan", "psql -f explain-search.sql", Status::Done),
        edited("column", "migrations/0042_search_column.sql", (7, 0)),
        writes(
            "Every search made the search words anew for all 480,000 products. Now they are kept \
in a column, with an index on it:

```sql
alter table products
  add column search tsvector
  generated always as
    (to_tsvector('english', name)) stored;

create index products_search
  on products using gin (search);
```

- shoes: 1,840 ms before, 24 ms now
- red shoes 42: 1,910 ms before, 37 ms now

The column stays right by itself when a name changes. I'm running",
        ),
    ]
}

fn release() -> Vec<Arc<Item>> {
    let deploy = scenes::asks_to(
        "deploy",
        "command",
        "./deploy production --version 2.4.0",
        scenes::waiting(Reply::LiveFeedback),
    );
    vec![
        user(
            "ask",
            "r1",
            "Release 2.4. Ask me before anything goes live.",
        ),
        answer(
            "ready",
            "r1",
            "All 412 tests pass, and version 2.4.0 is on staging.",
        ),
        item("deploys", "r1", Status::Running, deploy),
    ]
}

fn safari() -> Vec<Arc<Item>> {
    vec![
        user(
            "ask",
            "r1",
            "On Safari, people are signed out after a week.",
        ),
        edited("cookie", "src/auth/session.ts", (6, 2)),
        writes(
            "Safari keeps a cookie that a script has set for seven days at most. The server sets \
it now, so it lasts for the 30 days that you want. I'm checking",
        ),
    ]
}

fn vitest() -> Vec<Arc<Item>> {
    vec![
        user(
            "ask",
            "r1",
            "Move our tests from Jest to Vitest. They all have to pass.",
        ),
        answer(
            "first",
            "r1",
            "There are 64 test files. 58 need only another import, and six use mocks that work \
differently in Vitest.",
        ),
        edited("config", "vitest.config.ts", (18, 0)),
        edited("mocks", "test/orders.test.ts", (23, 31)),
        answer(
            "between",
            "r1",
            "- 58 files: imports changed
- 6 files: mocks rewritten
- Jest and its 4 plugins removed

Now I run all of them.",
        ),
        ran("run", "pnpm vitest run", Status::Running),
    ]
}

fn dark_mode() -> Vec<Arc<Item>> {
    vec![
        user(
            "ask",
            "r1",
            "Add dark mode to the account page, and follow the system setting.",
        ),
        edited("colours", "src/styles/colors.css", (32, 11)),
        writes(
            "The page now takes its colors from the system setting:

```css
@media (prefers-color-scheme: dark) {
  :root {
    --page: #101014;
    --text: #f4f4f6;
  }
}
```

Two icons were black on black, so I",
        ),
    ]
}

fn prices() -> Vec<Arc<Item>> {
    vec![
        user(
            "ask",
            "r1",
            "Import the supplier's new price list. Tell me what looks wrong before you save it.",
        ),
        ran("read", "head -5 imports/prices.csv", Status::Done),
        edited("import", "src/import/prices.ts", (64, 0)),
        writes(
            "The list has 12,400 products. Most prices moved by a few percent, but these three \
look like mistakes:

| Product | Now | New price |
| --- | --- | --- |
| Rain jacket | 89.00 | 8.90 |
| Trail shoes | 120.00 | 1,200.00 |
| Wool socks | 14.00 | 0.00 |

Nothing is saved yet. I'm adding a check that",
        ),
    ]
}

/// The accounts: two of Claude's, told apart by their letters, and one of each other agent.
pub(crate) fn config() -> Value {
    let one = |work: &Work| {
        json!({"instanceId": work.agent, "driver": work.agent, "displayName": work.called,
            "enabled": true, "installed": true, "status": "ready",
            "auth": {"status": "authenticated"},
            "models": [{"slug": work.model, "name": work.model_called, "isDefault": true}]})
    };
    let mut providers: Vec<Value> = WORK.iter().chain([&PRICES]).map(one).collect();
    let mut spare = providers[0].clone();
    for (account, id, name, colour) in [
        (&mut providers[0], "claudeAgent", "Work", "#16a34a"),
        (&mut spare, "claude_spare", "Spare", "#2563eb"),
    ] {
        account["instanceId"] = json!(id);
        account["displayName"] = json!(name);
        account["accentColor"] = json!(colour);
    }
    providers.push(spare);
    json!({ "providers": providers })
}
