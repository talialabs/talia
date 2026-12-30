//! A long thread with everything that costs something to draw, for `scripts/scroll-frames.mjs`: code, tables, pictures,
//! long prose, and steps folded and open. All of it is invented, and the same every time.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::Beside;
use talia_native_client::output::{Detail, Fetch, Styled};
use talia_native_client::shell::ShellFold;
use talia_native_client::tabs::Direction;
use talia_native_client::thread::agent::Record;
use talia_native_client::thread::{Item, Kind, Older, RunStatus, Status, Tool, ToolKind};
use talia_native_client::wire::ShellItem;

use crate::app::{App, Main};
use crate::scenes::{Scene, answer, invented, item, show, thread_of, tool, user};

pub const ALL: &[(&str, Scene)] = &[
    ("scroll", |app| mixed(app, false, false, false)),
    ("scroll-dark", |app| mixed(app, true, false, false)),
    ("scroll-open", |app| mixed(app, false, true, false)),
    ("scroll-writes", |app| mixed(app, false, false, true)),
    ("scroll-panes", panes),
    ("scroll-list", list),
    ("scroll-page", page),
];

const TURNS: usize = 80;

const WORDS: &[&str] = &[
    "harbour",
    "lamp",
    "tide",
    "reading",
    "keeper",
    "signal",
    "fog",
    "chart",
    "the",
    "a",
    "of",
    "before",
    "after",
    "station",
    "buoy",
    "log",
    "quay",
    "depth",
    "night",
    "turns",
    "sounds",
    "waits",
    "for",
    "and",
    "its",
    "metres",
    "lighthouse",
    "water",
    "with",
    "under",
    "clear",
    "slow",
    "between",
    "it",
    "is",
    "then",
    "measured",
    "again",
];

/// Words by a fixed row of numbers, so that no two turns are alike and every start gives the same.
struct Dice(u64);

impl Dice {
    fn under(&mut self, end: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 40).unwrap_or(0) % end.max(1)
    }

    fn word(&mut self) -> &'static str {
        WORDS[self.under(WORDS.len())]
    }

    fn line(&mut self, count: usize) -> String {
        let words: Vec<_> = (0..count).map(|_| self.word()).collect();
        words.join(" ")
    }

    fn prose(&mut self) -> String {
        let count = 45 + self.under(60);
        let words = self.line(count);
        let name = self.word();
        format!(
            "{words}, as `{name}.rs` says. **{}** {}.",
            self.line(3),
            self.line(12)
        )
    }

    fn code(&mut self, lines: usize) -> String {
        let mut code = String::from("```rust title=\"src/signal.rs\"\n");
        for at in 0..lines {
            let (one, two) = (self.word(), self.word());
            code += &match at % 5 {
                0 => format!("/// {}\n", self.line(8)),
                1 => format!("pub fn {one}_{at}({two}: u32) -> Option<&'static str> {{\n"),
                2 => format!("    let {one} = {two}.iter().filter(|n| **n > {at}).count();\n"),
                3 => format!(
                    "    if {one} == \"{two}\" {{ return Some(\"{}\"); }}\n",
                    self.line(4)
                ),
                _ => "}\n".to_owned(),
            };
        }
        code + "```\n"
    }

    fn table(&mut self, rows: usize) -> String {
        let mut table =
            String::from("| Station | Reading | Depth | What it says |\n|---|---|---:|---|\n");
        for at in 0..rows {
            table += &format!(
                "| {} {at} | `{}` | {} | {} |\n",
                self.word(),
                self.word(),
                self.under(900),
                self.line(7)
            );
        }
        table
    }

    fn list(&mut self, points: usize) -> String {
        (0..points)
            .map(|_| format!("- **{}** {}\n", self.word(), self.line(14)))
            .collect()
    }
}

fn said(dice: &mut Dice, turn: usize) -> String {
    let mut text = format!("{}\n\n", dice.prose());
    match turn % 4 {
        0 => text += &format!("{}\n{}", dice.code(28), dice.prose()),
        1 => text += &format!("{}\n{}", dice.table(9), dice.prose()),
        2 => {
            text += &format!(
                "## {}\n\n{}\n{}\n\n{}",
                dice.line(4),
                dice.list(6),
                dice.prose(),
                dice.prose()
            )
        }
        _ => text += &format!("{}\n{}\n{}", dice.code(12), dice.list(4), dice.table(4)),
    }
    text
}

