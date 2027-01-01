//! Linking and unlinking, against the stand-in's service and machine.

use tokio::sync::{Semaphore, mpsc};

use super::stand_in::{PAIRED, signed_for, unlinked};
use super::*;
use crate::connect::{Failure, Known, LinkStep, Told, Yes, link, switch};
use crate::keys::Keys;
use crate::routes::Found;
use crate::store::{Session, Token};

const CHALLENGES: &str = "/v1/client/environment-link-challenges";
const LINKS: &str = "/v1/client/environment-links";
const LISTED: &str = "/v1/client/environment-links/environment-1";
const PROOF: &str = "machine/api/connect/link-proof";
const CONFIG: &str = "machine/api/connect/relay-config";
const UNLINK: &str = "machine/api/connect/unlink";
const STATE: &str = "machine/api/connect/link-state";

type End = Result<Option<String>, Failure>;

/// What a press tells.
struct Press(mpsc::UnboundedReceiver<Told>);

impl Press {
    async fn next(&mut self) -> Told {
        let told = tokio::time::timeout(PATIENCE, self.0.recv()).await;
        told.expect("in time").expect("an end before it is over")
    }

    /// Goes on until `step` begins.
    async fn reaches(&mut self, step: LinkStep) {
        while self.next().await != Told::Step(step) {}
    }

    /// Nothing more is told for a moment: it waits for something.
    async fn waits(&mut self) {
        let moment = Duration::from_millis(100);
        let told = tokio::time::timeout(moment, self.0.recv()).await;
        assert!(told.is_err(), "{told:?}");
    }

    async fn end(mut self) -> (Vec<LinkStep>, End) {
        let mut steps = Vec::new();
        loop {
            match self.next().await {
                Told::Step(step) => steps.push(step),
                Told::Done(done) => {
                    // The end comes once, and last.
                    assert_eq!(self.0.recv().await, None);
                    return (steps, done);
                }
                Told::Unencrypted(address) => panic!("it asks about {address}"),
            }
        }
    }
}

impl Stage {
    /// The session of an app that was paired with the machine.
    fn paired(&self) -> Keys {
        Keys::of(self.session())
    }

    fn session(&self) -> Session {
        Session {
            origin: self.there.machine.clone(),
            environment_id: MACHINE.to_owned(),
            label: "A machine".to_owned(),
            token: Token::from(PAIRED.to_owned()),
        }
    }

    fn press(&self, account: &Account, on: bool) -> Press {
        Self::press_with(self.paired(), account, on)
    }

    fn press_with(keys: Keys, account: &Account, on: bool) -> Press {
        Self::press_saying(keys, account, on, None)
    }

    /// `yes`: with the yes to this address, where nothing encrypts the way.
    fn press_saying(keys: Keys, account: &Account, on: bool, yes: Option<&str>) -> Press {
        let (tell, told) = mpsc::unbounded_channel();
        let yes = yes.map(str::to_owned);
        let began = account.switch(keys, on, yes, move |one| {
            let _ = tell.send(one);
        });
        assert!(began);
        Press(told)
    }

    fn state(&self) -> Value {
        self.there.link.lock().expect("the link").clone()
    }

    fn set(&self, name: &str, value: Value) {
        self.there.link.lock().expect("the link")[name] = value;
    }

    fn instead(&self, what: &str, status: u16, body: Value) {
        let mut instead = self.there.instead.lock().expect("instead");
        instead.insert(what.to_owned(), (status, body));
    }

    fn cut(&self, what: &str) {
        self.there
            .cut
            .lock()
            .expect("the cuts")
            .insert(what.to_owned());
    }

    /// `what` waits for the test from now on.
    fn hold(&self, what: &str) -> Arc<Semaphore> {
        let held = Arc::new(Semaphore::new(0));
        let mut all = self.there.held.lock().expect("what waits");
        all.insert(what.to_owned(), Arc::clone(&held));
        held
    }

    fn listed(&self) -> bool {
        !self.there.unlinked.load(Ordering::SeqCst)
    }

    /// The machine is in the account of `user`, with its tunnel open.
    fn linked_to(&self, user: &str) {
        self.there.unlinked.store(false, Ordering::SeqCst);
        self.set("linked", json!(true));
        self.set("managedTunnelActive", json!(true));
        self.set("cloudUserId", json!(user));
    }
}

/// Waits until the stand-in has heard `what`.
async fn heard(stage: &Stage, what: &str) {
    let waiting = async {
        while stage.times(what) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, waiting)
        .await
        .expect("it is asked");
}

#[tokio::test]
async fn a_press_links_the_machine_and_another_takes_it_out() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let (steps, end) = stage.press(&account, true).end().await;
    assert_eq!(end, Ok(None));
    let forth = [
        LinkStep::Asking,
        LinkStep::Signing,
        LinkStep::Making,
        LinkStep::Opening,
    ];
    assert_eq!(steps, forth);
    assert_eq!(stage.state()["cloudUserId"], "user_1");
    assert!(stage.listed());
    let said = stage.there.said.lock().expect("what was said").clone();
    let given = |path: &str| {
        let (_, body) = said.iter().find(|(at, _)| at == path).expect(path);
        body.clone()
    };
    // What the service gave is what the machine has, and the challenge what it signed.
    let config = given("/api/connect/relay-config");
    let secrets = stage.there.given.lock().expect("given").clone();
    let is_given = |value: &Value| secrets.iter().any(|one| *value == one.as_str());
    assert!(is_given(&config["environmentCredential"]));
    assert!(is_given(&config["endpointRuntime"]["connectorToken"]));
    assert!(is_given(&given("/api/connect/link-proof")["challenge"]));
    assert_eq!(config["relayUrl"], stage.there.service);

    // Again changes nothing: it is linked.
    assert_eq!(stage.press(&account, true).end().await.1, Ok(None));
    assert_eq!(stage.times(LINKS), 1);

    let (steps, end) = stage.press(&account, false).end().await;
    assert_eq!(end, Ok(None));
    assert_eq!(steps, [LinkStep::Closing, LinkStep::Leaving]);
    assert_eq!(stage.state(), unlinked());
    assert!(!stage.listed());
}

