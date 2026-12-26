//! Addresses that nothing encrypts wait for the person's yes. Until then whoever is there is asked
//! who it is, and is sent nothing that opens anything.

use super::*;
use crate::client::Unencrypted;
use crate::connect::Yes;
use crate::details_card::forward::{self, Forward, Told};
use crate::keys::Unanswered;
use crate::routes::Found;

const NAME: &str = "desk.tail1234.ts.net";

impl Both {
    /// How often something that opens the machine was sent to it at this address.
    fn signed_at(&self, origin: &str) -> usize {
        let host = origin.strip_prefix("http://").expect("plain");
        let signed = self.stage.there.signed.lock().expect("signed").clone();
        signed.iter().filter(|(at, _)| at == host).count()
    }

    /// How often the account was asked for a way in, and the machine for a session.
    fn asked(&self) -> (usize, usize) {
        let times = |what: &str| self.stage.times(what);
        (times(&asked_for()), times("machine/oauth/token"))
    }
}

fn answers(view: &View) -> bool {
    view.unencrypted.answers.is_some()
}

/// Where these lead, and whether Tailscale is on.
fn leading(names: &[&str], door: &Door, here_is_tailscale: bool) -> Trust {
    let there = door.origin.strip_prefix("http://").expect("plain");
    let there: std::net::SocketAddr = there.parse().expect("an address");
    let tailscale = here_is_tailscale.then(|| there.ip());
    Trust::leading(names, there, tailscale.as_slice())
}

fn port(door: &Door) -> &str {
    door.origin.rsplit_once(':').expect("a port").1
}

#[tokio::test]
async fn nothing_that_opens_it_is_sent_before_the_yes_or_after_its_end() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::begins(None, door, stage, true).await;
    both.over(ACCOUNT).await;
    let before = both.asked();
    both.hears(1);
    let view = both.until("it answers", answers).await;
    assert_eq!(found(&view), [&*near]);
    assert_eq!(view.way.expect("a way").saved, ACCOUNT);
    assert!(!view.unencrypted.allowed);
    assert_eq!((both.asked(), both.signed_at(&near)), (before, 0));

    // Nor by the next start, which knows of it.
    both.on_disk().await;
    both.start_again(None, true).await;
    both.over(ACCOUNT).await;
    both.until("it answers", answers).await;
    assert_eq!(both.signed_at(&near), 0);

    // It is used from the yes on, also by the next start, and so is another one of that machine.
    both.says(true, true);
    both.over(&near).await;
    both.on_disk().await;
    both.start_again(None, true).await;
    both.over(&near).await;
    let second = Door::to(&both.stage.there.machine, true).await;
    let other = told_as(&second.origin);
    tells(&both.stage.there, &[&other]);
    both.hears(2);
    both.until("the other one", |view| found(view) == [&*other])
        .await;
    both.door.open.send_replace(false);
    both.over(&other).await;

    // Taken back, the connection ends at once, and there is none there after the next start.
    both.says(false, true);
    both.over(ACCOUNT).await;
    let sent = both.signed_at(&other);
    both.client.act(Action::RetryNow);
    both.until("it answers", answers).await;
    both.on_disk().await;
    both.start_again(None, true).await;
    both.over(ACCOUNT).await;
    let view = both.until("it answers", answers).await;
    assert!(!view.unencrypted.allowed);
    assert_eq!(both.signed_at(&other), sent);
}

#[tokio::test]
async fn over_tailscale_it_is_used_without_a_question() {
    for host in [NAME, "100.80.1.2"] {
        let mut stage = Stage::new().await;
        let door = Door::to(&stage.there.machine, true).await;
        stage.trust = leading(&[host], &door, true);
        let near = format!("http://{host}:{}", port(&door));
        let told = json!([{"httpBaseUrl": near, "kind": "tailnet"}]);
        *stage.there.endpoints.lock().expect("the addresses") = Some(told);
        let mut both = Both::begins(None, door, stage, false).await;
        both.over(ACCOUNT).await;
        both.hears(1);
        both.over(&near).await;
        let view = both.until("the end", |_| true).await;
        assert_eq!(view.unencrypted, Unencrypted::default());
        assert_eq!(both.each_has_its_own(), 2);
    }
}

