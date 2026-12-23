//! A guest link from the owner's click to its end: the page reaches talia
//! through the tunnel, without a session, and the owner answers what it sends.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use serde_json::{Value, json};
use talia_contracts_rpc::GuestShareCreateRpc;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use super::{Steps, THREAD, Watch, use_fake_claude};
use crate::client::Client;
use crate::server::{PATIENCE, Server};
use crate::sign_in::http;
use crate::tunnel::{Answer, Bench, HOST, Tunnel, connected, public_link};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot much of a picture";

/// The page of one guest.
struct Guest<'a> {
    tunnel: &'a Tunnel,
    share: String,
    cookie: String,
}

impl Guest<'_> {
    async fn ask(&self, line: &str, headers: &[(&str, &str)], body: &str) -> Answer {
        let cookie = [("Cookie", self.cookie.as_str())];
        let headers: Vec<_> = cookie.iter().chain(headers).copied().collect();
        let line = line.replace("SHARE", &self.share);
        self.tunnel.ask(&line, &headers, body).await
    }

    async fn get(&self, route: &str) -> Answer {
        self.ask(&format!("GET /api/guest/{route}"), &[], "").await
    }

    async fn says(&self, text: &str) -> Answer {
        let body = json!({ "shareId": self.share, "text": text }).to_string();
        let kind = [("Content-Type", "application/json")];
        let line = "POST /api/guest/messages?share=SHARE";
        self.ask(line, &kind, &body).await
    }

    /// Sends a message with one file.
    async fn attaches(&self, name: &str, kind: &str, bytes: &str) -> Answer {
        let share = &self.share;
        let field = "--part\r\nContent-Disposition: form-data; name=";
        let body = format!(
            "{field}\"shareId\"\r\n\r\n{share}\r\n{field}\"text\"\r\n\r\n\r\n\
             {field}\"file\"; filename=\"{name}\"\r\nContent-Type: {kind}\r\n\r\n{bytes}\r\n--part--\r\n"
        );
        let kind = [("Content-Type", "multipart/form-data; boundary=part")];
        let line = "POST /api/guest/messages?share=SHARE";
        self.ask(line, &kind, &body).await
    }

    async fn watch(&self) -> Events {
        let mut socket = TcpStream::connect(&self.tunnel.to).await.unwrap();
        let request = format!(
            "GET /api/guest/stream?share={} HTTP/1.1\r\nHost: {HOST}\r\nCookie: {}\r\n\
             CF-Ray: 1\r\nX-Forwarded-Proto: https\r\n\r\n",
            self.share, self.cookie
        );
        socket.write_all(request.as_bytes()).await.unwrap();
        let read = Vec::new();
        Events { socket, read }
    }
}

struct Events {
    socket: TcpStream,
    read: Vec<u8>,
}

impl Events {
    fn all(&self) -> Vec<Value> {
        let text = String::from_utf8_lossy(&self.read);
        // The last line may be half there.
        let whole = text.rfind("\n\n").map_or("", |end| &text[..end]);
        { whole.lines() }
            .filter_map(|line| talia_json::parse(line.strip_prefix("data: ")?).ok())
            .collect()
    }

    async fn until(&mut self, what: &str, done: impl Fn(&Value) -> bool) -> Value {
        let wait = async {
            loop {
                if let Some(event) = self.all().into_iter().find(|event| done(event)) {
                    return event;
                }
                let read = self.socket.read_buf(&mut self.read).await.unwrap();
                assert_ne!(read, 0, "the stream ended");
            }
        };
        let found = tokio::time::timeout(PATIENCE, wait).await;
        found.unwrap_or_else(|_| panic!("no {what}: {}", String::from_utf8_lossy(&self.read)))
    }
}

fn reason(answer: &Answer) -> (u16, String) {
    let body = talia_json::parse(&answer.body).unwrap_or_default();
    let reason = body["reason"].as_str().unwrap_or_default().to_owned();
    (answer.status, reason)
}