#[tokio::test]
async fn a_second_press_does_nothing_while_the_first_works() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let gate = stage.hold(PROOF);
    let press = stage.press(&account, true);
    heard(&stage, PROOF).await;
    assert!(!account.switch(stage.paired(), true, None, |_| panic!("it is told nothing")));
    assert!(!account.switch(stage.paired(), false, None, |_| panic!(
        "it is told nothing"
    )));
    // Nobody listens any more, as when the window is closed; the app that quits waits for it.
    drop(press);
    let quits = tokio::spawn({
        let account = account.clone();
        async move { finish(&account, PATIENCE).await }
    });
    gate.add_permits(1);
    assert!(quits.await.expect("no panic"));
    assert_eq!(stage.state()["linked"], true);
    assert_eq!((stage.times(LINKS), stage.times(UNLINK)), (1, 0));
}

#[tokio::test]
async fn nobody_is_linked_without_a_sign_in() {
    let stage = Stage::new().await;
    let account = stage.app().await;
    let failure = stage.press(&account, true).end().await.1;
    let failure = failure.expect_err("nobody is signed in");
    assert!(failure.words.starts_with("Sign in"), "{failure:?}");
    assert_eq!(stage.times(PROOF) + stage.times(CHALLENGES), 0);

    // Turning it off needs none: the machine closes its tunnel.
    stage.linked_to("user_1");
    let (_, end) = stage.press(&account, false).end().await;
    let note = end.expect("closed").expect("a word");
    assert!(note.contains("goes on listing"), "{note}");
    // Where to take it out is named.
    assert!(note.contains("Talia Connect settings"), "{note}");
    assert_eq!(stage.state()["linked"], false);
    assert!(stage.listed());
}

#[tokio::test]
async fn signing_out_in_between_stops_it_and_takes_the_link_back() {
    // Before the machine has signed, and after the service has made the link.
    for (at, made) in [(PROOF, 0), (LINKS, 1)] {
        let stage = Stage::new().await;
        stage.there.unlinked.store(true, Ordering::SeqCst);
        let account = stage.signed_in().await;
        let gate = stage.hold(at);
        let press = stage.press(&account, true);
        heard(&stage, at).await;
        account.sign_out();
        // Somebody else signs in, whose account it is not to get into.
        "user_2".clone_into(&mut stage.there.user.lock().expect("the user"));
        stage.sign_in(&account).await;
        gate.add_permits(9);
        let failure = press.end().await.1.expect_err("it stops");
        assert!(failure.words.contains("sign-in changed"), "{failure:?}");
        assert_eq!(stage.times(LINKS), made, "{at}");
        assert_eq!(stage.times(CONFIG), 0, "{at}");
        assert_eq!(stage.times(LISTED), made, "{at}");
        assert_eq!(stage.state(), unlinked(), "{at}");
        assert!(!stage.listed(), "{at}");
    }
}

#[tokio::test]
async fn what_the_machine_does_not_take_is_taken_back() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let tag = "EnvironmentCloudEndpointUnavailableError";
    let message = "Managed endpoint runtime could not be started.";
    stage.instead(CONFIG, 503, json!({"_tag": tag, "message": message}));
    let (steps, end) = stage.press(&account, true).end().await;
    let failure = end.expect_err("it does not run");
    let words = format!("Could not configure environment relay access: {message}");
    assert_eq!(failure.words, words);
    assert_eq!(steps.last(), Some(&LinkStep::TakingBack));
    assert_eq!((stage.times(LISTED), stage.listed()), (1, false));

    // The service cannot be told either: the person has to know what is left.
    stage.instead(LISTED, 503, json!({}));
    let failure = stage.press(&account, true).end().await.1;
    let failure = failure.expect_err("it does not run");
    assert!(failure.words.contains("may still list"), "{failure:?}");
    assert!(stage.listed());
    // Once it is out of the account, why it does not run is left.
    let left = failure.unlisted().expect("a reason");
    assert_eq!((left.words, left.listed), (words, false));
}

#[tokio::test]
async fn an_answer_that_is_lost_is_asked_about() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    // The machine has done it and could not say so.
    stage.cut(CONFIG);
    assert_eq!(stage.press(&account, true).end().await.1, Ok(None));
    assert_eq!((stage.times(LISTED), stage.listed()), (0, true));

    // It has closed its tunnel, and says so when it is asked again.
    stage.cut(UNLINK);
    assert_eq!(stage.press(&account, false).end().await.1, Ok(None));
    assert!(!stage.listed());

    // The service made a link and could not say so.
    stage.cut(LINKS);
    let failure = stage.press(&account, true).end().await.1;
    failure.expect_err("there is no link to hand over");
    assert!(!stage.listed());
    assert_eq!(stage.state(), unlinked());
}

