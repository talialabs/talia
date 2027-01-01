//! The account service is out. A machine that this device had reached, at an address of its own or
//! through its tunnel, lets it in there for the rest of a day, and a clear no ends that at once.

use super::*;
use crate::connect::machine::Yes;
use crate::connect::outage::Without;
use crate::routes::Found;

const HOUR: i64 = 60 * 60;
const DAY: i64 = 24 * HOUR * 1000;
/// What the machine gives without the service lasts ten minutes, and is had anew before.
const NEXT: i64 = 9 * 60 + 30;
const CONNECT: &str = "/v1/environments/environment-1/connect";
/// What the tokens begin with that the stand-in gives for a yes of the service.
const VOUCHED: &str = "made-up-session-";

struct Out {
    stage: Stage,
    account: Account,
    /// At an address that it told itself, or through its tunnel.
    machine: Machine,
    by_tunnel: bool,
}

fn near(origin: &str) -> String {
    origin.replace("127.0.0.1", "0.0.0.0")
}

fn at(machine: &Machine, origin: &str) -> Machine {
    let found = Found {
        origin: origin.to_owned(),
        tailscale: false,
        held: false,
        sure: false,
        account_only: false,
    };
    machine.at(&found, &Yes::new(true))
}

impl Out {
    /// Let in once while the service was there. The machine can go on without it and, unless a test
    /// changes that, finds out by itself that it is out.
    async fn new() -> Self {
        Self::by(false).await
    }

    async fn by(by_tunnel: bool) -> Self {
        let stage = Stage::new().await;
        stage.there.outlasts.store(true, Ordering::SeqCst);
        stage.there.outlasts_by_tunnel.store(true, Ordering::SeqCst);
        stage.there.finds_out.store(true, Ordering::SeqCst);
        Self::with(stage, by_tunnel).await
    }

    async fn with(stage: Stage, by_tunnel: bool) -> Self {
        let account = stage.signed_in().await;
        let machine = stage.machine(&account).await;
        let mut this = Self {
            stage,
            account,
            machine,
            by_tunnel,
        };
        if !by_tunnel {
            this.machine = at(&this.machine, &this.address());
        }
        this.gets_in("with the service").await;
        this
    }

    /// Where the machine is asked.
    fn address(&self) -> String {
        let tunnel = &self.stage.there.machine;
        if self.by_tunnel {
            tunnel.clone()
        } else {
            near(tunnel)
        }
    }

    /// The app starts again. Nobody tells it what the account has.
    async fn starts_again(&mut self) {
        self.account = self.stage.app().await;
        let machine = self.account.machine(MACHINE).expect("signed in");
        assert_eq!(machine.origin(), "", "nobody has said where it is");
        self.machine = if self.by_tunnel {
            machine
        } else {
            at(&machine, &self.address())
        };
    }

    async fn gets_in(&self, what: &str) {
        if let Err(refusal) = self.machine.pass().await {
            panic!("{what}: {refusal}");
        }
    }

    async fn stays_out(&self, what: &str) -> Refusal {
        let refusal = self.is_refused(what).await;
        assert_eq!(self.account.let_in_until(MACHINE), None, "{what}");
        refusal
    }

    /// This way. Another one may go on.
    async fn is_refused(&self, what: &str) -> Refusal {
        let refusal = self.machine.pass().await.err();
        refusal.unwrap_or_else(|| panic!("{what}: it is let in"))
    }

    /// The machine is there too.
    fn another_address(&self) -> String {
        let here = near(&self.stage.there.machine).replace("http://", "");
        let port = here.rsplit_once(':').expect("a port").1;
        let there = here.parse().expect("an address");
        self.stage.trust.lead("other.example", &[there]);
        format!("http://other.example:{port}")
    }

    /// No answer of the service comes.
    fn service_is_out(&self) {
        let mut cut = self.stage.there.cut.lock().expect("the cuts");
        cut.insert(CONNECT.to_owned());
        drop(cut);
        self.service_says(None);
    }

