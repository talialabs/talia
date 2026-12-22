//! What a browser does with text by itself and this window has to bring along: selecting across
//! messages, and composing letters.

use rune::{Ime, Runtime};
use talia_native::app::App;

use crate::{FRAME, scene, settle};

fn draft(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("the main screen");
    main.draft.text.to_string()
}

#[test]
fn a_selection_goes_across_messages() {
    let mut runtime = scene("long");
    let (x, from) = runtime.find("answer-400").expect("a message in sight");
    let (_, to) = runtime.find("answer-401").expect("the last message");
    runtime.pointer_move(x, from);
    runtime.pointer_down(x, from);
    for step in 1..=10 {
        let y = from + (to - from) * f32::from(u8::try_from(step).expect("small")) / 10.0;
        runtime.pointer_move(x, y);
        runtime.frame(FRAME);
    }
    runtime.pointer_up(x, to);
    let selected = runtime.selected_text().expect("a selection");
    assert!(
        selected.contains("Question 402 about the lighthouse"),
        "{selected}"
    );
}

#[test]
fn select_all_takes_the_messages_out_of_sight_too() {
    let mut runtime = scene("long");
    runtime.update(|_, tx| tx.select_all_text("rows"));
    settle(&mut runtime);
    let selected = runtime.selected_text().expect("a selection");
    for turn in [1, 200, 402] {
        let question = format!("Question {turn} about the lighthouse");
        assert!(selected.contains(&question), "{question}");
    }
}

#[test]
fn letters_are_composed_in_the_message_field() {
    let mut runtime = scene("tools");
    runtime.click("message");
    runtime.ime(Ime::Preedit("に".to_owned(), Some((3, 3)), Vec::new()));
    runtime.frame(FRAME);
    runtime.ime(Ime::Preedit(String::new(), None, Vec::new()));
    runtime.ime(Ime::Commit("日本".to_owned()));
    settle(&mut runtime);
    assert_eq!(draft(&runtime), "日本");
}