#[tokio::test]
async fn a_machine_that_closes_the_way_it_was_reached_by_is_unlinked() {
    // Cloudflare's own answers, once the machine's program has gone.
    for status in [502, 530] {
        let stage = Stage::new().await;
        let account = stage.signed_in().await;
        stage.linked_to("user_1");
        let gone = json!("error code: 1033");
        stage.instead(UNLINK, status, gone.clone());
        let held = stage.hold(UNLINK);
        let press = stage.press(&account, false);
        heard(&stage, UNLINK).await;
        // Its way is gone from now on.
        stage.instead(STATE, status, gone);
        held.add_permits(9);
        let (steps, end) = press.end().await;
        // It is out of the account. That its tunnel is closed nobody has said.
        let note = end.expect("it is unlinked").expect("a word");
        assert!(note.contains("did not confirm"), "{note}");
        assert!(note.contains("no longer leads"), "{note}");
        assert_eq!(steps, [LinkStep::Closing, LinkStep::Closing]);
        assert_eq!((stage.times(LISTED), stage.listed()), (1, false));

        // Without the service nothing is known to be done.
        stage.linked_to("user_1");
        stage.instead(LISTED, 500, json!({}));
        let failure = stage.press(&account, false).end().await.1;
        let failure = failure.expect_err("nobody has said anything");
        assert!(failure.words.contains("did not confirm"), "{failure:?}");
        assert!(failure.words.contains("may still list"), "{failure:?}");
        assert!(failure.listed);
        // Whether the tunnel is open is the machine's to say.
        assert_eq!(failure.unlisted(), None);
    }
}

#[tokio::test]
async fn whose_a_machine_is_is_not_guessed() {
    // It could not say whose it is, nor that it is closed.
    let silent = async || {
        let stage = Stage::new().await;
        let account = stage.signed_in().await;
        stage.instead(STATE, 530, json!("error code: 1033"));
        stage.cut(UNLINK);
        (stage, account)
    };
    // The account did not have it, so it may be in another one.
    let (stage, account) = silent().await;
    stage.instead(LISTED, 200, json!({"ok": false}));
    let failure = stage.press(&account, false).end().await.1;
    let failure = failure.expect_err("nothing is known to be done");
    assert!(failure.words.contains("did not confirm"), "{failure:?}");
    assert!(!failure.words.contains("no longer leads"), "{failure:?}");
    // The system's words for a lost line are no sentence, and another one follows.
    assert!(failure.words.contains(". The machine did"), "{failure:?}");

    // The account had it.
    let (stage, account) = silent().await;
    let note = stage.press(&account, false).end().await.1;
    let note = note.expect("it is out of the account").expect("a word");
    assert!(note.contains("did not confirm"), "{note}");
    assert!(!note.contains("no longer leads"), "{note}");

    // A yes that is none of the service's.
    let (stage, account) = silent().await;
    stage.instead(LISTED, 200, json!("a page"));
    let failure = stage.press(&account, false).end().await.1;
    assert!(failure.expect_err("not told").listed);
}

#[tokio::test]
async fn a_link_that_the_machine_still_holds_is_not_taken_back() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let held = stage.hold(CONFIG);
    stage.cut(CONFIG);
    let press = stage.press(&account, true);
    heard(&stage, CONFIG).await;
    // It has not begun with it when it is asked first.
    stage.instead(STATE, 200, unlinked());
    let before = stage.times(STATE);
    held.add_permits(1);
    let asked = async {
        while stage.times(STATE) == before {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let asked = tokio::time::timeout(PATIENCE, asked).await;
    asked.expect("it is asked");
    stage.there.instead.lock().expect("instead").remove(STATE);
    assert_eq!(press.end().await.1, Ok(None));
    assert_eq!((stage.times(LISTED), stage.listed()), (0, true));
}

/// The connection is up, over the only way.
fn opens(there: &mut Gate) {
    let way = there.routes()[0].clone();
    there.open(way);
}

#[tokio::test]
async fn a_connection_that_is_lost_for_a_moment_does_not_end_a_link() {
    // While the service makes the tunnel, and while the machine opens it: then the answer is lost
    // with the connection.
    for (at, step) in [(LINKS, LinkStep::Making), (CONFIG, LinkStep::Opening)] {
        let stage = Stage::new().await;
        let account = stage.signed_in().await;
        let mut there = Gate::new(stage.session(), Trust::default());
        opens(&mut there);
        let held = stage.hold(at);
        if at == CONFIG {
            stage.cut(CONFIG);
        }
        let mut press = Stage::press_with(there.keys(), &account, true);
        heard(&stage, at).await;
        press.reaches(step).await;
        there.close();
        held.add_permits(1);
        press.waits().await;
        opens(&mut there);
        assert_eq!(press.end().await.1, Ok(None), "{at}");
        assert_eq!((stage.times(LISTED), stage.listed()), (0, true), "{at}");
    }
}

#[tokio::test]
async fn a_machine_whose_way_ends_with_its_tunnel_says_over_the_next_one_that_it_is_closed() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    stage.linked_to("user_1");
    let mut there = Gate::new(stage.session(), Trust::default());
    opens(&mut there);
    let held = stage.hold(UNLINK);
    stage.cut(UNLINK);
    let mut press = Stage::press_with(there.keys(), &account, false);
    heard(&stage, UNLINK).await;
    there.close();
    held.add_permits(1);
    // The service hears of it without the machine.
    heard(&stage, LISTED).await;
    while press.0.try_recv().is_ok() {}
    press.waits().await;
    opens(&mut there);
    assert_eq!(press.end().await.1, Ok(None));
    assert!(!stage.listed());
}

