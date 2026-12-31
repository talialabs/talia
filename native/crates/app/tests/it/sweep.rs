//! The button Settle, Un-settle or Wake of a row, pressed and pulled over other rows.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::Store;
use talia_native_client::shell::{Section, ShellView, ThreadState};
use talia_native_testing::Home;

use crate::list_motion::{pin, put, told};
use crate::one_list::{pair_both, serve, started};
use crate::server::until;
use crate::short_drag::short;
use crate::threads::wait_out_a_double_click;
use crate::tidy::{answer_for, command, commands, full_list, list_rect, toasts};
use crate::window::main_of;
use crate::{FRAME, scene, settle};

/// Thirty threads, the newest (`t30`) on top.
fn cards() -> Runtime<App> {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    runtime
}

/// Of a row, which goes by another name each time it went across the others.
fn is_of(path: &str, id: &str) -> bool {
    path.split('/')
        .any(|part| part.split('~').next() == Some(id))
}

/// The middle of this part of a thread's row.
fn on(runtime: &Runtime<App>, id: &str, part: &str) -> [f32; 2] {
    let mut all = runtime.elements().into_iter();
    let one = all.find(|one| !one.exiting && one.path.ends_with(part) && is_of(&one.path, id));
    let [x, y, w, h] = one.unwrap_or_else(|| panic!("no {part} of {id}")).rect;
    [x + w / 2.0, y + h / 2.0]
}

/// The threads that are marked, from the top, and with what.
fn marked(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let all = runtime.elements();
    let mut found: Vec<(f32, String, String)> = { all.iter() }
        .filter(|one| !one.exiting && one.path.ends_with("/verb"))
        .map(|badge| {
            let mut parts = badge
                .path
                .split('/')
                .rev()
                .skip_while(|part| *part != "card");
            let id = parts.nth(1).expect("a row").split('~').next();
            let inside = format!("{}/", badge.path);
            let word = { all.iter() }
                .filter(|one| one.path.starts_with(&inside))
                .find_map(|one| one.text.clone());
            let word = word.unwrap_or_default().to_string();
            (badge.rect[1], id.unwrap_or_default().to_owned(), word)
        })
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().map(|(_, id, word)| (id, word)).collect()
}

#[track_caller]
fn marks(runtime: &Runtime<App>, verb: &str, ids: &[&str]) {
    let should: Vec<_> = { ids.iter() }
        .map(|id| ((*id).to_owned(), verb.to_owned()))
        .collect();
    assert_eq!(marked(runtime), should);
}

fn go(runtime: &mut Runtime<App>, [x, y]: [f32; 2]) {
    runtime.pointer_move(x, y);
    runtime.frame(FRAME);
}

/// Presses the button of a row and stays there.
fn press(runtime: &mut Runtime<App>, id: &str, button: &str) -> [f32; 2] {
    let at = on(runtime, id, button);
    go(runtime, at);
    wait_out_a_double_click(runtime);
    runtime.pointer_down(at[0], at[1]);
    runtime.frame(FRAME);
    at
}

/// And pulls it to the middle of another row.
fn pull(runtime: &mut Runtime<App>, id: &str, button: &str, to: &str) -> [f32; 2] {
    press(runtime, id, button);
    let to = on(runtime, to, "/card");
    go(runtime, to);
    to
}

fn let_go(runtime: &mut Runtime<App>, [x, y]: [f32; 2]) {
    runtime.pointer_up(x, y);
    settle(runtime);
}

fn settled(ids: &[&str]) -> Vec<Value> {
    { ids.iter() }
        .map(|id| command("thread.settle", id))
        .collect()
}

#[test]
fn a_pull_over_the_rows_marks_them_and_letting_go_settles_them() {
    for short_list in [false, true] {
        let (mut runtime, _folder) = if short_list {
            let (mut runtime, folder) = short("several");
            full_list(&mut runtime, &[]);
            (runtime, Some(folder))
        } else {
            (cards(), None)
        };
        let open = main_of(&runtime).thread_id().map(str::to_owned);
        pull(&mut runtime, "t29", "/row-settle", "t26");
        marks(&runtime, "Settle", &["t29", "t28", "t27", "t26"]);
        // Back lets the last one out, and up goes over those above.
        let to = on(&runtime, "t27", "/card");
        go(&mut runtime, to);
        marks(&runtime, "Settle", &["t29", "t28", "t27"]);
        let to = on(&runtime, "t30", "/card");
        go(&mut runtime, to);
        marks(&runtime, "Settle", &["t30", "t29"]);
        let to = on(&runtime, "t28", "/card");
        go(&mut runtime, to);
        assert!(commands(&runtime).is_empty());
        let_go(&mut runtime, to);
        assert!(marked(&runtime).is_empty());
        assert_eq!(commands(&runtime), settled(&["t29", "t28"]));
        assert_eq!(main_of(&runtime).thread_id(), open.as_deref(), "none opens");
    }
}