    fn service_is_there(&self) {
        { self.stage.there.cut.lock().expect("the cuts") }.remove(CONNECT);
        self.service_says(None);
    }

    fn service_says(&self, said: Option<(u16, Value)>) {
        let mut instead = self.stage.there.instead.lock().expect("instead");
        match said {
            Some(said) => instead.insert(CONNECT.to_owned(), said),
            None => instead.remove(CONNECT),
        };
    }

    /// How often the machine was asked to go on without the service.
    fn asks(&self) -> usize {
        { self.stage.there.outlasting.lock().expect("what was asked") }.len()
    }

    /// The hour that the service gave is over, and the machine goes on without it.
    async fn goes_on(&self) {
        self.service_is_out();
        self.stage.there.later(HOUR);
        self.gets_in("without the service").await;
        let until = self.account.let_in_until(MACHINE);
        assert_eq!(until, Some(START + DAY));
    }

    /// What was to be written is on the disk.
    async fn on_disk(&self) -> bool {
        assert!(finish(&self.account, PATIENCE).await);
        self.stage.file().contains(VOUCHED)
    }

    /// Nothing is left with which it could be asked again, whatever becomes of the service.
    async fn is_forgotten(&self, what: &str) {
        self.service_is_out();
        { self.stage.there.on_outage.lock().expect("the answer") }.take();
        let asks = self.asks();
        self.stage.there.later(NEXT);
        self.stays_out(what).await;
        assert_eq!(self.asks(), asks, "{what}");
        assert!(!self.on_disk().await, "{what}");
    }
}

fn of_link(tag: &str, reason: &str) -> Value {
    json!({"_tag": tag, "code": "x", "traceId": "t", "reason": reason})
}

#[tokio::test]
async fn a_machine_lets_this_device_in_until_a_day_after_the_services_last_yes() {
    for by_tunnel in [false, true] {
        let out = Out::by(by_tunnel).await;
        assert_eq!(out.account.let_in_until(MACHINE), None);
        assert_eq!(out.asks(), 0);
        out.goes_on().await;

        let (mut passed, mut tries) = (HOUR, 1);
        while passed + NEXT < 24 * HOUR {
            let asked = out.stage.times(CONNECT);
            out.stage.there.later(NEXT);
            passed += NEXT;
            out.gets_in("still that day").await;
            tries += 1;
            // The service is asked first each time, and the end is where it was.
            assert_eq!(out.stage.times(CONNECT), asked + 1);
            assert_eq!(out.asks(), tries);
            assert_eq!(out.account.let_in_until(MACHINE), Some(START + DAY));
        }
        // It is always the session that the service had vouched for, at the address that gave it.
        let host = out.address().replace("http://", "");
        let outlasting = out.stage.there.outlasting.lock().expect("all").clone();
        assert!(outlasting.iter().all(|one| *one == outlasting[0]));
        assert_eq!(outlasting[0].0, host);
        assert!(outlasting[0].1.starts_with(VOUCHED));

        out.stage.there.later(24 * HOUR - passed);
        let refusal = out.stays_out("the day is over").await;
        assert!(refusal.to_string().contains("Talia Connect"), "{refusal}");
        assert_eq!(out.asks(), tries, "it is not even asked");
    }
}

#[tokio::test]
async fn a_new_yes_of_the_service_ends_it_and_begins_another_day() {
    for by_tunnel in [false, true] {
        let out = Out::by(by_tunnel).await;
        out.goes_on().await;
        out.service_is_there();
        out.stage.there.later(NEXT);
        out.gets_in("with the service").await;
        assert_eq!(out.account.let_in_until(MACHINE), None);
        assert_eq!(out.asks(), 1);

        out.service_is_out();
        out.stage.there.later(HOUR);
        out.gets_in("without it").await;
        let until = START + (HOUR + NEXT) * 1000 + DAY;
        assert_eq!(out.account.let_in_until(MACHINE), Some(until));
    }
}