#[tokio::test]
async fn a_link_that_nobody_can_ask_about_any_more_is_taken_back() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let mut there = Gate::new(stage.session(), Trust::default());
    opens(&mut there);
    let held = stage.hold(CONFIG);
    stage.cut(CONFIG);
    let press = Stage::press_with(there.keys(), &account, true);
    heard(&stage, CONFIG).await;
    // The server was taken out of the app.
    there.close();
    drop(there);
    held.add_permits(1);
    let (steps, end) = press.end().await;
    end.expect_err("it is not known to be linked");
    assert_eq!(steps.last(), Some(&LinkStep::TakingBack));
    assert_eq!((stage.times(LISTED), stage.listed()), (1, false));
}

#[tokio::test]
async fn a_machine_that_goes_on_by_itself_keeps_the_link() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let gate = stage.hold(CONFIG);
    let message = "This machine is linked and goes on opening its tunnel by itself.";
    let tag = "EnvironmentHttpInternalServerError";
    stage.instead(CONFIG, 500, json!({"_tag": tag, "message": message}));
    let press = stage.press(&account, true);
    heard(&stage, CONFIG).await;
    stage.linked_to("user_1");
    gate.add_permits(1);
    let failure = press.end().await.1.expect_err("it says how it is");
    assert!(failure.words.ends_with(message), "{failure:?}");
    assert_eq!((stage.times(LISTED), stage.listed()), (0, true));
}

#[tokio::test]
async fn the_service_says_why_it_makes_no_link() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let tag = "RelayEnvironmentLinkLimitExceededError";
    let limit = json!({"_tag": tag, "maxTunnels": 5, "traceId": "trace-1"});
    stage.instead(LINKS, 403, limit);
    let failure = stage.press(&account, true).end().await.1;
    let failure = failure.expect_err("there is no place");
    assert_eq!(failure.full, Some(5));
    assert!(failure.words.contains("already has its 5 machines"));
    // Told no, there is nothing to take back.
    assert_eq!(stage.times(LISTED), 0);

    // A link for another machine is not handed to this one.
    stage.there.instead.lock().expect("instead").clear();
    let kind = "cloudflare_tunnel";
    let other = json!({
        "ok": true, "cloudUserId": "user_1", "environmentId": "environment-2",
        "endpoint": {"httpBaseUrl": "x", "wsBaseUrl": "x", "providerKind": kind},
        "endpointRuntime": null, "relayIssuer": "x", "environmentCredential": "x",
        "cloudMintPublicKey": "x",
    });
    stage.instead(LINKS, 200, other);
    let others = "/v1/client/environment-links/environment-2";
    stage.instead(others, 200, json!({"ok": true}));
    let failure = stage.press(&account, true).end().await.1;
    let failure = failure.expect_err("it is of another");
    assert!(failure.words.contains("different environment"));
    // The link that was made is taken back, and not one that was not.
    assert_eq!((stage.times(CONFIG), stage.times(LISTED)), (0, 0));
    assert_eq!(stage.times(others), 1);
    assert!(!failure.words.contains("may still list"), "{failure:?}");
}

#[tokio::test]
async fn a_proof_of_another_machine_does_not_reach_the_service() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let another = signed_for("environment-2", "made-up");
    for proof in [another.as_str(), "no proof"] {
        stage.instead(PROOF, 200, json!(proof));
        let failure = stage.press(&account, true).end().await.1;
        let failure = failure.expect_err("it is of another");
        assert!(failure.words.contains("the one to be linked"));
    }
    assert_eq!((stage.times(LINKS), stage.times(LISTED)), (0, 0));
}

#[tokio::test]
async fn a_link_with_another_service_is_left_alone() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    stage.linked_to("user_1");
    stage.set("relayUrl", json!("https://relay.example.org"));
    let before = stage.state();
    for on in [true, false] {
        let failure = stage.press(&account, on).end().await.1;
        let failure = failure.expect_err("it is not Talia Connect's");
        assert!(failure.words.contains("another service"), "{failure:?}");
    }
    assert_eq!(stage.state(), before);
    assert_eq!((stage.times(CHALLENGES), stage.times(LISTED)), (0, 0));
}

#[tokio::test]
async fn a_machine_of_another_account_is_only_closed() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    stage.linked_to("user_2");
    let failure = stage.press(&account, true).end().await.1;
    let failure = failure.expect_err("it is somebody else's");
    assert!(failure.words.contains("different cloud account"));
    assert_eq!(stage.times(CHALLENGES), 0);
    assert_eq!(stage.press(&account, false).end().await.1, Ok(None));
    assert_eq!(stage.state(), unlinked());
    // It is not in this account.
    assert_eq!(stage.times(LISTED), 0);
}

#[tokio::test]
async fn the_service_that_does_not_hear_of_the_end_goes_on_listing_it() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    stage.linked_to("user_1");
    stage.instead(LISTED, 500, json!({}));
    let failure = stage.press(&account, false).end().await.1;
    let failure = failure.expect_err("the service was not told");
    assert!(failure.short.starts_with("Disconnected here, but"));
    assert_eq!(stage.state(), unlinked());

    assert!(failure.words.contains("Talia Connect settings"));
    assert_eq!(failure.unlisted(), None);
}