fn steps(dice: &mut Dice, turn: usize, run: &str) -> Vec<Arc<Item>> {
    (0..6)
        .map(|at| {
            let (kind, title, subject) = match at % 3 {
                0 => (
                    ToolKind::Command,
                    "Ran command",
                    format!("cargo test {} -- {}", dice.word(), dice.word()),
                ),
                1 => (
                    ToolKind::Other,
                    "Read",
                    format!("src/{}/{}.rs", dice.word(), dice.word()),
                ),
                _ => (ToolKind::Edit, "Edited", format!("src/{}.rs", dice.word())),
            };
            let step = Tool {
                exit_code: (at % 3 == 0).then_some(0),
                lines: (at % 3 == 2).then_some((9, 4)),
                ..tool(kind, title, &subject)
            };
            item(
                &format!("step-{turn}-{at}"),
                run,
                Status::Done,
                Kind::Tool(step),
            )
        })
        .collect()
}

fn picture_of(turn: usize) -> Option<String> {
    (turn % 6 == 2).then(|| format!("view-{turn}"))
}

fn asked(dice: &mut Dice, turn: usize, run: &str) -> Arc<Item> {
    let words = format!("{}?", dice.line(9 + turn % 20));
    let mut asked = user(&format!("ask-{turn}"), run, &words);
    if let (Some(id), Kind::User { attachments, .. }) =
        (picture_of(turn), &mut Arc::make_mut(&mut asked).kind)
    {
        attachments.push(
            json!({"type": "image", "id": id, "name": format!("{id}.png"),
            "mimeType": "image/png", "sizeBytes": 20_000}),
        );
    }
    asked
}

/// `open`: what every other turn did stands open, with what its commands printed. `writes`: the last answer is not done.
fn mixed(app: &mut App, dark: bool, open: bool, writes: bool) {
    let mut dice = Dice(1);
    let runs: Vec<String> = (0..TURNS).map(|turn| format!("r{turn}")).collect();
    let mut items = Vec::new();
    for (turn, run) in runs.iter().enumerate() {
        items.push(asked(&mut dice, turn, run));
        items.extend(steps(&mut dice, turn, run));
        let text = said(&mut dice, turn);
        let id = format!("answer-{turn}");
        items.push(if writes && turn + 1 == TURNS {
            item(
                &id,
                run,
                Status::Running,
                Kind::Assistant {
                    text,
                    streaming: true,
                },
            )
        } else {
            answer(&id, run, &text)
        });
    }
    let of_runs: Vec<_> = { runs.iter().enumerate() }
        .map(|(turn, run)| {
            let works = writes && turn + 1 == TURNS;
            (
                run.as_str(),
                if works {
                    RunStatus::Running
                } else {
                    RunStatus::Completed
                },
            )
        })
        .collect();
    show(app, dark, thread_of(items, &of_runs));
    let Some(main) = app.main_mut() else { return };
    keys_as_sent(main);
    for turn in 0..TURNS {
        if let Some(id) = picture_of(turn)
            && let Some(file) = invented(720, 440, u16::try_from(turn * 37 % 360).unwrap_or(0))
        {
            main.keep_picture_file(&id, file);
        }
    }
    if !open {
        return;
    }
    let mut details = std::collections::HashMap::new();
    for turn in (0..TURNS).step_by(2) {
        for key in [
            format!("turn-fold:r{turn}"),
            format!("group:step-{turn}-0"),
            format!("step-{turn}-0"),
        ] {
            main.toggle(&key);
        }
        let text: String = (0..14)
            .map(|at| format!("test {}::{at} ... ok\n", dice.line(3).replace(' ', "_")))
            .collect();
        let printed = Detail {
            fetch: Fetch::Ready,
            output: Styled {
                text,
                runs: Vec::new(),
            },
            ..Detail::default()
        };
        details.insert(format!("step-{turn}-0"), Arc::new(printed));
    }
    main.view.details = Arc::new(details);
}

/// A server sends every binding, also those that are the defaults.
fn keys_as_sent(main: &mut Main) {
    let sent = include_str!("../../client/src/shortcuts_defaults.json");
    let sent: serde_json::Value = serde_json::from_str(sent).unwrap_or_default();
    main.set_config(&json!({"keybindings": sent}));
}

/// The same thread in two panes beside each other, as two threads.
fn panes(app: &mut App) {
    mixed(app, false, false, false);
    let Some(main) = app.main_mut() else { return };
    let left = main.pane();
    main.open_beside("t2", Direction::Right);
    main.focus_pane(left);
    let mut view = main.view.clone();
    let Some(mut thread) = view.thread.as_deref().cloned() else {
        return;
    };
    thread.id = "t2".into();
    let one = Beside {
        thread: Arc::new(thread),
        changes: None,
        no_repository: false,
        details: Arc::default(),
    };
    view.beside = Arc::new([("t2".to_owned(), one)].into());
    main.show_at_once(view);
}