#[test]
fn what_was_pulled_over_comes_back_with_one_undo() {
    let mut runtime = cards();
    let to = pull(&mut runtime, "t29", "/row-settle", "t27");
    let_go(&mut runtime, to);
    for id in ["t29", "t28", "t27"] {
        answer_for(&mut runtime, id, None);
    }
    let offered = main_of(&runtime).thread_id().map(str::to_owned);
    let before = commands(&runtime).len();
    runtime.click("undo-last");
    settle(&mut runtime);
    let back: Vec<Value> = { commands(&runtime).split_off(before).into_iter() }
        .map(|one| json!([one["type"], one["threadId"]]))
        .collect();
    let should = ["t29", "t28", "t27"].map(|id| json!(["thread.unsettle", id]));
    assert_eq!(back, should);
    assert_eq!(main_of(&runtime).thread_id(), offered.as_deref());
}

#[test]
fn escape_and_letting_go_beside_the_list_do_nothing() {
    let mut runtime = cards();
    let to = pull(&mut runtime, "t29", "/row-settle", "t27");
    runtime.key(KeyEvent::from(Key::Escape));
    runtime.frame(FRAME);
    assert!(marked(&runtime).is_empty());
    assert!(!runtime.state.is_dragging_row());
    // It goes on without marks, and letting go is no press.
    go(&mut runtime, [to[0], to[1] + 3.0]);
    assert!(marked(&runtime).is_empty());
    let_go(&mut runtime, to);
    assert!(commands(&runtime).is_empty());

    let to = pull(&mut runtime, "t29", "/row-settle", "t27");
    let [left, _, wide, _] = list_rect(&runtime);
    let beside = [left + wide + 30.0, to[1]];
    go(&mut runtime, beside);
    assert!(marked(&runtime).is_empty());
    go(&mut runtime, to);
    marks(&runtime, "Settle", &["t29", "t28", "t27"]);
    go(&mut runtime, beside);
    let_go(&mut runtime, beside);
    assert!(commands(&runtime).is_empty());

    // The button is pressed as before.
    let at = press(&mut runtime, "t29", "/row-settle");
    go(&mut runtime, [at[0] + 3.0, at[1] - 4.0]);
    assert!(marked(&runtime).is_empty());
    let_go(&mut runtime, at);
    assert_eq!(commands(&runtime), settled(&["t29"]));
}

/// Above the list its first row in sight counts, and no other section is touched on the way.
#[test]
fn only_rows_of_the_same_section_are_marked() {
    let mut runtime = cards();
    told(&mut runtime, |shell| {
        for id in ["t29", "t30"] {
            pin(shell, id);
        }
    });
    settle(&mut runtime);
    press(&mut runtime, "t27", "/row-settle");
    let [left, top, ..] = list_rect(&runtime);
    go(&mut runtime, [left + 40.0, top - 60.0]);
    marks(&runtime, "Settle", &["t28", "t27"]);
    // The row that is passed over keeps its buttons to itself.
    let over = on(&runtime, "t30", "/card");
    go(&mut runtime, over);
    settle(&mut runtime);
    let elements = runtime.elements();
    let button = { elements.iter() }
        .find(|one| one.path.ends_with("/row-settle") && is_of(&one.path, "t30"))
        .expect("its button");
    assert_eq!(button.opacity, 0.0);
    let_go(&mut runtime, over);
    assert_eq!(commands(&runtime), settled(&["t28", "t27"]));
}

