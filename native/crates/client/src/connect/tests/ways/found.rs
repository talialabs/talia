//! The addresses that a machine of the account tells itself. A door stands for one; it is told with
//! the number that every computer has beside 127.0.0.1, as an address of the machine alone.

use std::collections::{HashMap, HashSet};

use super::*;
use crate::Follow;
use crate::keys::Gate;
use crate::settings;

mod direct;
mod learned;
mod unencrypted;

const DESCRIPTION: &str = "machine/.well-known/t3/environment";

fn told_as(origin: &str) -> String {
    origin.replace("127.0.0.1", "0.0.0.0")
}

fn tells(there: &StandIn, origins: &[&str]) {
    let one = |origin: &&str| json!({"httpBaseUrl": origin, "kind": "lan"});
    let all = origins.iter().map(one).collect();
    *there.endpoints.lock().expect("the addresses") = Some(all);
}

impl Both {
    /// [`Both::begins`] with the person's yes to addresses that are not encrypted.
    async fn over_these(own: Option<&Door>, door: Door, stage: Stage, kept: bool) -> Self {
        let both = Self::begins(own, door, stage, kept).await;
        both.says(true, kept);
        both
    }

    /// What the person says to addresses that are not encrypted.
    fn says(&self, yes: bool, kept: bool) {
        if kept {
            let store = self.stage.store();
            assert!(store.allow_unencrypted(MACHINE, yes).expect("written"));
        }
        self.client.act(Action::AllowUnencrypted(yes));
    }

    /// As [`Both::by`], beginning with these ways.
    async fn begins(own: Option<&Door>, door: Door, stage: Stage, kept: bool) -> Self {
        *stage.there.paired.lock().expect("the token") = Some(PAIRED.to_owned());
        let account = stage.signed_in().await;
        let mut both = Self {
            client: Client::launch_by(
                Gate::by(
                    Route::over_connect(ACCOUNT, stage.machine(&account).await),
                    Vec::new(),
                    stage.trust.clone(),
                ),
                None,
                || {},
            )
            .expect("a thread"),
            stage,
            account,
            door,
        };
        if own.is_some() || kept {
            both.start_again(own, kept).await;
        }
        both
    }

    /// Everything that is to be kept is written.
    async fn on_disk(&mut self) {
        let written = self.client.keep_now();
        // The sender goes once it is on the disk.
        let on_disk = tokio::task::spawn_blocking(move || written.recv());
        let _ = on_disk.await.expect("no panic");
    }

    /// The app starts anew and knows of one way so far.
    fn start_with(&mut self, first: Route, own: &Door) {
        let session = Session {
            origin: own.origin.clone(),
            environment_id: MACHINE.to_owned(),
            label: "A machine".to_owned(),
            token: PAIRED.into(),
        };
        let kept = Some((&session, self.stage.store()));
        let client = Client::start_over(first, Vec::new(), kept, || {});
        self.client = client.expect("a thread");
    }

    async fn start_again(&mut self, own: Option<&Door>, kept: bool) {
        let machine = self.stage.machine(&self.account).await;
        let account = Route::over_connect(ACCOUNT, machine);
        let session = Session {
            origin: own.map_or(ACCOUNT, |own| &own.origin).to_owned(),
            environment_id: MACHINE.to_owned(),
            label: "A machine".to_owned(),
            token: PAIRED.into(),
        };
        let store = self.stage.store();
        if kept {
            store.save(&session).expect("saved");
        }
        let mut ways: Vec<Route> = own.map(|own| own.paired(PAIRED)).into_iter().collect();
        ways.push(account);
        let others = ways.split_off(1);
        let kept = kept.then_some((&session, store));
        let client = Client::start_over(ways.remove(0), others, kept, || {});
        self.client = client.expect("a thread");
    }

    /// Asks for the configuration, in which the machine tells its addresses.
    fn hears(&self, number: u64) {
        let follow = Follow::always(settings::SUBSCRIBE, json!({}));
        self.client.act(Action::Follow { number, follow });
    }

    /// The connection ends, and the next one is over this way.
    async fn connects_again(&mut self, saved: &str) {
        let before = self.stage.times("machine/ws");
        self.stage.there.ends_sockets();
        let there = Arc::clone(&self.stage.there);
        self.until("another connection", |view| {
            matches!(view.connection, State::Connected { .. }) && there.count("machine/ws") > before
        })
        .await;
        self.over(saved).await;
    }

    /// How often something that opens the machine was sent to it at this address.
    fn signed_at(&self, origin: &str) -> usize {
        let host = origin.strip_prefix("http://").expect("plain");
        let signed = self.stage.there.signed.lock().expect("signed").clone();
        signed.iter().filter(|(at, _)| at == host).count()
    }

