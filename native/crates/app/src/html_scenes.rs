//! Made-up pages an agent showed, for pictures and tests.

use serde_json::json;
use talia_native_client::html;
use talia_native_client::thread::{Kind, RunStatus, Status, ThreadView};

use crate::app::App;
use crate::scenes;

/// What the page says, as the server gives it out.
pub const LAMPS: &str = include_str!("../../page/tests/pages/lamp-hours.html");

pub const ATTACHMENT: &str = "scene-0f8fad5b-d9cb-469f-a165-70867728950e-html";

fn shown() -> html::Page {
    let output = json!({"htmlRender": {"attachmentId": ATTACHMENT, "title": "Lamp hours",
        "height": 260}});
    html::of("html_render", &output, "completed", "scene").unwrap_or_else(|| {
        unreachable!("the output above is a render");
    })
}

/// A conversation with a page in it that is not there yet.
pub fn page(app: &mut App, dark: bool) {
    let items = vec![
        scenes::user("ask", "r1", "How long was each lamp on this week?"),
        scenes::answer("lead", "r1", "Here are the hours by lamp:"),
        scenes::item("page", "r1", Status::Done, Kind::Page(Box::new(shown()))),
        scenes::answer("after", "r1", "The hall lamp was on the longest."),
    ];
    let thread = scenes::thread_of(items, &[("r1", RunStatus::Completed)]);
    scenes::show(app, dark, thread);
}

/// How many pages [`many`] shows.
pub const MANY: usize = 8;

/// The attachment of one of them.
#[must_use]
pub fn one_of_many(at: usize) -> String {
    format!("scene-many-{at}-html")
}

/// What one of them says: a table of its own length, so that each has another height.
#[must_use]
pub fn text_of_many(at: usize) -> String {
    let rows: String = (0..6 + at * 5 % 11)
        .map(|row| {
            format!(
                "<tr><td>Lamp {row}</td><td>{} h</td></tr>",
                (row * 7 + at) % 24
            )
        })
        .collect();
    format!(
        "<style>body{{margin:0}}td{{padding:6px 12px;border-bottom:1px solid gray}}</style>\
         <h3>Week {at}</h3><table>{rows}</table><p id=sum></p>\
         <p>{}</p>\
         {}\
         <script>sum.textContent = document.querySelectorAll('tr').length + ' lamps'</script>",
        // As wide as the page is, so many lines.
        "The hours are those of the week, from Monday to Sunday. ".repeat(6),
        // What is missing is said below the page.
        if at == MANY - 1 {
            "<video></video>"
        } else {
            ""
        }
    )
}

/// A long conversation with a page in every answer. As with pages of before servers measured them,
/// all that is known of their heights is what the agent asked for, which is not how tall they are.
#[must_use]
pub fn many(thread: &str) -> ThreadView {
    let mut items = Vec::new();
    let mut runs = Vec::new();
    for at in 0..MANY {
        let output = json!({"htmlRender": {"attachmentId": one_of_many(at),
            "title": format!("Week {at}"), "height": 300}});
        let Some(page) = html::of("html_render", &output, "completed", thread) else {
            continue;
        };
        let run = format!("r{at}");
        let words = "The hall lamp was on the longest, and the one at the stairs came after it. ";
        items.extend([
            scenes::user(&format!("ask-{at}"), &run, "How long was each lamp on?"),
            scenes::answer(&format!("lead-{at}"), &run, "Here are the hours by lamp:"),
            scenes::item(
                &format!("page-{at}"),
                &run,
                Status::Done,
                Kind::Page(Box::new(page)),
            ),
            scenes::answer(&format!("after-{at}"), &run, &words.repeat(2)),
        ]);
        runs.push(run);
    }
    let runs: Vec<_> = { runs.iter() }
        .map(|run| (run.as_str(), RunStatus::Completed))
        .collect();
    let mut shown = scenes::thread_of(items, &runs);
    shown.id = thread.to_owned();
    shown
}

/// A conversation in which the agent saved a widget for a phone's home screen.
pub fn home_widget(app: &mut App, dark: bool) {
    let items = vec![
        scenes::user("ask", "r1", "Put the lamp hours on my phone."),
        scenes::item("widget", "r1", Status::Done, Kind::HomeWidget),
        scenes::answer("after", "r1", "I saved the widget."),
    ];
    let thread = scenes::thread_of(items, &[("r1", RunStatus::Completed)]);
    scenes::show(app, dark, thread);
}

/// The same page drawn on this computer, where a process may be started for it.
pub fn drawn_here(app: &mut App, dark: bool) {
    page(app, dark);
    give(app, LAMPS.to_owned());
}

/// It with a ground of its own, black in the light app and white in the dark one: what lies over
/// a page is seen there too.
pub fn drawn_against(app: &mut App, dark: bool) {
    let [ground, words] = if dark {
        ["#fff", "#000"]
    } else {
        ["#000", "#fff"]
    };
    let own = format!(
        "<style>:root{{--background:{ground};--card:{ground};--border:{ground};\
         --foreground:{words}}}</style></body>"
    );
    page(app, dark);
    give(app, LAMPS.replace("</body>", &own));
}

fn give(app: &mut App, text: String) {
    let is_here = app.draws_pages();
    if let Some(main) = app.main_mut() {
        main.own_text(ATTACHMENT, Some(text));
        if is_here {
            main.draw_pages_here();
        }
    }
}

/// It open large over the window, drawn on this computer.
pub fn drawn_large(app: &mut App, dark: bool) {
    large(app, dark);
    give(app, LAMPS.to_owned());
}

/// The page open large over the window.
pub fn large(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        let pane = main.pane();
        main.enlarge_page(pane, shown());
    }
}
