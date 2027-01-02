//! What is done with a turn: plan mode, compacting, the queue, going back, forks.

use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;
use talia_native::app::changes::Scope;
use talia_native::app::pill::About;
use talia_native::app::pill_notices::Over;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::send::Picture;
use talia_native_client::thread::{Item, Kind};
use talia_native_client::{Action, Event, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::settings_chat::{attach_beside, hold_pictures, large_picture};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, many, scene, scene_in, settle};

#[test]
fn a_long_plan_is_cut_until_it_is_expanded() {
    let mut runtime = scene("plan");
    assert!(runtime.find("plan-card").is_some());
    let height = |runtime: &rune::Runtime<talia_native::app::App>| {
        let elements = runtime.elements();
        { elements.iter() }
            .find(|element| element.key.as_deref() == Some("plan-card"))
            .map(|card| card.rect[3])
    };
    let cut = height(&runtime);
    runtime.click("plan-more");
    settle(&mut runtime);
    assert!(height(&runtime) > cut, "{cut:?}");
}

#[test]
fn a_plan_is_downloaded_beside_what_is_there() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene("plan");
    // Without a folder for downloads there is nothing to press.
    runtime.click("plan-menu:proposed");
    settle(&mut runtime);
    assert!(runtime.find("plan-copy").is_some());
    assert!(runtime.find("plan-download").is_none());
    runtime.state.downloads = Some(folder.path().to_owned());
    for _ in 0..2 {
        runtime.update(|_, _| ());
        runtime.click("plan-download");
        settle(&mut runtime);
        runtime.click("plan-menu:proposed");
        settle(&mut runtime);
    }
    let read = |name: &str| std::fs::read_to_string(folder.path().join(name)).expect("the file");
    let first = read("start-the-fog-signal-at-once.md");
    assert!(first.starts_with("# Start the fog signal at once\n"));
    assert!(first.ends_with("no other module changes.\n"));
    assert_eq!(read("start-the-fog-signal-at-once (1).md"), first);
}

#[test]
fn a_plan_is_saved_to_the_workspace_once() {
    let mut runtime = scene("plan");
    runtime.click("plan-menu:proposed");
    settle(&mut runtime);
    runtime.click("plan-save-entry");
    settle(&mut runtime);
    runtime.click("plan-confirm");
    settle(&mut runtime);
    // Pressed again while the file is written.
    runtime.click("plan-confirm");
    settle(&mut runtime);
    let calls = |runtime: &rune::Runtime<talia_native::app::App>| {
        { actions(runtime).iter() }
            .filter_map(|action| match action {
                Action::Call { number, call } if call.method == "projects.writeFile" => {
                    Some((*number, call.payload.clone()))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let asked = calls(&runtime);
    assert_eq!(asked.len(), 1, "{asked:?}");
    let (number, payload) = &asked[0];
    assert_eq!(payload["cwd"], "/work/lighthouse");
    assert_eq!(payload["relativePath"], "start-the-fog-signal-at-once.md");
    let number = *number;
    let refusal = Refusal {
        tag: String::new(),
        text: "No such folder.".into(),
    };
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Err(refusal),
        });
    });
    settle(&mut runtime);
    let error = |runtime: &rune::Runtime<talia_native::app::App>| {
        let save = main_of(runtime).plan_save();
        save.and_then(|save| save.error.clone())
    };
    assert_eq!(
        error(&runtime).as_deref(),
        Some("Could not save plan. No such folder.")
    );
    runtime.click("plan-confirm");
    settle(&mut runtime);
    let (number, _) = calls(&runtime)[1].clone();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let answer = Ok(json!({"relativePath": "start-the-fog-signal-at-once.md"}));
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).plan_save().is_none());
    let said = main_of(&runtime)
        .rows
        .iter()
        .find_map(|row| row.aside.said.clone());
    assert_eq!(
        said,
        Some((
            "Plan saved to workspace: start-the-fog-signal-at-once.md".to_owned(),
            false
        ))
    );
}

/// Saving replaces the file, so another plan never starts from the path of the first.
#[test]
fn each_plan_is_offered_its_own_path() {
    let mut runtime = scene("plan");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        let mut items = thread.items.to_vec();
        let mut second: Item = (**items.last().expect("the plan")).clone();
        second.id = "second".into();
        second.kind = Kind::Plan {
            text: "# Clean the lens\n\nTwice a week.".into(),
            streaming: false,
        };
        items.push(Arc::new(second));
        thread.items = items.into();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(&mut runtime);
    let mut offered = |plan: &str, typed: Option<&str>| {
        let (plan, typed) = (plan.to_owned(), typed.map(str::to_owned));
        let mut path = String::new();
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.open_plan_menu(&plan);
            main.ask_where_to_save_plan();
            let save = main.plan_save_mut().expect("the question");
            path = save.path.text.to_string();
            if let Some(typed) = typed {
                save.path = rune::TextEdit::new(&typed);
                main.save_plan();
            } else {
                main.close_plan_save();
            }
        });
        path
    };
    let first = "start-the-fog-signal-at-once.md";
    assert_eq!(offered("proposed", Some("docs/fog.md")), first);
    assert_eq!(offered("second", None), "clean-the-lens.md");
    // The same plan again: where it was saved.
    assert_eq!(offered("proposed", None), "docs/fog.md");
}

