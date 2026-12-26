//! What a thread tells besides the agent's work: notices, made threads, wakes, limits and
//! messages of others.

use std::sync::Arc;

use rune::{Runtime, clipboard};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::scheduled_scenes::list;
use talia_native_client::thread::{Status, ThreadView};
use talia_native_client::{Action, Event, News};

use crate::threads::wait_out_a_double_click;
use crate::window::{actions, main_of};
use crate::{scene, settle};

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn open(runtime: &Runtime<App>) -> Option<String> {
    main_of(runtime).thread_id().map(str::to_owned)
}

#[test]
fn a_made_thread_has_a_card_under_the_answer_that_opens_it() {
    let mut runtime = scene("events");
    assert!(runtime.find("open-chat").is_some());
    press(&mut runtime, "open-chat");
    assert_eq!(open(&runtime).as_deref(), Some("t2"));
}

#[test]
fn a_woken_turn_opens_the_subagent_it_names() {
    let mut runtime = scene("events");
    press(&mut runtime, "open-subagent");
    assert_eq!(open(&runtime).as_deref(), Some("t4"));
}

/// What the button under a long message says.
fn fold(runtime: &Runtime<App>) -> Option<String> {
    let button = { runtime.elements().into_iter() }.find(|one| one.key.as_deref() == Some("full"));
    button.and_then(|button| button.label)
}

#[test]
fn a_long_message_is_opened_and_folded_again() {
    let mut runtime = scene("events-senders");
    assert_eq!(fold(&runtime).as_deref(), Some("Show full message"));
    press(&mut runtime, "full");
    assert_eq!(fold(&runtime).as_deref(), Some("Show less"));
    press(&mut runtime, "full");
    assert_eq!(fold(&runtime).as_deref(), Some("Show full message"));
}

#[test]
fn a_steer_the_agent_has_not_read_has_three_dots_beside_it_and_no_words() {
    let mut runtime = scene("events-steer");
    let said = |runtime: &Runtime<App>, what: &str| {
        (runtime.elements().iter())
            .filter(|one| one.text.as_deref() == Some(what))
            .count()
    };
    assert_eq!(said(&runtime, "steer"), 0);
    assert_eq!(said(&runtime, "waiting to be read"), 0);
    let dots = |runtime: &Runtime<App>| {
        (runtime.elements().into_iter())
            .filter(|one| one.key.as_deref() == Some("pending") && !one.exiting)
            .collect::<Vec<_>>()
    };
    // The bubble of the one that is not read.
    let bubble = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let words = (elements.iter())
            .find(|one| one.text.as_deref() == Some("Number them too."))
            .expect("its words");
        let [x, y] = [words.rect[0] + 1.0, words.rect[1] + 1.0];
        (elements.iter())
            .filter(|one| one.key.as_deref() == Some("bubble"))
            .map(|one| one.rect)
            .find(|rect| {
                (rect[0]..rect[0] + rect[2]).contains(&x)
                    && (rect[1]..rect[1] + rect[3]).contains(&y)
            })
            .expect("its bubble")
    };
    let [mark] = &dots(&runtime)[..] else {
        panic!("one message has dots");
    };
    assert_eq!(mark.label.as_deref(), Some("Waiting to be read"));
    let was = bubble(&runtime);
    let [x, y, width, height] = mark.rect;
    assert_eq!(x + width + 8.0, was[0], "in the room left of the bubble");
    assert_eq!(
        y + height / 2.0,
        was[1] + was[3] - 22.0,
        "by its last lines"
    );

    // Read: the dots go and the message stands where it stood.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        let mut view = main.view.clone();
        let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
        let mut items = thread.items.to_vec();
        let read = items.iter_mut().find(|item| item.id == "numbers");
        Arc::make_mut(read.expect("the steer")).status = Status::Done;
        thread.items = items.into();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert!(dots(&runtime).is_empty());
    assert_eq!(bubble(&runtime)[..1], was[..1]);
    assert_eq!(bubble(&runtime)[2..], was[2..]);
}

