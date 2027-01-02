//! Pictures of what does not come outside of the words of a thread: the screenshot of an
//! annotation, the rest of a large file, a file that a viewer shows, and of pull requests and issues
//! the diffs, the images and the comments.

use serde_json::{Value, json};
use talia_native_client::events::Author;
use talia_native_client::thread::{Kind, RunStatus, Status};
use talia_native_client::{Action, Event, Refusal, pull_code, pull_talk, unloaded};

use crate::app::pull_code::Tab;
use crate::app::right::Surface;
use crate::app::{App, Server};
use crate::late_others_scenes::refuse;
use crate::late_scenes::{disconnect, refold};
use crate::scenes::{Scene, answer, item, show, thread_of, tools};
use crate::{
    file_tools_scenes, issues_scenes, pull_code_rows_scenes, pull_code_scenes, pull_media_scenes,
};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("late-annotation", |app| annotation(app, false)),
    ("late-annotation-dark", |app| annotation(app, true)),
    ("late-annotation-away", |app| {
        annotated(app, false);
        disconnect(app);
    }),
    ("late-rest", |app| rest(app, false)),
    ("late-rest-dark", |app| rest(app, true)),
    ("late-database", |app| database(app, false)),
    ("late-database-dark", |app| database(app, true)),
    ("late-database-away", |app| {
        opened(app, false);
        disconnect(app);
    }),
    ("late-pull-images", |app| pull_images(app, false)),
    ("late-pull-images-dark", |app| pull_images(app, true)),
    ("late-pull-comments", |app| pull_comments(app, false)),
    ("late-pull-comments-dark", |app| pull_comments(app, true)),
    ("late-pull-diff", |app| pull_diff(app, false)),
    ("late-pull-diff-dark", |app| pull_diff(app, true)),
    ("late-issue-comments", |app| issue_comments(app, false)),
    ("late-issue-comments-dark", |app| issue_comments(app, true)),
    ("late-issue-older", |app| issue_older(app, false)),
    ("late-issue-older-dark", |app| issue_older(app, true)),
];

const WHY: &str = "The disk of the server does not answer.";

/// What a forge's program says when it asked for too much.
fn limited() -> Refusal {
    Refusal {
        tag: "PullRequestOperationError".to_owned(),
        text: "GitHub CLI failed: API rate limit exceeded".to_owned(),
    }
}

/// A message with a part of a page, its card open.
fn annotated(app: &mut App, dark: bool) {
    let context = json!({"records": [
        {"kind": "preview-annotation", "contextId": "a", "annotationId": "a1",
            "screenshotContextId": "image_a1", "pageUrl": "http://localhost:5173/",
            "pageTitle": "Harbour", "comment": "Make this one larger",
            "targetSummary": "1 selected element", "elements": [{"tagName": "button",
            "selector": "#go", "htmlPreview": "<button>Go</button>"}]},
        {"kind": "image", "contextId": "image_a1", "attachmentId": "shot-1"}]});
    let kind = Kind::User {
        steer: None,
        text: "Change [Harbour](t3-context://v1/preview-annotation/a) please.".into(),
        attachments: vec![
            json!({"type": "image", "id": "shot-1", "name": "harbour.png",
            "mimeType": "image/png", "sizeBytes": 20_000}),
        ],
        context,
        retried: false,
        author: Author::You,
        fresh: false,
        script: None,
        switch: None,
    };
    let items = vec![
        item("ask", "r1", Status::Done, kind),
        answer("said", "r1", "The button is larger now."),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    if let Some(main) = app.main_mut() {
        main.toggle("held:ask");
        main.want_sent_pictures(None, &["shot-1".to_owned()]);
    }
    refold(app);
}

fn annotation(app: &mut App, dark: bool) {
    annotated(app, dark);
    if let Some(main) = app.main_mut() {
        refuse(main, "", WHY);
        main.seen_mut().rest();
    }
    refold(app);
}

fn rest(app: &mut App, dark: bool) {
    tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    let path = "logs/foghorn.log";
    main.open_surface(Surface::File(path.to_owned()));
    let contents = "0001 the horn sounded\n0002 the horn sounded\n0003 the horn sounded\n";
    file_tools_scenes::answer(
        main,
        "projects.readFile",
        json!({"relativePath": path, "contents": contents, "byteLength": 2_000_000,
            "truncated": true}),
    );
    refuse(main, "", WHY);
}

fn opened(app: &mut App, dark: bool) {
    tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_surface(Surface::File("data/tides.db".to_owned()));
    }
}

