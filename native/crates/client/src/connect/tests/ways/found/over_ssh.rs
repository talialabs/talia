//! A machine that is reached over SSH, and what it tells there of its address on Tailscale, with nobody
//! signed in. The door stands for the tunnel: the plain session may be sent there and nowhere else.

use super::learned::{beside, host};
use super::unencrypted::leading;
use super::*;
use crate::connect::DeviceKey;
use crate::connect::tests::stand_in::FIRST;
use crate::offline::Keeper;
use crate::store::{Learned, PutAway};

const SSH: &str = "http://0123456789abcdef.ssh.invalid";
const TAILNET: &str = "https://desk.tail1234.ts.net";
const FOR_A_CODE: &str = "machine/api/auth/pairing-token";
const ENDED: &str = "machine/api/auth/clients/revoke";

struct Tunnelled {
    stage: Stage,
    account: Account,
    key: DeviceKey,
    ssh: Door,
    tailscale: Door,
    client: Client,
    number: u64,
}

fn tells_on_tailscale(there: &StandIn) {
    let all = json!([{"httpBaseUrl": TAILNET, "kind": "tailnet"}]);
    *there.endpoints.lock().expect("the addresses") = Some(all);
}

impl Tunnelled {
    /// Connected over SSH. `gives`: the server is new enough.
    async fn new(gives: bool) -> Self {
        let mut stage = Stage::new().await;
        let there = &stage.there;
        there.gives_over_ssh.store(gives, Ordering::SeqCst);
        *there.paired.lock().expect("the token") = Some(PAIRED.to_owned());
        there
            .encrypted
            .lock()
            .expect("encrypted")
            .insert(host(TAILNET).to_owned());
        tells_on_tailscale(there);
        let ssh = Door::to(&there.machine, true).await;
        let tailscale = Door::to(&there.machine, true).await;
        stage.trust = leading(&[host(TAILNET)], &tailscale, true);
        stage.trust.bare = true;
        let account = stage.app().await;
        let key = account.device_key();
        let session = Session {
            origin: SSH.to_owned(),
            environment_id: MACHINE.to_owned(),
            label: "A machine".to_owned(),
            token: PAIRED.into(),
        };
        stage.store().save(&session).expect("saved");
        let client = launch(&stage, way(&stage, &ssh, &key));
        let mut this = Self {
            stage,
            account,
            key,
            ssh,
            tailscale,
            client,
            number: 0,
        };
        this.over(SSH).await;
        this
    }

    /// It is used over Tailscale.
    async fn over_tailscale() -> Self {
        let mut this = Self::new(true).await;
        this.hears();
        this.over(TAILNET).await;
        this
    }

    /// The app starts anew, at Tailscale. A way that a client only went over to and that breaks in the
    /// next moments is not tried again for a while. Gives the client of before.
    async fn starts_anew(&mut self) -> Client {
        self.ssh.open.send_replace(false);
        let new = launch(&self.stage, way(&self.stage, &self.ssh, &self.key));
        let before = std::mem::replace(&mut self.client, new);
        self.over(TAILNET).await;
        self.ssh.open.send_replace(true);
        before
    }

    async fn until(&mut self, what: &str, done: impl FnMut(&View) -> bool) -> View {
        let view = tokio::time::timeout(PATIENCE, self.client.until(done)).await;
        let Ok(view) = view else {
            let kept = self.stage.store().put_away(MACHINE);
            let (learned, codes) = (self.learned().len(), self.stage.times(FOR_A_CODE));
            let ended = self.ended();
            panic!("not in time: {what}. {kept:?}, {learned} learned, {codes} codes, {ended:?}");
        };
        view.expect(what)
    }

    async fn over(&mut self, saved: &str) {
        self.until(saved, |view| {
            matches!(view.connection, State::Connected { .. })
                && view.way.as_ref().is_some_and(|way| way.saved == saved)
        })
        .await;
    }

    /// The machine tells its addresses.
    fn hears(&mut self) {
        self.number += 1;
        let follow = Follow::always(settings::SUBSCRIBE, json!({}));
        let number = self.number;
        self.client.act(Action::Follow { number, follow });
    }

    fn uses(&self, yes: bool) {
        self.client.act(Action::UseFound {
            origin: TAILNET.to_owned(),
            yes,
        });
    }

    fn learned(&self) -> Vec<Learned> {
        self.stage.store().learned_ways(MACHINE)
    }

    fn ended(&self) -> Vec<String> {
        let ended = self.stage.there.ended_ones.lock();
        ended.expect("the ended ones").clone()
    }