#[test]
fn the_dots_of_an_unread_steer_brighten_one_after_the_other_and_stand_where_asked() {
    let strengths = |runtime: &Runtime<App>| -> Vec<f32> {
        let elements = runtime.elements();
        let dots = (elements.iter())
            .find(|one| one.key.as_deref() == Some("pending"))
            .expect("the dots");
        (elements.iter())
            .filter(|one| one.path.starts_with(&dots.path) && one.path != dots.path)
            .map(|one| one.opacity)
            .collect()
    };
    let mut runtime = scene("events-steer");
    let mut seen = Vec::new();
    for _ in 0..28 {
        runtime.frame(0.05);
        let now = strengths(&runtime);
        assert_eq!(now.len(), 3);
        assert!(now.iter().all(|one| (0.39..=1.01).contains(one)), "{now:?}");
        seen.push(now);
    }
    // Each is pale and full in its turn, and not all at once.
    for dot in 0..3 {
        assert!(seen.iter().any(|one| one[dot] > 0.95), "{seen:?}");
        assert!(seen.iter().any(|one| one[dot] < 0.45), "{seen:?}");
    }
    assert!(seen.iter().any(|one| (one[0] - one[2]).abs() > 0.3));

    runtime.set_system_reduced_motion(true);
    for _ in 0..6 {
        runtime.frame(0.25);
        let still = strengths(&runtime);
        assert!(
            still.iter().all(|one| (one - 0.7).abs() < 0.01),
            "{still:?}"
        );
    }
}

#[test]
fn a_message_that_was_cut_off_says_how_it_ended() {
    let runtime = scene("events-endings");
    let elements = runtime.elements();
    // Not the list, where another thread's card says "Failed".
    let said: Vec<&str> = (elements.iter())
        .filter(|one| one.path.contains("/timeline/"))
        .filter_map(|one| one.text.as_deref())
        .filter(|text| ["Cancelled", "Interrupted", "Failed", "waiting to be read"].contains(text))
        .collect();
    // In their order: the reply a steer broke off, the two steers that never reached the agent,
    // the message that failed, and the last reply of each turn. The one that was read and the one
    // that another replaced say nothing.
    let expected = [
        "Interrupted",
        "Cancelled",
        "Cancelled",
        "Interrupted",
        "Failed",
        "Failed",
    ];
    assert_eq!(said, expected, "{elements:?}");
}

#[test]
fn a_message_is_folded_by_its_height_and_not_by_its_typed_lines() {
    let runtime = scene("events-tall");
    let elements = runtime.elements();
    // Twelve typed lines that are tall have the button; one very long line that is not has none.
    let buttons: Vec<_> = (elements.iter())
        .filter(|one| one.key.as_deref() == Some("full"))
        .collect();
    let [button] = &buttons[..] else {
        panic!("one message is folded, not {}", buttons.len());
    };
    assert!(button.path.contains("headings"), "{}", button.path);
    let tall = |of: &str| {
        let words = (elements.iter())
            .find(|one| one.key.as_deref() == Some("words") && one.path.contains(of));
        words.map_or(0.0, |one| one.rect[3])
    };
    assert!(tall("headings") >= 352.0, "{}", tall("headings"));
    let line = tall("one-line");
    assert!(line > 176.0 && line < 352.0, "{line}");
}

/// The commands of this kind that were sent.
fn commands(runtime: &Runtime<App>, kind: &str) -> Vec<Value> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.payload["type"] == kind => Some(call.payload.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_run_that_could_not_prepare_is_tried_again_once() {
    let mut runtime = scene("events-running");
    // It has just come up, maybe under a resting pointer.
    press(&mut runtime, "prepare-again");
    assert!(commands(&runtime, "prepared-run.retry").is_empty());
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "prepare-again");
    press(&mut runtime, "prepare-again");
    let [sent] = &commands(&runtime, "prepared-run.retry")[..] else {
        panic!("sent once");
    };
    assert_eq!(sent["threadId"], json!("t1"));
    assert_eq!(sent["runId"], json!("r1"));
}

