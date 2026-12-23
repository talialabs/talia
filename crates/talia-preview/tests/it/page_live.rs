//! `GET /api/talia/page-live`: a shown page run for somebody who looks at it, what they are told
//! of it, and what it is kept from.

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

use crate::render::{drawing, until};
use crate::support::{PATIENCE, Server, installed_browser};

const ID: &str = "t-0f8fad5b-d9cb-469f-a165-70867728950e-html";

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(server: &Server, ticket: &str) -> anyhow::Result<Socket> {
    let address = format!(
        "ws://{}/api/talia/page-live?thread=t&page={ID}&width=400&height=300&scale=1&appearance=dark&wsTicket={ticket}",
        server.address
    );
    Ok(tokio_tungstenite::connect_async(address).await?.0)
}

fn keep(server: &Server, html: &str) -> anyhow::Result<()> {
    let folder = server.home.path().join("userdata/attachments");
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join(format!("{ID}.html")), html)?;
    Ok(())
}

/// What the socket says next, with every picture answered.
async fn next(socket: &mut Socket) -> anyhow::Result<Message> {
    let message = tokio::time::timeout(PATIENCE, socket.next())
        .await?
        .ok_or_else(|| anyhow::anyhow!("the socket ended"))??;
    if message.is_binary() {
        socket.send(Message::text(r#"{"type":"ack"}"#)).await?;
    }
    Ok(message)
}

/// The next message of a `type`.
async fn said(socket: &mut Socket, kind: &str) -> anyhow::Result<Value> {
    loop {
        if let Message::Text(text) = next(socket).await? {
            let value: Value = serde_json::from_str(&text)?;
            if value["type"] == kind {
                return Ok(value);
            }
        }
    }
}

async fn click(socket: &mut Socket, x: u32, y: u32) -> anyhow::Result<()> {
    for (action, buttons) in [("move", 0), ("down", 1), ("up", 0)] {
        let button = if action == "move" { "none" } else { "left" };
        let message = json!({"type": "mouse", "action": action, "button": button,
            "buttons": buttons, "clickCount": 1, "x": x, "y": y, "modifiers": 0});
        socket.send(Message::text(message.to_string())).await?;
    }
    Ok(())
}

#[tokio::test]
async fn only_who_may_read_runs_only_a_page_the_thread_has() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    assert!(connect(&server, "nobody").await.is_err());
    assert!(connect(&server, "stranger").await.is_err());
    // Nothing is stored: told that it is gone.
    let mut socket = connect(&server, "reader").await?;
    let closed = next(&mut socket).await?;
    let code = match closed {
        Message::Close(frame) => frame.map(|frame| u16::from(frame.code)),
        other => anyhow::bail!("{other:?}"),
    };
    assert_eq!(code, Some(4404));
    keep(&server, "<!doctype html>x")?;
    let mut socket = connect(&server, "reader").await?;
    let why = said(&mut socket, "unavailable").await?;
    assert!(
        why["message"]
            .as_str()
            .unwrap_or_default()
            .contains("no browser")
    );
    assert!(!server.home.path().join("userdata/tools").exists());
    server.stop().await
}

/// A page that says by the address of its links what became of what it tried. Every link is 40
/// pixels tall, one under another.
fn trying(local: &str) -> String {
    format!(
        r#"<!doctype html><style>html,body{{margin:0}}a,div,button{{display:block;height:40px;width:400px}}</style>
<a id="out" href="https://example.org/outside">out</a>
<a id="script" href="javascript:void 0">tries</a>
<button id="go">go</button>
<a id="told" href="https://example.org/">told</a>
<a id="menu" href="file:///etc/passwd">file</a>
<script>
const tell = (words) => document.getElementById('told').href = 'https://example.org/?' + words;
document.getElementById('go').onclick = async () => {{
  const results = [];
  results.push('alert=' + String(alert('x')));
  results.push('confirm=' + confirm('x'));
  results.push('opened=' + String(window.open('https://example.org/')));
  results.push('tell=' + typeof window.taliaLive);
  try {{ localStorage.setItem('a', 'b'); results.push('storage=yes'); }} catch {{ results.push('storage=no'); }}
  try {{ await fetch('{local}', {{mode: 'no-cors'}}); results.push('local=reached'); }} catch {{ results.push('local=refused'); }}
  try {{ await fetch('file:///etc/passwd'); results.push('file=read'); }} catch {{ results.push('file=refused'); }}
  document.getElementById('out').click();
  location.href = 'https://example.org/away';
  setTimeout(() => tell(results.join('&') + '&still=here'), 500);
}};
</script>"#
    )
}

#[tokio::test]
async fn a_page_runs_and_reaches_nothing_it_may_not() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let local = format!("http://{}/", listener.local_addr()?);
    keep(&server, &trying(&local))?;
    let mut socket = connect(&server, "reader").await?;
    let shown = said(&mut socket, "viewport").await?;
    assert_eq!(
        (&shown["width"], &shown["height"]),
        (&json!(400), &json!(300))
    );
    // A picture comes, a JPEG.
    loop {
        if let Message::Binary(data) = next(&mut socket).await? {
            assert!(data.starts_with(&[0xff, 0xd8]));
            break;
        }
    }
    // A person's press on a link to the web is told, and nothing else of the page is.
    click(&mut socket, 100, 20).await?;
    let link = said(&mut socket, "link").await?;
    assert_eq!(link["url"], "https://example.org/outside");
    // A press on a link that is not to the web says nothing; the button's script tries it all,
    // its own click on the first link too, and then the last link says what it found.
    click(&mut socket, 100, 60).await?;
    click(&mut socket, 100, 100).await?;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    click(&mut socket, 100, 140).await?;
    let told = said(&mut socket, "link").await?;
    let url = told["url"].as_str().unwrap_or_default();
    for wanted in [
        "alert=undefined",
        "confirm=false",
        "opened=null",
        "tell=undefined",
        "storage=no",
        "local=refused",
        "file=refused",
        "still=here",
    ] {
        assert!(url.contains(wanted), "{wanted}: {url}");
    }
    let reached = tokio::time::timeout(std::time::Duration::ZERO, listener.accept()).await;
    assert!(reached.is_err(), "the page reached this machine");
    // It ends with its viewer.
    drop(socket);
    until("the browser to go", || drawing().is_empty()).await?;
    server.stop().await
}

