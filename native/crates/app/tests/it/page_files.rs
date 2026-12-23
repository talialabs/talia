//! A page of the real server's browser asks for files, and gets the ones chosen here.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;

use rune::{Env, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server as Talia};

use crate::server::{now, until};
use crate::{FRAME, beside, enter, settle};

/// One input over the whole page; its title says what it was given.
const PAGE: &str = "<!doctype html><title>Wants files</title><body style=\"margin:0\">\
<input type=file multiple accept=\".txt\" style=\"width:100vw;height:100vh;font-size:40px\">\
<script>const input = document.querySelector('input');\
input.addEventListener('change', async () => {\
const read = [...input.files].map(async (file) => file.name + '=' + await file.text());\
document.title = 'got ' + (await Promise.all(read)).join(',');\
});</script>";

fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("an address").port();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(mut socket) = socket else { continue };
            std::thread::spawn(move || {
                let mut request = [0; 4096];
                let _ = socket.read(&mut request);
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{PAGE}",
                    PAGE.len()
                );
            });
        }
    });
    port
}

fn named(runtime: &Runtime<App>, name: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|element| element.accessible_name.as_deref() == Some(name))
}

#[test]
fn a_real_page_that_asks_for_files_gets_the_chosen_ones() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    // Without a browser here the server would download one.
    if !home.browser() {
        eprintln!("no chrome-headless-shell here: skipped");
        return;
    }
    let port = serve();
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
    until(&mut runtime, "the page", |runtime| {
        let main = runtime.state.main();
        let seen = main.is_some_and(|main| {
            main.page
                .live
                .as_ref()
                .is_some_and(|live| live.size.is_some())
        });
        seen && named(runtime, "Wants files")
    });

    let folder = home.path().join("chosen");
    std::fs::create_dir_all(&folder).expect("a folder");
    let chosen = [("a.txt", "one"), ("b.txt", "two")].map(|(name, words)| {
        std::fs::write(folder.join(name), words).expect("a file");
        folder.join(name)
    });
    runtime.click("browser-page");
    until(&mut runtime, "the page's question", |runtime| {
        runtime.find("browser-files:choose").is_some()
    });
    runtime.click("browser-files:choose");
    runtime
        .resolve_file_dialog_files(Some(chosen.to_vec()))
        .expect("a dialog");
    until(&mut runtime, "the page to have both", |runtime| {
        named(runtime, "got a.txt=one,b.txt=two")
    });
    assert!(runtime.find("browser-files").is_none());

    // Asked again, and answered with none.
    runtime.click("browser-page");
    until(&mut runtime, "the second question", |runtime| {
        runtime.find("browser-files:cancel").is_some()
    });
    runtime.click("browser-files:cancel");
    until(&mut runtime, "the question to go", |runtime| {
        runtime.find("browser-files").is_none()
    });
    // A folder dropped on the question is no file, and says so.
    runtime.click("browser-page");
    until(&mut runtime, "the third question", |runtime| {
        runtime.find("browser-files").is_some()
    });
    let over = runtime.find("browser-files");
    runtime.drag_files(vec![folder.clone()], over);
    settle(&mut runtime);
    runtime.drop_files(vec![folder], over);
    until(&mut runtime, "why nothing was sent", |runtime| {
        let elements = runtime.elements();
        let why = "Could not send the files to the page. chosen is no file.";
        { elements.iter() }.any(|one| {
            let name = one.accessible_name.as_deref();
            name.is_some_and(|name| name.contains(why))
        })
    });
    assert!(runtime.find("browser-files").is_some(), "still asked");
    drop(runtime);
    tokio.block_on(server.kill());
}