/// Three hundred threads in the list beside the long one.
fn list(app: &mut App) {
    mixed(app, false, false, false);
    let mut dice = Dice(3);
    let threads: Vec<_> = (0..300)
        .map(|at| {
            let id = if at == 0 {
                "t1".to_owned()
            } else {
                format!("list-{at}")
            };
            let made = format!("2026-12-21T{:02}:{:02}:00Z", 10 - at / 60, 59 - at % 60);
            json!({
                "id": id, "projectId": format!("p{}", at % 3 + 1), "title": dice.line(4 + at % 4),
                "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
                "runtimeMode": "full-access", "branch": format!("feat/{}", dice.word()),
                "status": "completed", "latestRunId": "r",
                "latestRunStartedAt": made, "latestRunCompletedAt": made,
                "lastVisitedAt": "2026-12-21T11:55:00Z", "createdAt": made, "updatedAt": made,
            })
        })
        .collect();
    let projects: Vec<_> = { ["Lighthouse", "Harbour", "Tides"].into_iter().zip(1..) }
        .map(|(title, at)| {
            json!({"id": format!("p{at}"), "title": title, "workspaceRoot": format!("/work/{at}")})
        })
        .collect();
    let sent = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": projects, "threads": threads,
    }});
    let Ok(sent) = serde_json::from_value::<ShellItem>(sent) else {
        return;
    };
    let mut fold = ShellFold::default();
    fold.apply(sent);
    let Some(main) = app.main_mut() else { return };
    let mut view = main.view.clone();
    view.shell = Arc::new(fold.view());
    main.show_at_once(view);
}

/// The rows of [`list`], and forty subagents that have reported at length. Of the thread only the last half of its turns is
/// loaded: [`page_comes`] brings the others.
fn page(app: &mut App) {
    list(app);
    let mut dice = Dice(5);
    let records = (0..40).filter_map(|at| {
        let result = format!("{}\n\n{}\n{}", dice.prose(), dice.list(8), dice.prose());
        serde_json::from_value::<Record>(json!({
            "id": format!("agent-{at}"), "threadId": "t1", "runId": "r70", "status": "completed",
            "origin": "provider_native", "driver": "claudeAgent", "childThreadId": format!("child-{at}"),
            "title": dice.line(4), "result": result,
            "startedAt": "2026-12-21T10:00:00Z", "completedAt": "2026-12-21T10:04:00Z",
        }))
        .ok()
        .map(Arc::new)
    });
    let records: Arc<[Arc<Record>]> = records.collect();
    let Some(main) = app.main_mut() else { return };
    let mut view = main.view.clone();
    let Some(mut thread) = view.thread.as_deref().cloned() else {
        return;
    };
    let first = format!("ask-{}", TURNS / 2);
    let from = thread.items.iter().position(|item| item.id == first);
    thread.items = thread.items[from.unwrap_or(0)..].into();
    thread.older = Older::More;
    thread.subagents = records;
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
}

/// The page with the turns that [`page`] leaves out, for a measurement.
pub fn page_comes(app: &mut App) {
    let Some(main) = app.main_mut() else { return };
    let mut view = main.view.clone();
    let Some(mut thread) = view.thread.as_deref().cloned() else {
        return;
    };
    let mut dice = Dice(1);
    let mut items = Vec::new();
    for turn in 0..TURNS / 2 {
        let run = format!("r{turn}");
        items.push(asked(&mut dice, turn, &run));
        items.extend(steps(&mut dice, turn, &run));
        items.push(answer(
            &format!("answer-{turn}"),
            &run,
            &said(&mut dice, turn),
        ));
    }
    items.extend(thread.items.iter().cloned());
    thread.items = items.into();
    thread.older = Older::None;
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
}

/// The agent writes on, for a measurement: a few more words at the end of the last answer.
pub fn write_on(app: &mut App, count: usize) {
    let Some(main) = app.main_mut() else { return };
    let mut view = main.view.clone();
    let Some(mut thread) = view.thread.as_deref().cloned() else {
        return;
    };
    let mut items = thread.items.to_vec();
    if let Some(Kind::Assistant { text, .. }) =
        items.last_mut().map(|item| &mut Arc::make_mut(item).kind)
    {
        *text += &Dice(count as u64 + 7).line(4);
        text.push(' ');
    }
    thread.items = items.into();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
}