    /// What opens the machine at one address was sent to no other. How many addresses there were.
    fn each_has_its_own(&self) -> usize {
        let signed = self.stage.there.signed.lock().expect("signed").clone();
        let mut by_host: HashMap<String, HashSet<String>> = HashMap::new();
        for (host, sent) in signed {
            by_host.entry(host).or_default().insert(sent);
        }
        let all: HashSet<&String> = by_host.values().flatten().collect();
        assert_eq!(all.len(), by_host.values().map(HashSet::len).sum::<usize>());
        by_host.len()
    }
}

fn found(view: &View) -> Vec<&str> {
    { view.found.found.iter() }
        .map(|one| &*one.origin)
        .collect()
}

#[tokio::test]
async fn an_address_the_machine_tells_is_used_and_forgotten() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    // The one of this computer names whichever computer opens it.
    tells(&stage.there, &[&door.origin, &near]);
    let mut both = Both::over_these(None, door, stage, false).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    let mut broke = false;
    let view = both
        .until("the address it told", |view| {
            broke |= !matches!(view.connection, State::Connected { .. });
            view.way.as_ref().is_some_and(|way| way.saved == near)
        })
        .await;
    assert!(!broke, "the connection ended before the next one was open");
    assert_eq!(found(&view), [&*near]);
    assert_eq!(view.way.expect("a way").origin, near);
    assert_eq!(both.each_has_its_own(), 2);
    assert_eq!(both.stage.times("machine/oauth/token"), 2);

    // It is told no longer: it goes, and the connection stays while it holds.
    let sockets = both.stage.times("machine/ws");
    tells(&both.stage.there, &[]);
    both.hears(2);
    let gone = |view: &View| view.found.found.is_empty();
    let view = both.until("it is gone", gone).await;
    assert!(matches!(view.connection, State::Connected { .. }));
    assert_eq!(both.stage.times("machine/ws"), sockets);
    both.door.open.send_replace(false);
    both.over(ACCOUNT).await;
}

