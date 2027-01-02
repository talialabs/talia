//! Pictures of what else does not come: images of answers, messages and steps, earlier messages and
//! the diff of an approval.

use std::collections::HashMap;
use std::sync::Arc;

use talia_native_client::output::Detail;
use talia_native_client::pictures::size_key;
use talia_native_client::thread::{Kind, Older, RunStatus, Status, ToolKind};
use talia_native_client::unloaded::Unloaded;
use talia_native_client::{Action, Event, Refusal};

use crate::app::viewer::{Origin, tool_key};
use crate::app::{App, Main, Server};
use crate::late_scenes::{disconnect, refold};
use crate::scenes::{Scene, answer, approval_of_a_change, give, item, show, thread_of, tool, user};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("late-images", |app| images(app, false)),
    ("late-images-dark", |app| images(app, true)),
    ("late-images-gone", |app| gone(app, false)),
    ("late-images-gone-dark", |app| gone(app, true)),
    ("late-images-away", |app| {
        said(app, false);
        disconnect(app);
    }),
    ("late-images-away-dark", |app| {
        said(app, true);
        disconnect(app);
    }),
    ("late-images-sized", |app| sized(app, false)),
    ("late-images-sized-dark", |app| sized(app, true)),
    ("late-images-sized-away", |app| {
        known(app, false);
        disconnect(app);
    }),
    ("late-tiles", |app| tiles(app, false)),
    ("late-tiles-dark", |app| tiles(app, true)),
    ("late-tiles-small", |app| small(app, false)),
    ("late-tiles-small-dark", |app| small(app, true)),
    ("late-tiles-away", |app| {
        asked(app, false);
        disconnect(app);
    }),
    ("late-viewer", |app| viewer(app, false)),
    ("late-viewer-dark", |app| viewer(app, true)),
    ("late-earlier", |app| {
        earlier(app, false, Older::Failed, true)
    }),
    ("late-earlier-dark", |app| {
        earlier(app, true, Older::Failed, true)
    }),
    ("late-earlier-again", |app| {
        earlier(app, false, Older::Loading, true);
    }),
    ("late-earlier-away", |app| {
        earlier(app, false, Older::More, false);
        disconnect(app);
    }),
    ("late-diff", |app| diff(app, false)),
    ("late-diff-dark", |app| diff(app, true)),
    ("late-diff-away", |app| {
        approval_of_a_change(app);
        give(app, &[]);
        disconnect(app);
    }),
];

const WHY: &str = "The disk of the server does not answer.";

/// Images alone, side by side, between words and in a table.
const SAID: &str = "The new curve starts sooner:\n\n![The two curves](charts/curves.png)\n\n\
Both pages:\n\n![Before](pages/before.png)\n![After](pages/after.png)\n\n\
The sign ![a lamp](signs/lamp.png) stands for a lamp that is lit.\n\n\
| Page | Picture |\n|---|---|\n| Harbour | ![The harbour](charts/harbour.png) |\n";