#[tokio::test]
async fn another_start_of_the_app_does_not_move_the_end() {
    for by_tunnel in [false, true] {
        let mut out = Out::by(by_tunnel).await;
        out.goes_on().await;
        assert!(out.on_disk().await);
        out.starts_again().await;
        out.stage.there.later(3 * HOUR);
        out.gets_in("after another start").await;
        assert_eq!(out.machine.origin(), out.address());
        assert_eq!(out.account.let_in_until(MACHINE), Some(START + DAY));
    }
}

/// In the middle of the day. The connection that is open ends as well.
#[tokio::test]
async fn a_clear_no_ends_it_at_once_and_for_good() {
    for by_tunnel in [false, true] {
        let link = "RelayEnvironmentConnectNotAuthorizedError";
        let auth = "RelayAuthInvalidError";
        let closed = "RelayEnvironmentLinkUnavailableError";
        for (status, no) in [
            (403, of_link(link, "environment_link_not_found")),
            (401, of_link(auth, "invalid_bearer")),
            (503, of_link(closed, "managed_endpoint_not_configured")),
        ] {
            let what = no.to_string();
            let out = Out::by(by_tunnel).await;
            out.goes_on().await;
            out.service_is_there();
            out.service_says(Some((status, no)));
            let over = tokio::time::timeout(Duration::from_millis(20), out.machine.over()).await;
            assert!(over.is_err(), "{what}: nobody has said it yet");
            out.stage.there.later(NEXT);
            out.stays_out(&what).await;
            let over = tokio::time::timeout(PATIENCE, out.machine.over()).await;
            assert!(over.is_ok(), "{what}: it stays connected");
            assert_eq!(out.asks(), 1, "{what}");
            out.is_forgotten(&what).await;
        }
    }
}

/// It may be another computer that has the address by now: nothing shows that it is the machine.
#[tokio::test]
async fn a_no_at_an_address_ends_the_questions_there_and_nowhere_else() {
    let mut out = Out::new().await;
    let machine = out.stage.machine(&out.account).await;
    let other = at(&machine, &out.another_address());
    other.pass().await.expect("a session at the other address");
    out.goes_on().await;
    let no = json!({"_tag": "EnvironmentAuthInvalidError", "code": "auth_invalid",
        "reason": "invalid_credential", "traceId": "t"});
    *out.stage.there.on_outage.lock().expect("the answer") = Some((401, no));
    out.stage.there.later(NEXT);
    out.stays_out("whoever is there says no").await;
    let asks = out.asks();
    { out.stage.there.on_outage.lock().expect("the answer") }.take();
    out.stays_out("it is not asked again").await;
    assert_eq!(out.asks(), asks);
    assert!(out.on_disk().await, "what is kept stays");
    other.pass().await.expect("the machine, at another address");

    // It lets this device in there again, for a yes of the service.
    out.service_is_there();
    out.stage.there.later(NEXT);
    out.gets_in("with the service").await;
    out.service_is_out();
    out.stage.there.later(HOUR);
    out.gets_in("without it again").await;

    // The next start of the app asks once more.
    out.starts_again().await;
    out.stage.there.later(NEXT);
    out.gets_in("after another start").await;
}

