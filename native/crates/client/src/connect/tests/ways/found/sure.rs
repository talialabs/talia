//! Which connections the machine's word about its addresses counts over, and what is kept of the
//! addresses that an app from before took.

use futures_util::FutureExt as _;

use super::unencrypted::{leading, port};
use super::*;
use crate::client::{Event, News};
use crate::connect::Yes;
use crate::offline::headline;
use crate::routes::{Found, read_over_ssh};
use crate::{linked, network};

const HOST: &str = "100.80.1.2";

impl Both {
    /// Hears what the machine tells now, and waits until that is over. What the app is told of its
    /// addresses then, and whether that some are not shown.
    async fn has_heard(&mut self, number: u64) -> (Value, bool) {
        self.hears(number);
        let heard = async {
            loop {
                let event = self.client.next_event().await.expect("an event");
                if let Event::Streamed { number: one, news } = event
                    && one == number
                    && let News::Values(values) = news
                {
                    let config = &values[0]["config"];
                    return (config["directEndpoints"].clone(), network::withheld(config));
                }
            }
        };
        let heard = tokio::time::timeout(PATIENCE, heard).await;
        heard.expect("it is heard in time")
    }

    /// What the machine answers about a pairing with another one.
    async fn offered(&mut self, number: u64) -> linked::Offer {
        let call = linked::pair("elsewhere");
        self.client.act(Action::Call { number, call });
        let answered = async {
            let mut withheld = false;
            loop {
                match self.client.next_event().await.expect("an event") {
                    Event::OfferWithheld => withheld = true,
                    Event::Answered {
                        number: one,
                        answer,
                    } if one == number => return (answer.expect("an answer"), withheld),
                    _ => {}
                }
            }
        };
        let answer = tokio::time::timeout(PATIENCE, answered).await;
        let (answer, withheld) = answer.expect("in time");
        let offer = linked::Offer::of(&answer).expect("an offer");
        linked::Offer { withheld, ..offer }
    }

    /// What is on the disk, as an app from before writes it, with these addresses more.
    fn as_before(&self, more: &[&str]) {
        let file = file_of(self.stage.folder.path()).expect("the addresses are kept");
        let text = std::fs::read(&file).expect("the file");
        let mut all: Value = serde_json::from_slice(&text).expect("JSON");
        let mark = all.as_object_mut().expect("an object").remove("sure");
        assert_eq!(mark, Some(json!(true)));
        let mark = all.as_object_mut().expect("an object").remove("checked");
        assert_eq!(mark, Some(json!(true)));
        let found = all["told"]["found"].as_array_mut().expect("a list");
        for origin in more {
            found.push(json!({"origin": origin, "tailscale": origin.contains(HOST)}));
        }
        std::fs::write(file, all.to_string()).expect("written");
    }

    /// The same after a later app, which took only sure ones and kept all that was there.
    fn as_between(&self) {
        let file = file_of(self.stage.folder.path()).expect("the addresses are kept");
        let text = std::fs::read(&file).expect("the file");
        let mut all: Value = serde_json::from_slice(&text).expect("JSON");
        all["sure"] = true.into();
        std::fs::write(file, all.to_string()).expect("written");
    }

    /// What is on the disk of the addresses that the machine told.
    fn kept_addresses(&self) -> String {
        let file = file_of(self.stage.folder.path()).expect("the addresses are kept");
        std::fs::read_to_string(file).expect("the file")
    }
}

fn file_of(folder: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut all = std::fs::read_dir(folder).ok()?.flatten();
    all.find_map(|one| match one.file_name() == "found.json" {
        true => Some(one.path()),
        false => file_of(&one.path()),
    })
}