/// The network says that Tailscale's name, or its number, is somebody at home.
#[tokio::test]
async fn what_only_looks_like_tailscale_is_not_called() {
    let mut stage = Stage::new().await;
    let other = StandIn::start().await;
    let elsewhere = Door::to(&other.machine, true).await;
    stage.trust = leading(&[NAME, "100.80.1.2"], &elsewhere, false);
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    let of_tailscale = |host: &str| {
        let origin = format!("http://{host}:{}", port(&elsewhere));
        json!({"httpBaseUrl": origin, "kind": "tailnet"})
    };
    let told = json!([
        of_tailscale(NAME), of_tailscale("100.80.1.2"), {"httpBaseUrl": near, "kind": "lan"},
    ]);
    *stage.there.endpoints.lock().expect("the addresses") = Some(told);
    let mut both = Both::begins(None, door, stage, false).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    // It is said once all of them were looked at.
    let view = both.until("the one at home answers", answers).await;
    assert_eq!(found(&view).len(), 3);
    assert_eq!(view.way.expect("a way").saved, ACCOUNT);
    assert!(other.heard.lock().expect("heard").is_empty());
}

/// What a name leads to counts, at each connection. The yes is for home alone.
#[tokio::test]
async fn a_name_is_asked_about_and_used_only_while_it_leads_home_alone() {
    const HOST: &str = "desk.lan";
    for leads_home in [false, true] {
        let mut stage = Stage::new().await;
        let door = Door::to(&stage.there.machine, true).await;
        stage.trust = leading(&[HOST], &door, false);
        let outside = door.origin.strip_prefix("http://").expect("plain");
        let outside: std::net::SocketAddr = outside.parse().expect("an address");
        let home = std::net::SocketAddr::new([0, 0, 0, 0].into(), outside.port());
        let first = if leads_home {
            &[home][..]
        } else {
            &[home, outside]
        };
        stage.trust.lead(HOST, first);
        let near = format!("http://{HOST}:{}", port(&door));
        let second = Door::to(&stage.there.machine, true).await;
        let other = told_as(&second.origin);
        // Both are looked at together, and the name comes first.
        tells(&stage.there, &[&near, &other]);
        let mut both = Both::begins(None, door, stage, false).await;
        both.over(ACCOUNT).await;
        both.hears(1);
        let view = both.until("it answers", answers).await;
        assert_eq!(found(&view), [&*near, &*other]);
        let expected = if leads_home { &near } else { &other };
        assert_eq!(view.unencrypted.answers.as_deref(), Some(&**expected));
        both.says(true, false);
        both.over(expected).await;
        if !leads_home {
            assert_eq!(both.signed_at(&near), 0);
            continue;
        }

        // It was at home, and leads outside as well now.
        both.stage.trust.lead(HOST, &[home, outside]);
        both.door.open.send_replace(false);
        both.over(&other).await;
        let sent = both.signed_at(&near);
        assert!(sent > 0);
        both.door.open.send_replace(true);
        second.open.send_replace(false);
        both.over(ACCOUNT).await;
        assert_eq!(both.signed_at(&near), sent);
    }
}

#[tokio::test]
async fn an_encrypted_address_at_home_is_tried_without_a_question() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let (listener, port) = a_port().await;
    let near = format!("https://0.0.0.0:{port}");
    tells(&stage.there, &[&near]);
    let mut both = Both::begins(None, door, stage, false).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    let called = async {
        let (mut stream, _) = listener.accept().await.expect("a call");
        stream.read_u8().await.expect("a word")
    };
    let first = tokio::time::timeout(PATIENCE, called).await;
    assert_eq!(first.expect("in time"), 0x16, "a TLS handshake");
    let view = both.until("it is told", |view| !found(view).is_empty());
    assert_eq!(view.await.unencrypted, Unencrypted::default());
}

#[tokio::test]
async fn taken_back_it_also_ends_where_the_machine_tells_the_address_no_longer() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(None, door, stage, false).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.over(&near).await;
    tells(&both.stage.there, &[]);
    both.hears(2);
    both.until("it is gone", |view| found(view).is_empty())
        .await;
    both.says(false, false);
    both.over(ACCOUNT).await;
}