/// The service is there, on a slow line: each of its answers comes in time, and all of them take longer
/// than a machine that can go on without it is left alone for.
#[tokio::test]
async fn a_slow_answer_of_the_service_is_waited_for() {
    for (can_go_on, by_tunnel) in [(false, false), (true, false), (false, true), (true, true)] {
        let stage = Stage::new().await;
        for can in [&stage.there.outlasts, &stage.there.outlasts_by_tunnel] {
            can.store(can_go_on, Ordering::SeqCst);
        }
        let out = Out::with(stage, by_tunnel).await;
        out.stage.there.later(HOUR);
        let steps = ["/v1/client/dpop-token", CONNECT];
        let asked = steps.map(|step| out.stage.times(step));
        for step in steps {
            out.stage.there.holds(step);
        }
        let machine = out.machine.clone();
        let asking = tokio::spawn(async move { machine.pass().await.map(|_| ()) });
        for (step, asked) in steps.into_iter().zip(asked) {
            until(|| out.stage.times(step) == asked + 1).await;
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(9)).await;
            tokio::time::resume();
            if can_go_on && step == CONNECT {
                // It finds the service there, and the wait goes on.
                until(|| out.asks() == 1).await;
            }
            out.stage.there.lets_go(step);
        }
        let given = tokio::time::timeout(PATIENCE, asking).await;
        let given = given.expect("in time").expect("no panic");
        given.unwrap_or_else(|refusal| panic!("{can_go_on} {by_tunnel}: {refusal}"));
        assert_eq!(out.account.let_in_until(MACHINE), None);
    }
}

/// How long the machine looks for a service that is silent, from its own code.
fn machine_looks_for() -> Duration {
    let code = include_str!("../../../../../../crates/talia-connect/src/outage.rs");
    let seconds = ["FIRST", "SECOND"].map(|name| {
        let begin = format!("const {name}: Duration = Duration::from_secs(");
        let (_, rest) = code.split_once(&begin).expect(name);
        let (number, _) = rest.split_once(')').expect(name);
        number.parse::<u64>().expect(name)
    });
    Duration::from_secs(seconds.iter().sum())
}

/// Neither this device nor the machine hears anything of the service. The machine takes all of its time
/// to be sure of that, and this device still waits for it.
#[tokio::test]
async fn a_machine_that_waits_for_a_silent_service_is_waited_for() {
    const REDEEMS: &str = "machine/oauth/token";
    /// There and back on a slow line, over the tunnel too.
    const WAY: Duration = Duration::from_secs(2);
    let takes = machine_looks_for() + WAY;
    let patience = crate::connect::web::PATIENCE;
    assert!(takes < patience, "{takes:?} of {patience:?}");
    for by_tunnel in [false, true] {
        let out = Out::by(by_tunnel).await;
        out.stage.there.later(HOUR);
        let asked = [CONNECT, REDEEMS].map(|step| out.stage.times(step));
        for step in [CONNECT, REDEEMS] {
            out.stage.there.holds(step);
        }
        let machine = out.machine.clone();
        let asking = tokio::spawn(async move { machine.pass().await.map(|_| ()) });
        for ((step, asked), passes) in [CONNECT, REDEEMS]
            .into_iter()
            .zip(asked)
            .zip([patience, takes])
        {
            until(|| out.stage.times(step) == asked + 1).await;
            tokio::time::pause();
            tokio::time::advance(passes).await;
            tokio::time::resume();
        }
        out.stage.there.lets_go(REDEEMS);
        let given = tokio::time::timeout(PATIENCE, asking).await;
        let given = given.expect("in time").expect("no panic");
        given.unwrap_or_else(|refusal| panic!("{by_tunnel}: {refusal}"));
        assert_eq!(out.asks(), 1);
        assert_eq!(out.account.let_in_until(MACHINE), Some(START + DAY));
    }
}

/// How many noes there were, as somebody notes it who is about to ask the machine.
async fn noted(out: &Out) -> Without {
    let inner = out.account.inner();
    let key = inner.key().await.expect("a key");
    let address = out.address();
    let of = (Some(address.as_str()), key.thumbprint());
    let (_, since) = inner
        .lasting(inner.turn(), MACHINE, of)
        .await
        .expect("a session");
    Without { since }
}

