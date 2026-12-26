//! Made-up links in an answer, for pictures and tests.

use std::sync::Arc;

use rune::PointerPress;
use serde_json::json;
use talia_native_client::changes::{Totals, Turn};
use talia_native_client::preferences;
use talia_native_client::thread::{Item, Kind, RunStatus, Status, ToolKind};

use crate::app::App;
use crate::app::links::identity;
use crate::issues_scenes;
use crate::scenes::{answer, item, show, thread_of, tool, user};

pub const PULL: &str = "https://github.com/harbour/lighthouse/pull/44";
pub const ISSUE: &str = "https://github.com/harbour/lighthouse/issues/41";
pub const THREAD: &str = "t3-thread://v1/t4";
pub const PAGE: &str = "https://example.com/tides";
pub const CODE: &str = "src/lamp.rs:12";

const SAID: &str = "The lamp's state is written on every change in \
https://github.com/harbour/lighthouse/pull/44, which closes \
[#41](https://github.com/harbour/lighthouse/issues/41). The way there is in \
[old name](t3-thread://v1/t4), the tables are [on the harbour's page](https://example.com/tides) \
and <t3-thread://v1/nowhere> is what is left of an earlier try.";

/// The answer, with the message it is, so that it can be quoted.
fn said() -> Arc<Item> {
    let mut item = answer("said", "r0", SAID);
    Arc::make_mut(&mut item).message = Some("message-said".to_owned());
    item
}

/// An answer with a link of each kind.
pub(crate) fn answered(app: &mut App, dark: bool) {
    let items = vec![user("ask", "r0", "Where does the lamp fix stand?"), said()];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    let Some(main) = app.main_mut() else { return };
    main.origin = "http://harbour.local:3773".into();
    main.quotes.environment = "environment".into();
    let config = json!({"environment": {"capabilities": {"issues": true}}});
    main.configured(&json!({"version": 1, "type": "snapshot", "config": config}));
    let mut shell = (*main.view.shell).clone();
    for project in &mut shell.projects {
        if project.id == "p1" {
            let project = Arc::make_mut(project);
            project.repository_identity = Some(identity("github", "github.com/harbour/lighthouse"));
        }
    }
    main.view.shell = Arc::new(shell);
    main.follow_links_now();
    issues_scenes::answer(main, "orchestration.getThreadLinkMetadata", Ok(json!({})));
}

/// The same, where the linked thread's project has an icon of its own.
pub(crate) fn icons(app: &mut App, dark: bool) {
    answered(app, dark);
    let Some(main) = app.main_mut() else { return };
    let mut shell = (*main.view.shell).clone();
    for project in &mut shell.projects {
        let project = Arc::make_mut(project);
        project.project_icon = Some(json!({"kind": "lucide", "name": "anchor", "color": "teal"}));
    }
    main.view.shell = Arc::new(shell);
    main.follow_links_now();
}

/// A thread's title with what Markdown and formulas are written with.
const BRACKETS: &str = "[Lamp] Keep (again) \\ the $5 oil_can [2]";

const GONE: &str = r"Go on from [\[Buoys\] a \(lost\) \$5 title](t3-thread://v1/nowhere).";

const BRACKETED: &str = r"It goes on in [\[Lamp\] an \(old\) title](t3-thread://v1/t4).";

/// Links to threads as an agent is given them, whose titles have brackets.
pub(crate) fn brackets(app: &mut App, dark: bool) {
    answered(app, dark);
    let items = vec![user("ask", "r0", GONE), answer("said", "r0", BRACKETED)];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    let Some(main) = app.main_mut() else { return };
    let mut shell = (*main.view.shell).clone();
    for thread in &mut shell.threads {
        if thread.id == "t4" {
            Arc::make_mut(thread).title = BRACKETS.to_owned();
        }
    }
    main.view.shell = Arc::new(shell);
    main.follow_links_now();
    issues_scenes::answer(main, "orchestration.getThreadLinkMetadata", Ok(json!({})));
}

const FOLDED: &str = "The fix is in [lamp.rs](src/lamp.rs:12) and the pictures in \
[dusk.png](notes/dusk.png) and [chart.html](notes/chart.html).

<details>
<summary>The log of the <b>first</b> try</summary>

The lamp went out at dusk.

</details>

<details open>
<summary>What is left</summary>

