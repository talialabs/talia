//! What a run links to, in the place of the run or the question (`LinkedViewer`): the way back,
//! and the issue, pull request or thread in the app's own view of it.

use rune::{El, Tx, col, el, row};
use talia_native_client::workflows::Reference;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::{App, Main};
use crate::forks_view;
use crate::icons;
use crate::issues_view;
use crate::look::Look;

/// `question`: it lies over a question, not over a run.
pub(super) fn view(
    app: &App,
    main: &Main,
    dark: bool,
    reference: &Reference,
    question: bool,
) -> El {
    let look = app.look(dark);
    let back = if question {
        "Back to question"
    } else {
        "Back to run"
    };
    // A thread has no web address, and an address the browser would not take is not offered.
    let url = (reference.url.clone())
        .filter(|url| url.starts_with("http://") || url.starts_with("https://"));
    let web = url.map(|url| {
        issues_view::tool(
            look,
            "workflow-linked-web",
            &icons::EXTERNAL,
            "Open on the web",
        )
        .on_press(move |app: &mut App, tx: &mut Tx| {
            let opened = tx.open_url(&url).is_ok();
            if let (false, Some(main)) = (opened, app.main_mut()) {
                main.notice = Some(format!("This link cannot be opened here: {url}"));
            }
        })
    });
    let bar = row()
        .key("workflow-linked-bar")
        .h(36.0)
        .px(8.0)
        .gap(4.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(back_button(look, back))
        .child(el().grow(1.0))
        // The conversation has no line of its own over it.
        .children({ reference.thread() }.and_then(|_| forks_view::reconnecting(look, main)))
        .child(
            issues_view::tool(
                look,
                "workflow-linked-page",
                &icons::MAXIMIZE,
                "Open on its own page",
            )
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_workflow_beside_page();
                }
            }),
        )
        .children(web);
    col()
        // Another item is another page: nothing of the last one stays.
        .key(format!(
            "workflow-linked-{}-{}",
            reference.kind, reference.key
        ))
        .role("group")
        .label("Linked item")
        .grow(1.0)
        .min_h(0.0)
        .child(bar)
        .child(item(app, main, dark, look, reference))
}

fn back_button(look: &Look, words: &str) -> El {
    Button::new(words.to_owned())
        .variant(Variant::Ghost)
        .size(Size::Micro)
        .build(look.paint())
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.close_workflow_beside();
                // The button goes from the screen; what has the keyboard would go with it.
                tx.blur();
            }
        })
        .key("workflow-linked-back")
}

fn item(app: &App, main: &Main, dark: bool, look: &Look, reference: &Reference) -> El {
    let held = col().key("workflow-linked-item").grow(1.0).min_h(0.0);
    if let Some(issue) = reference.issue() {
        let id = crate::app::issues::id(&issue);
        return held.child(issues_view::issue(app, main, dark, &id, true));
    }
    if reference.pull().is_some() {
        let tab = crate::app::pull_code::Tab::Summary;
        return held
            .children(crate::pull_head_view::head(app, look, main, tab))
            .children(crate::git_actions::pull::pushed(look, main))
            .child(crate::git_actions::pull::view(app, look, main));
    }
    match reference.thread() {
        Some(thread) => {
            let page = main.workflows_width();
            // On a narrow page it has the list's place.
            let list = if main.workflows_narrow() {
                0.0
            } else {
                super::list_width(page)
            };
            let wide = page - list;
            held.child(forks_view::beside_pane(app, main, dark, thread, wide))
        }
        // Only what the app can show is opened here.
        None => held,
    }
}
