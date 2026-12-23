//! The refusals and the answers of `--tailscale`. The `tailscale` is the
//! scripted one of talia-tailscale's tests, and who answers at the https
//! address is scripted too: nothing leaves this machine.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::future::Future;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use talia_prims::ManualClock;

use super::*;

/// The waits between two probes pass at once; a call of the program has all the
/// time it needs.
struct NoWait(ManualClock);

impl Clock for NoWait {
    fn now_millis(&self) -> i64 {
        self.0.now_millis()
    }

    fn monotonic(&self) -> Duration {
        self.0.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        if duration == RETRY {
            return Box::pin(std::future::ready(()));
        }
        self.0.sleep(duration)
    }
}

const ROUTE: &str =
    r#"{"Web":{"desktop.invalid:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:7"}}}}}"#;
const OFF: &str = "`tailscale serve --https=443 --set-path=/ off`";

/// A folder with the scripted `tailscale` and what it answers.
struct Scripted(tempfile::TempDir);

impl Scripted {
    fn new() -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../talia-tailscale/tests/it/fake-tailscale.sh");
        symlink(script, folder.path().join("tailscale")).expect("a link");
        let scripted = Self(folder);
        let status = r#"{"BackendState":"Running","Self":{"DNSName":"desktop.invalid.","CapMap":{"https":null}}}"#;
        scripted.write("status.json", status);
        scripted.write("serve.json", "{}");
        // What its `serve --bg` leaves behind.
        scripted.write("after.json", ROUTE);
        scripted
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.path().join(name), text).expect("written");
    }

    /// The calls that would have published something.
    fn published(&self) -> usize {
        let calls = fs::read_to_string(self.0.path().join("calls")).unwrap_or_default();
        calls.lines().filter(|call| call.contains("--bg")).count()
    }

    fn program(&self) -> std::path::PathBuf {
        self.0.path().join("tailscale")
    }
}

/// The record of a server on port 7 that was started with this `--host`.
fn running(host: Option<&str>) -> Running {
    let record = serde_json::json!({
        "version": 1, "pid": 1, "origin": "http://127.0.0.1:7", "port": 7, "host": host,
    });
    serde_json::from_value(record).expect("a record")
}

/// `address` for the server `this`, with `answers` at the https address one
/// after the other, and nobody afterwards.
async fn reach(
    program: std::path::PathBuf,
    host: Option<&str>,
    answers: &[Answerer],
) -> Result<Reached, String> {
    let left = RefCell::new(answers.iter().cloned().collect::<VecDeque<_>>());
    let probe = async |_: &str| left.borrow_mut().pop_front().unwrap_or(Answerer::Nobody);
    let clock: Arc<dyn Clock> = Arc::new(NoWait(ManualClock::default()));
    let tailscale = Tailscale::with_program(program, Arc::clone(&clock));
    let running = running(host);
    address(&tailscale, &*clock, &probe, &running, "this", 443)
        .await
        .map_err(|failure| failure.message)
}

fn server(id: &str) -> Answerer {
    Answerer::Server(id.to_owned())
}

#[tokio::test]
async fn a_port_that_is_somebody_elses_is_not_published_on() {
    for (answer, why) in [
        (server("another"), "already fronts a different talia server"),
        (Answerer::Other, "that is not a talia server"),
    ] {
        let folder = Scripted::new();
        let refused = reach(folder.program(), None, &[answer]).await;
        let refused = refused.expect_err("refused");
        assert!(refused.contains(why), "{refused}");
        assert_eq!(folder.published(), 0);
    }
}

#[tokio::test]
async fn nothing_is_published_without_a_tailscale_that_tells() {
    let why = "Could not talk to Tailscale";
    let folder = Scripted::new();
    let missing = folder.0.path().join("not-there");
    let refused = reach(missing, None, &[]).await.expect_err("missing");
    assert!(refused.contains(why), "{refused}");

    folder.write("serve.fails", "");
    let refused = reach(folder.program(), None, &[]).await;
    let refused = refused.expect_err("unreadable routes");
    assert!(refused.contains(why), "{refused}");
    assert_eq!(folder.published(), 0);
}

#[tokio::test]
async fn an_install_that_proxies_to_localhost_only_is_said_to_be_one() {
    let folder = Scripted::new();
    folder.write(
        "bg.stderr",
        "serve doesn't support connecting to remote destinations",
    );
    let refused = reach(folder.program(), Some("192.0.2.1"), &[]).await;
    let refused = refused.expect_err("refused");
    let why = "can only proxy to localhost, and the server listens on 192.0.2.1";
    assert!(refused.contains(why), "{refused}");
}

#[tokio::test]
async fn what_answers_after_publishing_decides() {
    let nobody = Answerer::Nobody;
    let other = vec![Answerer::Other; 5];
    for (answers, why) in [
        (
            vec![nobody.clone(), nobody.clone(), server("another")],
            "Another talia server answers at https://desktop.invalid",
        ),
        (
            [vec![nobody.clone()], other].concat(),
            "Something that is not a talia server answers at https://desktop.invalid",
        ),
    ] {
        let folder = Scripted::new();
        let refused = reach(folder.program(), None, &answers).await;
        let refused = refused.expect_err("no code");
        assert!(refused.contains(why), "{refused}");
        assert!(refused.contains(OFF), "{refused}");
        assert_eq!(folder.published(), 1);
    }

    // The last answer counts: something else first, then this server.
    let answers = [nobody.clone(), Answerer::Other, server("this")];
    let folder = Scripted::new();
    let reached = reach(folder.program(), None, &answers).await;
    let reached = reached.expect("reached");
    assert!(reached.answered);
    assert!(reached.notes.is_empty(), "{:?}", reached.notes);

    let folder = Scripted::new();
    let silent = reach(folder.program(), None, &[]).await.expect("published");
    assert!(!silent.answered);
    let notes = silent.notes.join("\n");
    assert!(notes.contains("has not answered yet"), "{notes}");
}

#[tokio::test]
async fn a_route_on_funnel_is_said_to_be_public() {
    let folder = Scripted::new();
    let public = ROUTE.replacen('{', r#"{"AllowFunnel":{"desktop.invalid:443":true},"#, 1);
    folder.write("serve.json", &public);
    let reached = reach(folder.program(), None, &[server("this")]).await;
    let notes = reached.expect("reached").notes.join("\n");
    assert!(notes.contains("from the public internet"), "{notes}");

    folder.write("serve.json", ROUTE);
    let reached = reach(folder.program(), None, &[server("this")]).await;
    assert!(reached.expect("reached").notes.is_empty());
}

#[test]
fn a_serve_that_is_out_of_time_may_have_published() {
    let late = Error::Timeout {
        subcommand: "serve",
        limit: Duration::from_secs(10),
    };
    let said = not_published(&late, None, 443).message;
    assert!(said.contains("may have been set"), "{said}");
    assert!(said.contains(OFF), "{said}");
}
