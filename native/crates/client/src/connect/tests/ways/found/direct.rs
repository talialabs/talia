//! An address that a machine of the account told, with which this device is paired directly.

use super::*;
use crate::client::Event;

const CODE: &str = "machine/api/auth/pairing-token";
const REVOKED: &str = "machine/api/auth/pairing-links/revoke";
const REDEEMED: &str = "machine/oauth/token";
const TAKEN_BACK: &str = "machine/api/auth/clients/revoke";

/// Connected at an address that the machine told, with what is kept, and that address.
async fn at_home() -> (Both, String) {
    at_home_of(Stage::new().await).await
}

async fn at_home_of(stage: Stage) -> (Both, String) {
    let door = Door::to(&stage.there.machine, true).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(None, door, stage, true).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.over(&near).await;
    (both, near)
}

impl Both {
    fn pairs(&self, origin: &str) {
        self.client.act(Action::PairDirectly(origin.to_owned()));
    }

    /// Waits until it is connected at this address by what pairing with it gave.
    async fn directly(&mut self, origin: &str) -> View {
        self.until("the address that was paired", |view| {
            matches!(view.connection, State::Connected { .. }) && view.found.is_paired(origin) && {
                view.way.as_ref()
            }
            .is_some_and(|way| way.saved == origin && !way.pairs)
        })
        .await
    }

    /// Why an address was not paired.
    async fn not_paired(&mut self) -> String {
        let said = async {
            loop {
                let event = self.client.next_event().await.expect("an event");
                if let Event::FailedAt { title, reason } = event {
                    assert_eq!(title, "Could not pair directly");
                    return reason;
                }
            }
        };
        let said = tokio::time::timeout(PATIENCE, said).await;
        said.expect("it is said in time")
    }