#[tokio::test]
async fn only_so_many_pages_run_at_once_and_a_stuck_one_is_closed() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    keep(
        &server,
        "<!doctype html><button style='width:400px;height:300px' onclick='for(;;){}'>x</button>",
    )?;
    let mut held = Vec::new();
    for _ in 0..3 {
        let mut socket = connect(&server, "reader").await?;
        said(&mut socket, "viewport").await?;
        held.push(socket);
    }
    let mut fourth = connect(&server, "reader").await?;
    let why = said(&mut fourth, "unavailable").await?;
    assert!(why["message"].as_str().unwrap_or_default().contains("busy"));
    let mut stuck = held.remove(0);
    click(&mut stuck, 100, 100).await?;
    let why = said(&mut stuck, "unavailable").await?;
    assert!(
        why["message"]
            .as_str()
            .unwrap_or_default()
            .contains("stopped answering"),
        "{why}"
    );
    drop(held);
    until("the browsers to go", || drawing().is_empty()).await?;
    server.stop().await
}

/// An app that posts to its parent what it was told, and by whom.
const APP: &str = r#"<!doctype html><meta charset="utf-8"><body>app<script>
const post = (kind, more) => window.parent.postMessage({ kind, ...more }, '*');
window.addEventListener('message', (event) => {
  if (event.data === 'flood') { for (let i = 0; i < 700; i++) post('again'); return; }
  post('heard', { data: event.data, fromParent: event.source === window.parent });
});
window.addEventListener('resize', () => post('size', { width: innerWidth, height: innerHeight }));
window.taliaApp('forged{"kind":"forged"}');
post('hello', { framed: window.parent !== window, cookie: document.cookie });
</script>"#;

#[tokio::test]
async fn an_apps_messages_go_to_the_viewer_and_back() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    keep(&server, APP)?;
    let address = format!(
        "ws://{}/api/talia/page-live?thread=t&page={ID}&width=400&height=300&scale=1&appearance=dark&app=1&wsTicket=reader",
        server.address
    );
    let mut socket = tokio_tungstenite::connect_async(address).await?.0;
    let hello = said(&mut socket, "app").await?;
    // The forged one, which has no secret, was not passed on.
    assert_eq!(
        hello["data"],
        json!({ "kind": "hello", "framed": true, "cookie": "" })
    );
    // Whatever stands in the message is data, not script.
    let data = json!({ "text": "'\"`</script>${x}\u{2028}\\", "n": [1, null] });
    let message = json!({ "type": "app", "data": data });
    socket.send(Message::text(message.to_string())).await?;
    let heard = said(&mut socket, "app").await?;
    assert_eq!(
        heard["data"],
        json!({ "kind": "heard", "data": data, "fromParent": true })
    );
    let size = json!({ "type": "size", "width": 500, "height": 200 });
    socket.send(Message::text(size.to_string())).await?;
    let sized = said(&mut socket, "app").await?;
    assert_eq!(
        sized["data"],
        json!({ "kind": "size", "width": 500, "height": 200 })
    );
    let flood = json!({ "type": "app", "data": "flood" });
    socket.send(Message::text(flood.to_string())).await?;
    let why = said(&mut socket, "unavailable").await?;
    assert_eq!(why["message"], "The app sends too much.");
    server.stop().await
}