#[tokio::test]
async fn a_machine_that_does_not_close_its_tunnel_leaves_the_account() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    stage.linked_to("user_1");
    // It turns it down: nothing is done anywhere.
    let refusal =
        json!({"_tag": "EnvironmentScopeRequiredError", "requiredPermission": "relay:write"});
    stage.instead(UNLINK, 403, refusal);
    let failure = stage.press(&account, false).end().await.1;
    failure.expect_err("it may not be done");
    assert_eq!((stage.times(LISTED), stage.listed()), (0, true));

    // It could not: the service, which can cut the tunnel off, is told. It is not said to be closed.
    let said = json!({"_tag": "EnvironmentHttpInternalServerError", "message": "It is open."});
    stage.instead(UNLINK, 500, said);
    let failure = stage.press(&account, false).end().await.1;
    let failure = failure.expect_err("it is open");
    let words = "It is open. Talia Connect no longer leads anybody to it.";
    assert!(failure.words.ends_with(words), "{failure:?}");
    assert_eq!((stage.times(LISTED), stage.listed()), (1, false));
}

#[tokio::test]
async fn how_a_machine_stands_is_read_or_not_known() {
    let stage = Stage::new().await;
    let known = link::state(&stage.paired()).await;
    assert!(matches!(&known, Known::Read(state) if !state.is_on()));
    let refusal =
        json!({"_tag": "EnvironmentHttpInternalServerError", "message": "T3 Code broke."});
    stage.instead(STATE, 500, refusal);
    let Known::Failed(why) = link::state(&stage.paired()).await else {
        panic!("it cannot be read");
    };
    assert_eq!(
        why,
        "Could not read environment cloud link state: talia broke."
    );
    let refusal =
        json!({"_tag": "EnvironmentScopeRequiredError", "requiredPermission": "relay:read"});
    stage.instead(STATE, 403, refusal);
    let refused = link::state(&stage.paired()).await;
    assert!(matches!(&refused, Known::Failed(why) if why.contains("view and manage")));
    for (status, body) in [(404, json!({})), (405, json!(null))] {
        stage.instead(STATE, status, body);
        assert_eq!(link::state(&stage.paired()).await, Known::Old);
    }
    // Something that is no state is not read as "off".
    stage.instead(STATE, 200, json!({"ok": true}));
    assert!(matches!(
        link::state(&stage.paired()).await,
        Known::Failed(_)
    ));
}

#[tokio::test]
async fn a_machine_looks_again_before_it_says_how_it_stands() {
    const LOOK: &str = "machine/api/connect/reachability";
    let stage = Stage::new().await;
    stage.linked_to("user_1");
    let look = async || {
        let (tell, mut told) = mpsc::unbounded_channel();
        link::begin(stage.paired(), link::Ask::Look, move |heard| {
            let _ = tell.send(heard);
        });
        let heard = tokio::time::timeout(PATIENCE, told.recv()).await;
        heard.expect("in time").expect("an answer")
    };
    // The first cannot look, and says how it is all the same.
    for (status, times) in [(500, 1), (200, 2)] {
        stage.instead(LOOK, status, json!({"status": "reachable"}));
        let heard = look().await;
        assert!(matches!(heard, link::Heard::State(Known::Read(state)) if state.linked));
        assert_eq!((stage.times(LOOK), stage.times(STATE)), (times, times));
    }
}

#[tokio::test]
async fn webhooks_are_held_for_a_machine_and_the_rest_stays() {
    const PREFERENCES: &str = "machine/api/connect/preferences";
    let stage = Stage::new().await;
    let press = async |on: bool| {
        let (tell, mut told) = mpsc::unbounded_channel();
        link::begin(stage.paired(), link::Ask::Hold { on }, move |heard| {
            let _ = tell.send(heard);
        });
        let heard = tokio::time::timeout(PATIENCE, told.recv()).await;
        match heard.expect("in time") {
            Some(link::Heard::Held(held)) => held,
            other => panic!("{other:?}"),
        }
    };
    let refused = press(true).await.expect_err("it has no tunnel");
    assert!(refused.words.contains("not on"), "{refused:?}");
    assert_eq!(stage.times(PREFERENCES), 0);

    stage.linked_to("user_1");
    stage.set("publishAgentActivity", json!(true));
    for on in [true, false] {
        let state = press(on).await.expect("it is changed");
        assert_eq!(state.hold_webhooks_while_offline, Some(on));
        // As it was, and not as the page had it.
        assert!(state.publish_agent_activity);
        assert_eq!(stage.state()["holdWebhooksWhileOffline"], on);
    }
    let refusal =
        json!({"_tag": "EnvironmentHttpInternalServerError", "message": "The relay is away."});
    stage.instead(PREFERENCES, 500, refusal);
    let words = "Could not update environment cloud preferences: The relay is away.";
    assert_eq!(press(true).await.expect_err("refused").words, words);
    // A server that knows nothing of it says yes, and holds nothing.
    let mut old = stage.state();
    old.as_object_mut()
        .expect("a state")
        .remove("holdWebhooksWhileOffline");
    stage.instead(PREFERENCES, 200, old);
    let refused = press(true).await.expect_err("it does not hold them");
    assert!(refused.words.contains("Update it"), "{refused:?}");
    assert_eq!(format!("{:?}", link::Ask::Hold { on: true }), "Hold(true)");
}