#[test]
fn rows_are_woken_and_taken_back_by_a_pull_too() {
    for short_list in [false, true] {
        let (mut runtime, _folder) = if short_list {
            let (mut runtime, folder) = short("several");
            full_list(&mut runtime, &[]);
            (runtime, Some(folder))
        } else {
            (cards(), None)
        };
        told(&mut runtime, |shell| {
            shell.threads.truncate(8);
            for id in ["t29", "t28", "t27"] {
                put(shell, id, Section::Snoozed);
            }
            for id in ["t26", "t25", "t24"] {
                put(shell, id, Section::Settled);
                // The short list goes by this.
                let row = shell.threads.iter_mut().find(|row| row.id == id);
                std::sync::Arc::make_mut(row.expect("the thread")).settled = true;
            }
        });
        settle(&mut runtime);
        for section in [Section::Snoozed, Section::Settled] {
            if !shown(&runtime, section) {
                let word = format!("{section:?}");
                runtime.click(&if short_list {
                    format!("section-{word}")
                } else {
                    word
                });
            }
            settle(&mut runtime);
        }
        // From the snoozed ones into the settled ones: those are left alone.
        let mut snoozed = ["t29", "t28", "t27"];
        let top = |id: &str| on(&runtime, id, "/card")[1];
        snoozed.sort_by(|a, b| top(a).total_cmp(&top(b)));
        let to = pull(&mut runtime, snoozed[0], "/row-back", "t25");
        marks(&runtime, "Wake", &snoozed);
        let_go(&mut runtime, to);
        assert_eq!(commands(&runtime).len(), 3);
        let to = pull(&mut runtime, "t26", "/row-back", "t24");
        marks(&runtime, "Un-settle", &["t26", "t25", "t24"]);
        let_go(&mut runtime, to);
        let last = commands(&runtime).split_off(3);
        assert_eq!(last.len(), 3);
        assert!(last.iter().all(|one| one["type"] == "thread.unsettle"));
    }
}

/// Whether a row of this section is drawn.
fn shown(runtime: &Runtime<App>, section: Section) -> bool {
    let id = if section == Section::Snoozed {
        "t29"
    } else {
        "t26"
    };
    { runtime.elements().into_iter() }
        .any(|one| one.path.ends_with("/card") && is_of(&one.path, id))
}

fn runs(shell: &mut ShellView, id: &str) {
    let row = shell.threads.iter_mut().find(|row| row.id == id);
    let row = std::sync::Arc::make_mut(row.expect("the thread"));
    row.state = ThreadState::Working;
    row.section = Section::Working;
}

/// Where the running ones have a section of their own, a pull over the others leaves them alone.
#[test]
fn a_thread_that_runs_is_not_settled_from_another_section() {
    let mut runtime = cards();
    told(&mut runtime, |shell| {
        shell.threads.truncate(5);
        runs(shell, "t28");
    });
    settle(&mut runtime);
    if !{ runtime.elements().into_iter() }.any(|one| is_of(&one.path, "t28")) {
        runtime.click("Working");
    }
    settle(&mut runtime);
    // Down to the end of the list, over the Working section.
    press(&mut runtime, "t30", "/row-settle");
    let to = on(&runtime, "t28", "/card");
    go(&mut runtime, to);
    marks(&runtime, "Settle", &["t30", "t29", "t27", "t26"]);
    let_go(&mut runtime, to);
    assert_eq!(commands(&runtime), settled(&["t30", "t29", "t27", "t26"]));
}

/// A row that begins to run or leaves while it is marked is left alone, and what the server
/// refuses is said as after a press of the one button.
#[test]
fn what_changes_under_a_pull_is_looked_at_again() {
    let mut runtime = cards();
    let to = pull(&mut runtime, "t30", "/row-settle", "t27");
    marks(&runtime, "Settle", &["t30", "t29", "t28", "t27"]);
    told(&mut runtime, |shell| runs(shell, "t28"));
    runtime.frame(FRAME);
    let_go(&mut runtime, to);
    assert_eq!(commands(&runtime), settled(&["t30", "t29", "t27"]));
    let refusal = "Thread t29 is still running. Stop it before settling.";
    answer_for(&mut runtime, "t29", Some(refusal));
    let [(title, words)] = &toasts(&runtime)[..] else {
        panic!("{:?}", toasts(&runtime));
    };
    assert_eq!(title, "Failed to settle thread");
    assert_eq!(*words, format!("\"Tide table 29\": {refusal}"));
}

#[test]
fn a_pull_over_rows_of_two_servers_goes_to_each_and_one_undo_takes_it_back() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    let both = |runtime: &Runtime<App>| {
        ["one", "two"].map(|id| {
            runtime
                .find(&format!("{id}/card/row-buttons/row-settle"))
                .is_some()
        })
    };
    until(&mut runtime, "both servers' threads", |runtime| {
        both(runtime) == [true; 2]
    });
    settle(&mut runtime);
    let to = pull(&mut runtime, "one", "/row-settle", "two");
    assert_eq!(marked(&runtime).len(), 2);
    let_go(&mut runtime, to);
    until(&mut runtime, "both settled", |runtime| {
        runtime.find("undo-last").is_some() && both(runtime) == [false; 2]
    });
    runtime.click("undo-last");
    until(&mut runtime, "both back", |runtime| {
        both(runtime) == [true; 2]
    });
    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}
