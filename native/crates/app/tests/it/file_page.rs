//! An HTML file of the project in its tab, drawn here with the files that lie beside it, which the
//! real server gives: what the page gets and what it does not.

use std::path::PathBuf;
use std::time::Duration;

use rune::{Env, Runtime};
use talia_native::app::App;
use talia_native::app::file_tools::At;
use talia_native::app::html::{Place, Spot};
use talia_native::app::own_page::Shown;
use talia_native::app::right::Surface;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::{FRAME, enter, settle};

/// Each of its bars has the page's width, and a colour only when its file came.
const PAGE: &str = r#"<!doctype html><meta charset="utf-8"><link rel="stylesheet" href="css/a.css">
<style>html{background:#fff} body{margin:0} div,img{display:block;width:100%;height:40px}</style>
<div class="sheet"></div><div class="nested"></div><img src="beside.svg"><div id="script"></div>
<div id="hidden"></div><div id="above"></div><a href="go.html" style="display:block;height:40px"></a>
<script src="beside.js"></script><script src=".hidden.js"></script><script src="../outside.js"></script>
"#;

const RED: [u8; 3] = [255, 0, 0];
const LIME: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const AQUA: [u8; 3] = [0, 255, 255];
const WHITE: [u8; 3] = [255, 255, 255];

fn shown<'a>(runtime: &'a Runtime<App>, path: &str) -> Option<&'a Shown> {
    let main = runtime.state.main()?;
    let Some(At::Page(name)) = main.file_page(path) else {
        return None;
    };
    let spot = Spot {
        pane: main.pane(),
        place: Place::File,
    };
    main.html.own.get(spot, name)
}

/// The colours in the middle of the page, one for every 40 points from the top on.
fn bars(runtime: &Runtime<App>, path: &str) -> Vec<[u8; 3]> {
    let Some(strip) = shown(runtime, path).and_then(|shown| shown.strips.get(&0)) else {
        return Vec::new();
    };
    let (wide, tall) = (strip.size.0 as usize, strip.size.1 as usize);
    let pixels = strip.pixels.rgba();
    let at = |row: usize| (row * wide + wide / 2) * 4;
    let rows = (20..tall).step_by(40);
    rows.map(|row| [pixels[at(row)], pixels[at(row) + 1], pixels[at(row) + 2]])
        .collect()
}

fn show(runtime: &mut Runtime<App>, path: &'static str) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File(path.to_owned()));
    });
    settle(runtime);
}

#[test]
fn a_page_of_the_project_is_drawn_with_the_files_beside_it() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("project");
    let site = folder.join("site");
    std::fs::create_dir_all(site.join("css")).expect("the project's folder");
    let write = |path: &std::path::Path, text: &str| std::fs::write(path, text).expect("a file");
    let paints = |id: &str| format!("document.getElementById('{id}').style.background='#0ff';");
    write(&site.join("index.html"), PAGE);
    write(
        &site.join("css/a.css"),
        "@import 'b.css'; .sheet{background:#f00}",
    );
    write(&site.join("css/b.css"), ".nested{background:#0f0}");
    write(&site.join("beside.js"), &paints("script"));
    write(&site.join(".hidden.js"), &paints("hidden"));
    write(&folder.join("outside.js"), &paints("above"));
    let square = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="40" viewBox="0 0 400 40" preserveAspectRatio="none"><rect width="400" height="40" fill="#00f"/></svg>"##;
    write(&site.join("beside.svg"), square);
    write(&site.join("go.html"), "<!doctype html><p>there</p>");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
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
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    let program = PathBuf::from(env!("CARGO_BIN_EXE_talia-native"));
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_page_program(program, Duration::from_secs(120));

    show(&mut runtime, "site/index.html");
    until(&mut runtime, "the page", |runtime| {
        !bars(runtime, "site/index.html").is_empty()
    });
    // The style sheet and the one it names, the picture, the script; and nothing that is hidden
    // or above the page's folder.
    let wanted = [RED, LIME, BLUE, AQUA, WHITE, WHITE];
    assert_eq!(bars(&runtime, "site/index.html")[..6], wanted);

    // The source closes it: nothing of it is kept.
    runtime.click("view-source");
    until(&mut runtime, "the page closing", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        main.file_page("site/index.html").is_none()
    });
    // What is typed is written before the page is drawn from it.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let edit = main.file_editor_mut("site/index.html").expect("an editor");
        edit.text = "<!doctype html><body style='margin:0;background:#f00'><p>typed</p>".to_owned();
    });
    runtime.click("view-rendered");
    until(&mut runtime, "what was typed", |runtime| {
        bars(runtime, "site/index.html").first() == Some(&RED)
    });
    show(&mut runtime, "site/go.html");
    until(&mut runtime, "the other page", |runtime| {
        !bars(runtime, "site/go.html").is_empty()
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
