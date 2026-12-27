//! Which connections the machine's word about its addresses counts over, and what is kept of the
//! addresses that an app from before took.

use super::unencrypted::{leading, port};
use super::*;
use crate::client::Event;
use crate::offline::headline;

impl Both {
    /// Hears what the machine tells now, and waits until that is over.
    async fn has_heard(&mut self, number: u64) {
        self.hears(number);
        let heard = async {
            loop {
                let event = self.client.next_event().await.expect("an event");
                if matches!(event, Event::Streamed { number: one, .. } if one == number) {
                    return;
                }
            }
        };
        let heard = tokio::time::timeout(PATIENCE, heard).await;
        heard.expect("it is heard in time");
    }

    /// What is on the disk, as an app from before writes it, with these addresses more.
    fn as_before(&self, more: &[&str]) {
        let file = file_of(self.stage.folder.path()).expect("the addresses are kept");
        let text = std::fs::read(&file).expect("the file");
        let mut all: Value = serde_json::from_slice(&text).expect("JSON");
        let mark = all.as_object_mut().expect("an object").remove("sure");
        assert_eq!(mark, Some(json!(true)));
        let found = all["told"]["found"].as_array_mut().expect("a list");
        for origin in more {
            found.push(json!({"origin": origin, "tailscale": false}));
        }
        std::fs::write(file, all.to_string()).expect("written");
    }
}

fn file_of(folder: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut all = std::fs::read_dir(folder).ok()?.flatten();
    all.find_map(|one| match one.file_name() == "found.json" {
        true => Some(one.path()),
        false => file_of(&one.path()),
    })
}

/// An encrypted address where nobody answers. It is taken for as long as the listener is there.
async fn encrypted() -> (tokio::net::TcpListener, String) {
    let (listener, port) = a_port().await;
    (listener, format!("https://0.0.0.0:{port}"))
}

#[tokio::test]
async fn over_a_plain_connection_at_home_no_address_comes_and_none_goes() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    let (_listener, other) = encrypted().await;
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(None, door, stage, false).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.over(&near).await;
    tells(&both.stage.there, &[&other]);
    both.has_heard(2).await;
    let view = both.until("the end", |_| true).await;
    assert_eq!(found(&view), [&*near]);

    // Over the account it counts.
    both.door.open.send_replace(false);
    both.over(ACCOUNT).await;
    both.until("what it tells now", |view| found(view) == [&*other])
        .await;
}

/// The same at an address with a pairing of its own.
#[tokio::test]
async fn over_its_own_plain_address_none_goes() {
    let stage = Stage::new().await;
    let own = Door::to(&stage.there.machine, false).await;
    let door = Door::to(&stage.there.machine, false).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(Some(&own), door, stage, false).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.until("it is told", |view| found(view) == [&*near])
        .await;
    own.open.send_replace(true);
    both.client.act(Action::RetryNow);
    both.over(&own.origin).await;
    tells(&both.stage.there, &[]);
    both.has_heard(2).await;
    let view = both.until("the end", |_| true).await;
    assert_eq!(found(&view), [&*near]);
}

#[tokio::test]
async fn over_tailscale_they_come_and_go() {
    const HOST: &str = "100.80.1.2";
    let mut stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    stage.trust = leading(&[HOST], &door, true);
    let near = format!("http://{HOST}:{}", port(&door));
    let (_listener, other) = encrypted().await;
    let mut all = json!([{"httpBaseUrl": near, "kind": "tailnet"}]);
    *stage.there.endpoints.lock().expect("the addresses") = Some(all.clone());
    let mut both = Both::begins(None, door, stage, false).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.over(&near).await;
    let list = all.as_array_mut().expect("a list");
    list.push(json!({"httpBaseUrl": other, "kind": "lan"}));
    *both.stage.there.endpoints.lock().expect("the addresses") = Some(all);
    both.hears(2);
    both.until("one more", |view| found(view) == [&*near, &*other])
        .await;

    // It is told no longer: it goes, and the connection stays while it holds.
    let sockets = both.stage.times("machine/ws");
    tells(&both.stage.there, &[]);
    both.hears(3);
    let gone = |view: &View| found(view).is_empty();
    let view = both.until("they are gone", gone).await;
    assert!(matches!(view.connection, State::Connected { .. }));
    assert_eq!(both.stage.times("machine/ws"), sockets);
}