#[tokio::test]
async fn another_machine_at_an_address_it_tells_is_sent_nothing() {
    let stage = Stage::new().await;
    let other = StandIn::start().await;
    *other.claims.lock().expect("the claim") = Some("environment-9".to_owned());
    let door = Door::to(&other.machine, true).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(None, door, stage, false).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.until("it is told", |view| !found(view).is_empty())
        .await;
    for looked in 1..=2 {
        let again = async {
            while other.count(DESCRIPTION) < looked {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let again = tokio::time::timeout(PATIENCE, again).await;
        again.expect("it is looked at");
        both.client.act(Action::RetryNow);
    }
    both.over(ACCOUNT).await;
    let heard = other.heard.lock().expect("heard").clone();
    assert!(heard.iter().all(|one| one == DESCRIPTION), "{heard:?}");
    // Nor is the account asked for a way in, while the machine is not there.
    assert_eq!(both.stage.times(&asked_for()), 1);
}

#[tokio::test]
async fn they_go_with_the_way_over_the_account() {
    let stage = Stage::new().await;
    let own = Door::to(&stage.there.machine, false).await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(Some(&own), door, stage, false).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.over(&near).await;
    both.account.sign_out();
    both.has_ways(own.paired(PAIRED), None);
    let away = |view: &View| matches!(view.connection, State::Waiting { .. });
    both.until("the wait for its own way", away).await;
    let before = both.signed_at(&near);
    own.open.send_replace(true);
    both.client.act(Action::RetryNow);
    both.over(&own.origin).await;
    assert_eq!(both.signed_at(&near), before);
    assert_eq!(both.each_has_its_own(), 3);
}

/// The person put Talia Connect before the other ways.
#[tokio::test]
async fn they_are_behind_the_account_where_it_was_put_first() {
    let stage = Stage::new().await;
    let own = Door::to(&stage.there.machine, false).await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(Some(&own), door, stage, false).await;
    let machine = both.stage.machine(&both.account).await;
    let account = Route::over_connect(ACCOUNT, machine);
    let ways = |first: &Route, then: &Route| Action::Ways(vec![first.clone(), then.clone()]);
    both.client.act(ways(&account, &own.paired(PAIRED)));
    both.over(ACCOUNT).await;
    both.hears(1);
    both.until("it is told", |view| !found(view).is_empty())
        .await;
    // The next connection is made anew over all ways.
    both.connects_again(ACCOUNT).await;
    assert_eq!(both.signed_at(&near), 0);

    // It is last again.
    both.client.act(ways(&own.paired(PAIRED), &account));
    both.over(&near).await;
    assert!(both.signed_at(&near) > 0);
}

/// A machine whose only saved way is the account. Upstream has all ways in one list.
#[tokio::test]
async fn the_person_puts_one_behind_the_account_and_before_it() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(None, door, stage, true).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.over(&near).await;
    let order = |ways: [&str; 2]| Action::NewOrder(ways.map(str::to_owned).to_vec());
    both.client.act(order([ACCOUNT, &near]));
    let view = both
        .until("the order", |view| !view.found.order.is_empty())
        .await;
    assert_eq!(view.found.among(&[ACCOUNT.to_owned()])[0].0, 1);
    both.over(ACCOUNT).await;
    let sent = both.signed_at(&near);

    // Also at the next start and at every connection after it, until it is put back. Not looked at
    // before: a way that breaks soon after it was gone over to is tried last for a while.
    both.on_disk().await;
    both.start_again(None, true).await;
    both.over(ACCOUNT).await;
    both.connects_again(ACCOUNT).await;
    assert_eq!(both.signed_at(&near), sent);
    both.client.act(order([&near, ACCOUNT]));
    both.over(&near).await;
    assert!(both.signed_at(&near) > sent);
}

/// The app tells of the ways one after the other, and nothing is told by the machine in this run.
#[tokio::test]
async fn the_next_start_knows_them_however_late_the_account_comes() {
    let stage = Stage::new().await;
    let own = Door::to(&stage.there.machine, false).await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(Some(&own), door, stage, true).await;
    let file = both.stage.folder.path().join("app/sessions.json");
    let saved = std::fs::read(&file).expect("the saved servers");
    both.over(ACCOUNT).await;
    both.hears(1);
    both.over(&near).await;
    both.on_disk().await;

    // All at once.
    both.start_again(Some(&own), true).await;
    assert_eq!(both.over(&near).await.origin, near);
    both.on_disk().await;

    // Its own way alone, which does not answer; the account during the attempt, or after it.
    for waits in [false, true] {
        both.start_with(own.paired(PAIRED), &own);
        if waits {
            let away = |view: &View| matches!(view.connection, State::Waiting { .. });
            both.until("the wait for its own way", away).await;
        }
        let machine = both.stage.machine(&both.account).await;
        let account = Route::over_connect(ACCOUNT, machine);
        both.has_ways(own.paired(PAIRED), Some(account));
        assert_eq!(both.over(&near).await.origin, near);
        both.on_disk().await;
    }

    // While nothing answers there it begins over the account, and goes over once something does.
    both.door.open.send_replace(false);
    both.over(ACCOUNT).await;
    both.on_disk().await;
    let machine = both.stage.machine(&both.account).await;
    both.start_with(Route::over_connect(ACCOUNT, machine.clone()), &own);
    both.has_ways(
        own.paired(PAIRED),
        Some(Route::over_connect(ACCOUNT, machine)),
    );
    both.over(ACCOUNT).await;
    both.door.open.send_replace(true);
    both.client.act(Action::RetryNow);
    both.over(&near).await;
    assert_eq!(std::fs::read(&file).expect("the saved servers"), saved);
}

/// One that was silent for long is looked at anew when the machine tells it again.
#[tokio::test]
async fn one_that_comes_back_is_not_held_to_what_it_was() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, false).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(None, door, stage, false).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.until("it is told", |view| !found(view).is_empty())
        .await;
    tells(&both.stage.there, &[]);
    both.hears(2);
    both.until("it is gone", |view| found(view).is_empty())
        .await;
    both.door.open.send_replace(true);
    tells(&both.stage.there, &[&near]);
    both.hears(3);
    both.over(&near).await;
}

/// Whoever answers there may say so, or the machine is another one meanwhile: it ends no attempt.
#[tokio::test]
async fn another_version_at_an_address_it_tells_holds_up_no_other_way() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    let host = near.strip_prefix("http://").expect("plain").to_owned();
    { stage.there.versions.lock().expect("the versions") }.insert(host, 3);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(None, door, stage, true).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.until("it is told", |view| !found(view).is_empty())
        .await;
    both.on_disk().await;
    // It is asked first now, and answers.
    both.start_again(None, true).await;
    both.over(ACCOUNT).await;
}

/// Every way that is left would end as well: the connection does not outlive the sign-in.
#[tokio::test]
async fn signed_out_at_an_address_it_told_the_connection_ends() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(None, door, stage, false).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.over(&near).await;
    both.account.sign_out();
    let ended = |view: &View| !matches!(view.connection, State::Connected { .. });
    both.until("the end", ended).await;
}
