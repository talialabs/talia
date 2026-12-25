//! Made-up task lists for their line in the pill over the message field (`scenes.rs`).

use talia_native_client::details_card::tasks::{Progress, Step};
use talia_native_client::thread::RunStatus;
use talia_native_client::thread::task_line::TaskLine;

use crate::app::App;
use crate::app::pill::About;
use crate::scenes::{Scene, answer, show, thread_of, user};

pub const ALL: &[(&str, Scene)] = &[
    ("task-line", |app| task_line(app, false, &THREE, false)),
    ("task-line-dark", |app| task_line(app, true, &THREE, false)),
    ("task-line-long", |app| task_line(app, false, &MANY, false)),
    ("task-line-done", |app| task_line(app, false, &DONE, false)),
    ("task-line-over", |app| task_line(app, false, &THREE, true)),
    ("task-line-open", |app| open(app, false, &THREE)),
    ("task-line-open-dark", |app| open(app, true, &THREE)),
    ("task-line-open-long", |app| open(app, false, &MANY)),
];

/// The same, pressed.
fn open(app: &mut App, dark: bool, steps: &[(&str, Progress)]) {
    task_line(app, dark, steps, false);
    if let Some(main) = app.main_mut() {
        main.toggle_task_line("plan-1");
    }
}

const THREE: [(&str, Progress); 3] = [
    ("Read the logbook", Progress::Completed),
    ("Paint the door", Progress::Running),
    ("Trim the wick", Progress::Pending),
];

const DONE: [(&str, Progress); 3] = [
    ("Read the logbook", Progress::Completed),
    ("Paint the door", Progress::Completed),
    ("Trim the wick", Progress::Completed),
];

const MANY: [(&str, Progress); 14] = [
    ("Read the logbook of the last winter", Progress::Completed),
    ("Paint the door", Progress::Completed),
    ("Trim the wick", Progress::Completed),
    ("Polish the lens", Progress::Completed),
    ("Count the spare lamps", Progress::Completed),
    ("Oil the winding gear", Progress::Running),
    ("Test the fog signal", Progress::Pending),
    ("Order kerosene", Progress::Pending),
    ("Sweep the stairs", Progress::Pending),
    ("Mend the railing", Progress::Pending),
    ("Wash the windows", Progress::Pending),
    ("Check the barometer", Progress::Pending),
    ("Write to the harbour master", Progress::Pending),
    ("Close the logbook", Progress::Pending),
];

/// A turn with a list of `steps`, at work or over.
fn task_line(app: &mut App, dark: bool, steps: &[(&str, Progress)], over: bool) {
    let items = vec![
        user("ask", "r1", "Make the station ready for the winter."),
        answer("first-words", "r1", "Starting with what the logbook says."),
    ];
    let status = if over {
        RunStatus::Completed
    } else {
        RunStatus::Running
    };
    let mut thread = thread_of(items, &[("r1", status)]);
    let steps = steps.iter().enumerate().map(|(at, (text, status))| Step {
        id: format!("s{at}"),
        text: (*text).into(),
        status: *status,
        duration_ms: (*status == Progress::Completed).then_some(42_000),
    });
    thread.task_line = Some(TaskLine {
        plan: "plan-1".into(),
        steps: steps.collect::<Vec<_>>().into(),
        settled: over,
    });
    show(app, dark, thread);
    if let Some(main) = app.main_mut() {
        main.turn_pill(About::Work);
    }
}