async fn owner(server: &mut Server) -> Client {
    let link = public_link(server).await;
    let (_, code) = link.split_once("#token=").unwrap();
    let credential = json!({ "credential": code });
    let paired = http(
        server,
        "POST /api/auth/browser-session",
        None,
        Some(&credential),
    )
    .await;
    let cookie = { paired.head.lines() }
        .filter_map(|line| line.split_once(": "))
        .find(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
        .and_then(|(_, cookie)| cookie.split(';').next())
        .expect("a cookie");
    let ticket = "POST /api/auth/websocket-ticket";
    let ticket = http(server, ticket, Some(cookie), Some(&json!({}))).await;
    let ticket = ticket.body["ticket"].as_str().expect("a ticket");
    Client::connect_with_ticket(server, ticket).await
}

/// Switches guest links on, as Settings > Labs does.
fn allow_guests(bench: &Bench) {
    let path = bench.home.state_dir().join("settings.json");
    let mut settings = talia_json::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    settings["guestSharingEnabled"] = true.into();
    std::fs::write(&path, settings.to_string()).unwrap();
}

async fn redeem(tunnel: &Tunnel, credential: &str, name: &str) -> Answer {
    let body = json!({ "credential": credential, "name": name }).to_string();
    let kind = [("Content-Type", "application/json")];
    tunnel.ask("POST /api/guest/redeem", &kind, &body).await
}

async fn share(client: &mut Client) -> (String, String) {
    let id = client
        .request("guestShare.create", json!({ "threadId": THREAD }))
        .await;
    let answer = client.next(&id).await;
    let made = &answer["exit"]["value"];
    let url = made["url"]
        .as_str()
        .unwrap_or_else(|| panic!("no link: {answer}"));
    let credential = url
        .strip_prefix("https://talia.example.org/guest#")
        .expect("a link");
    let share = made["share"]["id"].as_str().unwrap();
    assert!(credential.starts_with(&format!("{share}.")), "{credential}");
    (share.to_owned(), credential.to_owned())
}

async fn join<'a>(tunnel: &'a Tunnel, share: &str, credential: &str) -> Guest<'a> {
    let joined = redeem(tunnel, credential, "Ada").await;
    assert_eq!(joined.status, 204, "{}", joined.body);
    let cookie = { joined.head.lines() }
        .filter_map(|line| line.split_once(": "))
        .find(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
        .map(|(_, cookie)| cookie.to_owned())
        .expect("a cookie");
    let (cookie, rules) = cookie.split_once(';').unwrap();
    assert!(
        cookie.starts_with(&format!("t3_guest_{share}=")),
        "{cookie}"
    );
    let expected = " Max-Age=86400; Path=/api/guest; HttpOnly; Secure; SameSite=Strict";
    assert_eq!(rules, expected);
    Guest {
        tunnel,
        share: share.to_owned(),
        cookie: cookie.to_owned(),
    }
}

/// The guest's messages as the last `view` shows them: status and text.
fn messages(event: &Value) -> Vec<(String, String)> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    { event["view"]["messages"].as_array().into_iter().flatten() }
        .map(|message| (text(&message["status"]), text(&message["text"])))
        .collect()
}

