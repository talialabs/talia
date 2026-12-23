//! Drawing on a page of the preview browser and sending it with the message: boxes and lines of
//! an annotation, which need neither the page to be the person's nor a server that picks.

use rune::{Env, Runtime};
use serde_json::json;
use talia_native::app::browser_mark::MarkTool;
use talia_native::app::{App, Main, Server};
use talia_native::{SIZE, host_with};
use talia_native_client::{Action, Store};
use talia_native_testing::{Home, Server as Talia};

use crate::browser_pick::{drag, press, say, start};
use crate::server::{now, until};
use crate::{FRAME, beside, enter, scene, settle};

fn sent(runtime: &Runtime<App>) -> Option<talia_native_client::send::Outgoing> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    actions.iter().rev().find_map(|action| match action {
        Action::Send { message, .. } => Some(message.clone()),
        _ => None,
    })
}

fn main(runtime: &Runtime<App>) -> &Main {
    runtime.state.main().expect("the main screen")
}

/// The agent holds the page.
fn agent_takes(runtime: &mut Runtime<App>) {
    say(
        runtime,
        json!({"type": "control", "controller": "agent", "canOperate": true}),
    );
}

#[test]
fn a_page_the_agent_moves_is_drawn_on_and_goes_with_the_message() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    agent_takes(&mut runtime);
    press(&mut runtime, "browser-pick");
    // Nothing is asked of the server: the elements are not the person's to select.
    assert_eq!(main(&runtime).mark_tool(), Some(MarkTool::Draw));
    assert!(runtime.find("browser-mark-tool:Select").is_none());
    assert!(runtime.find("browser-mark-why").is_some());
    drag(&mut runtime, (0.2, 0.3), (0.4, 0.35));
    press(&mut runtime, "browser-mark-tool:Region");
    drag(&mut runtime, (0.3, 0.5), (0.6, 0.6));
    assert_eq!(main(&runtime).marked(), 2);
    // The eraser takes the box without asking the page.
    press(&mut runtime, "browser-mark-tool:Erase");
    drag(&mut runtime, (0.45, 0.55), (0.45, 0.55));
    assert_eq!(main(&runtime).marked(), 1);

    press(&mut runtime, "browser-mark-add");
    assert!(!main(&runtime).picking_element());
    let words = beside::talk(&runtime, Main::draft_words);
    assert!(
        words.contains("(t3-context://v1/preview-annotation/"),
        "{words}"
    );
    assert_eq!(main(&runtime).pictures().len(), 1);
    let name = main(&runtime).pictures()[0].name.clone();
    assert!(name.starts_with("preview-annotation-annotation-"), "{name}");

    runtime.click("message");
    settle(&mut runtime);
    runtime.update(|app, tx| app.main_mut().expect("the main screen").send(tx));
    settle(&mut runtime);
    let message = sent(&runtime).expect("a message");
    let records = message.context.expect("a context")["records"].clone();
    assert_eq!(records[0]["kind"], "preview-annotation");
    assert_eq!(records[0]["targetSummary"], "1 drawing");
    assert_eq!(records[0]["strokeCount"], 1);
    assert_eq!(records[0]["pageUrl"], "http://localhost:5173/");
    assert_eq!(message.pictures.len(), 1);
}

#[test]
fn the_comment_stays_where_the_marking_is_lost() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    start(&mut runtime);
    press(&mut runtime, "browser-mark-tool:Draw");
    drag(&mut runtime, (0.2, 0.3), (0.4, 0.35));
    // The comment has the keyboard as soon as something is marked.
    for letter in "Higher".chars() {
        runtime.key(rune::KeyEvent::from(rune::Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    let comment = |runtime: &Runtime<App>| {
        let main = main(runtime);
        let thread = main.thread_id()?.to_owned();
        let comment = main.mark_comment(&thread, "tab-1")?;
        Some(comment.text.to_string())
    };
    assert_eq!(comment(&runtime).as_deref(), Some("Higher"));

    agent_takes(&mut runtime);
    assert!(!main(&runtime).picking_element());
    let said = main(&runtime).notice.as_ref().map(|one| format!("{one:?}"));
    assert!(
        said.as_ref()
            .is_some_and(|said| said.contains("your comment is kept")),
        "{said:?}"
    );
    assert_eq!(comment(&runtime).as_deref(), Some("Higher"));
}

/// A real page of the server's browser is drawn on and the server takes the message.
#[test]
fn a_drawing_on_a_real_page_is_taken_by_the_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    // Without a browser here the server would download one.
    if !home.browser() {
        eprintln!("no chrome-headless-shell here: skipped");
        return;
    }
    let port = crate::browser::small_page();
    let (server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "a server with a browser", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.browser_supported())
    });
    settle(&mut runtime);
    beside::new_tab(&mut runtime);
    runtime.click("open:b");
    until(&mut runtime, "a new tab", |runtime| {
        runtime.find("browser-address").is_some()
    });
    runtime.click("browser-address");
    enter(&mut runtime, &format!("localhost:{port}"));
    until(&mut runtime, "the page and its button", |runtime| {
        runtime.find("browser-pick").is_some()
    });
    runtime.click("browser-pick");
    until(&mut runtime, "the tools", |runtime| {
        runtime.find("browser-mark-tool:Draw").is_some()
    });
    runtime.click("browser-mark-tool:Draw");
    drag(&mut runtime, (0.2, 0.3), (0.5, 0.4));
    runtime.click("browser-mark-send");
    until(&mut runtime, "the message in the thread", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        assert_eq!(main.notice, None);
        main.draft_words().is_empty()
            && main.pictures().is_empty()
            && !main.sent_pictures().is_empty()
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
