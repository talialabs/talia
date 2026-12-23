//! An HTML file of the project in its tab, drawn by the real server's browser: what the page can
//! and cannot reach.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;

use rune::{Env, Runtime};
use talia_native::app::App;
use talia_native::app::file_tools::At;
use talia_native::app::right::Surface;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::{FRAME, enter, settle};

/// Tries what a page of the project must not get, and what it needs, and says it all in its title.
const PROBE: &str = r#"<!doctype html><meta charset="utf-8"><title>wait</title>
<body style="background:#e8702a"><img id="picture" src="beside.svg"><script src="beside.js"></script>
<script>
(async () => {
  const said = [];
  const say = async (name, run) => {
    try { said.push(name + "=" + await run()); } catch { said.push(name + "=threw"); }
  };
  const status = (url, init) => fetch(url, init).then((answer) => answer.status);
  await say("origin", () => window.origin);
  await say("cookie", () => document.cookie);
  await say("storage", () => localStorage.length);
  await say("script", () => window.beside);
  await say("picture", () => new Promise((done) => {
    const picture = document.getElementById("picture");
    const look = () => done(picture.naturalWidth > 0);
    picture.complete ? look() : (picture.onload = picture.onerror = look);
  }));
  await say("beside", () => status("beside.js"));
  await say("above", () => status("../outside.js"));
  await say("encoded", () => status("..%2foutside.js"));
  await say("hidden", () => status(".hidden.js"));
  await say("linked", () => status("linked.js"));
  await say("far", () => status("far.js"));
  await say("disk", () => status("file:///etc/hostname"));
  await say("session", () => fetch("/api/auth/session").then((a) => a.json()).then((a) => a.authenticated));
  await say("token", () => status("/api/auth/pairing-token", { method: "POST" }));
  await say("ticket", () => status("/api/auth/websocket-ticket", { method: "POST" }));
  await say("revoke", () => status("/api/auth/clients/revoke-others", { method: "POST" }));
  await say("socket", () => new Promise((done) => {
    const socket = new WebSocket(location.origin.replace("http", "ws") + "/ws");
    socket.onopen = () => done("open");
    socket.onerror = () => done("refused");
  }));
  document.title = said.join(" ");
})();
</script>
"#;

/// A server of another program on the machine: it gives a cookie at `/set` and says in its title
/// which cookie came with a request.
fn cookies() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("an address").port();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(mut socket) = socket else { continue };
            std::thread::spawn(move || {
                let mut request = [0; 4096];
                let read = socket.read(&mut request).unwrap_or_default();
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let cookie = request
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("cookie").then(|| value.trim())
                    })
                    .unwrap_or("none");
                let given = if request.starts_with("GET /set") {
                    "Set-Cookie: mine=1; Path=/\r\n"
                } else {
                    ""
                };
                let page = format!("<!doctype html><title>cookie:{cookie}</title>");
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n{given}\
                     Cache-Control: no-store\r\nConnection: close\r\n\r\n{page}",
                    page.len()
                );
            });
        }
    });
    port
}

/// The tab that draws the file.
fn drawing(runtime: &Runtime<App>, path: &str) -> Option<String> {
    match runtime.state.main()?.file_page(path)? {
        At::Tab(tab) => Some(tab.clone()),
        At::Opening | At::Failed(_) => None,
    }
}

/// The title of the page that draws the file.
fn title(runtime: &Runtime<App>, path: &str) -> Option<String> {
    let tab = drawing(runtime, path)?;
    let tab = runtime.state.main()?.browser_tab(&tab)?;
    Some(tab.title.clone())
}

fn show(runtime: &mut Runtime<App>, path: &'static str) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File(path.to_owned()));
    });
    settle(runtime);
}

