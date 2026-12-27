//! Four agents at work side by side on a shop and its API: made-up data for the website's picture.
//! The tasks are ones that a visitor of the page knows from their own work.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::Beside;
use talia_native_client::catalog::Catalog;
use talia_native_client::shell::{Section, ThreadRow, ThreadState};
use talia_native_client::tabs::Direction;
use talia_native_client::thread::{Item, Kind, RunStatus, Status, ThreadView, Tool, ToolKind};
use talia_native_client::time::Millis;

use crate::app::App;
use crate::scenes::{self, NOW, Scene, answer, item, thread_of, tool, user};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("four-agents", |app| four(app, false)),
    ("four-agents-dark", |app| four(app, true)),
];

const SECOND: Millis = 1_000;
const MINUTE: Millis = 60 * SECOND;

/// The projects of the list, by the ids that the scenes give them.
const PROJECTS: [(&str, &str); 2] = [("p1", "Storefront"), ("p2", "API")];

/// One agent's thread: how long it is at work, and what it did.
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
        items: dark_mode,
    },
];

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
    main.turn_shelf(Section::Working, true);

    let mut view = main.view.clone();
    view.catalog = Arc::new(Catalog::read(&config()));
    if let Some(changes) = &mut view.changes {
        changes.branch = Some(WORK[0].branch.into());
    }
    let shell = Arc::make_mut(&mut view.shell);
    for project in &mut shell.projects {
        if let Some((_, title)) = PROJECTS.iter().find(|(id, _)| *id == project.id) {
            Arc::make_mut(project).title = (*title).into();
        }
    }
    shell.threads = { WORK.iter() }.map(|work| Arc::new(row(work))).collect();
    for (id, title, project, state, minutes) in [
        (
            "release",
            "Release 2.4 to production",
            0,
            ThreadState::NeedsApproval,
            3,
        ),
        (
            "safari",
            "Fix the login on Safari",
            0,
            ThreadState::Completed,
            11,
        ),
        (
            "limits",
            "Rate limits for the public API",
            1,
            ThreadState::Completed,
            26,
        ),
    ] {
        let (project_id, project) = PROJECTS[project];
        let mut row = ThreadRow::sample(id, title, project, state, NOW - minutes * MINUTE);
        row.project_id = project_id.into();
        shell.threads.push(Arc::new(row));
    }
    let mut shown = HashMap::new();
    for work in &WORK {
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
}

fn row(work: &Work) -> ThreadRow {
    let (project_id, project) = PROJECTS[work.project];
    let at = NOW - work.seconds * SECOND;
    let mut row = ThreadRow::sample(work.id, work.title, project, ThreadState::Working, at);
    row.provider = work.agent.into();
    row.model = work.model_called.into();
    row.selection.instance_id = work.agent.into();
    row.selection.model = work.model.into();
    row.project_id = project_id.into();
    row.branch = Some(work.branch.into());
    row.cwd = format!("/work/{}", work.id);
    row.root = format!("/work/{}", project.to_lowercase());
    row.worktree = true;
    row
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

fn config() -> Value {
    let one = |work: &Work| {
        json!({"instanceId": work.agent, "driver": work.agent, "displayName": work.called,
            "enabled": true, "installed": true, "status": "ready",
            "auth": {"status": "authenticated"},
            "models": [{"slug": work.model, "name": work.model_called, "isDefault": true}]})
    };
    json!({ "providers": WORK.iter().map(one).collect::<Vec<_>>() })
}