/// Stop pressed right after a message was queued behind the first turn of a session, which had
/// hardly begun. The app sends both in order; the server holds the queued message and lets the turn
/// go on.
#[test]
fn an_early_stop_behind_a_queued_message_is_not_lost() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "wait for me");
    until(&mut runtime, "the button", |runtime| {
        runtime.find("stop").is_some()
    });
    for letter in "wait for me too".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    let mut queue = KeyEvent::from(Key::Enter);
    queue.mods = Mods {
        cmd: true,
        ..Mods::NONE
    };
    runtime.key(queue);
    until(&mut runtime, "the button again", |runtime| {
        runtime.find("stop").is_some()
    });
    runtime.click("stop");
    until(&mut runtime, "the end of the turn", |runtime| {
        !runtime.state.main().is_some_and(Main::is_running)
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// A project under git: the server stores a checkpoint after each turn, and queues what is
/// sent meanwhile for that moment.
#[test]
fn a_message_sent_while_nothing_runs_is_never_listed_as_queued() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("project");
    std::fs::create_dir_all(&folder).expect("the project's folder");
    for args in [
        &["init", "--quiet"][..],
        &["commit", "--quiet", "--allow-empty", "--message=start"],
    ] {
        let identity = ["-c", "user.name=A", "-c", "user.email=a@b.invalid"];
        let status = std::process::Command::new("git")
            .args(identity)
            .args(args)
            .current_dir(&folder)
            .env("HOME", home.path().join("home"))
            .status();
        assert!(status.is_ok_and(|status| status.success()), "git {args:?}");
    }
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.thread().is_some())
    });
    for round in 1..=4 {
        runtime.click("message");
        enter(&mut runtime, &format!("Is lamp {round} on?"));
        let answers = |runtime: &Runtime<App>| {
            let main = runtime.state.main().expect("paired");
            let thread = main.thread().expect("open");
            assert!(thread.queued.is_empty(), "{:?}", thread.queued);
            let answer = |item: &&Arc<Item>| matches!(item.kind, Kind::Assistant { .. });
            thread.items.iter().filter(answer).count()
        };
        until(&mut runtime, "the answer", |runtime| {
            answers(runtime) == round && !runtime.state.main().is_some_and(Main::is_running)
        });
    }
    // The status names the folder as the list does, which the notice of another branch asks for.
    until(
        &mut runtime,
        "the status of the thread's folder",
        |runtime| {
            let main = runtime.state.main().expect("paired");
            let row = main.thread_row().expect("listed");
            let changes = main.view.changes.as_ref();
            changes.is_some_and(|changes| changes.cwd == row.cwd)
        },
    );
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn the_context_is_compacted_from_its_button_once_there_is_something_to_compact() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new().compacting();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    let unavailable = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("paired");
        main.compact_unavailable()
    };
    until(&mut runtime, "the commands of the agent", |runtime| {
        let loaded = runtime.state.main().and_then(Main::thread).is_some();
        loaded && unavailable(runtime) == Some("Nothing to compact yet")
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "the button", |runtime| {
        runtime.state.main().is_some() && unavailable(runtime).is_none()
    });
    runtime.click("message");
    for letter in "Kept".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    runtime.click("compact");
    until(
        &mut runtime,
        "the line of a compaction under way",
        |runtime| {
            let mut shown = runtime.elements().into_iter();
            shown.any(|one| {
                one.role == "separator" && one.label.as_deref() == Some("Compacting context")
            })
        },
    );
    // Its line is the only one that says so.
    let shown = runtime.elements();
    let works = |one: &&str| one.starts_with("Compacting for") || one.starts_with("Working for");
    assert_eq!(
        shown
            .iter()
            .filter_map(|one| one.text.as_deref())
            .find(works),
        None
    );
    assert!(
        !shown
            .iter()
            .any(|one| one.text.as_deref() == Some("/compact"))
    );
    assert_eq!(
        unavailable(&runtime),
        Some("Compact when the agent finishes")
    );
    home.release(1);
    let compacted = |runtime: &Runtime<App>| {
        let thread = runtime.state.main().and_then(Main::thread);
        let mut items = thread.into_iter().flat_map(|thread| thread.items.iter());
        items.find_map(|item| match &item.kind {
            Kind::Compaction { words, .. } => Some(words.clone()),
            _ => None,
        })
    };
    until(&mut runtime, "the line of the compaction", |runtime| {
        compacted(runtime).is_some() && !runtime.state.main().is_some_and(Main::is_running)
    });
    let line = "Context compacted 37.3K \u{2192} 4.84K tokens";
    assert_eq!(compacted(&runtime).as_deref(), Some(line));
    let shown = runtime.elements();
    assert!(
        shown.iter().any(|one| one.label.as_deref() == Some(line)),
        "the line is drawn"
    );
    let draft = runtime.state.main().map(|main| main.draft.text.clone());
    assert_eq!(draft.as_deref(), Some("Kept"), "what is typed stays");
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn queued_messages_are_moved_rewritten_and_sent_after_stop() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new().streaming();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.thread().is_some())
    });
    let waiting = |runtime: &Runtime<App>| -> Vec<(String, String)> {
        let thread = runtime.state.main().and_then(Main::thread);
        let queued = thread.into_iter().flat_map(|thread| thread.queued.iter());
        queued
            .map(|one| (one.run.clone(), one.text.clone()))
            .collect()
    };
    let texts = |runtime: &Runtime<App>| -> Vec<String> {
        waiting(runtime).into_iter().map(|one| one.1).collect()
    };
    let draft = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("paired");
        main.draft.text.to_string()
    };
    let typed = |runtime: &mut Runtime<App>, words: &str| {
        for letter in words.chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
    };
    runtime.click("message");
    enter(&mut runtime, "stream Half| and the rest.");
    until(&mut runtime, "a running turn", |runtime| {
        runtime.state.main().is_some_and(Main::is_running)
    });
    for words in ["first", "second"] {
        runtime.click("message");
        typed(&mut runtime, words);
        let mut queue = KeyEvent::from(Key::Enter);
        queue.mods = Mods {
            cmd: true,
            ..Mods::NONE
        };
        runtime.key(queue);
    }
    until(&mut runtime, "both queued", |runtime| {
        texts(runtime) == ["first", "second"]
    });

    let second = waiting(&runtime)[1].0.clone();
    runtime.click(&format!("{second}/queue-buttons/moves/move-up"));
    until(&mut runtime, "the other order", |runtime| {
        texts(runtime) == ["second", "first"]
    });

    // What the thread has not sent yet stays beside the edit, and comes back.
    runtime.click("message");
    typed(&mut runtime, "unsent");
    runtime.click(&format!("{second}/queue-buttons/edit-queued"));
    runtime.frame(FRAME);
    assert_eq!(draft(&runtime), "second");
    runtime.click("cancel-edit");
    runtime.frame(FRAME);
    assert_eq!(draft(&runtime), "unsent");
    assert_eq!(texts(&runtime), ["second", "first"]);

    runtime.click(&format!("{second}/queue-buttons/edit-queued"));
    runtime.frame(FRAME);
    runtime.click("message");
    typed(&mut runtime, " and more");
    runtime.key(KeyEvent::from(Key::Enter));
    until(&mut runtime, "the new words", |runtime| {
        texts(runtime) == ["second and more", "first"] && draft(runtime) == "unsent"
    });

    // Stop holds what waits; "Send now" starts it.
    if let Some(main) = runtime.state.main_mut() {
        main.draft.replace_text("");
    }
    runtime.frame(FRAME);
    runtime.click("stop");
    until(&mut runtime, "a stopped turn", |runtime| {
        !runtime.state.main().is_some_and(Main::is_running) && texts(runtime).len() == 2
    });
    runtime.click(&format!("{second}/queue-buttons/send-queued"));
    until(&mut runtime, "its answer", |runtime| {
        let thread = runtime.state.main().and_then(Main::thread);
        let mut items = thread.into_iter().flat_map(|thread| thread.items.iter());
        items.any(|item| {
            matches!(&item.kind, Kind::Assistant { text, .. }
                if text == "You said: second and more")
        })
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_queued_quote_is_still_a_link_once_its_message_is_rewritten() {
    const LINK: &str = "[Assistant quote](t3-citation://v1/environment/t1/message-source\
        ?text=Reading&start=0&end=7&prefix=&suffix=)";
    let mut runtime = scene("queue");
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = Arc::make_mut(main.view.thread.as_mut().expect("a thread"));
    let mut queued = thread.queued.to_vec();
    let run = queued[1].run.clone();
    queued[1].text = format!("{LINK} Run the tests.");
    thread.queued = queued.into();
    main.edit_queued(&run);
    settle(&mut runtime);
    // The field has a chip, not the words of the link.
    let main = main_of(&runtime);
    assert!(
        !main.draft.text.contains("t3-citation"),
        "{}",
        main.draft.text
    );

    runtime.click("message");
    runtime.key(KeyEvent::from(Key::End));
    for letter in " now".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let Some(Action::Call { call, .. }) = actions(&runtime).last() else {
        panic!("{:?}", actions(&runtime));
    };
    assert_eq!(call.payload["type"], "queued-run.edit");
    assert_eq!(call.payload["text"], format!("{LINK} Run the tests. now"));
}

/// The files of a queued message are left alone until one is taken off or another is added.
#[test]
fn the_files_of_a_queued_message_go_with_its_edit() {
    let file = |id: &str| {
        json!({"type": "file", "id": id, "name": format!("{id}.txt"),
            "mimeType": "text/plain", "sizeBytes": 4})
    };
    let under_edit = || {
        let mut runtime = scene("queue");
        let main = runtime.state.main_mut().expect("the main screen");
        let thread = Arc::make_mut(main.view.thread.as_mut().expect("a thread"));
        let mut queued = thread.queued.to_vec();
        let run = queued[1].run.clone();
        queued[1].attachments = vec![file("one"), file("two")];
        thread.queued = queued.into();
        main.edit_queued(&run);
        settle(&mut runtime);
        runtime
    };
    let save = |runtime: &mut Runtime<App>, more: &str| {
        runtime.click("message");
        runtime.key(KeyEvent::from(Key::End));
        for letter in more.chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        runtime.key(KeyEvent::from(Key::Enter));
        settle(runtime);
    };
    let edited = |runtime: &Runtime<App>| {
        let Some(Action::Call { call, .. }) = actions(runtime).last() else {
            panic!("{:?}", actions(runtime));
        };
        assert_eq!(call.payload["type"], "queued-run.edit");
        call.payload.clone()
    };

    // Only the words: the command leaves the files out.
    let mut runtime = under_edit();
    save(&mut runtime, " now");
    assert!(edited(&runtime).get("attachments").is_none());

    // One taken off: what stays is named.
    let mut runtime = under_edit();
    runtime.click("kept-one");
    settle(&mut runtime);
    save(&mut runtime, "");
    assert_eq!(edited(&runtime)["attachments"], json!([file("two")]));

    // One added: stored first, then named behind those that are there.
    let mut runtime = under_edit();
    let main = runtime.state.main_mut().expect("the main screen");
    let png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
    main.attach(Picture::new("rail.png", png).expect("a picture"));
    settle(&mut runtime);
    save(&mut runtime, "");
    let (number, _) = many::calls(&runtime, "assets.persistChatAttachments")
        .pop()
        .expect("the picture is stored");
    let stored = json!({"type": "image", "id": "stored", "name": "rail.png",
        "mimeType": "image/png", "sizeBytes": 8});
    many::answer(
        &mut runtime,
        number,
        Ok(json!({"attachments": [stored.clone()]})),
    );
    assert_eq!(
        edited(&runtime)["attachments"],
        json!([file("one"), file("two"), stored])
    );
}

/// A file added to the edit of a message that then starts is not lost with the edit.
#[test]
fn what_an_edit_added_stays_when_its_message_starts() {
    let mut runtime = scene("queue");
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    let run = main.view.thread.as_ref().expect("a thread").queued[1]
        .run
        .clone();
    main.edit_queued(&run);
    let png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
    main.attach(Picture::new("rail.png", png).expect("a picture"));
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(main.pictures_for(&thread).is_empty());

    // It starts: the words were not touched, and the picture alone is an edit.
    let mut view = main.view.clone();
    let shown = Arc::make_mut(view.thread.as_mut().expect("a thread"));
    let queued = shown.queued.iter().filter(|one| one.run != run);
    shown.queued = queued.cloned().collect::<Vec<_>>().into();
    main.show_at_once(view);
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(main.editing_queued().is_none());
    assert_eq!(main.pictures_for(&thread).len(), 1);
}

/// Return while a picture is still made ready for the edit keeps both.
#[test]
fn an_edit_with_a_picture_on_its_way_is_not_closed_by_return() {
    let home = Home::new();
    let file = large_picture(home.path());
    let mut runtime = scene("queue");
    let gate = hold_pictures(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    let run = main.view.thread.as_ref().expect("a thread").queued[1]
        .run
        .clone();
    main.edit_queued(&run);
    let key = main.edit_files(None).expect("an edit");
    // From the disk, as a window reads it: it is the edit's, not the thread's own message's.
    attach_beside(&mut runtime, &file);
    settle(&mut runtime);
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(main.editing_queued(), Some(run.as_str()));
    assert_eq!(main.pictures_coming(&key), 1);
    drop(gate);
}

/// A waiting message of several lines is one line until it is opened.
#[test]
fn a_queued_message_of_several_lines_can_be_read_in_full() {
    let mut runtime = scene("queue");
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = Arc::make_mut(main.view.thread.as_mut().expect("a thread"));
    let mut queued = thread.queued.to_vec();
    queued[1].text = "Run the tests.\n\nThen say what failed.".into();
    thread.queued = queued.into();
    settle(&mut runtime);
    let says = |runtime: &Runtime<App>, words: &str| {
        let mut elements = runtime.elements().into_iter();
        elements.any(|one| one.text.as_deref() == Some(words))
    };
    // The breaks are spaces on the one line, so nothing of it looks to be all.
    assert!(says(&runtime, "Run the tests. Then say what failed."));
    runtime.click("r3/queue-buttons/show-queued");
    settle(&mut runtime);
    assert!(says(&runtime, "Run the tests.\n\nThen say what failed."));
    runtime.click("r3/queue-buttons/show-queued");
    settle(&mut runtime);
    assert!(says(&runtime, "Run the tests. Then say what failed."));
}

/// The type and payload of every command a scene's window has asked for.
fn commands(runtime: &Runtime<App>) -> Vec<(String, serde_json::Value)> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Call { call, .. } => {
                let kind = call.payload["type"].as_str().unwrap_or(call.method);
                Some((kind.to_owned(), call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

/// The pill says one notice at a time: the others stand in it once it is open.
pub(crate) fn reached(runtime: &mut Runtime<App>, key: &str) {
    crate::stands(runtime);
    if runtime.find(key).is_none() {
        runtime.click("pill-line");
        crate::stands(runtime);
    }
    assert!(runtime.find(key).is_some(), "no {key}");
}

fn press_in_pill(runtime: &mut Runtime<App>, key: &str) {
    reached(runtime, key);
    runtime.click(key);
    settle(runtime);
}

#[test]
fn the_files_a_turn_changed_open_its_diff_from_the_pill() {
    let mut runtime = scene("pill-changed");
    press_in_pill(&mut runtime, "pill-files");
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(main.diff_scope(), Scope::Turn(None));
    let is_diff = |main: &mut Main| main.surface() == Some(&Surface::Diff);
    let mut panes = main.panes().into_iter();
    assert!(panes.any(|pane| main.in_pane(pane, is_diff) == Some(true)));

    // A turn that runs has no diff yet: not that of the one before it.
    let mut runtime = scene("pill-work-open");
    press_in_pill(&mut runtime, "pill-files");
    assert_ne!(main_of(&runtime).diff_scope(), Scope::Turn(None));

    // Nor where every diff opens at the latest turn since that was chosen.
    let mut runtime = scene("pill-work-open");
    let main = runtime.state.main_mut().expect("the main screen");
    main.choose_scope(Scope::Turn(None));
    main.open_diff();
    assert_eq!(main.diff_scope(), Scope::Turn(None));
    main.open_turn_diff();
    assert_eq!(main.diff_scope(), Scope::Branch);
    // The choice itself stands.
    main.open_diff();
    assert_eq!(main.diff_scope(), Scope::Turn(None));
}

/// Between two steps there is none to name, and the conversation does not say it again.
#[test]
fn between_two_steps_the_pill_alone_says_that_it_works() {
    let runtime = scene("banners");
    let main = main_of(&runtime);
    let step = main.doing().and_then(|doing| doing.step).expect("a step");
    assert_eq!(step.item, "");
    let face = main.work_face(scenes::NOW + 60_000).expect("a turn");
    assert_eq!(face.words, "Working");
    let shown = runtime.elements();
    let mut words = shown.iter().filter_map(|one| one.text.as_deref());
    assert_eq!(words.find(|one| one.starts_with("Working for")), None);
}

/// The files a turn changed go some time after it, but not from under one who has the pill open,
/// whatever stands in front in it.
#[test]
fn under_an_opened_notice_the_files_of_the_last_turn_stay() {
    let mut runtime = ended_under_a_notice();
    let main = runtime.state.main_mut().expect("the main screen");
    let about = About::Notice(Over::Branch);
    let is_front = |main: &Main| main.pill_face(scenes::NOW).map(|face| face.about) == Some(about);
    assert!(is_front(main));
    let says = |main: &Main, after: i64| {
        let face = main.work_face(scenes::NOW + after);
        face.map(|face| face.about)
    };
    assert_eq!(says(main, 0), Some(About::Changed));
    assert_eq!(says(main, 13_000), None);
    main.turn_pill(about);
    assert_eq!(says(main, 13_000), Some(About::Changed));
    // Closed, they are there a little longer.
    main.turn_pill(about);
    assert_eq!(says(main, 11_500), Some(About::Changed));
    assert_eq!(says(main, 13_000), None);
}

thread_local! {
    static LATER: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

/// A turn that has just ended, under a notice about its branch.
fn ended_under_a_notice() -> Runtime<App> {
    LATER.set(0);
    let mut runtime = crate::scene_in("pill-changed", SIZE, || scenes::NOW + LATER.get());
    let main = runtime.state.main_mut().expect("the main screen");
    let shell = Arc::make_mut(&mut main.view.shell);
    let row = shell.threads.iter_mut().find(|row| row.id == "t1");
    let row = Arc::make_mut(row.expect("the thread's row"));
    row.branch = Some("fix/fog-horn".into());
    row.worktree = false;
    main.draft.replace_text("And the door?");
    pass(&mut runtime, 0);
    runtime
}

fn pass(runtime: &mut Runtime<App>, millis: i64) {
    LATER.set(LATER.get() + millis);
    runtime.update(|_, _| ());
    runtime.frame(FRAME);
    settle(runtime);
}

fn tells_files(runtime: &Runtime<App>) -> bool {
    let face = main_of(runtime).work_face(scenes::NOW + LATER.get());
    face.is_some_and(|face| face.about == About::Changed)
}

/// Nothing else happens in the window, and still the pill goes when its time is over.
#[test]
fn the_files_of_the_last_turn_go_by_themselves() {
    LATER.set(0);
    let mut runtime = crate::scene_in("pill-changed", SIZE, || scenes::NOW + LATER.get());
    let line = |runtime: &Runtime<App>| {
        let mut shown = runtime.elements().into_iter();
        shown.any(|one| !one.exiting && one.key.as_deref() == Some("pill-line"))
    };
    runtime.frame(FRAME);
    assert!(line(&runtime));
    LATER.set(13_000);
    for _ in 0..4 {
        runtime.frame(1.0);
    }
    assert!(!line(&runtime));
}

/// What a turn of long ago changed does not come back with a notice that is opened later.
#[test]
fn files_that_are_old_do_not_come_back_under_a_notice() {
    let mut runtime = ended_under_a_notice();
    assert!(tells_files(&runtime));
    pass(&mut runtime, 13_000);
    assert!(!tells_files(&runtime));
    for _ in 0..2 {
        let main = runtime.state.main_mut().expect("the main screen");
        main.turn_pill(About::Notice(Over::Branch));
        pass(&mut runtime, 100);
        assert!(!tells_files(&runtime));
    }
}

/// Where the opened notice goes by itself, what stood under it stays a little longer.
#[test]
fn files_under_a_notice_that_goes_stay_a_little_longer() {
    let mut runtime = ended_under_a_notice();
    let main = runtime.state.main_mut().expect("the main screen");
    main.turn_pill(About::Notice(Over::Branch));
    pass(&mut runtime, 60_000);
    assert!(tells_files(&runtime));
    let main = runtime.state.main_mut().expect("the main screen");
    main.dismiss_branch();
    pass(&mut runtime, 0);
    assert!(tells_files(&runtime));
    pass(&mut runtime, 13_000);
    assert!(!tells_files(&runtime));
}

/// Every notice is read out when it comes, also one that stands behind another in the closed pill,
/// and not again when the pill opens.
#[test]
fn a_notice_behind_another_is_read_out_too() {
    let mut runtime = scene("banners");
    crate::stands(&mut runtime);
    let read = |runtime: &Runtime<App>| -> Vec<(String, String)> {
        { runtime.elements().into_iter() }
            .filter(|one| !one.exiting && matches!(one.role, "alert" | "status"))
            .filter(|one| one.key.as_deref().is_some_and(|key| key.ends_with("-told")))
            .map(|one| (one.role.to_owned(), one.label.unwrap_or_default()))
            .collect()
    };
    let closed = read(&runtime);
    let count = main_of(&runtime).over_notices(scenes::NOW).len();
    assert!(count > 1);
    assert_eq!(closed.len(), count, "{closed:?}");
    assert!(closed.iter().all(|(_, words)| !words.is_empty()));
    assert!(runtime.find("branch-line").is_none());
    assert!(runtime.find("branch-line-told").is_some());
    reached(&mut runtime, "branch-line");
    assert_eq!(read(&runtime), closed);
}

/// Over the field of a new thread the pill opens as far as there is room, and no further where
/// there is hardly any.
#[test]
fn the_pill_of_a_new_thread_opens_within_its_pane() {
    let height = |high: f32| {
        let mut runtime = crate::scene_in("new-thread", (SIZE.0, high), || scenes::NOW);
        let main = runtime.state.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.connection = Connection::Blocked {
            reason: "Nobody answers.\n".repeat(200).into(),
            way_out: WayOut::None,
        };
        main.show_at_once(view);
        settle(&mut runtime);
        reached(&mut runtime, "connection-whole");
        let above = main_of(&runtime).navigate.size.1;
        let shown = runtime.elements();
        let more = { shown.iter() }.find(|one| one.key.as_deref() == Some("pill-more"));
        let more = more.expect("the opened pill").rect;
        let pane = { shown.iter() }.find(|one| one.key.as_deref() == Some("above"));
        (above, more[3], more[1] - pane.expect("its room").rect[1])
    };
    // Over the heading, up to a little under the pane's edge.
    let (above, high, under) = height(SIZE.1);
    assert!(high > above / 2.0, "{high} of {above}");
    assert!((0.0..24.0).contains(&under), "{under}");
    let (above, high, _) = height(200.0);
    assert!(above < 96.0, "{above}");
    assert!((high - 96.0).abs() < 1.0, "{high} of {above}");
}

#[test]
fn the_lines_over_the_field_do_what_they_offer() {
    let mut runtime = scene("banners");
    let last = |runtime: &Runtime<App>| commands(runtime).pop().expect("a command");

    press_in_pill(&mut runtime, "force-stop");
    let (kind, payload) = last(&runtime);
    assert_eq!(kind, "orchestration.forceStopThread");
    assert_eq!(payload, json!({"threadId": "t1", "runId": "r1"}));
    // Not twice while it is on its way.
    let sent = commands(&runtime).len();
    press_in_pill(&mut runtime, "force-stop");
    assert_eq!(commands(&runtime).len(), sent);

    // Claude's goals are cleared, not resumed.
    assert!(runtime.find("goal-resume").is_none());
    runtime.click("goal-clear");
    settle(&mut runtime);
    let (kind, payload) = last(&runtime);
    assert_eq!(kind, "message.dispatch");
    assert_eq!(payload["text"], "/goal clear");
    assert_eq!(payload["deliveryIntent"], "steer");
    let typed = "Run the tests for a clear night too.";
    assert_eq!(main_of(&runtime).draft.text, typed, "what is typed stays");

    // Something is not committed, so it asks before it switches.
    let sent = commands(&runtime).len();
    press_in_pill(&mut runtime, "restore-branch");
    assert_eq!(commands(&runtime).len(), sent);
    press_in_pill(&mut runtime, "cancel-switch");
    press_in_pill(&mut runtime, "restore-branch");
    press_in_pill(&mut runtime, "confirm-switch");
    let switched = actions(&runtime).last();
    assert!(
        matches!(switched, Some(Action::Switch { branch, .. }) if branch == "fix/fog-horn"),
        "{switched:?}"
    );
    press_in_pill(&mut runtime, "dismiss-branch");
    assert!(runtime.find("branch-line").is_none());
}

/// A session that may only read: what the lines ask for beside their own command is refused aloud.
#[test]
fn a_refused_change_beside_a_line_is_said() {
    let mut runtime = scene("banners");
    let main = runtime.state.main_mut().expect("a server");
    let shell = Arc::make_mut(&mut main.view.shell);
    let row = shell.threads.iter_mut().find(|row| row.id == "t1");
    Arc::make_mut(row.expect("the thread")).plan_mode = true;
    let refuse = |runtime: &mut Runtime<App>, kind: &str, words: &str| {
        let number = (actions(runtime).iter().rev())
            .find_map(|action| match action {
                Action::Call { number, call } if call.payload["type"] == kind => Some(*number),
                _ => None,
            })
            .expect("the command");
        let refusal = Refusal {
            tag: String::new(),
            text: words.into(),
        };
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.heard(Event::Answered {
                number,
                answer: Err(refusal),
            });
        });
        settle(runtime);
        let said = (runtime.elements().iter()).any(|one| one.text.as_deref() == Some(words));
        assert!(said, "{words}");
    };

    // Plan mode is left before the goal's command; where it cannot be, nothing is sent.
    runtime.click("goal-clear");
    settle(&mut runtime);
    refuse(
        &mut runtime,
        "thread.interaction-mode.set",
        "Not yours to change.",
    );
    let sent = commands(&runtime);
    assert!(
        sent.iter().all(|(kind, _)| kind != "message.dispatch"),
        "{sent:?}"
    );

    // A message records the checked out branch first.
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    refuse(&mut runtime, "thread.metadata.update", "Nor its branch.");
}

#[test]
fn a_usage_limit_offers_to_resume_and_can_be_put_away() {
    let mut runtime = scene("limited");
    crate::stands(&mut runtime);
    runtime.click("limit-resume");
    settle(&mut runtime);
    let (kind, payload) = commands(&runtime).pop().expect("a command");
    assert_eq!(kind, "thread.metadata.update");
    let recovery =
        json!({"runId": "r1", "resetAt": "2026-12-21T14:05:00.000Z", "autoResume": true});
    assert_eq!(payload["limitRecovery"], recovery);
    crate::stands(&mut runtime);
    runtime.click("dismiss-limit");
    settle(&mut runtime);
    assert!(runtime.find("limit-line").is_none());
}

#[test]
fn a_usage_limit_is_said_in_one_place() {
    for name in ["limited", "limited-dark"] {
        let runtime = scene(name);
        assert!(runtime.find("limit-line").is_some());
        assert!(
            runtime.find("failed-run").is_none(),
            "no \"Run failed\" beside it"
        );
        let shown: String = (runtime.elements().iter())
            .filter(|one| !one.exiting)
            .flat_map(|one| [one.label.as_deref(), one.text.as_deref()])
            .flatten()
            .collect::<Vec<_>>()
            .join("\n");
        assert!(shown.contains("Reading how it decides"), "{shown}");
        assert!(!shown.contains("This turn is paused"), "{shown}");
        assert!(!shown.contains("Retry after"), "{shown}");
        assert!(!shown.contains("rate limit reached"), "{shown}");
    }
}

#[test]
fn a_workspaces_limit_gives_the_words_for_the_admin() {
    let mut runtime = scene("limited");
    assert!(runtime.find("limit-admin").is_none());
    let main = runtime.state.main_mut().expect("a server");
    let shell = Arc::make_mut(&mut main.view.shell);
    let row = shell.threads.iter_mut().find(|row| row.id == "t1");
    let limited = row.and_then(|row| Arc::make_mut(row).limited.as_mut());
    let code = "subscription_sharing_workplace_individual_usage_limit_exceeded";
    Arc::make_mut(limited.expect("a limit")).code = Some(code.to_owned());
    let board = rune::clipboard::memory();
    runtime.use_clipboard(&board);
    runtime.update(|_, _| ());
    crate::stands(&mut runtime);
    runtime.click("limit-admin");
    settle(&mut runtime);
    let words = board.text().expect("copied");
    assert!(words.contains("Go to admin.openai.com"), "{}", *words);
}

/// A real server with the stand-in `claude`.
fn paired(tokio: &tokio::runtime::Runtime, home: &Home) -> (Server, Runtime<App>) {
    let (server, link) = tokio.block_on(async {
        let server = Server::start(home, 0).await;
        let session = server.pair().await;
        server.create_project(home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.thread().is_some())
    });
    (server, runtime)
}

#[test]
fn the_server_takes_resuming_at_a_usage_limits_reset() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new().streaming();
    let (server, mut runtime) = paired(&tokio, &home);
    runtime.click("message");
    enter(&mut runtime, "meet the limit");
    let title = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("paired");
        main.limit_line(now()).map(|line| line.title)
    };
    until(&mut runtime, "the notice of the limit", |runtime| {
        title(runtime).as_deref() == Some("Usage limit reached")
    });
    // It hears the pointer once it has stood there for a moment.
    runtime.frame(FRAME);
    runtime.frame(1.0);
    runtime.click("limit-resume");
    until(&mut runtime, "the time it resumes", |runtime| {
        title(runtime).is_some_and(|title| title.starts_with("Resumes "))
    });
    runtime.frame(FRAME);
    runtime.frame(1.0);
    runtime.click("limit-resume");
    until(&mut runtime, "the notice as it was", |runtime| {
        title(runtime).as_deref() == Some("Usage limit reached")
    });
    let notice = runtime.state.main().and_then(|main| main.notice.clone());
    assert_eq!(notice, None);
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The rectangles of all with the key, from the top.
fn rects(runtime: &Runtime<App>, key: &str) -> Vec<[f32; 4]> {
    let elements = runtime.elements();
    let those = { elements.iter() }.filter(|one| one.key.as_deref() == Some(key));
    those.map(|one| one.rect).collect()
}

#[test]
fn the_buttons_of_a_queued_message_have_one_height_and_the_first_shows_its_keys() {
    let runtime = scene("queue");
    for button in ["send-queued", "edit-queued", "remove-queued", "move-up"] {
        assert_eq!(rects(&runtime, button)[0][3], 24.0, "{button}");
    }
    // The others leave the room of the keys empty: all buttons stand in columns.
    let sends = rects(&runtime, "send-queued");
    assert_eq!(sends[0][2], sends[1][2]);
    let all = runtime.elements();
    let words = { all.iter() }.filter(|one| one.path.contains("/send-queued/"));
    let keys = words.filter(|one| { one.text.as_deref() }.is_some_and(|text| text != "Send now"));
    let seen: Vec<f32> = keys.map(|one| one.opacity * one.layer_opacity).collect();
    assert_eq!(seen[..2], [1.0, 0.0], "only the first shows its keys");
    // The first cannot go up: dimmed once, and told so.
    crate::dimmed_once(&runtime, "move-up");
}

#[test]
fn a_queued_message_keeps_its_words_and_its_buttons_in_a_narrow_window() {
    for name in ["queue", "queue-edit"] {
        for wide in [400.0, 440.0, 488.0, 535.0, 600.0, 700.0, 860.0, SIZE.0] {
            let runtime = scene_in(name, (wide, SIZE.1), || scenes::NOW);
            let what = format!("{name}, {wide}");
            let [left, _, room, _] = rects(&runtime, "queue-rows")[0];
            for key in ["remove-queued", "send-queued", "cancel-edit", "move-up"] {
                for [x, _, w, _] in rects(&runtime, key) {
                    assert!(x >= left && x + w <= left + room + 0.5, "{what}: {key}");
                }
            }
            assert!(!rects(&runtime, "remove-queued").is_empty(), "{what}");
            // The words are what is long in a row.
            let elements = runtime.elements();
            let said = elements.iter().filter(|one| {
                let long = one.text.as_deref().is_some_and(|words| words.len() > 24);
                long && one.path.contains("/queue-rows/")
            });
            let least = said.map(|one| one.rect[2]).fold(f32::MAX, f32::min);
            let kept = (100.0..2_000.0).contains(&least);
            assert!(kept, "{what}: words {least} wide");
        }
    }
}

/// A grip that is held keeps the pointer, and one with the keyboard keeps that, when the window is
/// made narrower and the buttons go under the words.
#[test]
fn the_controls_of_a_queued_message_have_one_place_in_the_tree_at_every_width() {
    for name in ["queue", "queue-edit"] {
        let places = |wide: f32| {
            let runtime = scene_in(name, (wide, SIZE.1), || scenes::NOW);
            let elements = runtime.elements();
            let paths = elements.iter().filter(|one| one.role == "button");
            let paths = paths.filter_map(|one| Some(one.path.split_once("/queue-rows/")?.1));
            paths.map(str::to_owned).collect::<Vec<_>>()
        };
        let narrow = places(400.0);
        assert!(!narrow.is_empty(), "{name}");
        assert_eq!(narrow, places(SIZE.0), "{name}");
    }
}

#[test]
fn a_queued_message_is_dragged_to_another_place_and_escape_puts_it_back() {
    let mut runtime = scene("queue");
    runtime.click("queue-more");
    settle(&mut runtime);
    let grips = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        { elements.into_iter() }
            .filter(|element| element.key.as_deref() == Some("grip"))
            .map(|grip| (grip.rect[0] + 6.0, grip.rect[1] + 13.0))
            .collect::<Vec<_>>()
    };
    let (x, y) = grips(&runtime)[0];
    let drag = |runtime: &mut Runtime<App>, by: f32| {
        runtime.pointer_down(x, y);
        runtime.frame(FRAME);
        runtime.pointer_move(x, y + by);
        settle(runtime);
    };

    let sent = commands(&runtime).len();
    drag(&mut runtime, 56.0);
    let first = |runtime: &Runtime<App>| main_of(runtime).dragged_queued().map(|(_, to)| to);
    assert_eq!(first(&runtime), Some(2));
    runtime.key(KeyEvent::from(Key::Escape));
    runtime.pointer_up(x, y + 56.0);
    settle(&mut runtime);
    assert_eq!(first(&runtime), None);
    assert_eq!(commands(&runtime).len(), sent);

    drag(&mut runtime, 56.0);
    runtime.pointer_up(x, y + 56.0);
    settle(&mut runtime);
    let (kind, payload) = commands(&runtime).pop().expect("a command");
    assert_eq!(kind, "queued-run.reorder");
    assert_eq!(payload["runId"], "r2");
    assert_eq!(payload["beforeRunId"], "r5");
}

/// The queue of a thread that was stopped waits for "Resume" and is put in order as any other.
#[test]
fn a_message_of_a_held_queue_is_dragged_to_another_place() {
    let mut runtime = scene("resume-held");
    let grips: Vec<_> = { runtime.elements().into_iter() }
        .filter(|element| element.path.contains("/queue-rows/"))
        .filter(|element| element.key.as_deref() == Some("grip"))
        .map(|grip| (grip.rect[0] + 6.0, grip.rect[1] + 13.0))
        .collect();
    let [(x, y), _] = grips[..] else {
        panic!("two wait: {grips:?}");
    };
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_move(x, y + 28.0);
    settle(&mut runtime);
    let to = main_of(&runtime).dragged_queued().map(|(_, to)| to);
    assert_eq!(to, Some(1));
    runtime.pointer_up(x, y + 28.0);
    settle(&mut runtime);
    let (kind, payload) = commands(&runtime).pop().expect("a command");
    assert_eq!(kind, "queued-run.reorder");
    assert_eq!(payload["runId"], "r2");
    assert!(payload["beforeRunId"].is_null());
}

#[test]
fn a_branch_of_another_folder_is_neither_said_nor_recorded() {
    let recorded = |runtime: &Runtime<App>| {
        let commands = commands(runtime);
        { commands.iter() }.any(|(kind, _)| kind == "thread.metadata.update")
    };
    let send = |runtime: &mut Runtime<App>| {
        runtime.update(|app, tx| app.main_mut().expect("the main screen").send(tx));
        settle(runtime);
    };

    let mut runtime = scene("banners");
    send(&mut runtime);
    assert!(
        recorded(&runtime),
        "a message records the checked out branch"
    );

    let mut runtime = scene("banners");
    reached(&mut runtime, "branch-line");
    // What was followed last is still the checkout of the thread that was open before.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let shell = Arc::make_mut(&mut main.view.shell);
        for row in &mut shell.threads {
            Arc::make_mut(row).cwd = "/work/harbour".into();
        }
    });
    settle(&mut runtime);
    assert!(runtime.find("branch-line").is_none());
    send(&mut runtime);
    assert!(matches!(
        actions(&runtime).last(),
        Some(Action::Send { .. })
    ));
    assert!(!recorded(&runtime));
}

#[test]
fn a_compaction_that_is_refused_says_why() {
    let mut runtime = scene("compact");
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        let done = |id: &str| id != "third" && id != "going";
        thread.items = { thread.items.iter() }
            .filter(|item| done(&item.id))
            .cloned()
            .collect::<Vec<_>>()
            .into();
        thread.runs = { thread.runs.iter() }
            .filter(|run| run.id != "r4")
            .cloned()
            .collect::<Vec<_>>()
            .into();
        view.thread = Some(Arc::new(thread));
        let mut shell = (*view.shell).clone();
        for row in &mut shell.threads {
            Arc::make_mut(row).turn_over = true;
        }
        view.shell = shell.into();
        main.show(view, tx);
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).compact_unavailable(), None);
    runtime.update(|app, _| app.main_mut().expect("the main screen").compact());
    let number = { actions(&runtime).iter().rev() }.find_map(|action| match action {
        Action::Call { number, call } if call.method == "orchestration.dispatchCommand" => {
            Some(*number)
        }
        _ => None,
    });
    let number = number.expect("the command");
    runtime.update(|app, _| {
        let refusal = Refusal {
            tag: String::new(),
            text: "This login may only read.".into(),
        };
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Err(refusal),
        });
    });
    settle(&mut runtime);
    assert_eq!(
        main_of(&runtime).notice.as_deref(),
        Some("This login may only read.")
    );
}

#[test]
fn a_context_handoff_is_a_line_that_says_from_which_agent_to_which() {
    let runtime = scene("context-handoff");
    let said = |words: &[String], line: &str| {
        let said = words.iter().filter(|one| one.ends_with(line));
        said.count()
    };
    let words = |runtime: &Runtime<App>| -> Vec<String> {
        let elements = runtime.elements().into_iter();
        elements.filter_map(|one| one.text).collect()
    };
    // They are of no turn, so nothing folds them away. Each is there with both of its ends.
    let words = words(&runtime);
    assert_eq!(said(&words, "Context handoff"), 2, "{words:?}");
    // The button under the field may name the same model.
    assert!(said(&words, "Opus 5.5") >= 2, "{words:?}");
    assert_eq!(said(&words, "gpt-5.4"), 2, "{words:?}");
}