    /// Waits until the machine was asked this so often.
    async fn was_asked(&self, what: &str, times: usize) {
        let asked = async {
            while self.stage.times(what) < times {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let asked = tokio::time::timeout(PATIENCE, asked).await;
        asked.unwrap_or_else(|_| panic!("not asked in time: {what}"));
    }

    /// Presses "Pair directly", and waits until the machine has this request of it and holds it.
    async fn pairs_until(&mut self, origin: &str, held: &str) {
        let before = self.stage.times(held);
        self.stage.there.holds(held);
        self.pairs(origin);
        self.was_asked(held, before + 1).await;
        let pairing = |view: &View| view.pairing.as_deref() == Some(origin);
        self.until("it is being paired", pairing).await;
    }

    /// What is kept of the pairings.
    fn kept(&self) -> Vec<crate::store::Direct> {
        self.stage.store().direct_ways(MACHINE).ways
    }
}

/// The machine gives a device that it lets in without the service nothing that lasts longer.
#[tokio::test]
async fn nothing_is_paired_while_the_machine_goes_on_without_the_service() {
    let stage = Stage::new().await;
    stage.there.outlasts.store(true, Ordering::SeqCst);
    stage.there.finds_out.store(true, Ordering::SeqCst);
    let (mut both, near) = at_home_of(stage).await;
    let there = Arc::clone(&both.stage.there);
    let no = json!({"_tag": "TaliaConnectOutageError", "code": "connect_outage", "traceId": "t"});
    { there.instead.lock().expect("instead") }.insert(CODE.to_owned(), (403, no));
    both.pairs(&near);
    let why = both.not_paired().await;
    assert!(why.contains("could not issue a pairing code"), "{why}");

    { there.cut.lock().expect("the cuts") }.insert(asked_for());
    there.later(2 * 60 * 60);
    both.connects_again(&near).await;
    both.pairs(&near);
    let why = both.not_paired().await;
    assert_eq!(why, crate::connect::NOT_WITHOUT_CONNECT);
    assert!(both.kept().is_empty());
}

#[tokio::test]
async fn an_address_that_was_paired_needs_the_account_service_no_more() {
    let (mut both, near) = at_home().await;
    let file = both.stage.folder.path().join("app/sessions.json");
    let saved = std::fs::read(&file).expect("the saved servers");
    both.pairs(&near);
    let mut broke = false;
    both.until("it is paired", |view| {
        broke |= !matches!(view.connection, State::Connected { .. });
        view.found.is_paired(&near) && { view.way.as_ref() }.is_some_and(|way| !way.pairs)
    })
    .await;
    assert!(!broke, "the connection ended before the next one was open");
    both.directly(&near).await;
    let there = Arc::clone(&both.stage.there);
    assert_eq!((there.count(CODE), there.count(REVOKED)), (1, 0));
    assert_eq!(there.codes(), 0, "it is spent");
    // The code went to the address that it was made for alone, and the session with it.
    let host = near.strip_prefix("http://").expect("plain");
    let redeemed = there.redeemed.lock().expect("redeemed").clone();
    let codes: Vec<_> = { redeemed.iter() }
        .filter(|(_, sent)| sent.contains("-code-"))
        .collect();
    assert!(codes.len() == 1 && codes[0].0 == host, "{codes:?}");
    let signed = there.signed.lock().expect("signed").clone();
    let mut direct = signed.iter().filter(|(_, sent)| sent.contains("-direct-"));
    assert!(direct.all(|(at, _)| at == host), "{signed:?}");
    both.each_has_its_own();

    // The next start does not ask the account service for a way in.
    both.on_disk().await;
    let asked = both.stage.times(&asked_for());
    both.start_again(None, true).await;
    both.directly(&near).await;
    // Nor when the session is over: the machine gives the next one.
    let first = both.kept();
    let renewed = both.stage.times("machine/oauth/token");
    there.later(2 * 60 * 60);
    both.connects_again(&near).await;
    both.directly(&near).await;
    assert_eq!(both.stage.times("machine/oauth/token"), renewed + 1);
    let next = both.kept();
    assert_eq!(next[0].link, first[0].link);
    assert!(next[0].expires_at > first[0].expires_at && next[0].token != first[0].token);
    both.start_again(None, true).await;
    both.directly(&near).await;
    assert_eq!(both.stage.times("machine/oauth/token"), renewed + 1);
    assert_eq!(both.stage.times(&asked_for()), asked);
    assert_eq!(std::fs::read(&file).expect("the saved servers"), saved);
}

/// The machine's owner took the device away: the account still leads there, and what was paired is
/// shown as refused, until the person pairs once more.
#[tokio::test]
async fn one_that_is_refused_is_shown_and_can_be_paired_once_more() {
    let (mut both, near) = at_home().await;
    both.pairs(&near);
    both.directly(&near).await;
    // Begun there, and not gone over to: one that breaks soon after that is tried last for a while.
    both.on_disk().await;
    both.start_again(None, true).await;
    both.directly(&near).await;
    both.stage.there.end_direct();
    both.stage.there.ends_sockets();
    let way = both.over(ACCOUNT).await;
    assert_eq!(way.refused, [&*near]);
    assert!(way.pairs);
    // An answer takes nothing away: whoever is in between could give it.
    let before = both.kept();
    assert_eq!(before.len(), 1);
    both.pairs(&near);
    let view = both.directly(&near).await;
    assert!(view.way.expect("a way").refused.is_empty());
    let after = both.kept();
    assert!(after.len() == 1 && after[0].link != before[0].link);
}

/// Before the machine is known to be there, no code is asked for.
#[tokio::test]
async fn another_machine_at_the_address_is_sent_no_code() {
    let stage = Stage::new().await;
    let other = StandIn::start().await;
    *other.claims.lock().expect("the claim") = Some("environment-9".to_owned());
    let door = Door::to(&other.machine, true).await;
    let near = told_as(&door.origin);
    tells(&stage.there, &[&near]);
    let mut both = Both::over_these(None, door, stage, true).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.until("it is told", |view| !found(view).is_empty())
        .await;
    both.pairs(&near);
    assert_eq!(both.not_paired().await, crate::keys::OTHER_SERVER);
    let still = |view: &View| view.pairing.is_none() && !view.found.is_paired(&near);
    both.until("it is not paired", still).await;
    assert_eq!(both.stage.times(CODE), 0);
    let heard = other.heard.lock().expect("heard").clone();
    assert!(heard.iter().all(|one| one == DESCRIPTION), "{heard:?}");
    assert_eq!(both.kept(), []);
}

#[tokio::test]
async fn a_code_that_was_not_used_is_taken_back() {
    let (mut both, near) = at_home().await;
    both.stage.there.unapproved.store(true, Ordering::SeqCst);
    both.pairs(&near);
    both.not_paired().await;
    assert_eq!((both.stage.times(CODE), both.stage.times(REVOKED)), (1, 1));
    assert_eq!(both.stage.there.codes(), 0);
    assert_eq!(both.kept(), []);
    // What there was goes on.
    both.over(&near).await;
}

/// The yes to an address that is not encrypted counts for one that was paired as well.
#[tokio::test]
async fn without_the_yes_it_is_neither_paired_nor_used() {
    let (mut both, near) = at_home().await;
    both.pairs(&near);
    both.directly(&near).await;
    both.says(false, true);
    both.over(ACCOUNT).await;
    let (sent, codes) = (both.signed_at(&near), both.stage.times(CODE));
    both.pairs(&near);
    both.connects_again(ACCOUNT).await;
    assert_eq!(both.signed_at(&near), sent);
    assert_eq!(both.stage.times(CODE), codes);
    both.says(true, true);
    both.directly(&near).await;
    assert_eq!(both.stage.times(CODE), codes);
}

#[tokio::test]
async fn it_goes_when_the_person_takes_it_away_and_with_the_account() {
    let (mut both, near) = at_home().await;
    both.pairs(&near);
    both.directly(&near).await;
    both.client.act(Action::Unpair(near.clone()));
    // The machine still tells the address: the account opens it again.
    both.until("it is found alone", |view| {
        let way = view.way.as_ref();
        !view.found.is_paired(&near) && way.is_some_and(|way| way.saved == near && way.pairs)
    })
    .await;
    both.pairs(&near);
    both.directly(&near).await;
    assert_eq!(both.kept().len(), 1);

    let machine = both.stage.machine(&both.account).await;
    both.account.sign_out();
    both.until("the end", gave_up).await;
    let sent = both.signed_at(&near);
    // Nor at the next start, however much there still is on the disk: its first attempt is over.
    let session = Session {
        origin: ACCOUNT.to_owned(),
        environment_id: MACHINE.to_owned(),
        label: "A machine".to_owned(),
        token: PAIRED.into(),
    };
    let account = Route::over_connect(ACCOUNT, machine);
    let kept = Some((&session, both.stage.store()));
    let client = Client::start_over(account, Vec::new(), kept, || {});
    both.client = client.expect("a thread");
    both.until("the end of the first attempt", gave_up).await;
    assert_eq!(both.signed_at(&near), sent);
}

/// An attempt is over, and none is under way.
fn gave_up(view: &View) -> bool {
    matches!(
        view.connection,
        State::Waiting { .. } | State::Blocked { .. }
    )
}

/// The person takes the address away before the machine has given a code for it.
#[tokio::test]
async fn one_that_is_taken_away_before_its_code_came_is_not_paired() {
    let (mut both, near) = at_home().await;
    let there = Arc::clone(&both.stage.there);
    let redeemed = there.count(REDEEMED);
    both.pairs_until(&near, CODE).await;
    both.client.act(Action::Unpair(near.clone()));
    both.until("the end of it", |view| view.pairing.is_none())
        .await;
    there.lets_go(CODE);
    both.was_asked(REVOKED, 1).await;
    assert_eq!((there.codes(), there.count(REDEEMED)), (0, redeemed));
    assert_eq!(both.kept(), []);
    // What there was goes on.
    both.over(&near).await;
}

/// The person takes the address away while the machine makes a session for it, and it was paired
/// before. The machine is not told to end any by what the address says.
#[tokio::test]
async fn a_session_that_comes_after_it_was_taken_away_is_not_kept() {
    let (mut both, near) = at_home().await;
    both.pairs(&near);
    both.directly(&near).await;
    both.on_disk().await;
    both.start_again(None, true).await;
    both.directly(&near).await;
    let there = Arc::clone(&both.stage.there);
    there.end_direct();
    there.ends_sockets();
    both.over(ACCOUNT).await;
    both.pairs_until(&near, REDEEMED).await;
    both.client.act(Action::Unpair(near.clone()));
    let gone = |view: &View| view.pairing.is_none() && !view.found.is_paired(&near);
    both.until("the end of it", gone).await;
    // The one from before.
    both.on_disk().await;
    assert_eq!(both.kept(), []);
    there.lets_go(REDEEMED);
    let comes = async {
        while there.direct_devices() == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let comes = tokio::time::timeout(PATIENCE, comes).await;
    comes.expect("the machine makes it");
    assert_eq!(both.kept(), []);
    let view = both.until("it stays away", |_| true).await;
    assert!(view.pairing.is_none() && !view.found.is_paired(&near));
    // By the end of the next one it would have been asked.
    both.pairs(&near);
    both.directly(&near).await;
    assert_eq!(there.count(TAKEN_BACK), 0);
    assert_eq!(both.kept().len(), 1);
}

/// Another running app holds the files while the person takes the address away and closes the app.
#[tokio::test]
async fn one_that_is_taken_away_right_before_the_app_closes_is_not_back_at_the_next_start() {
    let (mut both, near) = at_home().await;
    both.pairs(&near);
    both.directly(&near).await;
    let other = both.stage.store().try_hold().expect("nobody else has it");
    both.client.act(Action::Unpair(near.clone()));
    let lets_go = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(other);
    };
    let closes = async {
        both.on_disk().await;
        both.kept()
    };
    let (kept, ()) = tokio::join!(closes, lets_go);
    assert_eq!(kept, []);
}

/// It is paired once more before the one from before is gone from the disk.
#[tokio::test]
async fn a_removal_that_comes_late_does_not_take_the_next_pairing_along() {
    let (mut both, near) = at_home().await;
    both.pairs(&near);
    both.directly(&near).await;
    let other = both.stage.store().try_hold().expect("nobody else has it");
    let asked = both.stage.times(CODE);
    both.client.act(Action::Unpair(near.clone()));
    both.until("it is found alone", |view| {
        let way = view.way.as_ref();
        !view.found.is_paired(&near) && way.is_some_and(|way| way.saved == near && way.pairs)
    })
    .await;
    both.pairs(&near);
    let pairing = |view: &View| view.pairing.as_deref() == Some(&*near);
    both.until("it is being paired", pairing).await;
    // One that did not wait would have asked for its code by now.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(both.stage.times(CODE), asked);
    drop(other);
    both.directly(&near).await;
    both.on_disk().await;
    assert_eq!(both.kept().len(), 1);
}

/// What comes after the sign-out is kept nowhere, and nothing is sent any more.
#[tokio::test]
async fn a_session_that_comes_after_the_sign_out_is_not_kept() {
    let (mut both, near) = at_home().await;
    both.pairs_until(&near, REDEEMED).await;
    both.account.sign_out();
    both.until("the end", gave_up).await;
    let sent = both.signed_at(&near);
    both.stage.there.lets_go(REDEEMED);
    let words = "You signed out of Talia Connect while pairing.";
    assert_eq!(both.not_paired().await, words);
    assert_eq!(both.kept(), []);
    assert_eq!(
        (both.signed_at(&near), both.stage.times(TAKEN_BACK)),
        (sent, 0)
    );
}

/// Talia Connect is what the connection goes over right then.
#[tokio::test]
async fn an_address_that_is_not_reached_does_not_blame_talia_connect() {
    let (mut both, near) = at_home().await;
    both.door.open.send_replace(false);
    both.over(ACCOUNT).await;
    both.pairs(&near);
    let why = both.not_paired().await;
    assert!(
        why.contains("address") && !why.contains("Talia Connect"),
        "{why}"
    );
    assert_eq!(both.stage.times(CODE), 0);
}

/// Paired by an app from before. The machine tells one of two over the account.
#[tokio::test]
async fn one_from_before_goes_when_the_machine_does_not_tell_it_over_the_account() {
    let stage = Stage::new().await;
    let door = Door::to(&stage.there.machine, true).await;
    let more = Door::to(&stage.there.machine, true).await;
    let (near, other) = (told_as(&door.origin), told_as(&more.origin));
    tells(&stage.there, &[&near, &other]);
    let mut both = Both::over_these(None, door, stage, true).await;
    both.over(ACCOUNT).await;
    both.hears(1);
    both.over(&near).await;
    // Paired over the account's own way or one that it opened.
    for origin in [&other, &near] {
        both.pairs(origin);
        let paired = |view: &View| view.found.is_paired(origin);
        both.until("it is paired", paired).await;
    }
    both.on_disk().await;
    let file = both.stage.folder.path().join("app/direct.json");
    let text = std::fs::read_to_string(&file).expect("the file");
    std::fs::write(&file, text.replace("\"sure\":true", "\"sure\":false")).expect("written");
    assert!(both.kept().iter().all(|one| !one.sure));
    tells(&both.stage.there, &[&near]);

    // The tunnel is off: both are used as they were.
    let off = (502, super::sure::tunnel_is_off());
    { both.stage.there.instead.lock().expect("instead") }.insert(asked_for(), off);
    both.start_again(None, true).await;
    let used = both.until("one of both", |view| {
        let way = view.way.as_ref().map(|way| &*way.saved);
        let is_one = way.is_some_and(|way| way == near || way == other);
        is_one && matches!(view.connection, State::Connected { .. })
    });
    let used = used.await;
    assert!(used.found.is_paired(&near) && used.found.is_paired(&other));
    both.hears(1);
    assert_eq!(both.kept().len(), 2);

    // It is on again: the app is over the account once, and goes back by itself.
    { both.stage.there.instead.lock().expect("instead") }.clear();
    both.client.act(Action::RetryNow);
    both.over(ACCOUNT).await;
    both.until("the other one goes", |view| !view.found.is_paired(&other))
        .await;
    both.client.act(Action::RetryNow);
    both.directly(&near).await;
    let view = both.until("the end", |_| true).await;
    assert!(!view.found.is_paired(&other));
    let checked = async {
        while both.kept().iter().any(|one| !one.sure) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let checked = tokio::time::timeout(PATIENCE, checked).await;
    checked.expect("it is written");
    let kept: Vec<String> = { both.kept().into_iter() }
        .map(|one| one.found.origin)
        .collect();
    assert_eq!(kept, [near]);
}
