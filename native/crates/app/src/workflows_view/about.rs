//! The workflow runs about an issue or a pull request, on its page (`WorkflowRunsAbout`).

use rune::{El, Tx, col, el, icon, row, text};
use serde_json::Value;
use talia_native_client::workflows::list::{self, Node, Tone};

use crate::app::{App, Main};
use crate::icons;
use crate::look::{BADGE, Look, TINY, TINY_MEDIUM};

/// Nothing is seen, and no room taken, while no server has a run about `item`, what
/// `workflows.about` is asked. `above` and `below` are the room the rows stand in.
pub(crate) fn section(
    app: &App,
    main: &Main,
    look: &Look,
    item: Value,
    (above, below): (f32, f32),
) -> El {
    let asked = talia_json::stringify(&item);
    let servers = app.workflow_servers(main);
    let rows: Vec<El> = (servers.iter())
        .filter_map(|(server, _)| Some((*server, app.server_screen(server)?)))
        .flat_map(|(server, screen)| {
            let runs = screen.runs_about(&asked).iter();
            runs.map(move |node| line(look, server, node))
        })
        .collect();
    let ids: Vec<&str> = servers.iter().map(|(server, _)| *server).collect();
    // By key: it is made anew for another item, and when another server can be asked.
    let ask = el()
        .key(format!("workflow-about-ask:{asked}:{}", ids.join(",")))
        .on_mount(move |app: &mut App, _: &mut Tx| app.ask_runs_about(&item));
    let section = col().key("workflow-about").child(ask);
    if rows.is_empty() {
        return section;
    }
    section
        .pt(above)
        .pb(below)
        .gap(4.0)
        .child(text("Workflow runs").font(TINY_MEDIUM).color(look.muted))
        .children(rows)
}

fn line(look: &Look, server: &str, node: &Node) -> El {
    let run = &node.run;
    let (letters, shade) = list::chip(&run.workflow);
    // Sky, violet, amber, emerald, rose.
    let shade = look.project([10, 13, 3, 7, 17][shade % 5]);
    let (word, tone) = list::state(node);
    let ink = match tone {
        Tone::Input => look.waiting,
        Tone::Failed => look.failed,
        Tone::Working => look.working,
        Tone::Quiet => look.muted,
        Tone::Done => look.done,
    };
    let question = node.questions.first().map(|one| list::asked(one).title);
    let mark = match tone {
        Tone::Working => Some(el().size(6.0, 6.0).radius(3.0).fill(ink)),
        Tone::Done => Some(icon(&icons::CHECK, 12.0).color(ink)),
        _ => None,
    };
    let (server, id) = (server.to_owned(), run.id.clone());
    row()
        .key(format!("workflow-about:{server}:{id}"))
        .role("link")
        .focusable(true)
        .label(format!("Open run {}, {}, {word}", run.title, run.workflow))
        .h(26.0)
        .px(6.0)
        .gap(6.0)
        .min_w(0.0)
        .radius(6.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| app.open_run_of(&server, &id, tx))
        .child(
            row()
                .size(16.0, 16.0)
                .radius(4.0)
                .center()
                .fill(shade.alpha(0.15))
                .child(text(letters).font(BADGE).color(shade)),
        )
        .child(
            text(run.title.clone())
                .font(TINY)
                .color(look.text)
                .truncate()
                .min_w(0.0)
                .grow(1.0),
        )
        .children(question.map(|question| {
            text(question)
                .font(TINY)
                .color(look.muted)
                .truncate()
                .min_w(0.0)
                .max_w(240.0)
        }))
        .child(
            row()
                .gap(4.0)
                .items_center()
                .children(mark)
                .child(text(word).font(TINY_MEDIUM).color(ink)),
        )
}