#[tokio::test]
async fn a_guest_reads_one_thread_and_the_owner_answers_for_it() {
    let bench = Bench::new().await;
    use_fake_claude(&bench.home);
    allow_guests(&bench);
    let picture = bench.home.path().join("shown.png");
    let secret = bench.home.path().join("secret.png");
    std::fs::write(&picture, PNG).unwrap();
    std::fs::write(&secret, PNG).unwrap();
    bench.set_up().await;
    let (mut server, tunnel) = bench.start().await;
    connected(&server).await;
    let client = owner(&mut server).await;
    let mut path = Steps {
        client,
        home: &bench.home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&bench.home, &mut path.client).await;
    let run = path.send("tool", "Use a tool").await;
    watch.ended(&mut path.client, &run).await;
    let shows = format!("![it]({})", picture.display());
    let run = path.send("picture", &shows).await;
    watch.ended(&mut path.client, &run).await;

    let (share_id, credential) = share(&mut path.client).await;
    // The link alone shows nothing, and only the right one lets in, once.
    let (id, signature) = credential.split_once('.').unwrap();
    let forged = format!(
        "{id}.{}{}",
        if signature.starts_with('A') { 'B' } else { 'A' },
        &signature[1..]
    );
    for wrong in [forged.as_str(), id, "a.b", &format!("{credential}.x")] {
        let answer = redeem(&tunnel, wrong, "Ada").await;
        assert_eq!(reason(&answer), (403, "invalid".into()), "{wrong}");
    }
    let nameless = redeem(&tunnel, &credential, "\u{202e}").await;
    assert_eq!(reason(&nameless), (400, "invalid".into()));
    let guest = join(&tunnel, &share_id, &credential).await;
    let again = redeem(&tunnel, &credential, "Eve").await;
    assert_eq!(reason(&again), (409, "used".into()));
    assert_eq!(guest.get("session?share=SHARE").await.status, 204);

    // The cookie opens this share's routes and nothing else.
    for route in [
        "session",
        "stream",
        "item?item=a",
        "media?path=/a.png",
        "session?share=other",
    ] {
        let answer = guest.get(route).await;
        assert_eq!(reason(&answer), (403, "invalid".into()), "{route}");
    }
    let shell = guest.ask("GET /api/orchestration/shell", &[], "").await;
    assert_eq!(shell.status, 401);

    // A picture loads once the guest was sent the reply that shows it.
    let load = format!("media?share=SHARE&path={}", picture.display());
    assert_eq!(reason(&guest.get(&load).await), (403, "unavailable".into()));
    let mut events = guest.watch().await;
    let view = events.until("view", |event| event["type"] == "view").await;
    assert_eq!(view["view"]["guestName"], "Ada");
    assert_eq!(view["view"]["model"]["driver"], "claudeAgent");
    let snapshot = events
        .until("thread", |event| event["type"] == "thread")
        .await;
    let shown = snapshot.to_string();
    assert!(shown.contains("It said hi."), "{shown}");
    let loaded = guest.get(&load).await;
    assert_eq!(loaded.status, 200, "{}", loaded.body);
    let head = loaded.head.to_ascii_lowercase();
    for line in [
        "content-type: image/png",
        "nosniff",
        "default-src 'none'; sandbox",
        "no-store",
    ] {
        assert!(head.contains(line), "{line} is not in {head}");
    }
    let other = format!("media?share=SHARE&path={}", secret.display());
    assert_eq!(
        reason(&guest.get(&other).await),
        (403, "unavailable".into())
    );

    // What a command printed, as its opened row asks for it.
    let rows = snapshot["item"]["projection"]["visibleTurnItems"]
        .as_array()
        .unwrap();
    let command = rows
        .iter()
        .map(|row| &row["item"])
        .find(|item| item["type"] == "command_execution");
    let command = command.unwrap_or_else(|| panic!("no command in {shown}"));
    let id = command["id"].as_str().unwrap().replace(':', "%3A");
    let item = guest.get(&format!("item?share=SHARE&item={id}")).await;
    let item = talia_json::parse(&item.body).unwrap();
    assert_eq!(item["item"]["id"], command["id"]);
    let output = guest
        .get(&format!("command-output?share=SHARE&item={id}"))
        .await;
    assert!(output.body.contains("\"running\":false"), "{}", output.body);

    // Messages wait for the owner, who sends one and dismisses another.
    assert_eq!(guest.says("Hello from Ada").await.status, 204);
    assert_eq!(
        guest
            .attaches("notes.txt", "text/plain", "my notes")
            .await
            .status,
        204
    );
    let page = guest.attaches("a.png", "image/png", "<html>").await;
    assert_eq!(reason(&page), (400, "unsupported_file".into()));
    assert_eq!(reason(&guest.says(" ").await), (400, "empty".into()));
    let waiting = events
        .until("two messages", |event| messages(event).len() == 2)
        .await;
    let sent = waiting["view"]["messages"].as_array().unwrap();
    let file = sent[1]["attachments"][0]["id"].as_str().unwrap().to_owned();
    let file = format!("attachment?share=SHARE&id={file}");
    let loaded = guest.get(&file).await;
    assert_eq!((loaded.status, loaded.body.as_str()), (200, "my notes"));
    assert!(
        loaded.head.contains("attachment; filename=\"notes.txt\""),
        "{}",
        loaded.head
    );
    assert_eq!(guest.says("three").await.status, 204);
    assert_eq!(reason(&guest.says("four").await), (409, "busy".into()));

    let message = json!({"text": "x", "attachments": [], "guestMessageId": sent[0]["id"]});
    let run = path
        .send_message("guest", message, "start_immediately")
        .await;
    path.dispatch(json!({
        "type": "thread.guest-message.dismiss", "commandId": "command-dismiss",
        "threadId": THREAD, "guestMessageId": sent[1]["id"],
    }))
    .await;
    let expected = [
        ("sent", "Hello from Ada"),
        ("dismissed", ""),
        ("pending", "three"),
    ]
    .map(|(status, text)| (status.to_owned(), text.to_owned()));
    let answered = events
        .until("answers", |event| messages(event) == expected)
        .await;
    let third = answered["view"]["messages"][2]["id"].clone();
    // The agent is told whose words they are, and the guest sees its answer.
    let told = |event: &Value| {
        let item = &event["item"]["event"]["payload"];
        item["type"] == "assistant_message" && { item["text"].as_str() }
            .is_some_and(|text| text.contains("Hello from Ada"))
    };
    let told = events.until("the answer", told).await.to_string();
    assert!(told.contains("Ada"), "{told}");
    watch.ended(&mut path.client, &run).await;
    let gone = async {
        while guest.get(&file).await.status == 200 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(PATIENCE, gone)
        .await
        .expect("the dismissed file goes");

    // A new link ends the old one for good, once no message waits.
    path.dispatch(json!({
        "type": "thread.guest-message.dismiss", "commandId": "command-dismiss-last",
        "threadId": THREAD, "guestMessageId": third,
    }))
    .await;
    let (second, credential) = share(&mut path.client).await;
    events
        .until("the end", |event| event["type"] == "ended")
        .await;
    assert_eq!(
        reason(&guest.get("session?share=SHARE").await),
        (403, "inactive".into())
    );
    let guest = join(&tunnel, &second, &credential).await;
    let mut events = guest.watch().await;
    events
        .until("thread", |event| event["type"] == "thread")
        .await;
    path.dispatch(json!({
        "type": "thread.guest-share.close", "commandId": "command-close", "threadId": THREAD,
    }))
    .await;
    events
        .until("the end", |event| event["type"] == "ended")
        .await;
    assert_eq!(reason(&guest.says("late").await), (403, "inactive".into()));

    let said = server.log.text();
    assert!(!said.contains(&credential), "the log has the link");
    assert!(!said.contains("t3_guest_"), "the log has a cookie");
    drop(path);
    server.stop().await;
}

#[tokio::test]
async fn there_is_no_guest_link_while_they_are_switched_off_or_no_tunnel_is_open() {
    for (allowed, expected) in [(false, "disabled"), (true, "connect_unavailable")] {
        let bench = Bench::new().await;
        use_fake_claude(&bench.home);
        if allowed {
            allow_guests(&bench);
        }
        let server = Server::start(&bench.home).await;
        let mut client = Client::connect(&server).await;
        let refused = client
            .call::<GuestShareCreateRpc>(json!({ "threadId": THREAD }))
            .await;
        assert!(refused.is_none());
        let said = format!("{}", client.report);
        assert!(said.contains(expected), "{said}");
        server.stop().await;
    }
}
