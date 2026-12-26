//! An address that a machine of the account told, with which this device is paired directly.

use super::*;
use crate::client::Event;

const CODE: &str = "machine/api/auth/pairing-token";
const REVOKED: &str = "machine/api/auth/pairing-links/revoke";

/// Connected at an address that the machine told, with what is kept, and that address.
async fn at_home() -> (Both, String) {
    let stage = Stage::new().await;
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

    /// What is kept of the pairings.
    fn kept(&self) -> Vec<crate::store::Direct> {
        self.stage.store().direct_ways(MACHINE).ways
    }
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

    both.account.sign_out();
    let ended = |view: &View| !matches!(view.connection, State::Connected { .. });
    both.until("the end", ended).await;
    let sent = both.signed_at(&near);
    both.client.act(Action::RetryNow);
    both.until("the end", ended).await;
    assert_eq!(both.signed_at(&near), sent);
}