#[test]
fn the_warnings_of_a_running_turn_open_from_its_working_line() {
    let mut runtime = scene("events-running");
    press(&mut runtime, "turn-warnings");
    let words = (runtime.elements().into_iter()).filter_map(|element| element.text);
    let said = words.collect::<Vec<_>>().join("\n");
    assert!(said.contains("Failed to connect to linear-mcp right now."));
    assert!(said.contains("The model answers slowly."));
}

#[test]
fn a_line_of_a_scheduled_task_names_it_and_opens_it() {
    let mut runtime = scene("events-senders");
    let follow = (actions(&runtime).iter())
        .filter_map(|action| match action {
            Action::Follow { number, follow } if follow.method == "scheduledTasks.subscribe" => {
                Some(*number)
            }
            _ => None,
        })
        .next_back()
        .expect("the tasks are followed while a message of one is shown");
    let mut tasks = list();
    tasks["tasks"][0]["id"] = "nightly".into();
    tasks["tasks"][0]["title"] = "Tidy the tide tables".into();
    let news = News::Values(vec![tasks]);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Streamed {
        number: follow,
        news,
    });
    settle(&mut runtime);
    let words = (runtime.elements().into_iter()).filter_map(|element| element.text);
    assert!({ words }.any(|words| words == "Tidy the tide tables"));
    // Its prompt is folded, and what can be done with it stands under it once it is open.
    let fold = runtime.elements().iter().find_map(|one| {
        let named = one
            .label
            .as_deref()
            .is_some_and(|label| label.starts_with("Automation: "));
        named.then(|| one.path.clone())
    });
    press(&mut runtime, &fold.expect("the folded message"));
    press(&mut runtime, "open-automation");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Scheduled));
}

#[test]
fn a_messages_files_fold_and_each_is_previewed_in_the_panel() {
    let mut runtime = scene("events-files");
    assert!(runtime.find("file-card:f3").is_some());
    assert!(runtime.find("file-card:f4").is_none());
    press(&mut runtime, "more-files");
    assert!(runtime.find("file-card:f5").is_some());
    press(&mut runtime, "file-card:f1/open-file");
    let asked = actions(&runtime).iter().any(|action| {
        matches!(action, Action::Call { call, .. }
            if call.payload["resource"]["attachmentId"] == "f1")
    });
    assert!(asked);
    assert!(runtime.find("attachment-head").is_some());
}

#[test]
fn an_opened_markdown_file_is_drawn_and_shows_its_source() {
    let mut runtime = scene("events-file-open");
    assert!(runtime.find("attachment-markdown").is_some());
    press(&mut runtime, "attachment-source");
    assert!(runtime.find("attachment-lines").is_some());
}