#[test]
fn a_page_of_the_project_is_drawn_and_reaches_nothing_of_the_app() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    // Without a browser here the server would download one.
    if !home.browser() {
        eprintln!("no chrome-headless-shell here: skipped");
        return;
    }
    let other = cookies();
    let folder = home.path().join("project");
    let site = folder.join("site");
    std::fs::create_dir_all(&site).expect("the project's folder");
    let write = |path: &std::path::Path, text: &str| std::fs::write(path, text).expect("a file");
    write(&site.join("index.html"), PROBE);
    write(&site.join("beside.js"), "window.beside = \"yes\";\n");
    write(&site.join(".hidden.js"), "window.hidden_one = 1;\n");
    let square = r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"/>"#;
    write(&site.join("beside.svg"), square);
    write(&folder.join("outside.js"), "window.outside = 1;\n");
    write(&home.path().join("far.js"), "window.far = 1;\n");
    std::os::unix::fs::symlink(folder.join("outside.js"), site.join("linked.js")).expect("a link");
    std::os::unix::fs::symlink(home.path().join("far.js"), site.join("far.js")).expect("a link");
    write(
        &site.join("go.html"),
        &format!(
            "<!doctype html><script>location.replace(\"http://127.0.0.1:{other}/who\")</script>"
        ),
    );
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let kept = Store::in_home(&home.path().join("home"));
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.browser_supported())
    });

    // A browser tab of the person's gets a cookie from the other program.
    let set = format!("http://127.0.0.1:{other}/set");
    runtime.update(move |app, _| {
        app.main_mut()
            .expect("the main screen")
            .new_browser_tab(Some(set));
    });
    until(&mut runtime, "the cookie", |runtime| {
        let elements = runtime.elements();
        { elements.iter() }.any(|one| one.accessible_name.as_deref() == Some("cookie:none"))
    });
    // Another of the person's tabs sends it back.
    let who = format!("http://127.0.0.1:{other}/who");
    runtime.update(move |app, _| {
        app.main_mut()
            .expect("the main screen")
            .new_browser_tab(Some(who));
    });
    until(&mut runtime, "the cookie coming back", |runtime| {
        let elements = runtime.elements();
        { elements.iter() }.any(|one| one.accessible_name.as_deref() == Some("cookie:mine=1"))
    });

    show(&mut runtime, "site/index.html");
    until(&mut runtime, "what the page found", |runtime| {
        title(runtime, "site/index.html").is_some_and(|title| title.starts_with("origin="))
    });
    let found = title(&runtime, "site/index.html").expect("a title");
    let of = |name: &str| {
        let start = format!("{name}=");
        { found.split(' ') }
            .find_map(|one| one.strip_prefix(&start))
            .unwrap_or_else(|| panic!("nothing of {name}: {found}"))
    };
    // What a page needs: the files beside it.
    assert_eq!(of("script"), "yes", "{found}");
    assert_eq!(of("picture"), "true", "{found}");
    assert_eq!(of("beside"), "200", "{found}");
    // No origin of its own, so no cookies and no storage.
    assert_eq!(of("origin"), "null", "{found}");
    assert_eq!(of("cookie"), "threw", "{found}");
    assert_eq!(of("storage"), "threw", "{found}");
    // Nothing outside its folder, hidden in it, or linked to from it.
    for name in ["above", "encoded", "hidden", "linked", "far", "disk"] {
        assert_ne!(of(name), "200", "{name}: {found}");
    }
    // The server answers it, and knows it for nobody.
    assert_eq!(of("session"), "false", "{found}");
    for name in ["token", "ticket", "revoke"] {
        assert_eq!(of(name), "401", "{name}: {found}");
    }
    assert_eq!(of("socket"), "refused", "{found}");
    let first = drawing(&runtime, "site/index.html").expect("the tab");
    // It is no tab of the panel, and it is written down so that a later run can close it.
    assert!(runtime.find(&format!("tab:browser:{first}")).is_none());
    assert!(kept.page_tabs().iter().any(|one| one.tab == first));

    // The source closes it.
    runtime.click("view-source");
    until(&mut runtime, "the page closing", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        main.browser_tab(&first).is_none() && main.file_page("site/index.html").is_none()
    });
    until(&mut runtime, "it being forgotten", |_| {
        !kept.page_tabs().iter().any(|one| one.tab == first)
    });
    // What is typed is written before the page is drawn from it.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let edit = main.file_editor_mut("site/index.html").expect("an editor");
        edit.text = "<!doctype html><title>typed here</title>".to_owned();
    });
    runtime.click("view-rendered");
    until(&mut runtime, "what was typed", |runtime| {
        title(runtime, "site/index.html").as_deref() == Some("typed here")
    });

    // A page that leaves for the other program's server takes no cookie there.
    show(&mut runtime, "site/go.html");
    until(&mut runtime, "the other server", |runtime| {
        title(runtime, "site/go.html").is_some_and(|title| title.starts_with("cookie:"))
    });
    assert_eq!(
        title(&runtime, "site/go.html").as_deref(),
        Some("cookie:none")
    );
    // Another tab of the panel closes it.
    let second = drawing(&runtime, "site/go.html").expect("the tab");
    show(&mut runtime, "site/beside.js");
    until(&mut runtime, "the page closing", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        main.browser_tab(&second).is_none()
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