#[tokio::test]
async fn an_app_that_leaves_its_page_is_stopped() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    for leaving in [
        "location.reload()",
        "location.href = 'https://example.org/'",
    ] {
        keep(
            &server,
            &format!("<!doctype html><script>setTimeout(() => {{ {leaving} }}, 300);</script>x"),
        )?;
        let address = format!(
            "ws://{}/api/talia/page-live?thread=t&page={ID}&width=400&height=300&scale=1&appearance=dark&app=1&wsTicket=reader",
            server.address
        );
        let mut socket = tokio_tungstenite::connect_async(address).await?.0;
        let why = said(&mut socket, "unavailable").await?;
        assert_eq!(why["message"], "The app left its page and was stopped.");
    }
    server.stop().await
}

/// Whether a new viewer gets the page, not "busy".
async fn served(server: &Server) -> anyhow::Result<Option<Socket>> {
    let mut socket = connect(server, "reader").await?;
    loop {
        if let Message::Text(text) = next(&mut socket).await? {
            let value: Value = serde_json::from_str(&text)?;
            match value["type"].as_str() {
                Some("viewport") => return Ok(Some(socket)),
                Some("unavailable") => return Ok(None),
                _ => {}
            }
        }
    }
}

/// Three viewers of a page that hangs, who leave: their places and browsers come back.
async fn hangs_and_is_left(hanging: &str) -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    keep(&server, hanging)?;
    let mut held = Vec::new();
    for _ in 0..3 {
        held.push(connect(&server, "reader").await?);
    }
    let mut fourth = connect(&server, "reader").await?;
    said(&mut fourth, "unavailable").await?;
    drop(held);
    keep(&server, "<!doctype html>x")?;
    tokio::time::timeout(PATIENCE, async {
        loop {
            if served(&server).await?.is_some() {
                return anyhow::Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await??;
    until("the browsers to go", || drawing().is_empty()).await?;
    server.stop().await
}

#[tokio::test]
async fn a_page_that_hangs_while_it_is_opened_frees_its_place_when_the_viewer_leaves()
-> anyhow::Result<()> {
    // The server asks a page for its height, and this one never says it.
    hangs_and_is_left(
        "<!doctype html><script>Object.defineProperty(Element.prototype, 'scrollHeight', \
         { get() { for (;;) {} } });</script>x",
    )
    .await
}

#[tokio::test]
async fn a_page_that_hangs_after_its_first_frame_frees_its_place_when_the_viewer_leaves()
-> anyhow::Result<()> {
    hangs_and_is_left(
        "<!doctype html><script>requestAnimationFrame(() => setTimeout(() => \
         { for (;;) {} }));</script>x",
    )
    .await
}

/// A page that makes clicks of its own, also through a label of a control inside a link.
const FORGING: &str = r#"<!doctype html><style>html,body{margin:0}button,a{display:block;width:400px;height:100px}</style>
<button id="go">go</button>
<label id="label" for="box">t</label>
<a href="https://example.org/forged"><input type="checkbox" id="box"></a>
<div style="height:2000px"></div>
<script>
const label = document.getElementById('label');
label.click();
document.getElementById('go').onclick = () => { label.click(); label.click(); };
</script>"#;

#[tokio::test]
async fn a_click_the_page_makes_itself_opens_nothing() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    keep(&server, FORGING)?;
    let mut socket = connect(&server, "reader").await?;
    said(&mut socket, "viewport").await?;
    click(&mut socket, 100, 50).await?;
    // Scrolled past the end of the list of what came: the chain says the page has been heard.
    let mut links = 0;
    let wheel = json!({"type": "wheel", "x": 100, "y": 50, "deltaX": 0, "deltaY": -100});
    socket.send(Message::text(wheel.to_string())).await?;
    loop {
        if let Message::Text(text) = next(&mut socket).await? {
            let value: Value = serde_json::from_str(&text)?;
            match value["type"].as_str() {
                Some("link") => links += 1,
                Some("chain") => break,
                _ => {}
            }
        }
    }
    assert_eq!(links, 0);
    server.stop().await
}

/// Writes the clipboard on a click and by itself, and says what came of it.
const COPIER: &str = r#"<!doctype html><meta charset="utf-8"><body style="height:100vh"><script>
const write = (how) => navigator.clipboard.writeText(how + " words")
  .then(() => "written", (error) => error.name)
  .then((came) => window.parent.postMessage({ how, came }));
document.addEventListener("click", () => write("clicked"));
write("unasked");
</script>"#;

/// Copies with the old command on a click, and says what it answered.
const OLD_COPIER: &str = r#"<!doctype html><meta charset="utf-8"><body style="height:100vh">
<textarea>old words</textarea><script>
document.addEventListener("click", () => {
  document.querySelector("textarea").select();
  window.parent.postMessage({ answered: document.execCommand("copy") });
});
window.parent.postMessage({ ready: true });
</script>"#;

#[tokio::test]
async fn an_apps_copy_command_goes_to_the_viewer() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    keep(&server, OLD_COPIER)?;
    let address = format!(
        "ws://{}/api/talia/page-live?thread=t&page={ID}&width=400&height=300&scale=1&appearance=dark&app=1&wsTicket=reader",
        server.address
    );
    let mut socket = tokio_tungstenite::connect_async(address).await?.0;
    said(&mut socket, "app").await?;
    click(&mut socket, 200, 200).await?;
    let copied = said(&mut socket, "app").await?;
    assert_eq!(
        copied["data"],
        json!({ "talia/clipboard": "old words", "talia/command": true })
    );
    let answered = said(&mut socket, "app").await?;
    assert_eq!(answered["data"], json!({ "answered": true }));
    socket.close(None).await?;
    server.stop().await
}

/// On a click: copies as `copy-to-clipboard` 3.3.3 does (the event is stopped where it starts),
/// does the same with words of its own that cannot be read, cuts, and copies half a character.
const HARD_COPIER: &str = r#"<!doctype html><meta charset="utf-8"><body style="height:100vh">
<input value="cut words"><script>
const say = (answered) => window.parent.postMessage({ answered });
const marked = (text, heard) => {
  const mark = document.createElement("span");
  mark.textContent = text;
  mark.style.userSelect = "text";
  mark.addEventListener("copy", heard);
  document.body.appendChild(mark);
  const range = document.createRange();
  range.selectNodeContents(mark);
  getSelection().removeAllRanges();
  getSelection().addRange(range);
  say(document.execCommand("copy"));
  mark.remove();
};
document.addEventListener("click", () => {
  marked("package words", (event) => event.stopPropagation());
  marked("lost words", (event) => {
    event.stopPropagation();
    event.preventDefault();
    event.clipboardData.setData("text/plain", "other words");
  });
  const field = document.querySelector("input");
  field.focus();
  field.select();
  say(document.execCommand("cut"));
  say(field.value);
  field.value = "half \ud83d";
  field.select();
  say(document.execCommand("copy"));
});
</script>"#;

#[tokio::test]
async fn an_apps_copy_and_cut_reach_the_viewer_however_the_app_listens() -> anyhow::Result<()> {
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    keep(&server, HARD_COPIER)?;
    let address = format!(
        "ws://{}/api/talia/page-live?thread=t&page={ID}&width=400&height=300&scale=1&appearance=dark&app=1&wsTicket=reader",
        server.address
    );
    let mut socket = tokio_tungstenite::connect_async(address).await?.0;
    click(&mut socket, 200, 200).await?;
    let words = |words: &str| json!({ "talia/clipboard": words, "talia/command": true });
    let answered = |value: Value| json!({ "answered": value });
    for expected in [
        words("package words"),
        answered(json!(true)),
        answered(json!(false)),
        words("cut words"),
        answered(json!(true)),
        answered(json!("")),
        words("half \u{fffd}"),
        answered(json!(true)),
    ] {
        assert_eq!(said(&mut socket, "app").await?["data"], expected);
    }
    socket.close(None).await?;
    server.stop().await
}

#[tokio::test]
async fn an_app_writes_the_viewers_clipboard_only_when_declared_and_clicked() -> anyhow::Result<()>
{
    let Some(browser) = installed_browser() else {
        return Ok(());
    };
    let server = Server::start(Some(&browser)).await?;
    keep(&server, COPIER)?;
    for copy in ["", "&copy=1"] {
        let address = format!(
            "ws://{}/api/talia/page-live?thread=t&page={ID}&width=400&height=300&scale=1&appearance=dark&app=1{copy}&wsTicket=reader",
            server.address
        );
        let mut socket = tokio_tungstenite::connect_async(address).await?.0;
        let unasked = said(&mut socket, "app").await?;
        assert_eq!(
            unasked["data"],
            json!({ "how": "unasked", "came": "NotAllowedError" })
        );
        click(&mut socket, 50, 50).await?;
        let first = said(&mut socket, "app").await?["data"].clone();
        if copy.is_empty() {
            assert_eq!(
                first,
                json!({ "how": "clicked", "came": "NotAllowedError" })
            );
        } else {
            assert_eq!(
                first,
                json!({ "talia/clipboard": "clicked words", "talia/id": 1 })
            );
            // The app waits for the viewer's answer.
            let data = json!({ "talia/copied": 1, "ok": true });
            let answer = json!({ "type": "app", "data": data });
            socket.send(Message::text(answer.to_string())).await?;
            let came = said(&mut socket, "app").await?;
            assert_eq!(came["data"], json!({ "how": "clicked", "came": "written" }));
        }
        socket.close(None).await?;
    }
    server.stop().await
}
