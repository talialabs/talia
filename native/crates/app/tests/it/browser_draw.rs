//! Drawing on a page of the preview browser and sending it with the message.

use rune::{Env, Runtime};
use talia_native::app::{App, Main, Server};
use talia_native::{SIZE, host_with};
use talia_native_client::{Action, Store};
use talia_native_testing::{Home, Server as Talia};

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

#[test]
fn a_drawing_goes_into_the_message_with_its_picture() {
    let mut runtime = scene("browser-draw");
    settle(&mut runtime);
    assert!(runtime.find("browser-draw-room").is_some());
    let marks = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.page_drawing("tab-1").map(|sheet| sheet.marks.len())
    };
    assert_eq!(marks(&runtime), Some(2));
    runtime.click("draw-undo");
    settle(&mut runtime);
    assert_eq!(marks(&runtime), Some(1));

    runtime.click("draw-add");
    settle(&mut runtime);
    // The page is back, and the field holds the chip and the picture.
    assert!(runtime.find("browser-draw-room").is_none());
    assert!(runtime.find("browser-page").is_some());
    let main = runtime.state.main().expect("the main screen");
    let words = beside::talk(&runtime, Main::draft_words);
    assert!(
        words
            .contains("[Make this button the blue of the bar](t3-context://v1/preview-annotation/"),
        "{words}"
    );
    assert_eq!(main.pictures().len(), 1);
    let name = main.pictures()[0].name.clone();
    assert!(name.starts_with("preview-annotation-annotation-"), "{name}");

    runtime.click("message");
    settle(&mut runtime);
    runtime.update(|app, tx| app.main_mut().expect("the main screen").send(tx));
    settle(&mut runtime);
    let message = sent(&runtime).expect("a message");
    let records = message.context.expect("a context")["records"].clone();
    assert_eq!(records[0]["kind"], "preview-annotation");
    assert_eq!(records[0]["targetSummary"], "1 marked region");
    assert_eq!(records[0]["pageUrl"], "http://localhost:5173/");
    assert_eq!(message.pictures.len(), 1);
}

#[test]
fn a_drawing_stays_with_its_tab_until_it_is_thrown_away() {
    let mut runtime = scene("browser-draw");
    settle(&mut runtime);
    runtime.key(rune::Key::Escape.into());
    runtime.click("browser-draw-room");
    runtime.key(rune::Key::Escape.into());
    settle(&mut runtime);
    // Escape does not throw away what has marks on it.
    assert!(runtime.find("browser-draw-room").is_some());
    runtime.click("draw-cancel");
    settle(&mut runtime);
    assert!(runtime.find("browser-draw-room").is_none());
    runtime.click("browser-draw");
    settle(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    assert!(
        main.page_drawing("tab-1")
            .is_some_and(|sheet| !sheet.filled())
    );
    runtime.key(rune::Key::Escape.into());
    settle(&mut runtime);
    assert!(runtime.find("browser-draw-room").is_none());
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
    until(&mut runtime, "the page's picture", |runtime| {
        runtime.find("browser-draw").is_some()
    });
    runtime.click("browser-draw");
    until(&mut runtime, "the page to draw on", |runtime| {
        runtime.find("browser-draw-room").is_some()
    });
    let tab = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.page.live.as_ref().expect("a socket").tab.clone()
    };
    let tab = tab(&runtime);
    runtime.click("browser-draw-room");
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.send_drawing(&tab, tx);
    });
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
