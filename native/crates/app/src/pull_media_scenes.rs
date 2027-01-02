//! Made-up states of a pull request's page with pictures in it, for pictures and tests.

use std::cell::Cell;

use serde_json::{Value, json};

use crate::app::pull_code::Tab;
use crate::app::pull_media::Key;
use crate::app::right::Surface;
use crate::app::{App, Main};
use crate::{beside_scenes, issues_scenes, pull_code_scenes, pulls_scenes, scenes, viewer_scenes};

pub const ALL: &[(&str, scenes::Scene)] = &[
    ("pull-media", |app| pictured(app, false)),
    ("pull-media-dark", |app| pictured(app, true)),
    ("pull-media-coming", |app| open(app, false)),
    ("pull-media-screens", |app| screens(app, false, &shots())),
    ("pull-media-screens-dark", |app| {
        screens(app, true, &shots());
    }),
    ("pull-media-lines", |app| screens(app, false, &lines())),
    ("pull-media-said", |app| screens(app, false, &captions())),
    ("pull-media-two-servers", beside),
    ("pull-media-two-servers-below", below),
];

/// The commit the branch stands at.
pub const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

/// A picture that the host gives only to who is signed in.
pub const ATTACHED: &str = "https://github.com/user-attachments/assets/aaaa-bbbb";

/// One of the web.
pub const OPEN: &str = "https://pictures.invalid/shore.png";

#[must_use]
pub fn detail() -> Value {
    let mut detail = pull_code_scenes::lines_detail();
    detail["headSha"] = HEAD.into();
    detail["url"] = "https://github.com/Harbour/Lighthouse/pull/44".into();
    detail["workspaceRoot"] = "/work/lighthouse".into();
    detail["repository"] = "Harbour/Lighthouse".into();
    detail
}

/// A conversation whose words hold two pictures.
#[must_use]
pub fn activity() -> Value {
    let mut activity = pull_code_scenes::activity();
    let body = format!(
        "The lamp at dusk:\n\n<img width=\"300\" alt=\"The lamp\" src=\"{ATTACHED}\" />\n\n\
         ![The shore]({OPEN})"
    );
    activity["reviewThreads"] = json!([{"id": "t1", "path": "src/lamp.ts", "line": 4,
        "side": "right", "isResolved": false, "comments": [{"id": "t1-1",
        "author": {"login": "bea"}, "body": body,
        "createdAt": "2026-12-21T12:00:00.000Z"}]}]);
    activity
}

/// A diff with a new picture, of which the host sends no lines.
#[must_use]
pub fn page() -> Value {
    let patch = [
        "diff --git a/art/lamp.png b/art/lamp.png",
        "new file mode 100644",
        "index 0000000..8888888",
        "Binary files /dev/null and b/art/lamp.png differ",
        "diff --git a/src/lamp.ts b/src/lamp.ts",
        "index 3333333..4444444 100644",
        "--- a/src/lamp.ts",
        "+++ b/src/lamp.ts",
        "@@ -1,4 +1,6 @@",
        " export class Lamp {",
        "-  private on = false;",
        "+  private on = this.read();",
        "+",
        "+  remember() { write(\"lamp\", this.on); }",
        "   light() { this.on = true; }",
        " }",
        "",
    ]
    .join("\n");
    json!({"patch": patch, "truncated": false, "nextCursor": null})
}