#[tokio::test]
async fn the_devices_of_the_account_are_let_in_at_home_by_a_machine_that_can_do_it() {
    const PREFERENCES: &str = "machine/api/connect/preferences";
    let stage = Stage::new().await;
    let press = async |on: bool| {
        let (tell, mut told) = mpsc::unbounded_channel();
        link::begin(stage.paired(), link::Ask::AtHome { on }, move |heard| {
            let _ = tell.send(heard);
        });
        let heard = tokio::time::timeout(PATIENCE, told.recv()).await;
        match heard.expect("in time") {
            Some(link::Heard::Held(held)) => held,
            other => panic!("{other:?}"),
        }
    };
    let refused = press(true).await.expect_err("it has no tunnel");
    assert!(refused.words.contains("not on"), "{refused:?}");
    assert_eq!(stage.times(PREFERENCES), 0);

    stage.linked_to("user_1");
    stage.set("publishAgentActivity", json!(true));
    for on in [true, false] {
        let state = press(on).await.expect("it is changed");
        assert_eq!(state.account_devices_at_home, Some(on));
        assert!(state.publish_agent_activity);
    }
    let refusal = json!({"_tag": "EnvironmentHttpForbiddenError", "message": "Not now."});
    stage.instead(PREFERENCES, 403, refusal);
    let words = press(true).await.expect_err("refused").words;
    assert!(words.ends_with(": Not now."), "{words}");
    // An older server says yes, and opens nothing.
    let mut old = stage.state();
    let fields = old.as_object_mut().expect("a state");
    fields.remove("accountDevicesAtHome");
    stage.instead(PREFERENCES, 200, old);
    let refused = press(true).await.expect_err("it cannot do it");
    assert!(refused.words.contains("Update it"), "{refused:?}");
    assert_eq!(
        format!("{:?}", link::Ask::AtHome { on: true }),
        "AtHome(true)"
    );
}

#[tokio::test]
async fn no_secret_is_in_what_a_person_sees() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let mut seen = String::new();
    for what in [PROOF, CONFIG, LINKS, CHALLENGES, LISTED] {
        stage.there.instead.lock().expect("instead").clear();
        // After a 500 the machine would be asked for a while whether it goes on.
        let status = if what == CONFIG { 400 } else { 500 };
        stage.instead(what, status, json!("nothing that can be read"));
        let end = stage.press(&account, true).end().await;
        seen.push_str(&format!("{end:?}"));
    }
    for secret in stage.there.given.lock().expect("given").iter() {
        assert!(!seen.contains(secret), "{seen}");
    }
    let ask = link::Ask::Switch {
        account,
        on: true,
        unencrypted: None,
    };
    assert_eq!(format!("{ask:?}"), "Switch(true)");
}

#[test]
fn it_says_and_sends_what_upstream_does() {
    let upstream = include_str!("../../../tests/upstream/expected/connect_switch.json");
    let upstream: Value = serde_json::from_str(upstream).expect("upstream's answers");
    let (service, origin) = ("https://relay.example.org", "http://192.0.2.7:3773");
    let bodies = link::bodies::all(service, origin, &upstream["link"]);
    let theirs = upstream["bodies"].as_array().expect("the bodies");
    assert_eq!(bodies.as_slice(), theirs.as_slice());
    switch::tests::compare(&upstream);
}

const RIGHT: &str = "machine/api/talia/connect-right";

/// A machine that says so of the sign-in it was paired with, which may not link it.
async fn paired_only(right: &str) -> (Stage, Account) {
    let stage = Stage::new().await;
    stage.set("linkableHere", json!(false));
    stage.set("connectRight", json!(right));
    let account = stage.signed_in().await;
    (stage, account)
}

#[tokio::test]
async fn a_paired_sign_in_is_given_the_right_at_the_press() {
    let (stage, account) = paired_only("press").await;
    assert_eq!(stage.times(RIGHT), 0, "nothing before the press");
    let (steps, end) = stage.press(&account, true).end().await;
    assert_eq!(end, Ok(None));
    let first = [LinkStep::Asking, LinkStep::Allowing, LinkStep::Asking];
    assert_eq!(steps[..3], first);
    assert_eq!(stage.state()["linked"], true);

    // Turning it off needs no right, and asks for none. Nor does one that has it.
    assert_eq!(stage.press(&account, false).end().await.1, Ok(None));
    assert_eq!(stage.press(&account, true).end().await.1, Ok(None));
    assert_eq!(stage.times(RIGHT), 1);
}

/// Another way there goes by another sign-in, which was given nothing.
#[tokio::test]
async fn the_sign_in_that_was_given_the_right_does_all_that_needs_it() {
    let (stage, account) = paired_only("press").await;
    let session = stage.session();
    let first = Route::paired(&session.origin, session.clone());
    let token = Token::from("made-up-other".to_owned());
    let other = Route::paired("http://other.invalid", Session { token, ..session });
    let mut there = Gate::by(first.clone(), vec![other.clone()], Trust::default());
    there.open(first);
    let held = stage.hold(CHALLENGES);
    let press = Stage::press_with(there.keys(), &account, true);
    heard(&stage, CHALLENGES).await;
    there.open(other);
    held.add_permits(1);
    assert_eq!(press.end().await.1, Ok(None));
    assert_eq!((stage.times(PROOF), stage.times(CONFIG)), (1, 1));
    assert_eq!(stage.state()["linked"], true);
}

#[tokio::test]
async fn a_machine_that_does_not_give_the_right_is_not_linked() {
    let (stage, account) = paired_only("press").await;
    let refusal = json!({"_tag": "EnvironmentHttpForbiddenError", "message": "Not this one."});
    stage.instead(RIGHT, 403, refusal);
    let failure = stage.press(&account, true).end().await.1.expect_err("no");
    assert!(failure.words.ends_with(": Not this one."), "{failure:?}");
    assert_eq!((stage.times(PROOF), stage.times(LINKS)), (0, 0));
    assert_eq!(stage.state()["linked"], false);
}