/// Every word on screen, one element to a line.
fn words(runtime: &Runtime<App>) -> String {
    let elements = runtime.elements().into_iter();
    elements
        .filter_map(|one| one.text)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_sent_messages_markdown_is_drawn_and_copied_as_it_was_typed() {
    let mut runtime = scene("events-markdown");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let shown = words(&runtime);
    for source in [
        "**at**",
        "](https",
        "```",
        "`horn`",
        "t3-context",
        "&#32;",
        "\\~",
    ] {
        assert!(!shown.contains(source), "{source} in {shown}");
    }
    // A tag and a formula are their letters.
    assert!(shown.contains("<b>as typed</b>, and $x$ too."), "{shown}");
    assert!(shown.contains("in ~/tide/log, then (~/b.md)."), "{shown}");
    assert!(shown.contains("  two spaces before"), "{shown}");
    assert!(runtime.find("sent:first:0/b2/code-0/#0/#1/copy").is_some());
    press(&mut runtime, "first/#0/sent/buttons/copy-message");
    let copied = board.text().expect("the message was copied");
    assert!(
        copied.starts_with("Look **at** this:\n\n- one [the site](https://example.com/a)\n"),
        "{:?}",
        *copied
    );
    assert!(copied.ends_with("```\nsay: Seen."), "{:?}", *copied);
    press(&mut runtime, "second/#0/sent/buttons/copy-message");
    let copied = board.text().expect("the message was copied");
    assert!(
        copied.contains("\n  two spaces before\n\n3. three\n5. five"),
        "{:?}",
        *copied
    );
}

#[test]
fn a_chip_in_a_sent_message_opens_its_file() {
    let mut runtime = scene("events-markdown");
    press(&mut runtime, "t3-context://v1/mention/a");
    let asked = actions(&runtime).iter().any(|action| {
        matches!(action, Action::Call { call, .. }
            if call.payload.to_string().contains("src/signal/horn_bell.rs"))
    });
    assert!(asked);
}

/// A file link in a person's own words is looked for as one in an answer is; a chip is not.
#[test]
fn a_file_link_in_a_sent_message_is_looked_for() {
    let mut runtime = scene("events-markdown");
    let asks = |runtime: &Runtime<App>| {
        let mut actions = actions(runtime).iter();
        actions.any(|action| {
            matches!(action, Action::Call { call, .. }
                if call.method == "filesystem.getMetadata"
                    && call.payload.to_string().contains("/src/signal.rs"))
        })
    };
    assert!(!asks(&runtime));
    press(&mut runtime, "src/signal.rs");
    assert!(asks(&runtime));
}

#[test]
fn a_file_and_a_skill_named_in_a_sent_message_are_chips() {
    let mut runtime = scene("events-markdown");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let shown = words(&runtime);
    for source in ["](src/signal.rs)", "$tide-tables", "mentioned-skill"] {
        assert!(!shown.contains(source), "{source} in {shown}");
    }
    // What the provider has no skill of stays words.
    assert!(shown.contains("$nope"), "{shown}");
    press(&mut runtime, "second/#0/sent/buttons/copy-message");
    let copied = board.text().expect("the message was copied");
    assert!(
        copied.starts_with("Use $tide-tables, not $nope, on [signal.rs](src/signal.rs)."),
        "{:?}",
        *copied
    );
    let tides = "Read the harbour's tide tables";
    assert!(!words(&runtime).contains(tides));
    press(&mut runtime, "t3-context://v1/mentioned-skill/tide-tables");
    let shown = words(&runtime);
    assert!(shown.contains(tides), "{shown}");
    press(&mut runtime, "src/signal.rs");
    let asked = actions(&runtime).iter().any(|action| {
        matches!(action, Action::Call { call, .. }
            if call.payload.to_string().contains("src/signal.rs"))
    });
    assert!(asked);
}

#[test]
fn an_answer_has_a_skill_chip_a_quote_card_and_a_link_to_a_workflow_run() {
    let mut runtime = scene("events-answer");
    let shown = words(&runtime);
    for source in ["$tide-tables", "mentioned-skill", "t3-citation"] {
        assert!(!shown.contains(source), "{source} in {shown}");
    }
    assert!(shown.contains("$nope"), "{shown}");
    assert!(shown.contains("low water"), "{shown}");
    let tides = "Read the harbour's tide tables";
    assert!(!shown.contains(tides), "{shown}");
    press(&mut runtime, "t3-context://v1/mentioned-skill/tide-tables");
    let shown = words(&runtime);
    assert!(shown.contains(tides), "{shown}");
    let page = talia_native::app::pages::Page::Workflows;
    assert!(!main_of(&runtime).shows_page(page));
    press(&mut runtime, "/workflows?env=environment&run=run-7");
    assert!(main_of(&runtime).shows_page(page));
    assert_eq!(
        main_of(&runtime).shown_workflow_run().as_deref(),
        Some("run-7")
    );
}

#[test]
fn a_sent_skill_becomes_a_chip_when_the_folders_skills_arrive() {
    let mut runtime = scene("events-markdown");
    assert!(words(&runtime).contains("$nope"));
    let (number, asked) = { actions(&runtime).iter().rev() }
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == "server.refreshProviders" => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .expect("the folder is looked into");
    let answer = json!({"providers": [{
        "instanceId": asked["instanceId"], "driver": asked["instanceId"],
        "slashCommands": [], "skills": [],
        "workspaceSnapshots": [{"cwd": asked["cwd"], "slashCommands": [],
            "skills": [{"name": "nope", "path": "/x", "enabled": true}]}],
    }]});
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Ok(answer),
        });
    });
    settle(&mut runtime);
    let shown = words(&runtime);
    assert!(!shown.contains("$nope"), "{shown}");
}
