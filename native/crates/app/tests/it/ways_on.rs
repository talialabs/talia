//! What went wrong in a thread has a way on: a sign-in, the reason of a failure, a subagent that
//! has ended or is gone.

use rune::{Runtime, clipboard};
use serde_json::json;
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native_client::attached::{File, Source};
use talia_native_client::thread::GONE;
use talia_native_client::usage::SESSION;
use talia_native_client::{Action, Event, News, Refusal};

use crate::mcp_sign_in::{heard, on_screen, press, sent};
use crate::window::{actions, main_of};
use crate::{scene, settle};

const SETTINGS: &str = "server.updateSettings";

/// The session turns out to be one that may do these things.
fn may(runtime: &mut Runtime<App>, scopes: &[&str]) {
    let number = { actions(runtime).iter().rev() }.find_map(|action| match action {
        Action::Fetch {
            number,
            source: Source::Own(path),
            ..
        } if path == SESSION => Some(*number),
        _ => None,
    });
    let session = json!({"authenticated": true, "scopes": scopes});
    let file = File {
        bytes: session.to_string().into_bytes().into(),
        decoded: None,
    };
    let event = Event::Fetched {
        number: number.expect("the session is asked for"),
        file: Ok(file),
    };
    runtime.update(move |app, _| app.main_mut().expect("the screen").heard(event));
    settle(runtime);
}

#[test]
fn a_servers_warning_signs_in_and_is_turned_off() {
    let mut runtime = scene("ways-on");
    press(&mut runtime, "Sign in to tides");
    let calls = sent(&runtime, talia_native_client::mcp_sign_in::START);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        json!({"threadId": "t1", "providerThreadId": "provider-1", "server": "tides"})
    );

    // Only a session that may change the settings can turn it off.
    let mut runtime = scene("ways-on");
    assert!(runtime.find("mcp-quiet").is_none());
    may(&mut runtime, &["orchestration:operate", "settings:write"]);
    press(&mut runtime, "Turn off tides for agents in talia");
    let calls = sent(&runtime, SETTINGS);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        json!({"patch": {"setAgentMcpServerOff": {"name": "tides", "off": true}}})
    );
    heard(
        &mut runtime,
        SETTINGS,
        Ok(json!({"disabledAgentMcpServers": ["tides"], "dismissedMcpSignIns": []})),
    );
    assert!(on_screen(&runtime, "Turned off"));
    assert!(runtime.find("mcp-begin").is_none());
}

#[test]
fn a_providers_raw_error_is_a_sentence_and_all_of_it_on_request() {
    let mut runtime = scene("ways-on");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    assert!(on_screen(&runtime, "The lamp room is overloaded."));
    assert!(!on_screen(&runtime, "req_made_up"));
    press(&mut runtime, "Show details");
    assert!(on_screen(&runtime, "req_made_up"));
    press(&mut runtime, "Hide details");
    assert!(!on_screen(&runtime, "req_made_up"));
    press(&mut runtime, "Copy error");
    let copied = board.text().expect("something copied");
    assert!(copied.starts_with("API Error: 529 {"), "{:?}", *copied);
    assert!(on_screen(&runtime, "Copied"));
}

#[test]
fn a_fetch_that_failed_opens_to_the_reason() {
    let mut runtime = scene("ways-on");
    let reason = "Request failed with status code 503";
    assert!(!on_screen(&runtime, reason));
    let row = { runtime.elements().into_iter() }
        .find(|one| one.path.contains("page") && one.role == "button")
        .expect("the row of the fetch");
    runtime.click(&row.path);
    settle(&mut runtime);
    assert!(on_screen(&runtime, reason));
}

/// The server's answer to the request for the thread `thread:subagent:t9`.
fn refused(runtime: &mut Runtime<App>, text: &str) {
    let number = { actions(runtime).iter().rev() }.find_map(|action| match action {
        Action::Follow { number, follow } if follow.payload["threadId"] == "thread:subagent:t9" => {
            Some(*number)
        }
        _ => None,
    });
    let refusal = Refusal {
        tag: "OrchestrationV2GetThreadProjectionError".to_owned(),
        text: text.to_owned(),
    };
    let news = News::Ended(Some(refusal));
    let number = number.expect("the subagent's thread is asked for");
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the screen");
        main.heard(Event::Streamed { number, news });
    });
    settle(runtime);
}

#[test]
fn a_finished_subagents_row_has_its_first_words_and_one_that_is_gone_opens_beside() {
    let mut runtime = scene("ways-on");
    for words in ["Read the tide log", "High water is at 22:14.", "Finished"] {
        assert!(on_screen(&runtime, words), "no {words:?}");
    }
    press(&mut runtime, "Open Read the tide log");
    // The thread that is read stays, and the subagent is a tab beside it.
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    let side = Surface::Side("thread:subagent:t9".to_owned());
    let shown = main_of(&runtime).surface().cloned();
    assert_eq!(shown, Some(side));
    refused(&mut runtime, GONE);
    assert!(on_screen(&runtime, GONE));
    assert!(runtime.find("side-writing").is_none(), "nobody to write to");
}