#[tokio::test]
async fn a_sign_in_that_is_not_given_it_asks_for_nothing() {
    for right in ["never", "something new"] {
        let (stage, account) = paired_only(right).await;
        let failure = stage.press(&account, true).end().await.1.expect_err("no");
        assert!(failure.words.contains("permission"), "{failure:?}");
        assert_eq!((stage.times(RIGHT), stage.times(PROOF)), (0, 0), "{right}");
    }
}

/// At an address of this computer nobody is in between. The other leads there as well, as one at home.
#[tokio::test]
async fn where_the_tunnel_leads_counts_only_over_a_sure_way_or_from_the_account() {
    let stage = Stage::new().await;
    let there = "https://prod-0123456789abcdef.example.org";
    let state = json!({"linked": true, "managedTunnelActive": true, "linkRevoked": false,
        "tunnelHostname": there.strip_prefix("https://"), "publishAgentActivity": false,
        "holdWebhooksWhileOffline": true});
    stage.instead(STATE, 200, state.clone());
    stage.instead("machine/api/connect/preferences", 200, state);
    let here = stage.session();
    let port = here.origin.rsplit_once(':').expect("a port").1;
    let at_home = Session {
        origin: format!("http://0.0.0.0:{port}"),
        ..here.clone()
    };
    for (session, is_sure) in [(here, true), (at_home, false)] {
        let Known::Read(read) = link::state(&Keys::of(session.clone())).await else {
            panic!("it is read");
        };
        let (tell, mut told) = mpsc::unbounded_channel();
        link::begin(
            Keys::of(session),
            link::Ask::Hold { on: true },
            move |heard| {
                let _ = tell.send(heard);
            },
        );
        let held = tokio::time::timeout(PATIENCE, told.recv()).await;
        let Ok(Some(link::Heard::Held(Ok(held)))) = held else {
            panic!("it is held");
        };
        for link in [*read, held] {
            assert_eq!(link.address(None).is_some(), is_sure);
            assert_eq!(link.withholds_address(None), !is_sure);
            assert_eq!(link.address(Some(there)).as_deref(), Some(there));
        }
    }
}

const TAILSCALE: &str = "100.80.1.2";

impl Stage {
    /// The way by a pairing with this address of the machine.
    fn by_hand(&self, host: &str) -> Route {
        let origin = self.there.machine.replace("127.0.0.1", host);
        let session = Session {
            origin: origin.clone(),
            ..self.session()
        };
        Route::paired(&origin, session)
    }

    /// The addresses at which the machine was asked anything about a link.
    fn linked_at(&self) -> Vec<String> {
        let all = self.there.linked_at.lock().expect("where").clone();
        let mut hosts: Vec<String> = { all.into_iter() }
            .filter_map(|(host, _)| Some(host.split(':').next()?.to_owned()))
            .collect();
        hosts.dedup();
        hosts
    }
}

/// Connected over the first of these.
fn connected(first: Route, others: Vec<Route>, trust: Trust) -> Gate {
    let mut there = Gate::by(first.clone(), others, trust);
    there.open(first);
    there
}

/// The press ends with the question, and nothing was asked of the machine or the service. Gives the
/// address it is about.
async fn asks(stage: &Stage, account: &Account, there: &Gate, yes: Option<&str>) -> String {
    let before = stage.linked_at();
    let mut press = Stage::press_saying(there.keys(), account, true, yes);
    press.reaches(LinkStep::Asking).await;
    let told = press.next().await;
    let Told::Unencrypted(address) = told else {
        panic!("{told:?}");
    };
    assert_eq!(press.0.recv().await, None);
    assert_eq!(stage.linked_at(), before);
    assert_eq!((stage.times(CHALLENGES), stage.times(LINKS)), (0, 0));
    assert!(!account.is_switching(MACHINE));
    address
}

#[tokio::test]
async fn a_machine_is_linked_over_a_protected_way_while_another_is_in_use() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let (home, own) = (stage.by_hand("0.0.0.0"), stage.by_hand("127.0.0.1"));
    let there = connected(home, vec![own], Trust::default());
    let press = Stage::press_with(there.keys(), &account, true);
    assert_eq!(press.end().await.1, Ok(None));
    assert_eq!((stage.times(PROOF), stage.times(CONFIG)), (1, 1));
    assert_eq!(stage.linked_at(), ["127.0.0.1"]);
}

#[tokio::test]
async fn without_a_protected_way_a_machine_is_linked_after_a_yes() {
    // There is no other way, or its sign-in is not good any more.
    for has_other in [false, true] {
        let stage = Stage::new().await;
        let account = stage.signed_in().await;
        let session = Session {
            token: Token::from("made-up-other".to_owned()),
            ..stage.session()
        };
        let other = Route::paired(&session.origin.clone(), session);
        let others = if has_other { vec![other] } else { Vec::new() };
        let there = connected(stage.by_hand("0.0.0.0"), others, Trust::default());
        let address = asks(&stage, &account, &there, None).await;
        // The question is asked again as long as nobody says yes.
        asks(&stage, &account, &there, None).await;
        assert_eq!(stage.state()["linked"], false);

        let press = Stage::press_saying(there.keys(), &account, true, Some(&address));
        assert_eq!(press.end().await.1, Ok(None));
        assert_eq!(stage.linked_at(), ["0.0.0.0"]);
        assert_eq!(stage.state()["linked"], true);
    }
}