fn database(app: &mut App, dark: bool) {
    opened(app, dark);
    if let Some(main) = app.main_mut() {
        refuse(main, "", WHY);
    }
}

fn pull_images(app: &mut App, dark: bool) {
    pull_media_scenes::open(app, dark);
    let Some(main) = app.main_mut() else { return };
    pull_media_scenes::ask(main);
    // The server has no login for the host, and the web does not give them either.
    let mut done = 0;
    loop {
        refuse(main, "AssetWorkspaceAssetNotFoundError", "No.");
        let Server::Scripted(actions) = &main.server else {
            return;
        };
        let got = { actions.iter().skip(done) }.filter_map(|action| match action {
            Action::Fetch { number, source, .. } => Some((
                *number,
                format!("{source:?}").contains(pull_media_scenes::ATTACHED),
            )),
            _ => None,
        });
        let got: Vec<(u64, bool)> = got.collect();
        if done == actions.len() {
            return;
        }
        done = actions.len();
        // One is given only to who is signed in, the others' host does not answer.
        for (number, private) in got {
            let tag = if private { unloaded::FILE_GONE } else { "" };
            let file = Err(Refusal {
                tag: tag.to_owned(),
                text: "HTTP 503 from pictures.invalid".to_owned(),
            });
            main.heard(Event::Fetched { number, file });
        }
    }
}

fn pull_comments(app: &mut App, dark: bool) {
    pull_code_rows_scenes::long(app, dark);
    let Some(main) = app.main_mut() else { return };
    if let Some(page) = main.pull_key() {
        main.load_more_pull_comments(&page, "t1", "next-1");
    }
    issues_scenes::answer(main, pull_talk::MORE, Err(limited()));
}

/// One file's diff that was asked for by itself, and the files after those that are here.
fn pull_diff(app: &mut App, dark: bool) {
    pull_code_scenes::open(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.choose_pull_tab(Tab::Code);
    issues_scenes::answer(main, "pullRequests.invalidate", Ok(Value::Null));
    issues_scenes::answer(
        main,
        "pullRequests.filesViewed",
        Ok(pull_code_scenes::marks()),
    );
    issues_scenes::answer(main, pull_code::DIFF, Ok(pull_code_scenes::page(Some("2"))));
    main.load_withheld("pnpm-lock.yaml");
    issues_scenes::answer(main, pull_code::DIFF, Err(limited()));
    main.load_more_pull_diff();
    issues_scenes::answer(main, pull_code::DIFF, Err(limited()));
}

fn issue(app: &mut App, dark: bool, change: impl FnOnce(&mut Value)) {
    issues_scenes::open_with(app, dark, change);
}

fn issue_comments(app: &mut App, dark: bool) {
    issue(app, dark, |detail| {
        detail["comments"] = json!([]);
        detail["commentsUnavailable"] = true.into();
    });
}

fn issue_older(app: &mut App, dark: bool) {
    issue(app, dark, |detail| {
        detail["commentsCursor"] = "before-c1".into()
    });
    let Some(main) = app.main_mut() else { return };
    if let Some(id) = main.issues.selected().map(str::to_owned) {
        main.older_issue_comments(&id);
    }
    let limited = json!({"_tag": "IssueOperationError", "operation": "comments",
        "detail": "GitHub CLI failed: API rate limit exceeded", "reason": "rate-limited"});
    let refusal = Refusal {
        tag: "IssueOperationError".to_owned(),
        text: limited.to_string(),
    };
    issues_scenes::answer(main, "issues.comments", Err(refusal));
}