    async fn comes(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let waits = async {
            while !done(self) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let waits = tokio::time::timeout(PATIENCE, waits).await;
        waits.unwrap_or_else(|_| panic!("not in time: {what}"));
    }

    /// The plain session was sent through the tunnel alone, and a code as well; at the other address
    /// all that was sent came with a proof.
    fn nothing_left_the_tunnel(&self) {
        let ssh = host(&self.ssh.origin);
        let there = &self.stage.there;
        for (at, sent) in there.signed.lock().expect("signed").iter() {
            assert!(at == ssh || sent.starts_with("DPoP "), "{at}: {sent}");
        }
        let given = there.given.lock().expect("given").clone();
        let is_code = |sent: &String| sent.contains("-code-") && given.contains(sent);
        for (at, sent) in there.redeemed.lock().expect("redeemed").iter() {
            assert!(at == ssh || !is_code(sent), "{at}: {sent}");
        }
        assert_eq!(*there.bare.lock().expect("bare"), [""; 0]);
    }
}

fn way(stage: &Stage, ssh: &Door, key: &DeviceKey) -> Route {
    let session = stage.store().load().expect("it is saved");
    let session = Session {
        origin: ssh.origin.clone(),
        ..session
    };
    Route::paired_with(SSH, session, Some(key))
}

fn launch(stage: &Stage, way: Route) -> Client {
    let session = stage.store().load().expect("it is saved");
    let gate = Gate::by(way, Vec::new(), stage.trust.clone());
    let kept = Keeper::new(stage.store(), &session);
    Client::launch_by(gate, Some(kept), || {}).expect("a thread")
}

#[tokio::test]
async fn it_goes_over_to_tailscale_and_back_to_ssh_when_that_is_away() {
    let mut one = Tunnelled::over_tailscale().await;
    let view = one.until("the view", |_| true).await;
    assert_eq!(beside(&view), [TAILNET]);
    assert_eq!(view.found.beside[0].own, SSH);
    assert!(view.found.beside[0].found.held && !view.found.older);
    let wanted = one.stage.there.wanted_own.lock().expect("wanted").clone();
    assert_eq!(wanted.len(), 1);
    assert_eq!(
        wanted[0]["ownKeyThumbprint"].as_str().map(str::len),
        Some(43)
    );
    assert!(wanted[0]["scopes"].is_null());

    one.tailscale.open.send_replace(false);
    one.over(SSH).await;
    // It did not hold, so it is let alone for a while, unless there is no other.
    one.tailscale.open.send_replace(true);
    one.ssh.open.send_replace(false);
    one.over(TAILNET).await;
    assert_eq!(one.stage.times(FOR_A_CODE), 1);
    one.nothing_left_the_tunnel();
}

/// The server says so only there: it tells such an address to the devices of the account alone.
#[tokio::test]
async fn at_an_address_for_the_account_alone_nothing_is_asked_for_or_sent() {
    const WHO: &str = "machine/.well-known/t3/environment";
    let mut one = Tunnelled::new(true).await;
    let before = one.stage.times(WHO);
    let who = json!({"environmentId": MACHINE, "label": "A machine", "accountOnly": true,
        "orchestrationProtocolVersion": 2,
        "capabilities": {"accessTokenRenewal": true, "sessionKeyPairing": true}});
    { one.stage.there.instead.lock().expect("instead") }.insert(WHO.to_owned(), (200, who));
    one.hears();
    one.comes("it is asked who it is", |one| one.stage.times(WHO) > before)
        .await;
    one.over(SSH).await;
    assert_eq!(one.stage.times(FOR_A_CODE), 0);
    assert!(one.learned().is_empty());
    let signed = one.stage.there.signed.lock().expect("signed").clone();
    assert!(signed.iter().all(|(at, _)| at != host(TAILNET)));
}

/// Also by the next start, while there is no connection over SSH.
#[tokio::test]
async fn without_ssh_it_is_reached_over_tailscale() {
    let mut one = Tunnelled::over_tailscale().await;
    one.ssh.open.send_replace(false);
    let session = one.stage.store().load().expect("it is saved");
    let why = Shut::Later("SSH is not up.".to_owned());
    let shut = Route::shut_over_ssh(SSH, &session, Some(&one.key), why);
    one.client = launch(&one.stage, shut);
    one.over(TAILNET).await;
    // And once SSH is there again it stays so.
    one.ssh.open.send_replace(true);
    let ways = vec![way(&one.stage, &one.ssh, &one.key)];
    one.client.act(Action::Ways(ways));
    one.hears();
    one.over(TAILNET).await;
    assert_eq!(one.stage.times(FOR_A_CODE), 1);
    one.nothing_left_the_tunnel();
}

#[tokio::test]
async fn one_that_was_taken_away_is_ended_and_stays_away_until_the_person_has_it_back() {
    let mut one = Tunnelled::over_tailscale().await;
    let given = one.learned()[0].given.clone().expect("over SSH");
    assert_eq!(given.by, FIRST);
    one.uses(false);
    one.over(SSH).await;
    one.comes("its end", |one| one.ended() == [given.session.clone()])
        .await;
    one.comes("it is written", |one| {
        let kept = one.stage.store().put_away(MACHINE);
        kept.removed == [TAILNET] && kept.ends.is_empty()
    })
    .await;
    assert_eq!(one.learned(), []);
    // Told once more, and in the next run.
    let is_removed = |view: &View| view.found.removed.len() == 1 && view.found.beside.is_empty();
    one.hears();
    one.until("it is said", is_removed).await;
    one.client = launch(&one.stage, way(&one.stage, &one.ssh, &one.key));
    one.over(SSH).await;
    one.hears();
    one.until("it is said", is_removed).await;
    assert_eq!(one.stage.times(FOR_A_CODE), 1);

    one.uses(true);
    one.over(TAILNET).await;
    let view = one.until("the view", |view| view.found.removed.is_empty());
    assert_eq!(beside(&view.await), [TAILNET]);
    assert_eq!(one.stage.times(FOR_A_CODE), 2);
    one.nothing_left_the_tunnel();
}

/// While its session is being made, which is not left behind.
#[tokio::test]
async fn one_that_is_taken_away_while_it_is_made_is_ended_too() {
    let mut one = Tunnelled::new(true).await;
    one.stage.there.holds(FOR_A_CODE);
    one.hears();
    one.comes("the question", |one| one.stage.times(FOR_A_CODE) == 1)
        .await;
    one.uses(false);
    one.until("it is said", |view| view.found.removed.len() == 1)
        .await;
    one.stage.there.lets_go(FOR_A_CODE);
    one.comes("its end", |one| one.ended().len() == 1).await;
    one.comes("it is written", |one| {
        let kept = one.stage.store().put_away(MACHINE);
        kept.removed == [TAILNET] && kept.ends.is_empty()
    })
    .await;
    assert_eq!(one.learned(), []);
    one.over(SSH).await;
}

/// Somebody ended it in the list of devices, and left the one inside of SSH.
#[tokio::test]
async fn one_that_a_person_ended_at_the_machine_does_not_come_back_by_itself() {
    let mut one = Tunnelled::over_tailscale().await;
    drop(one.starts_anew().await);
    one.stage.there.end_given();
    one.stage.there.ends_sockets();
    one.over(SSH).await;
    one.hears();
    one.until("it is said", |view| view.found.removed.len() == 1)
        .await;
    one.comes("it is written", |one| {
        one.stage.store().put_away(MACHINE).removed == [TAILNET]
    })
    .await;
    assert_eq!(one.stage.times(FOR_A_CODE), 1);
    one.uses(true);
    one.over(TAILNET).await;
    assert_eq!(one.stage.times(FOR_A_CODE), 2);
}

/// Its answer is lost, so that it was over the second time says nothing of a person.
#[tokio::test]
async fn one_whose_end_was_not_answered_is_not_taken_for_one_that_a_person_ended() {
    let mut one = Tunnelled::over_tailscale().await;
    drop(one.starts_anew().await);
    one.stage.there.refuses_given();
    { one.stage.there.cut.lock().expect("the cuts") }.insert(ENDED.to_owned());
    one.stage.there.ends_sockets();
    one.comes("the question", |one| one.stage.times(ENDED) == 1)
        .await;
    { one.stage.there.cut.lock().expect("the cuts") }.clear();
    one.hears();
    one.comes("another one", |one| {
        one.client.act(Action::RetryNow);
        one.stage.times(FOR_A_CODE) == 2
    })
    .await;
    one.over(TAILNET).await;
    assert!(one.stage.times(ENDED) >= 2);
    assert_eq!(one.stage.store().put_away(MACHINE), PutAway::default());
}

/// One app takes the address away and has it back. The other one still has the session of before.
#[tokio::test]
async fn what_another_running_app_has_back_is_not_taken_away_again() {
    let mut one = Tunnelled::over_tailscale().await;
    let mut other = one.starts_anew().await;
    std::mem::swap(&mut one.client, &mut other);
    one.uses(false);
    one.over(SSH).await;
    one.comes("its end", |one| one.stage.times(ENDED) == 1)
        .await;
    one.uses(true);
    one.over(TAILNET).await;
    let new = one.learned();
    assert_eq!(new.len(), 1);

    std::mem::swap(&mut one.client, &mut other);
    one.stage.there.ends_sockets();
    one.comes("the question", |one| one.stage.times(ENDED) == 2)
        .await;
    one.over(TAILNET).await;
    assert_eq!(one.learned(), new);
    one.comes("nothing is taken away", |one| {
        one.stage.store().put_away(MACHINE) == PutAway::default()
    })
    .await;
    assert_eq!(one.stage.times(FOR_A_CODE), 2);
    one.nothing_left_the_tunnel();
}

/// It would take the session for the whole device, and end all that this one has, Talia Connect's too.
#[tokio::test]
async fn an_older_server_on_the_same_data_is_told_of_no_end() {
    for by_hand in [true, false] {
        let mut one = Tunnelled::over_tailscale().await;
        one.stage
            .there
            .gives_over_ssh
            .store(false, Ordering::SeqCst);
        drop(one.starts_anew().await);
        if by_hand {
            one.stage.there.end_given();
            one.stage.there.ends_sockets();
        } else {
            one.uses(false);
        }
        one.over(SSH).await;
        one.hears();
        one.until("it is said", |view| view.found.older).await;
        one.client.act(Action::RetryNow);
        one.hears();
        one.over(SSH).await;
        assert_eq!(one.stage.times(ENDED), 0);

        one.stage.there.gives_over_ssh.store(true, Ordering::SeqCst);
        one.stage.there.ends_sockets();
        one.comes("the word of it", |one| one.stage.times(ENDED) == 1)
            .await;
        one.comes("it is written", |one| {
            let kept = one.stage.store().put_away(MACHINE);
            kept.removed == [TAILNET] && kept.ends.is_empty()
        })
        .await;
    }
}

/// Nothing was given with it, so nothing is there to end it. An older server ends it by itself later.
#[tokio::test]
async fn the_session_over_ssh_ends_with_the_machine_also_alone() {
    for gives in [true, false] {
        let one = Tunnelled::new(gives).await;
        let store = one.stage.store();
        let given = store.given_over_ssh(MACHINE).expect("SSH");
        assert_eq!(given.ways, []);
        store.remove(MACHINE).expect("removed");
        let door = Some(one.ssh.origin.as_str());
        given.end(&one.key, door, &one.stage.trust).await;
        assert_eq!(one.ended(), if gives { &[FIRST][..] } else { &[] });
        one.nothing_left_the_tunnel();
    }
}

/// The way over SSH goes, or the machine: with SSH there, and without it.
#[tokio::test]
async fn with_the_machine_all_that_it_gave_ends() {
    for with_ssh in [true, false] {
        let mut one = Tunnelled::over_tailscale().await;
        let store = one.stage.store();
        let given = store.given_over_ssh(MACHINE).expect("one");
        store.remove(MACHINE).expect("removed");
        assert!(store.given_over_ssh(MACHINE).is_none());
        one.ssh.open.send_replace(with_ssh);
        let door = with_ssh.then_some(one.ssh.origin.as_str());
        given
            .end(&one.account.device_key(), door, &one.stage.trust)
            .await;
        assert_eq!(one.ended(), [FIRST]);
        assert_eq!(*one.stage.there.paired.lock().expect("the token"), None);
        // Neither opens the machine any more.
        one.stage.there.ends_sockets();
        one.ssh.open.send_replace(true);
        let is_off = |view: &View| !matches!(view.connection, State::Connected { .. });
        one.until("it is not let in", is_off).await;
        one.nothing_left_the_tunnel();
    }
}

#[tokio::test]
async fn an_older_server_goes_on_over_ssh_and_is_said_to_be_older() {
    let mut one = Tunnelled::new(false).await;
    one.hears();
    let view = one.until("it is said", |view| view.found.older).await;
    assert_eq!(beside(&view), [""; 0]);
    one.client.act(Action::RetryNow);
    one.over(SSH).await;
    assert_eq!(one.stage.times(FOR_A_CODE), 0);
    let to_tailscale = one.stage.there.signed.lock().expect("signed").clone();
    let to_tailscale = to_tailscale.iter().filter(|(at, _)| at == host(TAILNET));
    assert_eq!(to_tailscale.count(), 0);
    // An update of the server is all that it takes.
    one.stage.there.gives_over_ssh.store(true, Ordering::SeqCst);
    one.stage.there.ends_sockets();
    one.over(SSH).await;
    one.hears();
    one.over(TAILNET).await;
    let view = one.until("the view", |_| true).await;
    assert!(!view.found.older);
}