#[tokio::test]
async fn a_yes_is_to_the_address_that_was_asked_about() {
    const HOME: &str = "192.168.1.20";
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.there.machine.strip_prefix("http://").expect("plain");
    let trust = Trust::leading(&[HOME], machine.parse().expect("an address"), &[]);
    let (first, second) = (stage.by_hand("0.0.0.0"), stage.by_hand(HOME));
    let mut there = connected(first.clone(), vec![second.clone()], trust);
    let address = asks(&stage, &account, &there, None).await;
    assert_eq!(address, first.saved());

    // The app goes over another one by the time of the yes, without a break in between.
    there.open(second.clone());
    let address = asks(&stage, &account, &there, Some(&address)).await;
    assert_eq!(address, second.saved());
    let press = Stage::press_saying(there.keys(), &account, true, Some(&address));
    assert_eq!(press.end().await.1, Ok(None));
    assert_eq!(stage.linked_at(), [HOME]);
}

#[tokio::test]
async fn a_protected_way_that_stops_answering_leaves_the_link_to_the_next() {
    let stage = Stage::new().await;
    let (first, second) = (stage.by_hand("localhost"), stage.by_hand("127.0.0.1"));
    let machine = stage.there.machine.strip_prefix("http://").expect("plain");
    let trust = Trust::leading(&["localhost"], machine.parse().expect("an address"), &[]);
    // It says who it is, and then nothing more.
    let _held = stage.hold(&format!("{STATE} at localhost"));
    let there = connected(first, vec![second.clone()], trust);
    let keys = there.keys();
    let mut looking = tokio::spawn(async move { link::way_to_link(&keys).await });
    let both = async {
        while stage.times(STATE) < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, both)
        .await
        .expect("both are asked");
    // The first one has its time.
    let moment = Duration::from_millis(100);
    assert!(tokio::time::timeout(moment, &mut looking).await.is_err());
    tokio::time::pause();
    tokio::time::advance(link::LOOKS).await;
    tokio::time::resume();
    let found = tokio::time::timeout(PATIENCE, looking).await;
    let (way, known) = { found.expect("in time").expect("no panic") }.expect("a way");
    assert_eq!(way.origin(), second.saved());
    assert!(matches!(known, Some(Known::Read(_))), "{known:?}");
}

#[tokio::test]
async fn a_name_that_the_system_goes_on_looking_for_does_not_hold_up_the_question() {
    const NAME: &str = "tower.example";
    let stage = Stage::new().await;
    let trust = Trust::default();
    trust.lead(NAME, &[]);
    let first = stage.by_hand(NAME);
    let there = connected(first.clone(), Vec::new(), trust);
    let keys = there.keys();
    tokio::time::pause();
    let found = tokio::time::timeout(link::LOOKS, link::way_to_link(&keys)).await;
    tokio::time::resume();
    let (way, known) = found.expect("in time").expect("a way");
    assert_eq!(way.origin(), first.saved());
    // Nothing is known of it: the person is asked.
    assert!(known.is_none(), "{known:?}");
}

/// The machine at a number of Tailscale's, which this computer reaches by Tailscale or not.
fn at_tailscale(stage: &Stage, is_on: bool) -> Gate {
    let machine = stage.there.machine.strip_prefix("http://").expect("plain");
    let mut machine: std::net::SocketAddr = machine.parse().expect("an address");
    if !is_on {
        // Then the number at this end is not one of Tailscale's.
        machine.set_ip([0, 0, 0, 0].into());
    }
    let trust = Trust::leading(&[TAILSCALE], machine, &[machine.ip()]);
    connected(stage.by_hand(TAILSCALE), Vec::new(), trust)
}

#[tokio::test]
async fn an_address_of_tailscale_that_was_paired_by_hand_is_linked_over_tailscale_alone() {
    for is_on in [true, false] {
        let stage = Stage::new().await;
        let account = stage.signed_in().await;
        let there = at_tailscale(&stage, is_on);
        if is_on {
            let press = Stage::press_with(there.keys(), &account, true);
            assert_eq!(press.end().await.1, Ok(None));
            assert_eq!(stage.linked_at(), [TAILSCALE]);
            continue;
        }
        // A yes to something else does not count for it either.
        let address = stage.by_hand(TAILSCALE).saved().to_owned();
        for yes in [None, Some(&*address)] {
            let press = Stage::press_saying(there.keys(), &account, true, yes);
            let failure = press.end().await.1.expect_err("Tailscale is off");
            assert!(failure.words.contains("over Tailscale"), "{failure:?}");
            assert!(stage.linked_at().is_empty());
            assert_eq!(stage.times(CHALLENGES), 0);
        }
    }
}

#[tokio::test]
async fn over_tailscale_a_sign_in_that_may_not_link_is_told_so() {
    let (stage, account) = paired_only("never").await;
    let there = at_tailscale(&stage, true);
    let press = Stage::press_with(there.keys(), &account, true);
    let failure = press.end().await.1.expect_err("it may not");
    assert!(failure.words.contains("permission"), "{failure:?}");
    assert_eq!((stage.times(PROOF), stage.times(CHALLENGES)), (0, 0));
}

#[tokio::test]
async fn the_yes_to_an_address_found_at_home_is_not_one_to_a_link() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    let found = Found {
        origin: stage.there.machine.replace("127.0.0.1", "0.0.0.0"),
        tailscale: false,
        held: false,
        sure: false,
        account_only: false,
    };
    let home = Route::found(&found, &machine, &Yes::new(true));
    let there = connected(home, Vec::new(), Trust::default());
    let all = || {
        let mut heard = stage.there.heard.lock().expect("heard").clone();
        heard.retain(|one| one.starts_with("machine/") || one.starts_with("/v1/environments/"));
        heard
    };
    let before = all();
    asks(&stage, &account, &there, None).await;
    // Neither the machine nor the service was asked anything, nor for a way in.
    assert_eq!(all(), before);
}