/// The first start after an app from before: the numbers at home and of Tailscale are used as they
/// were, and nothing changes in what the person saved, put in order or allowed. An encrypted address
/// comes back once the machine tells it over the account.
#[tokio::test]
async fn of_what_an_app_from_before_kept_the_encrypted_ones_are_told_again() {
    const HOST: &str = "100.80.1.2";
    for at_home in [true, false] {
        let mut stage = Stage::new().await;
        let door = Door::to(&stage.there.machine, true).await;
        let (_listener, other) = encrypted().await;
        let (near, kind) = if at_home {
            (told_as(&door.origin), "lan")
        } else {
            stage.trust = leading(&[HOST], &door, true);
            (format!("http://{HOST}:{}", port(&door)), "tailnet")
        };
        let told = json!({"httpBaseUrl": near, "kind": kind});
        *stage.there.endpoints.lock().expect("the addresses") = Some(json!([told]));
        let mut both = Both::over_these(None, door, stage, true).await;
        both.over(ACCOUNT).await;
        both.hears(1);
        both.over(&near).await;
        let order = vec![near.clone(), ACCOUNT.to_owned()];
        both.client.act(Action::NewOrder(order.clone()));
        both.until("the order", |view| view.found.order == order)
            .await;
        both.on_disk().await;
        let folder = both.stage.folder.path().join("app");
        let saved = || {
            let read = |name: &str| std::fs::read(folder.join(name)).expect(name);
            (read("sessions.json"), read("unencrypted.json"))
        };
        let before = saved();
        both.as_before(&[&other, "https://desk.tail1234.ts.net"]);

        // Nothing is heard in this run yet.
        both.start_again(None, true).await;
        both.over(&near).await;
        let view = both.until("the end", |_| true).await;
        assert_eq!(found(&view), [&*near]);
        assert_eq!(view.found.order, order);
        assert!(view.unencrypted.allowed);

        let all = json!([told, {"httpBaseUrl": other, "kind": "lan"}]);
        *both.stage.there.endpoints.lock().expect("the addresses") = Some(all);
        both.door.open.send_replace(false);
        both.over(ACCOUNT).await;
        both.hears(1);
        let both_of_them = |view: &View| found(view) == [&*near, &*other];
        both.until("it is told again", both_of_them).await;
        both.on_disk().await;
        both.start_again(None, true).await;
        both.over(ACCOUNT).await;
        both.until("it is kept", both_of_them).await;
        assert!(saved() == before, "what the person saved is another");
    }
}

/// The machine's tunnel is off, and the one other address that was known is to be told again.
#[tokio::test]
async fn while_it_cannot_be_told_again_the_app_says_what_is_the_matter() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, false).await;
    let (_listener, other) = encrypted().await;
    tells(&stage.there, &[&other]);
    let mut both = Both::over_these(None, door, stage, true).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.until("it is told", |view| found(view) == [&*other])
        .await;
    both.on_disk().await;
    both.as_before(&[]);
    let off = json!({
        "_tag": "RelayEnvironmentEndpointUnavailableError", "traceId": "trace-1",
        "reason": "endpoint_request_failed", "endpointFailure": "tunnel_down", "endpointStatus": 530,
    });
    { both.stage.there.instead.lock().expect("instead") }.insert(asked_for(), (502, off));
    both.start_again(None, true).await;
    let waits = |view: &View| matches!(view.connection, State::Waiting { .. });
    let view = both.until("it is away", waits).await;
    assert!(found(&view).is_empty());
    let State::Waiting { reason, .. } = view.connection else {
        unreachable!()
    };
    assert_eq!(
        headline("Workshop", &reason),
        "Workshop's tunnel is offline"
    );
}