- Write the state down, see [the tides](https://example.com/tides).

<details>
<summary>Later</summary>

Paint the door.

</details>

</details>

That is all.";

/// An answer with collapsible parts and links to files, one of which the last turn changed.
pub(crate) fn folded(app: &mut App, dark: bool) {
    answered(app, dark);
    let now = app.now;
    let Some(main) = app.main_mut() else { return };
    let config = json!({"environment": {"capabilities": {"serverBrowser": true}},
        "availableEditors": ["zed", "file-manager"], "shellRevealInFileManager": true});
    main.configured(&json!({"version": 1, "type": "snapshot", "config": config}));
    let items = vec![
        user("ask", "r0", "Where does the lamp fix stand?"),
        answer("folded", "r0", FOLDED),
    ];
    let mut thread = thread_of(items, &[("r1", RunStatus::Completed)]);
    thread.turns = vec![Turn {
        run: "r1".into(),
        ordinal: 1,
        ready: true,
        totals: Totals::default(),
        completed: Some(now),
        files: vec!["src/lamp.rs".into()],
        cut: false,
    }]
    .into();
    let mut view = main.view.clone();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
}

const PATHS: &str = "Done. The change is at `src/lamp.rs:12` and the reasons are in \
`docs/notes.md`.

- The tide tables: `data/tides.csv`
- Your own settings: `~/.config/lamp/settings.toml`
- Not files: `cargo test`, `and/or`, `example.com/index.html`, `lamp.rs`";

/// An answer that names files in code.
pub(crate) fn paths(app: &mut App, dark: bool) {
    answered(app, dark);
    let Some(main) = app.main_mut() else { return };
    let config = json!({"homeDirectory": "/home/keeper/"});
    main.configured(&json!({"version": 1, "type": "snapshot", "config": config}));
    let items = vec![
        user("ask", "r0", "Where does the lamp fix stand?"),
        answer("paths", "r0", PATHS),
    ];
    let mut view = main.view.clone();
    view.thread = Some(Arc::new(thread_of(items, &[("r1", RunStatus::Completed)])));
    main.show_at_once(view);
}

/// A side chat beside its thread, with a folder of its own, whose agent went to another one and
/// names a file there.
pub(crate) fn aside(app: &mut App, dark: bool) {
    beside(app, dark, "By `Makefile:12`.");
}

/// The same, whose answer shows a picture of its folder.
pub(crate) fn aside_picture(app: &mut App, dark: bool) {
    beside(app, dark, "![The dock](charts/dock.png)");
}

fn beside(app: &mut App, dark: bool, words: &str) {
    answered(app, dark);
    let Some(main) = app.main_mut() else { return };
    let went = tool(ToolKind::Command, "Ran command", "cd /work/harbour && make");
    let items = vec![
        user("why", "s1", "Where is it built?"),
        item("went", "s1", Status::Done, Kind::Tool(went)),
        answer("built", "s1", words),
    ];
    let mut side = thread_of(items, &[("s1", RunStatus::Completed)]);
    side.id = "aside".into();
    // The server's list has it, with its folder.
    let mut view = main.view.clone();
    let mut shell = (*view.shell).clone();
    if let Some(row) = shell.threads.iter().find(|row| row.id == "t1") {
        let mut listed = (**row).clone();
        listed.id = "aside".to_owned();
        listed.cwd = "/work/annex".to_owned();
        shell.threads.push(Arc::new(listed));
    }
    view.shell = Arc::new(shell);
    main.show_at_once(view);
    main.open_side_chat("aside");
    main.hold_side_view("aside", side);
}

/// The right-click menu of a link of [`folded`], opened at a point.
pub(crate) fn menu(app: &mut App, dark: bool, address: &str, at: PointerPress) {
    folded(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_link_menu(address, at);
    }
}

/// The answer with the card of this link open.
/// `rect` is where the link stands in the picture.
fn open(app: &mut App, dark: bool, url: &str, rect: [f32; 4]) {
    answered(app, dark);
    let now = app.time();
    let Some(main) = app.main_mut() else { return };
    if let Some(due) = main.point_link(Some((url, rect)), now) {
        main.link_card_tick(due);
    }
}

pub(crate) fn pull(app: &mut App, dark: bool) {
    open(app, dark, PULL, [632.0, 146.0, 305.0, 18.0]);
    previewed(app);
}

/// The card of a link to a comment of the pull request.
pub(crate) fn comment(app: &mut App, dark: bool) {
    let url = format!("{PULL}#issuecomment-7");
    open(app, dark, &url, [632.0, 146.0, 305.0, 18.0]);
    previewed(app);
    let Some(main) = app.main_mut() else { return };
    let activity = json!({"comments": [{
        "id": "c7", "url": url, "author": {"login": "mira"},
        "createdAt": "2026-12-22T09:00:00.000Z",
        "body": "The state is written **before** the switch is confirmed. If the relay fails, the \
                 lamp stays dark and the file says it is lit.\n\n```rs\nsave();\n```\n",
    }]});
    issues_scenes::answer(main, "pullRequests.activity", Ok(activity));
}

/// The card of a link to a commit of the pull request.
pub(crate) fn commit(app: &mut App, dark: bool) {
    let oid = "4f0c2a9d81b3e5f6a7c8d9e0f1a2b3c4d5e6f708";
    let url = format!("{PULL}/commits/{oid}");
    open(app, dark, &url, [632.0, 146.0, 305.0, 18.0]);
    previewed(app);
    let Some(main) = app.main_mut() else { return };
    let activity = json!({"commits": [{
        "oid": oid, "messageHeadline": "Write the lamp's state after the relay answers",
        "committedDate": "2026-12-22T11:00:00.000Z", "authors": [{"login": "oskar"}],
    }]});
    issues_scenes::answer(main, "pullRequests.activity", Ok(activity));
}

/// The server's word on the pull request of the card.
fn previewed(app: &mut App) {
    let Some(main) = app.main_mut() else { return };
    let preview = json!({
        "projectId": "p1", "repository": "harbour/lighthouse", "number": 44,
        "title": "Keep the lamp's state on disk", "url": PULL,
        "author": {"login": "juno", "name": "Juno Berg", "avatarUrl": null},
        "state": "open", "isDraft": false, "createdAt": "2026-12-21T09:00:00.000Z"
    });
    issues_scenes::answer(main, "pullRequests.preview", Ok(preview));
}

/// A Linear issue, which the server's tracker lets the app read.
pub const LINEAR: &str = "https://linear.app/harbour/issue/SEA-12/lamp";

/// The card of a Linear link, over the answer that holds it.
pub(crate) fn linear(app: &mut App, dark: bool) {
    answered(app, dark);
    let Some(main) = app.main_mut() else { return };
    let words = format!("The keeper's note is {LINEAR} and nothing else.");
    let items = vec![
        user("ask", "r0", "Who is on it?"),
        answer("linear", "r0", &words),
    ];
    let thread = thread_of(items, &[("r1", RunStatus::Completed)]);
    let mut view = main.view.clone();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
    main.follow_links_now();
    let trackers = json!({
        "trackers": [{"tracker": "linear", "account": "Sam", "workspace": "harbour"}],
        "bindings": {"p1": {"tracker": "linear", "scope": "SEA"}},
    });
    issues_scenes::answer(main, "issueTrackers.list", Ok(trackers));
    let now = app.time();
    let Some(main) = app.main_mut() else { return };
    if let Some(due) = main.point_link(Some((LINEAR, [373.0, 146.0, 330.0, 18.0])), now) {
        main.link_card_tick(due);
    }
    let mut detail = issues_scenes::detail();
    detail["tracker"] = json!("linear");
    detail["host"] = json!("linear.app");
    detail["scope"] = json!("SEA");
    detail["key"] = json!("SEA-12");
    detail["displayKey"] = json!("SEA-12");
    detail["url"] = json!(LINEAR);
    issues_scenes::answer(main, "issues.detail", Ok(detail));
}

pub(crate) fn issue(app: &mut App, dark: bool) {
    open(app, dark, ISSUE, [354.0, 170.0, 42.0, 18.0]);
    let Some(main) = app.main_mut() else { return };
    issues_scenes::answer(main, "issues.detail", Ok(issues_scenes::detail()));
}

pub(crate) fn thread(app: &mut App, dark: bool) {
    open(app, dark, THREAD, [534.0, 169.0, 217.0, 18.0]);
}

const MATH: &str = r"The lamp costs $5 a night, or $0.60 to $12.50 a season. Its reach is \
$d = \sqrt{2Rh}$, and over a whole year it burns

$$
E = \int_0^{365} P(t)\,dt
$$

which the keeper rounds to $E \approx 4.4\,\mathrm{MWh}$.";

/// An answer with prices and equations, with "Render math" on.
pub(crate) fn math(app: &mut App, dark: bool) {
    answered(app, dark);
    if let Some(one) = preferences::setting("mathRenderingEnabled") {
        app.set_setting(one, json!(true));
    }
    let Some(main) = app.main_mut() else { return };
    let items = vec![
        user("ask", "r0", "How far does the lamp reach?"),
        answer("math", "r0", MATH),
    ];
    let thread = thread_of(items, &[("r1", RunStatus::Completed)]);
    let mut view = main.view.clone();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
}

const FORGES: &str = "The same fix is on [GitHub](https://github.com/harbour/lighthouse/pull/44), \
on a [gist](https://gist.github.com/harbour/1), on \
[GitLab](https://gitlab.com/harbour/charts/-/merge_requests/3), \
on [Bitbucket](https://bitbucket.org/harbour/pier/pull-requests/2), \
on [Codeberg](https://codeberg.org/harbour/lamp/pulls/5), \
on [Cursor Origin](https://origin.cursor.com/harbour/lamp), \
on [GitCafe](https://git.cafe/harbour/kettle), on \
[TanStack Source](https://source.tanstack.com/harbour/horn) and on \
[a page](https://example.com/tides).";

/// An answer with a link to each host that has a mark of its own.
pub(crate) fn forges(app: &mut App, dark: bool) {
    answered(app, dark);
    let Some(main) = app.main_mut() else { return };
    let items = vec![
        user("ask", "r0", "Where is the fix?"),
        answer("forges", "r0", FORGES),
    ];
    let thread = thread_of(items, &[("r1", RunStatus::Completed)]);
    let mut view = main.view.clone();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
}