fn said(app: &mut App, dark: bool) {
    let items = vec![
        user("ask", "r1", "Show me the curves and the pages."),
        answer("said", "r1", SAID),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    if let Some(main) = app.main_mut() {
        main.want_answer_media("said");
    }
}

/// The same where the server has said how large the images are.
fn known(app: &mut App, dark: bool) {
    said(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut view = main.view.clone();
    if let Some(thread) = &mut view.thread {
        let size = |source, size| (size_key(source), size);
        let sizes = [
            size("charts/curves.png", (960, 540)),
            size("pages/before.png", (320, 200)),
            size("pages/after.png", (320, 200)),
            size("signs/lamp.png", (24, 24)),
            size("charts/harbour.png", (300, 190)),
        ];
        let sizes: HashMap<String, (u32, u32)> = sizes.into_iter().collect();
        let sizes = [("said".to_owned(), Arc::new(sizes))];
        Arc::make_mut(thread).sizes = Arc::new(sizes.into_iter().collect());
    }
    main.show_at_once(view);
    refold(app);
}

fn sized(app: &mut App, dark: bool) {
    known(app, dark);
    if let Some(main) = app.main_mut() {
        refuse(main, "", WHY);
        main.seen_mut().rest();
    }
    refold(app);
}

fn images(app: &mut App, dark: bool) {
    said(app, dark);
    if let Some(main) = app.main_mut() {
        refuse(main, "", WHY);
        main.seen_mut().rest();
    }
    refold(app);
}

fn gone(app: &mut App, dark: bool) {
    said(app, dark);
    if let Some(main) = app.main_mut() {
        let why = "Workspace asset was not found.";
        refuse(main, "AssetWorkspaceAssetNotFoundError", why);
    }
    refold(app);
}

/// A message with one picture, one with three, and steps that looked at two.
fn asked(app: &mut App, dark: bool) {
    let sent = |id: &str, run: &str, words: &str, names: &[&str]| {
        let attachments = names.iter().map(|name| {
            serde_json::json!({"type": "image", "id": name, "name": format!("{name}.png"),
                "mimeType": "image/png", "sizeBytes": 20_000})
        });
        let attachments = attachments.collect();
        let mut message = (*user(id, run, words)).clone();
        if let Kind::User {
            attachments: all, ..
        } = &mut message.kind
        {
            *all = attachments;
        }
        Arc::new(message)
    };
    let read = |id: &str, path: &str| {
        let mut looked = tool(ToolKind::Other, "Read", path);
        looked.viewed = Some(path.to_owned());
        item(id, "r2", Status::Done, Kind::Tool(looked))
    };
    let items = vec![
        sent("ask", "r1", "Why is the chart dark?", &["chart"]),
        answer("told", "r1", "The lamp is drawn over it."),
        sent("more", "r2", "And these?", &["north", "south", "quay"]),
        read("before", "charts/before.png"),
        read("after", "charts/after.png"),
    ];
    let runs = [("r1", RunStatus::Completed), ("r2", RunStatus::Running)];
    show(app, dark, thread_of(items, &runs));
    if let Some(main) = app.main_mut() {
        for id in ["chart", "north", "south", "quay"] {
            main.load_picture(id.to_owned());
        }
        let looked = main.gallery();
        let looked: Vec<_> = { looked.into_iter() }
            .filter(|one| matches!(one.origin, Origin::Viewed { .. }))
            .collect();
        main.want_pictures(None, &looked);
    }
}

fn tiles(app: &mut App, dark: bool) {
    asked(app, dark);
    if let Some(main) = app.main_mut() {
        refuse(main, "", WHY);
        main.seen_mut().rest();
    }
    refold(app);
}

/// The same where the steps' images are known to be a low one and a narrow one: no button fits in.
fn small(app: &mut App, dark: bool) {
    tiles(app, dark);
    if let Some(main) = app.main_mut() {
        for one in main.gallery() {
            if let Origin::Viewed { path, .. } = &one.origin {
                let size = match path.contains("before") {
                    true => (300, 20),
                    false => (40, 160),
                };
                main.learn_shape(&tool_key(&one.origin), size);
            }
        }
        main.seen_mut().rest();
    }
    refold(app);
}

/// One that could not be got, opened over the window.
fn viewer(app: &mut App, dark: bool) {
    said(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_picture(&Origin::Named {
            item: "said".to_owned(),
            source: "charts/curves.png".to_owned(),
        });
        refuse(main, "", WHY);
        main.seen_mut().rest();
    }
    refold(app);
}

/// The server refuses every file it was asked for and has not answered for.
pub fn refuse(main: &mut Main, tag: &str, why: &str) {
    let mut done = 0;
    loop {
        let Server::Scripted(actions) = &main.server else {
            return;
        };
        let asked: Vec<u64> = { actions.iter().skip(done) }
            .filter_map(|action| match action {
                Action::Call { number, call } if call.method == "assets.createUrl" => Some(*number),
                _ => None,
            })
            .collect();
        if done == actions.len() {
            return;
        }
        done = actions.len();
        for number in asked {
            let refusal = Refusal {
                tag: tag.to_owned(),
                text: why.to_owned(),
            };
            let answer = Err(refusal);
            main.heard(Event::Answered { number, answer });
        }
    }
}

fn earlier(app: &mut App, dark: bool, older: Older, why: bool) {
    let items = vec![
        user("ask", "r1", "Make the signal start at once."),
        answer(
            "said",
            "r1",
            "It starts at the first low reading now, and both tests pass.",
        ),
    ];
    let mut thread = thread_of(items, &[("r1", RunStatus::Completed)]);
    thread.older = older;
    thread.older_why = why.then(|| {
        Arc::new(Unloaded {
            why: "The server did not answer in time.".to_owned(),
            again: true,
        })
    });
    show(app, dark, thread);
}

fn diff(app: &mut App, dark: bool) {
    approval_of_a_change(app);
    app.dark = Some(dark);
    let failed = Detail::failed("The database is locked by another program.".to_owned());
    give(app, &[("change", failed.clone()), ("added", failed)]);
    refold(app);
}
