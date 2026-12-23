//! The card of an MCP server the agent needs a sign-in for, and its dialog; against the real server
//! with an MCP server of its own that asks for OAuth.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

use rune::{Env, Key, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server as Wire};
use talia_native::{SIZE, host_with};
use talia_native_client::mcp_sign_in::{COMPLETE, START};
use talia_native_client::thread::Kind;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server, call};

use crate::server::until;
use crate::{FRAME, enter, scene, settle};

pub(crate) fn path(
    runtime: &Runtime<App>,
    what: &str,
    wanted: impl Fn(&rune::ElementInfo) -> bool,
) -> String {
    let found = runtime.elements().into_iter().find(|one| wanted(one));
    found
        .unwrap_or_else(|| panic!("no {what} on the screen"))
        .path
}

pub(crate) fn press(runtime: &mut Runtime<App>, name: &str) {
    let button = path(runtime, name, |element| {
        element.role == "button" && element.accessible_name.as_deref() == Some(name)
    });
    runtime.click(&button);
    settle(runtime);
}

/// Clicks into the field of the dialog and types.
fn paste(runtime: &mut Runtime<App>, text: &str) {
    let field = path(runtime, "field for the address", |element| {
        element.path.contains("/callback") && element.path.ends_with("/input")
    });
    runtime.click(&field);
    for letter in text.chars() {
        runtime.key(Key::Text(letter.to_string()).into());
    }
    settle(runtime);
}

pub(crate) fn on_screen(runtime: &Runtime<App>, words: &str) -> bool {
    format!("{:?}", runtime.elements()).contains(words)
}

pub(crate) fn sent(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let main = runtime.state.main().expect("the main screen");
    let Wire::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let calls = actions.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    calls.collect()
}

pub(crate) fn heard(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let number = sent(runtime, method).last().expect("a request").0;
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(runtime);
}

fn open(runtime: &Runtime<App>) -> bool {
    let main = runtime.state.main().expect("the main screen");
    main.mcp.dialog().is_some()
}

#[test]
fn the_address_goes_into_one_request_and_a_lost_answer_is_no_refusal() {
    let mut runtime = scene("mcp-sign-in-dialog");
    // The host is told before anything is pressed.
    assert!(on_screen(
        &runtime,
        "The sign-in page is on auth.tides.example."
    ));
    let address = "http://127.0.0.1:4/callback?code=hush-4471";
    paste(&mut runtime, address);
    press(&mut runtime, "Finish sign-in");
    let calls = sent(&runtime, COMPLETE);
    assert_eq!(calls.len(), 1, "one request");
    assert_eq!(
        calls[0].1,
        json!({"threadId": "t1", "providerThreadId": "provider-1", "server": "plugin:ops:logs",
            "callbackUrl": address})
    );
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The answer of the server was lost.".to_owned(),
    };
    heard(&mut runtime, COMPLETE, Err(lost));
    assert!(on_screen(&runtime, "The server did not answer. Try again."));
    let notice = runtime.state.main().and_then(|main| main.notice.clone());
    assert_eq!(notice, None);
    // What was typed is still there to send again.
    press(&mut runtime, "Finish sign-in");
    assert_eq!(sent(&runtime, COMPLETE).len(), 2);
    let done = json!({"signedInAt": "2026-07-27T10:00:00.000Z"});
    heard(&mut runtime, COMPLETE, Ok(done));
    assert!(!open(&runtime));
    assert!(on_screen(&runtime, "Signed in to logs"));
}

#[test]
fn a_link_that_is_no_web_page_is_not_offered_and_another_thread_closes_the_dialog() {
    let mut runtime = scene("mcp-sign-in");
    press(&mut runtime, "Sign in");
    let answer = json!({"authorizationUrl": "file:///etc/passwd", "signedInAt": null});
    heard(&mut runtime, START, Ok(answer));
    assert!(on_screen(&runtime, "is not a web address"));
    assert!(!on_screen(&runtime, "Open sign-in page"));
    press(&mut runtime, "Try again");
    assert_eq!(sent(&runtime, START).len(), 2);
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.open_thread("t2");
        }
    });
    assert!(!open(&runtime));
}