/// Nobody asks for the next session, as when the computer has left the house, and nothing else happens.
#[tokio::test]
async fn the_app_is_woken_when_a_session_without_the_service_runs_out() {
    const FIRST: i64 = 200;
    const LAST: i64 = 400;
    let out = Out::new().await;
    let (inner, without) = (out.account.inner(), noted(&out).await);
    let now = out.stage.there.now.load(Ordering::SeqCst);
    for (origin, until, ends) in [("one", DAY, FIRST), ("two", DAY / 2, LAST)] {
        let ends = (now + until, now + ends);
        inner.goes_on(inner.turn(), (MACHINE, origin), ends, without);
    }
    assert!(finish(&out.account, PATIENCE).await);
    // What is said is another time first, and then nothing.
    for (at, left) in [(FIRST, Some(now + DAY / 2)), (LAST, None)] {
        let woken = out.stage.woken.load(Ordering::SeqCst);
        out.stage.there.now.store(now + at, Ordering::SeqCst);
        until(|| out.stage.woken.load(Ordering::SeqCst) > woken).await;
        assert_eq!(out.account.let_in_until(MACHINE), left);
    }
    // It is over, and nobody is woken again and again.
    let woken = out.stage.woken.load(Ordering::SeqCst);
    out.stage.there.later(HOUR);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(out.stage.woken.load(Ordering::SeqCst), woken);
}

/// The next session of another way comes just then, and changes nothing of what is said.
#[tokio::test]
async fn an_end_that_passes_while_another_session_comes_wakes_the_app_too() {
    let out = Out::new().await;
    let (inner, without) = (out.account.inner(), noted(&out).await);
    let now = out.stage.there.now.load(Ordering::SeqCst);
    let comes = |origin, ends| {
        let ends = (now + DAY, now + ends);
        inner.goes_on(inner.turn(), (MACHINE, origin), ends, without);
    };
    comes("one", 5_000);
    comes("two", 600_000);
    assert!(finish(&out.account, PATIENCE).await);
    out.stage.there.now.store(now + 5_000, Ordering::SeqCst);
    let woken = out.stage.woken.load(Ordering::SeqCst);
    comes("two", 600_000);
    assert!(out.stage.woken.load(Ordering::SeqCst) > woken);
}

/// The no comes after the machine gave the session, and before that is noted.
#[tokio::test]
async fn a_no_that_comes_just_before_it_is_shown_leaves_nothing_on_the_screen() {
    let out = Out::new().await;
    let (inner, without) = (out.account.inner(), noted(&out).await);
    let now = out.stage.there.now.load(Ordering::SeqCst);
    let ends = (now + DAY, now + 600_000);
    inner.goes_on(inner.turn(), (MACHINE, "one"), ends, without);
    assert_eq!(out.account.let_in_until(MACHINE), Some(now + DAY));
    inner.says_no(inner.turn(), MACHINE);
    inner.goes_on(inner.turn(), (MACHINE, "one"), ends, without);
    assert_eq!(out.account.let_in_until(MACHINE), None);
}

async fn until(is: impl Fn() -> bool) {
    let waits = async {
        while !is() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, waits)
        .await
        .expect("in time");
}

#[tokio::test]
async fn a_list_of_the_account_without_the_machine_ends_it() {
    for by_tunnel in [false, true] {
        let out = Out::by(by_tunnel).await;
        out.goes_on().await;
        out.account.refresh();
        asked(&out.account).await;
        assert!(out.account.let_in_until(MACHINE).is_some(), "it is in it");
        // Nothing is asked again so soon after a clean answer, unless a person asks.
        out.stage.there.unlinked.store(true, Ordering::SeqCst);
        out.stage.there.later(60);
        out.account.refresh();
        asked(&out.account).await;
        let over = tokio::time::timeout(PATIENCE, out.machine.over()).await;
        assert!(over.is_ok(), "it stays connected");
        out.is_forgotten("taken out of the account").await;
    }
}

