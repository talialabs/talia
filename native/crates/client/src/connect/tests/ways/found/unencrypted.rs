//! Addresses that nothing encrypts wait for the person's yes. Until then whoever is there is asked
//! who it is, and is sent nothing that opens anything.

use tokio::io::AsyncReadExt as _;

use super::*;
use crate::client::Unencrypted;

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
    view.unencrypted.answers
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