const SESSION: &str = "machine/oauth/token";
const TUNNEL: &str = "machine/api/preview/tunnel";

async fn heard(stage: &Stage, what: &str, times: usize) {
    let waiting = async {
        while stage.times(what) < times {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let heard = tokio::time::timeout(PATIENCE, waiting).await;
    heard.unwrap_or_else(|_| panic!("{what} was not asked"));
}

/// The machine at an address at home that the person said yes to, with the way over the account
/// behind it.
async fn at_home(stage: &Stage, door: &Door) -> (Gate, Yes, String, Machine) {
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    let near = told_as(&door.origin);
    let found = Found {
        origin: near.clone(),
        tailscale: false,
    };
    let yes = Yes::new(true);
    let first = Route::found(&found, &machine, &yes);
    let mut gate = Gate::by(
        first.clone(),
        vec![Route::over_connect(ACCOUNT, machine.clone())],
        stage.trust.clone(),
    );
    gate.open(first);
    (gate, yes, near, machine)
}

/// What a forwarded port carries holds on to the address it began at. The port itself stays, for the
/// way over the account.
#[tokio::test]
async fn taken_back_what_is_forwarded_there_ends_and_nothing_more_is_sent() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let (mut gate, yes, near, machine) = at_home(&stage, &door).await;
    let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
    let tell = Arc::new(move |seen| drop(tell.send(seen)));
    let (_inbox, inbox) = tokio::sync::mpsc::unbounded_channel();
    let run = tokio::spawn(forward::run(gate.keys(), Forward::Unprobed(0), inbox, tell));
    let Some(crate::browser::stream::Seen::Said(said)) = told.recv().await else {
        panic!("it said nothing");
    };
    let Some(Told::Listening(port)) = Told::read(&said) else {
        panic!("{said}");
    };
    let call = || tokio::net::TcpStream::connect(("127.0.0.1", port));
    let mut open = call().await.expect("a listener");
    heard(&stage, TUNNEL, 1).await;
    let pinned = gate.keys().pinned();

    yes.take_back();
    let read = tokio::time::timeout(PATIENCE, open.read(&mut [0])).await;
    assert!(matches!(read.expect("in time"), Ok(0) | Err(_)));
    assert!(!run.is_finished());
    // The session is good for long, and the client is still connected.
    let host = near.strip_prefix("http://").expect("plain");
    let signed = || {
        let signed = stage.there.signed.lock().expect("signed").clone();
        signed.iter().filter(|(at, _)| at == host).count()
    };
    let (before, sessions) = (signed(), stage.times(SESSION));
    assert!(before > 0 && sessions == 1);
    let request = Request::builder().uri("/api/anything");
    let refused = pinned.request(request, Bytes::new(), true).await;
    assert!(matches!(refused, Err(Unanswered::NotSent(_))));
    assert_eq!((signed(), stage.times(SESSION)), (before, sessions));

    // Over the account it goes on. A connection has had a session, and with it the machine's address.
    machine.pass().await.expect("a session");
    gate.open(gate.routes()[1].clone());
    let _open = call().await.expect("the same listener");
    heard(&stage, TUNNEL, 2).await;
    assert_eq!(signed(), before);
}

/// The yes ends while the account is asked for the code that opens the machine there.
#[tokio::test]
async fn taken_back_a_request_that_waits_for_a_session_sends_no_code() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let (gate, yes, ..) = at_home(&stage, &door).await;
    let held = Arc::new(tokio::sync::Semaphore::new(0));
    { stage.there.held.lock().expect("what waits") }.insert(asked_for(), Arc::clone(&held));
    let pinned = gate.keys().pinned();
    let waits = tokio::spawn(async move {
        let request = Request::builder().uri("/api/anything");
        pinned.request(request, Bytes::new(), true).await
    });
    heard(&stage, &asked_for(), 1).await;
    yes.take_back();
    let refused = tokio::time::timeout(PATIENCE, waits).await;
    let refused = refused.expect("at once").expect("no panic");
    assert!(matches!(refused, Err(Unanswered::NotSent(_))));
    held.add_permits(1);
    assert_eq!(stage.times(SESSION), 0);
}
