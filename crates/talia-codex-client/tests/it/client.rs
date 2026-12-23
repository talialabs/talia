//! The wire, against what `protocol.test.ts` and `client.test.ts` ask of
//! upstream's client.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_codex_client::{Client, Connection, Control, Error, ExitStatus, Handler, RequestError};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf};
use tokio::sync::watch;

struct Process(watch::Sender<Option<ExitStatus>>);

#[async_trait]
impl Control for Process {
    fn pid(&self) -> Option<u32> {
        None
    }
    async fn wait(&self) -> ExitStatus {
        let mut exit = self.0.subscribe();
        exit.wait_for(Option::is_some).await.unwrap().unwrap()
    }
    fn gone(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
        let mut exit = self.0.subscribe();
        Box::pin(async move {
            let _ = exit.wait_for(Option::is_some).await;
        })
    }
    async fn stderr_tail(&self) -> String {
        "error: the config is bad\n".to_owned()
    }
    async fn close(&self) {}
    fn kill(&self) {}
}

#[derive(Default)]
struct Heard {
    log: Mutex<Vec<String>>,
}

impl Heard {
    fn add(&self, line: String) {
        self.log.lock().unwrap().push(line);
    }
    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

#[async_trait]
impl Handler for Heard {
    async fn notification(&self, method: &str, params: Value) {
        if method == "slow" {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        self.add(format!("{method} {params}"));
    }
    async fn request(&self, method: &str, params: Value) -> Result<Value, Error> {
        self.add(format!("? {method} {params}"));
        match method {
            "wait" => std::future::pending().await,
            "refuse" => Err(RequestError::method_not_found(method).into()),
            "break" => Err(Error::InputEnded),
            _ => Ok(json!({"decision": "accept"})),
        }
    }
    async fn terminated(&self, error: &Error) {
        self.add(format!("ended: {error}"));
    }
}

struct Server {
    client: Client,
    heard: Arc<Heard>,
    process: Arc<Process>,
    out: Option<DuplexStream>,
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
}

fn server() -> Server {
    let (stdout, out) = tokio::io::duplex(1 << 20);
    let (stdin, theirs) = tokio::io::duplex(1 << 20);
    let process = Arc::new(Process(watch::Sender::new(None)));
    let heard = Arc::new(Heard::default());
    let connection = Connection {
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        control: process.clone(),
    };
    let client = Client::open(connection, heard.clone());
    Server {
        client,
        heard,
        process,
        out: Some(out),
        lines: BufReader::new(tokio::io::split(theirs).0).lines(),
    }
}

impl Server {
    async fn say(&mut self, line: &str) {
        let out = self.out.as_mut().unwrap();
        out.write_all(format!("{line}\n").as_bytes()).await.unwrap();
    }
    async fn next(&mut self) -> String {
        self.lines.next_line().await.unwrap().unwrap()
    }
}

#[tokio::test(start_paused = true)]
async fn requests_are_numbered_and_answered() {
    let mut server = server();
    let client = server.client.clone();
    let asked = tokio::spawn(async move {
        let one = client
            .request("thread/start", Some(json!({"cwd": "/w"})))
            .await;
        let two = client.request("model/list", None).await;
        (one, two)
    });
    let line = server.next().await;
    assert_eq!(
        line,
        r#"{"id":1,"method":"thread/start","params":{"cwd":"/w"}}"#
    );
    server.say(r#"{"id":1,"result":{"ok":true}}"#).await;
    assert_eq!(server.next().await, r#"{"id":2,"method":"model/list"}"#);
    server
        .say(r#"{"id":"2","error":{"code":-32600,"message":"no","data":{"a":1}}}"#)
        .await;
    let (one, two) = asked.await.unwrap();
    assert_eq!(one.unwrap(), json!({"ok": true}));
    let refused = two.unwrap_err();
    let refused = refused.as_request().unwrap();
    assert_eq!((refused.code, refused.message.as_str()), (-32600, "no"));
    assert_eq!(refused.data, Some(json!({"a": 1})));
    assert_eq!(refused.method.as_deref(), Some("model/list"));
}

#[tokio::test(start_paused = true)]
async fn an_answer_is_seen_after_the_notifications_before_it() {
    let mut server = server();
    let (client, heard) = (server.client.clone(), server.heard.clone());
    let asked = tokio::spawn(async move {
        client.request("turn/start", None).await.unwrap();
        heard.log()
    });
    server.next().await;
    server.say(r#"{"method":"slow","params":{"n":1}}"#).await;
    server.say(r#"{"method":"quick"}"#).await;
    server.say(r#"{"id":1,"result":{}}"#).await;
    assert_eq!(asked.await.unwrap(), [r#"slow {"n":1}"#, "quick null"]);
}

#[tokio::test(start_paused = true)]
async fn requests_of_the_app_server_are_answered() {
    let mut server = server();
    server
        .say(r#"{"id":"a","method":"approve","params":{}}"#)
        .await;
    let line = server.next().await;
    assert_eq!(line, r#"{"id":"a","result":{"decision":"accept"}}"#);
    server.say(r#"{"id":7,"method":"refuse"}"#).await;
    let line = server.next().await;
    assert_eq!(
        line,
        r#"{"id":7,"error":{"code":-32601,"message":"Method not found: refuse"}}"#
    );
    server.say(r#"{"id":8,"method":"break"}"#).await;
    let line = server.next().await;
    assert_eq!(
        line,
        r#"{"id":8,"error":{"code":-32603,"message":"Codex App Server request handler failed for method 'break'"}}"#
    );
}

#[tokio::test(start_paused = true)]
async fn a_request_codex_settles_frees_its_place() {
    let mut server = server();
    for id in 0..32 {
        server
            .say(&format!(r#"{{"id":{id},"method":"wait"}}"#))
            .await;
    }
    server.say(r#"{"id":32,"method":"approve"}"#).await;
    let line = server.next().await;
    assert_eq!(
        line,
        r#"{"id":32,"error":{"code":-32001,"message":"Too many Codex requests are already active."}}"#
    );
    server
        .say(r#"{"method":"serverRequest/resolved","params":{"threadId":"t","requestId":3}}"#)
        .await;
    server.say(r#"{"id":33,"method":"approve"}"#).await;
    let line = server.next().await;
    assert_eq!(line, r#"{"id":33,"result":{"decision":"accept"}}"#);
}

#[tokio::test(start_paused = true)]
async fn a_stray_line_costs_only_itself() {
    let mut server = server();
    for line in ["warning: old", "[]", r#"{"id":null,"method":"x"}"#, "", "7"] {
        server.say(line).await;
    }
    server.say(r#"{"method":"still/here"}"#).await;
    for _ in 0..100 {
        server.say("noise").await;
    }
    server.say(r#"{"method":"and/here"}"#).await;
    for _ in 0..101 {
        server.say("noise").await;
    }
    let error = server.client.ended().await;
    let failed = "Codex App Server protocol operation 'decode-wire-message' failed.";
    assert_eq!(error.to_string(), failed);
    tokio::time::sleep(Duration::from_millis(1)).await;
    let ended = format!("ended: {failed}");
    assert_eq!(
        server.heard.log(),
        ["still/here null", "and/here null", &ended]
    );
}

#[tokio::test(start_paused = true)]
async fn a_crash_fails_what_waits_with_the_reason() {
    let mut server = server();
    let client = server.client.clone();
    let asked = tokio::spawn(async move { client.request("turn/start", None).await });
    server.next().await;
    server.out = None;
    tokio::time::sleep(Duration::from_millis(100)).await;
    server.process.0.send_replace(Some(ExitStatus {
        code: Some(1),
        signal: None,
    }));
    let words = "Codex App Server process exited with code 1: error: the config is bad";
    assert_eq!(asked.await.unwrap().unwrap_err().to_string(), words);
    let later = server.client.request("model/list", None).await;
    assert_eq!(later.unwrap_err().to_string(), words);
}

#[tokio::test(start_paused = true)]
async fn closed_pipes_of_a_process_that_runs_on_end_it_too() {
    let mut server = server();
    server.out = None;
    let error = server.client.ended().await;
    assert_eq!(error.to_string(), "Codex App Server input stream ended.");
}