/// The page of a hotel, a redirect or a no that says nothing of this device: the machine is not asked.
/// Nothing is forgotten either.
#[tokio::test]
async fn an_answer_that_is_neither_does_not_count_as_out() {
    for by_tunnel in [false, true] {
        let out = Out::by(by_tunnel).await;
        out.stage.there.later(HOUR);
        for (status, body) in [
            (200, json!("<html>")),
            (302, json!("<html>")),
            (403, json!("<html>")),
            (404, json!({})),
            (429, json!({})),
        ] {
            out.service_says(Some((status, body)));
            out.stays_out(&format!("a {status}")).await;
            assert_eq!(out.asks(), 0, "{status}");
        }
        // A page of something in front of the service that is broken.
        out.service_says(Some((502, json!("<html>"))));
        out.gets_in("a 502").await;
        assert_eq!(out.asks(), 1);
    }
}

/// It is only this device that does not reach the service.
#[tokio::test]
async fn the_machine_has_the_say_whether_the_service_is_out() {
    for by_tunnel in [false, true] {
        let out = Out::by(by_tunnel).await;
        out.stage.there.finds_out.store(false, Ordering::SeqCst);
        out.service_is_out();
        out.stage.there.later(HOUR);
        let refusal = out.stays_out("the service is there").await;
        assert_eq!(out.asks(), 1);
        assert!(refusal.to_string().contains("Talia Connect"), "{refusal}");
        out.stage.there.finds_out.store(true, Ordering::SeqCst);
        out.gets_in("now it is out").await;
        out.stage.there.finds_out.store(false, Ordering::SeqCst);
        out.stage.there.later(NEXT);
        out.stays_out("and there again").await;
    }
}

#[tokio::test]
async fn an_older_machine_goes_on_as_before() {
    for by_tunnel in [false, true] {
        let out = Out::with(Stage::new().await, by_tunnel).await;
        out.service_is_out();
        out.stage.there.later(HOUR);
        out.stays_out("an older machine").await;
        assert_eq!(out.asks(), 0);
        assert!(!out.on_disk().await);
    }
}

/// Each address has a session of its own, and one without gets none now.
#[tokio::test]
async fn an_address_that_was_never_used_opens_nothing() {
    let out = Out::new().await;
    out.service_is_out();
    let machine = out.stage.machine(&out.account).await;
    let other = at(&machine, &out.another_address());
    let looked = out.stage.times("machine/.well-known/t3/environment");
    assert!(other.pass().await.is_err());
    let after = out.stage.times("machine/.well-known/t3/environment");
    assert_eq!(after, looked + 1, "it is there");
    assert_eq!(out.asks(), 0);
    // Nor does the tunnel, over which it was never used either.
    assert!(machine.pass().await.is_err());
    assert_eq!(out.asks(), 0);
}

#[tokio::test]
async fn what_it_goes_by_leaves_with_the_machine_and_with_the_sign_in() {
    for by_tunnel in [false, true] {
        let out = Out::by(by_tunnel).await;
        out.goes_on().await;
        out.account.forget_machine(MACHINE);
        out.is_forgotten("removed here").await;

        let out = Out::by(by_tunnel).await;
        out.goes_on().await;
        assert!(out.stage.file().contains(VOUCHED));
        out.account.sign_out();
        let over = tokio::time::timeout(PATIENCE, out.machine.over()).await;
        assert!(over.is_ok(), "it stays connected");
        out.stays_out("signed out").await;
        assert!(!out.on_disk().await);
    }
}

/// One from before this lets nobody in through its tunnel, and says no there as if it were for good. So
/// it is not asked there, and nothing is kept.
#[tokio::test]
async fn a_machine_that_can_do_it_only_at_its_own_addresses_is_let_alone_behind_its_tunnel() {
    let stage = Stage::new().await;
    stage.there.outlasts.store(true, Ordering::SeqCst);
    stage.there.finds_out.store(true, Ordering::SeqCst);
    let out = Out::with(stage, true).await;
    assert!(!out.on_disk().await);
    let direct = at(&out.machine, &near(&out.stage.there.machine));
    direct.pass().await.expect("a session at its own address");
    out.service_is_out();
    out.stage.there.later(HOUR);
    out.stays_out("through the tunnel").await;
    assert_eq!(out.asks(), 0);
    direct.pass().await.expect("at its own address");
    assert_eq!(out.asks(), 1);

    // It was updated, and then went back to the version before.
    let out = Out::by(true).await;
    { &out.stage.there.outlasts_by_tunnel }.store(false, Ordering::SeqCst);
    out.service_is_out();
    out.stage.there.later(HOUR);
    out.stays_out("it is older now").await;
    assert_eq!(out.asks(), 0);
}