/// The app offers them to others: in a link that lets a device in, and to another machine.
#[tokio::test]
async fn the_app_is_told_only_of_those_that_it_may_offer() {
    let stage = Stage::new().await;
    let own = Door::to(&stage.there.machine, false).await;
    let door = Door::to(&stage.there.machine, false).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(Some(&own), door, stage, false).await;
    both.over(ACCOUNT).await;
    let all = json!([{"httpBaseUrl": near, "kind": "lan"}]);
    assert_eq!(both.has_heard(1).await, (all.clone(), false));
    both.door.open.send_replace(true);
    both.client.act(Action::RetryNow);
    both.over(&near).await;
    assert_eq!(both.has_heard(2).await, (Value::Null, true));
    tells(&both.stage.there, &[]);
    assert_eq!(both.has_heard(3).await, (Value::Null, false));
    tells(&both.stage.there, &[&near]);
    // At an address of this computer itself nobody is in between.
    own.open.send_replace(true);
    both.client.act(Action::RetryNow);
    both.over(&own.origin).await;
    assert_eq!(both.has_heard(4).await, (all, false));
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

/// The first start after an app from before: a plain address at home is used as it was, and nothing
/// changes in what the person saved, put in order or allowed. The others are told again.
#[tokio::test]
async fn of_what_an_app_from_before_kept_only_the_plain_ones_at_home_stay() {
    let mut stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    let (_listener, other) = encrypted().await;
    let (silent, port) = a_port().await;
    let there = silent.local_addr().expect("an address");
    stage.trust = Trust::leading(&[HOST], there, &[there.ip()]);
    let of_tailscale = format!("http://{HOST}:{port}");
    tells(&stage.there, &[&near]);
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
    both.as_before(&[&other, "https://desk.tail1234.ts.net", &of_tailscale]);

    // It is over the account once, to hear which addresses are the machine's.
    both.start_again(None, true).await;
    both.over(ACCOUNT).await;
    let sent = both.signed_at(&near);
    let view = both.until("the end", |_| true).await;
    assert_eq!(found(&view), [&*near]);
    both.hears(1);
    both.over(&near).await;
    assert!(both.signed_at(&near) > sent);
    let view = both.until("the end", |_| true).await;
    assert_eq!(found(&view), [&*near]);
    assert_eq!(view.found.order, order);
    assert!(view.unencrypted.allowed);
    assert!(silent.accept().now_or_never().is_none(), "it was called");
    both.on_disk().await;
    let kept = both.kept_addresses();
    assert!(!kept.contains(&other) && !kept.contains("ts.net") && !kept.contains(HOST));

    // The next start begins there.
    let sockets = both.stage.times("machine/ws");
    both.start_again(None, true).await;
    both.over(&near).await;
    assert_eq!(both.stage.times("machine/ws"), sockets + 1);

    tells(&both.stage.there, &[&near, &other]);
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

/// A machine with an address at home, and one more that an app from before kept and that the machine
/// does not tell. Nothing was heard since, and the app starts.
async fn with_one_more(own: Option<&Door>) -> (Both, String, Door) {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let more = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(own, door, stage, true).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.over(&near).await;
    both.on_disk().await;
    both.as_before(&[&told_as(&more.origin)]);
    (both, near, more)
}

#[tokio::test]
async fn one_at_home_from_before_goes_when_the_machine_does_not_tell_it_over_the_account() {
    let (mut both, near, more) = with_one_more(None).await;
    let more = told_as(&more.origin);
    let sent = both.signed_at(&more);
    both.start_again(None, true).await;
    both.over(ACCOUNT).await;
    let view = both.until("the end", |_| true).await;
    assert_eq!(found(&view), [&*near, &*more]);
    // The app goes back by itself.
    both.hears(1);
    both.until("the other one goes", |view| found(view) == [&*near])
        .await;
    both.over(&near).await;
    both.on_disk().await;
    let kept = both.kept_addresses();
    assert!(kept.contains(&near) && !kept.contains(&more));
    assert_eq!(both.signed_at(&more), sent);
}

/// An app in between kept it, and wrote down that it takes only sure ones. This one is started and
/// writes, and is started once more before the machine has told anything.
#[tokio::test]
async fn one_that_an_app_in_between_kept_is_looked_at_as_well_however_often_it_starts() {
    let (mut both, near, more) = with_one_more(None).await;
    let more = told_as(&more.origin);
    both.as_between();
    for order in [[&*near, ACCOUNT, &*more], [&*more, ACCOUNT, &*near]] {
        both.start_again(None, true).await;
        both.over(ACCOUNT).await;
        let order: Vec<String> = order.map(str::to_owned).into();
        both.client.act(Action::NewOrder(order.clone()));
        both.until("the order", |view| view.found.order == order)
            .await;
        both.on_disk().await;
        let kept: Value = serde_json::from_str(&both.kept_addresses()).expect("JSON");
        assert_eq!(
            (&kept["sure"], &kept["checked"]),
            (&json!(true), &json!(false))
        );
    }
    let sent = both.signed_at(&more);
    both.start_again(None, true).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.until("it goes", |view| found(view) == [&*near]).await;
    both.on_disk().await;
    let kept: Value = serde_json::from_str(&both.kept_addresses()).expect("JSON");
    assert_eq!(kept["checked"], true);
    assert_eq!(both.signed_at(&more), sent);
}

/// The person pairs with it directly: before the machine has told its addresses, or after it told
/// none. The next list over the account says whether it stays.
#[tokio::test]
async fn one_that_is_paired_directly_meanwhile_stays_only_if_the_machine_tells_it() {
    for (has_none_told, is_its) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut both, near, more) = with_one_more(None).await;
        let more = told_as(&more.origin);
        let tells_these = |both: &Both| match is_its {
            true => tells(&both.stage.there, &[&near, &more]),
            false => tells(&both.stage.there, &[&near]),
        };
        both.start_again(None, true).await;
        both.over(ACCOUNT).await;
        if has_none_told {
            tells(&both.stage.there, &[]);
            both.has_heard(1).await;
            both.over(&near).await;
        }
        both.client.act(Action::PairDirectly(more.clone()));
        both.until("it is paired", |view| view.found.is_paired(&more))
            .await;
        let kept = |both: &Both| {
            let kept = both.stage.store().direct_ways(MACHINE).ways;
            let kept = kept.iter().map(|one| (one.found.origin.clone(), one.sure));
            kept.collect::<Vec<_>>()
        };
        assert_eq!(kept(&both), [(more.clone(), false)]);

        tells_these(&both);
        if has_none_told {
            both.start_again(None, true).await;
            both.over(ACCOUNT).await;
        }
        both.hears(2);
        let decided = async {
            while kept(&both).contains(&(more.clone(), false)) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let decided = tokio::time::timeout(PATIENCE, decided).await;
        decided.expect("the list decides");
        let stays = is_its.then(|| (more.clone(), true));
        assert_eq!(kept(&both), Vec::from_iter(stays), "{has_none_told}");
        let view = both.until("the view", |_| true).await;
        assert_eq!(view.found.is_paired(&more), is_its);
    }
}

/// An app in between kept one at home from before, and one of Tailscale that it had heard itself. The
/// second is in no doubt, and so nor is what it is given before the machine has told its list.
#[tokio::test]
async fn one_of_tailscale_beside_one_from_before_stays_paired() {
    let mut stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    stage.trust = leading(&[HOST], &door, true);
    let near = format!("http://{HOST}:{}", port(&door));
    let told = json!([{"httpBaseUrl": near, "kind": "tailnet"}]);
    *stage.there.endpoints.lock().expect("the addresses") = Some(told);
    let mut both = Both::over_these(None, door, stage, true).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.over(&near).await;
    both.on_disk().await;
    let (_silent, at_home) = a_port().await;
    let at_home = format!("http://0.0.0.0:{at_home}");
    both.as_before(&[&at_home]);
    both.as_between();

    both.start_again(None, true).await;
    let connected = |view: &View| matches!(view.connection, State::Connected { .. });
    both.until("it is connected", connected).await;
    both.client.act(Action::PairDirectly(near.clone()));
    both.until("it is paired", |view| view.found.is_paired(&near))
        .await;
    both.start_again(None, true).await;
    let kept = both.stage.store().direct_ways(MACHINE).ways;
    let kept: Vec<_> = { kept.iter() }
        .map(|one| (&*one.found.origin, one.sure))
        .collect();
    assert_eq!(kept, [(&*near, true)]);
    // The one at home still is, so the list is asked for, and then the app goes back.
    let kept: Value = serde_json::from_str(&both.kept_addresses()).expect("JSON");
    assert!(both.kept_addresses().contains(&at_home) && kept["checked"] != true);
    both.hears(1);
    both.until("the one at home goes", |view| found(view) == [&*near])
        .await;
    both.over(&near).await;
    let view = both.until("the view", |_| true).await;
    assert!(view.found.is_paired(&near));
}

/// A list without any address says nothing of those that are there.
#[tokio::test]
async fn an_empty_list_takes_none_from_before_away() {
    let (mut both, near, more) = with_one_more(None).await;
    tells(&both.stage.there, &[]);
    both.start_again(None, true).await;
    both.over(ACCOUNT).await;
    both.has_heard(1).await;
    both.over(&near).await;
    let view = both.until("the end", |_| true).await;
    assert_eq!(found(&view), [&*near, &*told_as(&more.origin)]);
}

/// The person's own address is in front of the account, and the found one in front of that.
#[tokio::test]
async fn the_account_is_asked_also_while_an_address_before_it_is_in_use() {
    let stage = Stage::new().await;
    let own = Door::to(&stage.there.machine, false).await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(Some(&own), door, stage, true).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.over(&near).await;
    let order = vec![near.clone(), own.origin.clone(), ACCOUNT.to_owned()];
    both.client.act(Action::NewOrder(order.clone()));
    both.until("the order", |view| view.found.order == order)
        .await;
    both.on_disk().await;
    both.as_before(&[]);
    own.open.send_replace(true);
    let asked = both.stage.times(&asked_for());
    both.start_again(Some(&own), true).await;
    both.over(&own.origin).await;
    both.hears(1);
    both.client.act(Action::RetryNow);
    both.over(&near).await;
    assert!(both.stage.times(&asked_for()) > asked);
}

pub(super) fn tunnel_is_off() -> Value {
    json!({
        "_tag": "RelayEnvironmentEndpointUnavailableError", "traceId": "trace-1",
        "reason": "endpoint_request_failed", "endpointFailure": "tunnel_down",
        "endpointStatus": 530,
    })
}

/// The machine at its address in Tailscale, which was told and is in use.
async fn over_tailscale() -> (Both, String) {
    let mut stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    stage.trust = leading(&[HOST], &door, true);
    let near = format!("http://{HOST}:{}", port(&door));
    let told = json!([{"httpBaseUrl": near, "kind": "tailnet"}]);
    *stage.there.endpoints.lock().expect("the addresses") = Some(told);
    let mut both = Both::over_these(None, door, stage, true).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.over(&near).await;
    both.on_disk().await;
    (both, near)
}

#[tokio::test]
async fn one_of_tailscale_from_before_is_used_once_it_is_told_again() {
    let (mut both, near) = over_tailscale().await;
    both.as_before(&[]);
    let sent = both.signed_at(&near);
    both.start_again(None, true).await;
    both.over(ACCOUNT).await;
    let view = both.until("the end", |_| true).await;
    assert!(found(&view).is_empty());
    both.on_disk().await;
    assert!(!both.kept_addresses().contains(HOST));
    assert_eq!(both.signed_at(&near), sent);
    both.hears(1);
    both.over(&near).await;
    // And from now on it stays.
    both.on_disk().await;
    both.start_again(None, true).await;
    both.over(&near).await;
}

/// The machine's tunnel is off, and the one other address that was known is to be told again.
#[tokio::test]
async fn while_it_cannot_be_told_again_the_app_says_what_is_the_matter() {
    let (listener, other) = encrypted().await;
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, false).await;
    tells(&stage.there, &[&other]);
    let mut at_encrypted = Both::over_these(None, door, stage, true).await;
    at_encrypted.over(ACCOUNT).await;
    at_encrypted.hears(1);
    at_encrypted
        .until("it is told", |view| found(view) == [&*other])
        .await;
    at_encrypted.on_disk().await;
    let (at_tailscale, _) = over_tailscale().await;
    for mut both in [at_encrypted, at_tailscale] {
        both.as_before(&[]);
        let off = (502, tunnel_is_off());
        { both.stage.there.instead.lock().expect("instead") }.insert(asked_for(), off);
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
    drop(listener);
}

/// Over which kinds of way the app offers to others the addresses that the machine tells.
#[tokio::test]
async fn over_each_kind_of_way_it_is_known_whether_they_are_offered() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    let paired = |saved: &str, origin: &str| {
        let session = Session {
            origin: origin.to_owned(),
            environment_id: MACHINE.to_owned(),
            label: "A machine".to_owned(),
            token: PAIRED.into(),
        };
        Route::paired(saved, session)
    };
    let by_hand = |origin: &str| paired(origin, origin);
    let itself = |origin: &str, tailscale: bool| {
        let origin = origin.to_owned();
        let found = Found {
            origin,
            tailscale,
            held: false,
            sure: false,
            account_only: false,
        };
        Route::found(&found, &machine, &Yes::new(true))
    };
    let own = Session {
        token: "DPoP made-up".into(),
        origin: "http://192.168.1.20:4773".to_owned(),
        environment_id: MACHINE.to_owned(),
        label: "A machine".to_owned(),
    };
    let own = Route::paired_with(&own.origin, own.clone(), Some(&account.device_key()));
    let learned = |origin: &str, held: bool| {
        let found = Found {
            origin: origin.to_owned(),
            tailscale: true,
            held,
            sure: false,
            account_only: false,
        };
        let own = own.own_by_key().expect("a bound one");
        Route::learned(&found, own.unopened(&found, &Yes::new(true)))
    };
    let inside_ssh = |origin: &str| {
        let session = Session {
            origin: "http://127.0.0.1:4773".to_owned(),
            environment_id: MACHINE.to_owned(),
            label: "A machine".to_owned(),
            token: PAIRED.into(),
        };
        let key = account.device_key();
        let own = Route::paired_with("http://made-up.ssh.invalid", session, Some(&key));
        let told = json!([{"httpBaseUrl": origin, "kind": "tailnet"}]);
        let found = read_over_ssh(&told).remove(0);
        let giver = own.giver().expect("over SSH");
        Route::learned(&found, giver.unopened(&found, &Yes::new(true)))
    };
    for (what, way, are_offered) in [
        (
            "SSH",
            paired("http://made-up.ssh.invalid", "http://127.0.0.1:4773"),
            true,
        ),
        ("this computer", by_hand("http://127.0.0.1:4773"), true),
        ("HTTPS", by_hand("https://box.example.org"), true),
        ("home, by hand", by_hand("http://192.168.1.20:4773"), false),
        (
            "Tailscale, by hand",
            by_hand("http://100.80.1.2:4773"),
            false,
        ),
        (
            "Tailscale's name, by hand",
            by_hand("http://desk.tail1234.ts.net:4773"),
            false,
        ),
        (
            "the account",
            Route::over_connect(ACCOUNT, machine.clone()),
            true,
        ),
        (
            "Tailscale, found",
            itself("http://100.80.1.2:4773", true),
            true,
        ),
        (
            "home, found",
            itself("http://192.168.1.20:4773", false),
            false,
        ),
        (
            "HTTPS, learned over HTTPS",
            learned("https://box.example.org", false),
            true,
        ),
        (
            "Tailscale's HTTPS, learned at home",
            learned("https://desk.tail1234.ts.net", true),
            false,
        ),
        (
            "Tailscale, learned",
            learned("http://100.80.1.2:4773", false),
            false,
        ),
        (
            "Tailscale, learned over SSH",
            inside_ssh("http://100.80.1.2:4773"),
            false,
        ),
        (
            "Tailscale's HTTPS, learned over SSH",
            inside_ssh("https://desk.tail1234.ts.net"),
            true,
        ),
        (
            "home, learned",
            learned("http://192.168.1.20:4773", false),
            false,
        ),
    ] {
        assert_eq!(!way.is_plain(), are_offered, "{what}");
        // What links the machine goes nowhere where nothing encrypts it.
        let gate = Gate::by(way, Vec::new(), Trust::default());
        let is_at_home = what.starts_with("home, ") && what != "home, by hand";
        assert_eq!(gate.keys().protected().is_empty(), is_at_home, "{what}");
    }
}

/// Where another machine is, and a code for it.
#[tokio::test]
async fn an_offer_to_pair_with_another_machine_is_not_taken_from_an_unencrypted_way() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, false).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(None, door, stage, false).await;
    both.over(ACCOUNT).await;
    both.has_heard(1).await;
    let sure = both.offered(2).await;
    assert_eq!(sure.urls, ["https://tide.example.org"]);
    assert!(sure.credential.is_some() && !sure.withheld);

    both.door.open.send_replace(true);
    both.client.act(Action::RetryNow);
    both.over(&near).await;
    let offer = both.offered(3).await;
    assert!(offer.withheld && offer.urls.is_empty() && offer.credential.is_none());
    assert_eq!(offer.label, "Tide");
    let ended =
        tokio::task::spawn_blocking(move || linked::dial_blocking(Some(&offer), "elsewhere", None));
    let ended = ended.await.expect("it ends");
    assert!(matches!(ended, linked::Dialled::Withheld));
}
