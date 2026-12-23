//! What somebody who is not signed in can take from those who are: nothing. A
//! server on a public address gets such requests from anybody.

use std::process::Stdio;
use std::time::Duration;

use serde_json::json;
use talia_contracts_rpc::VcsListRefsRpc;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::process::Command;

use crate::client::Client;
use crate::server::{Home, PATIENCE, Server, command_on};
use crate::sign_in::{http, pair, signed_in_by, ticket};

/// The usual limit is not much more.
pub const DESCRIPTORS: usize = 900;
/// The connections strangers have then, and the bodies that are waited for.
const STRANGERS: usize = 263;
const BODIES: usize = STRANGERS / 4;
const FLOOD: usize = 1_050;

/// The server under these limits of its shell, as `ulimit` takes them.
fn limited(home: &Home, limits: &str) -> Command {
    under(&command_on(home, "0"), limits)
}

/// `server` as [`limited`] would run it.
pub fn under(server: &Command, limits: &str) -> Command {
    let server = server.as_std();
    let mut shell = Command::new("/bin/sh");
    shell
        .args(["-c", &format!(r#"ulimit {limits} && exec "$0" "$@""#)])
        .arg(server.get_program())
        .args(server.get_args())
        .env_clear()
        .envs(
            server
                .get_envs()
                .filter_map(|(name, value)| Some((name, value?))),
        )
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    shell
}

/// Sends a request whose body is only begun.
async fn begin(server: &Server, line: &str, headers: &str) -> TcpStream {
    let host = server.origin.strip_prefix("http://").expect("an origin");
    let mut socket = TcpStream::connect(host).await.expect("a connection");
    let head = format!(
        "{line} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{headers}\
         Content-Length: 1000\r\n\r\n{{"
    );
    // A server that has said no may have closed it.
    let _ = socket.write_all(head.as_bytes()).await;
    socket
}

/// The status of the answer, or `None` when the server still waits.
async fn told(socket: &mut TcpStream) -> Option<String> {
    let mut answer = [0; 12];
    let read = socket.read_exact(&mut answer);
    let read = tokio::time::timeout(Duration::from_millis(5), read).await;
    read.ok()?.ok()?;
    Some(String::from_utf8_lossy(&answer[9..]).into_owned())
}

#[tokio::test]
async fn slow_requests_of_strangers_leave_room_for_who_is_signed_in() {
    let home = Home::new();
    let made = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .arg(home.project())
        .status();
    assert!(made.expect("git runs").success());
    // For good: the server cannot raise it.
    let command = limited(&home, &format!("-n {DESCRIPTORS}"));
    let (server, token) = signed_in_by(command).await;
    let cookie = pair(&server, &token).await;

    let form = "Content-Type: application/x-www-form-urlencoded\r\n";
    let mut flood = Vec::new();
    for _ in 0..FLOOD {
        flood.push(begin(&server, "POST /oauth/token", form).await);
    }
    let json = "Content-Type: application/json\r\n";
    let slow = format!("{json}Cookie: {cookie}\r\n");
    // Here the session is only looked at with what the body says.
    let mut decision = begin(&server, "POST /oauth/mcp/decision", &slow).await;
    let mut slow = begin(&server, "POST /api/auth/pairing-token", &slow).await;

    // Whoever is signed in notices nothing: not a request, not a socket, not
    // what starts a program and reads its pipes.
    let session = http(&server, "GET /api/auth/session", Some(&cookie), None).await;
    assert_eq!(session.body["authenticated"], true);
    let mut client = Client::connect_with_ticket(&server, &ticket(&server, &cookie).await).await;
    let project = home.project().display().to_string();
    let refs = client
        .call::<VcsListRefsRpc>(json!({ "cwd": project }))
        .await;
    assert!(refs.expect("git ran").is_repo);

    // Nor does whoever signs in now.
    let code = http(
        &server,
        "POST /api/auth/pairing-token",
        Some(&cookie),
        Some(&json!({})),
    )
    .await;
    pair(&server, code.body["credential"].as_str().expect("a code")).await;

    // The last ones have a moment before they need a place.
    let settled = async {
        loop {
            let mut waited_for = Vec::new();
            for mut socket in flood.drain(..) {
                match told(&mut socket).await {
                    None => waited_for.push(socket),
                    Some(status) => assert_eq!(status, "503"),
                }
            }
            if waited_for.len() <= BODIES {
                return waited_for;
            }
            flood = waited_for;
        }
    };
    let waited_for = tokio::time::timeout(PATIENCE, settled).await;
    assert!(!waited_for.expect("too many are waited for").is_empty());
    // One line, not a thousand.
    let lines = server.log.text();
    let lines = lines.matches("too many bodies are on their way").count();
    assert_eq!(lines, 1);

    // The slow ones of somebody who is signed in were waited for.
    let rest = format!("{:>999}", "}");
    for (socket, says) in [(&mut slow, "200"), (&mut decision, "400")] {
        assert_eq!(told(socket).await, None);
        socket.write_all(rest.as_bytes()).await.expect("it reads");
        let mut answer = String::new();
        let read = socket.read_to_string(&mut answer);
        let read = tokio::time::timeout(PATIENCE, read).await;
        read.expect("an answer").expect("text");
        assert_eq!(answer.get(9..12), Some(says), "{answer}");
    }
}

/// All the connections strangers can have, and some more.
pub async fn crowd(server: &Server) -> Vec<TcpStream> {
    let host = server.origin.strip_prefix("http://").expect("an origin");
    let mut held = Vec::new();
    for _ in 0..STRANGERS + 5 {
        let mut socket = TcpStream::connect(host).await.expect("a connection");
        socket
            .write_all(b"GET / HTTP/1.1\r\nHost:")
            .await
            .expect("sent");
        held.push(socket);
    }
    held
}

/// Strangers that hold their connections, with a request that never ends to
/// come, and what they are told once there are too many.
#[tokio::test]
async fn who_is_signed_in_gets_in_beside_as_many_strangers_as_there_can_be() {
    const DESCRIPTOR: &str = "GET /.well-known/t3/environment";
    let home = Home::new();
    let command = limited(&home, &format!("-n {DESCRIPTORS}"));
    let (server, token) = signed_in_by(command).await;
    let cookie = pair(&server, &token).await;
    let held = crowd(&server).await;
    // A file or an answer that is for everybody, too: their page has to load.
    let answer = http(&server, DESCRIPTOR, Some(&cookie), None).await;
    assert_eq!(answer.status, 200, "{}", answer.head);
    Client::connect_with_ticket(&server, &ticket(&server, &cookie).await).await;
    let answer = http(&server, DESCRIPTOR, None, None).await;
    assert_eq!(answer.status, 503, "{}", answer.head);
    // A code that is good is an introduction as well.
    let code = http(
        &server,
        "POST /api/auth/pairing-token",
        Some(&cookie),
        Some(&json!({})),
    )
    .await;
    pair(&server, code.body["credential"].as_str().expect("a code")).await;
    drop(held);
}

/// Who is not signed in is told so before the body came, and who is may be slow.
#[tokio::test]
async fn a_pull_requests_diff_is_asked_for_by_somebody_first() {
    let home = Home::new();
    let server = Server::start(&home).await;
    let line = "POST /api/pull-requests/diff";
    let mut socket = begin(&server, line, "").await;
    let mut answer = String::new();
    let read = socket.read_to_string(&mut answer);
    let read = tokio::time::timeout(PATIENCE, read).await;
    read.expect("an answer").expect("text");
    assert!(answer.starts_with("HTTP/1.1 401"), "{answer}");
}

/// Whoever sends to a hook that is not there is told before the body came.
#[tokio::test]
async fn a_hooks_token_is_checked_before_the_body_is_read() {
    let home = Home::new();
    let server = Server::start(&home).await;
    for hook in ["scheduled-task:none", "wf-none.none"] {
        let line = format!("POST /api/hooks/{hook}/wrong");
        let mut socket = begin(&server, &line, "").await;
        let mut answer = String::new();
        let read = socket.read_to_string(&mut answer);
        let read = tokio::time::timeout(PATIENCE, read).await;
        read.expect("an answer").expect("text");
        assert!(answer.starts_with("HTTP/1.1 404"), "{answer}");
        assert!(answer.ends_with(r#"{"error":"hook_not_found"}"#));
    }
}

/// The soft and the hard limit of a process.
#[cfg(target_os = "linux")]
fn open_files(pid: u32) -> (String, String) {
    let limits = std::fs::read_to_string(format!("/proc/{pid}/limits")).expect("its limits");
    let line = limits
        .lines()
        .find(|line| line.starts_with("Max open files"));
    let mut words = line.expect("the line").split_whitespace().skip(3);
    let mut next = || words.next().expect("a limit").to_owned();
    (next(), next())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_server_may_open_more_files_and_its_programs_as_many_as_before() {
    use talia_contracts_rpc::{TerminalCloseRpc, TerminalOpenRpc};
    let home = Home::new();
    let mut command = limited(&home, "-Sn 1000 && ulimit -Hn 4096");
    command.stdout(Stdio::null());
    let server = Server::spawn(command).await;
    let of = |soft: &str| (soft.to_owned(), "4096".to_owned());
    assert_eq!(open_files(server.pid()), of("4096"));

    let mut client = Client::connect(&server).await;
    let cwd = home.project().display().to_string();
    let terminal = json!({ "threadId": "thread-1", "terminalId": "term-1", "cwd": cwd });
    let open = client.call::<TerminalOpenRpc>(terminal).await;
    let pid = open.expect("a terminal").pid.expect("a process");
    let pid = u32::try_from(pid).expect("a pid");
    assert_eq!(open_files(pid), of("1000"));
    let close = json!({ "threadId": "thread-1", "terminalId": "term-1" });
    client.call::<TerminalCloseRpc>(close).await;
}