/// Each way has a session of its own, which goes nowhere else, and all of them end together.
#[tokio::test]
async fn the_tunnel_and_an_address_of_the_machine_go_on_side_by_side() {
    let out = Out::by(true).await;
    let direct = at(&out.machine, &near(&out.stage.there.machine));
    direct.pass().await.expect("a session at its own address");
    out.goes_on().await;
    direct.pass().await.expect("at its own address");
    let outlasting = out.stage.there.outlasting.lock().expect("all").clone();
    let [(tunnel, one), (address, other)] = &outlasting[..] else {
        panic!("{outlasting:?}");
    };
    assert!(tunnel != address && one != other);
    assert_eq!(out.account.let_in_until(MACHINE), Some(START + DAY));

    // The machine says no behind its tunnel: it is not asked there again, and says so itself elsewhere.
    let no = json!({"_tag": "EnvironmentAuthInvalidError", "code": "auth_invalid",
        "reason": "invalid_credential", "traceId": "t"});
    *out.stage.there.on_outage.lock().expect("the answer") = Some((401, no));
    out.stage.there.later(NEXT);
    out.is_refused("the machine says no").await;
    { out.stage.there.on_outage.lock().expect("the answer") }.take();
    let asks = out.asks();
    out.is_refused("it is not asked again").await;
    assert_eq!(out.asks(), asks);
    // What is said of the machine stays, before its own address is asked again and after that.
    assert_eq!(out.account.let_in_until(MACHINE), Some(START + DAY));
    direct.pass().await.expect("still at its own address");
    assert_eq!(out.account.let_in_until(MACHINE), Some(START + DAY));

    // The machine finds the service, and says so at one way after the other.
    out.stage.there.finds_out.store(false, Ordering::SeqCst);
    out.stage.there.later(NEXT);
    assert!(out.account.let_in_until(MACHINE).is_some());
    assert!(direct.pass().await.is_err());
    assert_eq!(out.account.let_in_until(MACHINE), None, "no way goes on");
    out.stage.there.finds_out.store(true, Ordering::SeqCst);
    direct.pass().await.expect("at its own address again");
    // Nobody asks there any more, as when this computer has left the house.
    out.stage.there.later(NEXT + 60);
    assert_eq!(
        out.account.let_in_until(MACHINE),
        None,
        "it was not renewed"
    );
    direct.pass().await.expect("at its own address again");

    // The person removes the machine: none of it is left for either way.
    out.account.forget_machine(MACHINE);
    for way in [&out.machine, &direct] {
        let over = tokio::time::timeout(PATIENCE, way.over()).await;
        assert!(over.is_ok(), "it stays connected");
    }
    out.is_forgotten("removed here").await;
    assert!(direct.pass().await.is_err());
}

/// What is behind the tunnel says that it is another machine: nothing is sent there.
#[tokio::test]
async fn nothing_is_sent_to_another_machine_behind_the_tunnel() {
    let out = Out::by(true).await;
    out.service_is_out();
    out.stage.there.later(HOUR);
    *out.stage.there.claims.lock().expect("the claim") = Some("environment-2".to_owned());
    out.stays_out("another machine").await;
    assert_eq!(out.asks(), 0);
    { out.stage.there.claims.lock().expect("the claim") }.take();
    out.gets_in("the machine again").await;
}
