//! A request of the app's own and what happens after it.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};
use talia_native_client::{Action, Call, Event, Follow, News, Refusal};

use crate::scene;
use crate::window::actions;

#[test]
fn an_answer_reaches_who_asked_once() {
    let mut runtime = scene("tools");
    let main = runtime.state.main_mut().expect("the main screen");
    main.call(Call::read("server.getConfig", json!({})), |main, answer| {
        main.notice = Some(answer.map_or_else(|refusal| refusal.text, |value| value.to_string()));
    });
    let Some(Action::Call { number, .. }) = actions(&runtime).last().cloned() else {
        panic!("nothing was asked");
    };
    let main = runtime.state.main_mut().expect("the main screen");
    let answer = Ok(json!({"cwd": "seven"}));
    main.heard(Event::Answered { number, answer });
    assert_eq!(main.notice.as_deref(), Some(r#"{"cwd":"seven"}"#));
    let answer = Err(Refusal {
        tag: String::new(),
        text: "again".into(),
    });
    main.heard(Event::Answered { number, answer });
    assert_eq!(main.notice.as_deref(), Some(r#"{"cwd":"seven"}"#));
}

/// What a shell wrote, as one item of the stream.
fn output(data: &str) -> Value {
    json!({"type": "output", "data": data})
}

#[test]
fn a_stream_can_be_given_up_while_it_is_heard() {
    let mut runtime = scene("tools");
    let main = runtime.state.main_mut().expect("the main screen");
    let heard = Rc::new(RefCell::new(Vec::new()));
    let (own, sink) = (Rc::new(RefCell::new(0)), Rc::clone(&heard));
    let number = Rc::clone(&own);
    let follow = Follow::always(
        "terminal.attach",
        json!({"threadId": "t1", "terminalId": "term-1"}),
    );
    *own.borrow_mut() = main.follow(follow, move |main, news| {
        sink.borrow_mut().push(news.clone());
        if news == News::Values(vec![output("enough")]) {
            main.unfollow(*number.borrow());
        }
    });
    let number = *own.borrow();
    for news in ["more", "enough", "too much"] {
        let news = News::Values(vec![output(news)]);
        main.heard(Event::Streamed { number, news });
    }
    assert_eq!(heard.borrow().len(), 2);
    let last = actions(&runtime).last();
    assert!(matches!(last, Some(Action::Unfollow { number: one }) if *one == number));
}