/// An MCP server that wants OAuth: it says where to register and hands out a token. Gives its
/// address.
fn provider() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let base = format!("http://{}", listener.local_addr().expect("an address"));
    let known_as = base.clone();
    std::thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            let base = known_as.clone();
            std::thread::spawn(move || answer(socket, &base));
        }
    });
    base
}

fn answer(mut socket: std::net::TcpStream, base: &str) {
    let mut reader = BufReader::new(socket.try_clone().expect("a socket"));
    let mut head = String::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
        if head.is_empty() {
            head = line;
        }
    }
    let _ = reader.read_exact(&mut vec![0; length]);
    let mut words = head.split(' ');
    let (status, body) = match (words.next(), words.next()) {
        (Some("GET"), Some("/.well-known/oauth-authorization-server")) => (
            "200 OK",
            json!({
                "issuer": base,
                "authorization_endpoint": format!("{base}/authorize"),
                "token_endpoint": format!("{base}/token"),
                "registration_endpoint": format!("{base}/register"),
            }),
        ),
        (Some("POST"), Some("/register")) => ("201 Created", json!({"client_id": "c"})),
        (Some("POST"), Some("/token")) => (
            "200 OK",
            json!({"access_token": "t", "expires_in": 3600, "refresh_token": "r"}),
        ),
        _ => ("404 Not Found", json!({})),
    };
    let body = body.to_string();
    let _ = write!(
        socket,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
}

/// A value of the link's query, decoded.
fn query(link: &str, name: &str) -> String {
    let pairs = link.split_once('?').expect("a query").1.split('&');
    let value = pairs
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| *key == name)
        .expect("the parameter")
        .1;
    let mut bytes = value.bytes();
    let mut decoded = Vec::new();
    while let Some(byte) = bytes.next() {
        match byte {
            b'%' => {
                let hex = [bytes.next(), bytes.next()].map(|one| one.expect("hex"));
                let hex = std::str::from_utf8(&hex).expect("hex");
                decoded.push(u8::from_str_radix(hex, 16).expect("hex"));
            }
            byte => decoded.push(byte),
        }
    }
    String::from_utf8(decoded).expect("text")
}

fn link(runtime: &Runtime<App>) -> Option<String> {
    let main = runtime.state.main()?;
    main.mcp.dialog()?.link.clone()
}

#[test]
fn a_real_server_is_signed_in_to_from_the_card() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let logs = format!("{}/mcp", provider());
    let (server, pairing) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let on = json!({"patch": {"mcpGatewayEnabled": true}});
        call(&session, "server.updateSettings", &on).await;
        let pairing = server.new_pairing_url(&session).await;
        (server, pairing)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &pairing);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    runtime.click("message");
    let tool = r#"call t3_mcp_server_update {"name":"logs","server":{"url":"URL"}}"#;
    enter(&mut runtime, &tool.replace("URL", &logs));
    until(&mut runtime, "the card", |runtime| {
        let thread = runtime.state.main().and_then(|main| main.thread());
        let mut items = thread.into_iter().flat_map(|thread| thread.items.iter());
        items.any(|item| matches!(item.kind, Kind::McpSignIn(_)))
            && !runtime.state.main().is_some_and(|main| main.is_running())
    });
    settle(&mut runtime);
    press(&mut runtime, "Sign in");
    until(&mut runtime, "the sign-in page", |runtime| {
        link(runtime).is_some()
    });
    runtime.frame(FRAME);
    let page = link(&runtime).expect("a link");
    let callback = format!(
        "{}?code=the-code&state={}",
        query(&page, "redirect_uri"),
        query(&page, "state")
    );
    paste(&mut runtime, &callback);
    runtime.key(Key::Enter.into());
    until(&mut runtime, "the sign-in", |runtime| {
        !open(runtime) && on_screen(runtime, "Signed in to logs")
    });
    let thread = runtime.state.main().and_then(|main| main.thread());
    let items = thread.map(|thread| format!("{:?}", thread.items.iter().collect::<Vec<_>>()));
    assert!(!items.expect("a thread").contains("the-code"));
    drop(runtime);
    tokio.block_on(server.kill());
}