/// The page of it with this said, everything of the pull request answered.
pub fn said(app: &mut App, dark: bool, detail: &Value, activity: &Value) {
    pulls_scenes::page(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.keep_preference("diffFilesCollapsed", false.into());
    let groups = main.pulls.groups();
    let mut entries = groups.iter().flat_map(|group| &group.entries);
    let first = entries.find(|one| one.number == 44).cloned();
    let Some(first) = first else { return };
    main.select_pull(&first);
    scenes::answer_pull(main, detail, activity);
}

/// The Code tab of it, everything answered but the pictures.
pub fn open(app: &mut App, dark: bool) {
    said(app, dark, &detail(), &activity());
    if let Some(main) = app.main_mut() {
        code(main);
    }
}

fn code(main: &mut Main) {
    main.choose_pull_tab(Tab::Code);
    issues_scenes::answer(main, "pullRequests.invalidate", Ok(Value::Null));
    issues_scenes::answer(
        main,
        "pullRequests.filesViewed",
        Ok(pull_code_scenes::marks()),
    );
    issues_scenes::answer(main, talia_native_client::pull_code::DIFF, Ok(page()));
}

/// What the page shown asks for the picture `source` by.
#[must_use]
pub fn key(main: &Main, source: &str) -> Key {
    Key {
        page: main.shown_pull().map(|shown| shown.key).unwrap_or_default(),
        cwd: "/work/lighthouse".to_owned(),
        repository: "Harbour/Lighthouse".to_owned(),
        source: source.to_owned(),
    }
}

/// Where the pictures of [`shots`] are.
pub const SHOTS: &str = "https://pictures.invalid/shots/";

/// A description with its screens in tables, as tools write them. Six pictures: a page gets no
/// more at once.
#[must_use]
pub fn shots() -> String {
    let shot = |name: &str, wide: u32| {
        let at = format!("{SHOTS}{}.png", name.replace(' ', "-"));
        format!(
            "<td valign=\"top\"><a href=\"{at}\"><img src=\"{at}\" width=\"{wide}\" \
             alt=\"{name}\"></a></td>"
        )
    };
    let head = |name: &str| format!("<tr><td valign=\"top\"><b>{name}</b></td>");
    let day = |name: &str| format!("{}{}</tr>\n", head(name), shot(&format!("Day {name}"), 720));
    let night = |name: &str| {
        let [app, phone] = ["App", "Phone"].map(|one| shot(&format!("{one} {name}"), 180));
        format!("{}{app}{phone}</tr>\n", head(name))
    };
    format!(
        "## Screens\n\n#### The lamp by day\n\n<table>\n{}{}</table>\n\n#### The lamp by night\n\n\
         <table>\n<tr><th></th><th>App</th><th>Phone</th></tr>\n{}{}</table>\n",
        day("Before"),
        day("After"),
        night("Before"),
        night("After"),
    )
}

/// One with pictures in a table of Markdown, in a link and side by side.
#[must_use]
pub fn lines() -> String {
    format!(
        "| Old | New |\n|---|---|\n| ![Old one]({SHOTS}old.png) | ![New one]({SHOTS}new.png)<br>\
         Brighter |\n\nSee [![The run]({SHOTS}run.png)](https://example.invalid/run)\n\n\
         <img src=\"{SHOTS}left.png\" width=\"120\" alt=\"Left\"> \
         <img src=\"{SHOTS}right.png\" width=\"120\" alt=\"Right\">\n"
    )
}

/// Screens with a line under each, in more columns than have room for them.
#[must_use]
pub fn captions() -> String {
    let row = |name: &str| {
        let cells = [("App", 180), ("Phone", 180), ("Computer", 720)].map(|(one, wide)| {
            let at = format!("{SHOTS}{one}-{name}.png");
            format!(
                "<td><a href=\"{at}\"><img src=\"{at}\" width=\"{wide}\" alt=\"{one} {name}\">\
                 </a><br><sub>The lamp takes {wide} of the screen</sub></td>"
            )
        });
        format!("<tr><td><b>{name}</b></td>{}</tr>\n", cells.concat())
    };
    format!(
        "<table>\n<tr><th></th><th>App</th><th>Phone</th><th>Computer</th></tr>\n{}{}</table>\n",
        row("Before"),
        row("After"),
    )
}

/// The page of it, its pictures here.
fn screens(app: &mut App, dark: bool, body: &str) {
    let mut detail = detail();
    detail["body"] = body.into();
    let mut quiet = activity();
    quiet["reviewThreads"] = json!([]);
    said(app, dark, &detail, &quiet);
    if let Some(main) = app.main_mut() {
        for source in talia_native_client::pull_media::sources(
            &talia_native_client::pull_html::readable(body),
        ) {
            main.want_pull_picture(&key(main, &source));
        }
        viewer_scenes::serve(main);
    }
}

fn want(main: &mut Main) {
    ask(main);
    viewer_scenes::serve(main);
}

/// Asks for the pictures, which the page does only once it is drawn.
pub(crate) fn ask(main: &mut Main) {
    let changed = format!("https://github.com/Harbour/Lighthouse/raw/{HEAD}/art/lamp.png");
    for source in [ATTACHED, OPEN, &changed] {
        main.want_pull_picture(&key(main, source));
    }
}

/// The same with the pictures here.
pub fn pictured(app: &mut App, dark: bool) {
    open(app, dark);
    if let Some(main) = app.main_mut() {
        want(main);
    }
}

/// Two servers side by side, each with a pull request and its pictures in a tab of its thread;
/// "Desk" has the keyboard.
fn beside(app: &mut App) {
    two(app, |main, _| {
        main.keep_preference("diffFilesCollapsed", false.into());
        scenes::answer_pull(main, &detail(), &activity());
        code(main);
        want(main);
    });
}

/// The picture that stands far down "Tower"'s conversation.
pub const BELOW: &str = "https://pictures.invalid/below.png";

/// The same, where only "Tower"'s pull request has a picture, and it is out of sight: at the end
/// of a long conversation.
fn below(app: &mut App) {
    two(app, |main, tower| {
        // The server sends the oldest first and the page shows the newest first: the first of
        // ten is the last in sight.
        let mut comments: Vec<Value> = (1..10)
            .map(|number| {
                comment(
                    number,
                    &"The lamp is lit again after the cut.\n\n".repeat(8),
                )
            })
            .collect();
        if tower {
            comments.insert(0, comment(0, &format!("![The cut]({BELOW})")));
        }
        let mut activity = activity();
        activity["comments"] = json!(comments);
        activity["reviewThreads"] = json!([]);
        let mut detail = detail();
        detail["body"] = "Short.".into();
        scenes::answer_pull(main, &detail, &activity);
    });
}

fn comment(number: u32, body: &str) -> Value {
    json!({"id": format!("c{number}"), "kind": "issue-comment", "author": {"login": "bea"},
        "body": body, "createdAt": format!("2026-12-20T15:{number:02}:00.000Z")})
}

/// "Desk" and "Tower" side by side, each with the pull request, which `answer` fills. That is told
/// whether it is "Tower".
fn two(app: &mut App, answer: impl Fn(&mut Main, bool)) {
    let tower = Cell::new(true);
    let tools = |app: &mut App| scenes::tools(app, false);
    beside_scenes::both(app, tools, |main| {
        main.open_surface(Surface::PullRequest {
            project: Some("p1".into()),
            host: Some("github.com".into()),
            repository: "Harbour/Lighthouse".into(),
            number: 44,
        });
        answer(main, tower.replace(false));
    });
}
