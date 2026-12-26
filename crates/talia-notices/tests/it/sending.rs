//! The way of a notice: what goes over, to whom, and what an answer does.

use std::cell::RefCell;
use std::io::Write;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use serde_json::json;
use talia_connect::NoPushSignature;
use talia_prims::DateTimeUtc;

use crate::support::{ANSWERS, AUTH, KEY, Machine, OTHER_KEY, P256DH, asks, ends, runs};

#[tokio::test]
async fn a_push_service_hears_what_it_has_to_and_no_more() {
    let machine = Machine::new().await;
    machine.on("phone").await;
    machine.thread("one", &asks(2, "a1")).await;
    machine.passes(1).await;
    machine.thread("one", &asks(4, "a2")).await;
    machine.thread("two", &asks(4, "a3")).await;
    machine.passes(1).await;
    let got = machine.push.hears_only(3, "three waits").await;
    let first = &got[0];
    let signature = format!("vapid t=signature-2, k={KEY}");
    for (name, value) in [
        ("authorization", signature.as_str()),
        ("content-encoding", "aes128gcm"),
        ("ttl", "14400"),
        ("urgency", "high"),
    ] {
        assert_eq!(first.header(name), value);
    }
    assert_eq!(first.header("topic").len(), 32);
    // One signature for all, asked for the push service alone.
    assert!(got.iter().all(|it| it.header("authorization") == signature));
    let asked = machine.world.asked.lock().unwrap().clone();
    assert_eq!(asked, [None, Some(machine.push.origin.clone())]);
    let topics = |thread: &str| {
        let of = got.iter().filter(|it| it.message["threadId"] == thread);
        of.map(|it| it.header("topic")).collect::<Vec<_>>()
    };
    assert_eq!(topics("one")[0], topics("one")[1]);
    assert_ne!(topics("one")[0], topics("two")[0]);
}

#[tokio::test]
async fn who_wants_only_what_needs_them_does_not_hear_what_is_done() {
    let machine = Machine::new().await;
    machine.on("tablet").await;
    let mut wanted = machine.subscription("phone");
    wanted["onlyWhenNeeded"] = true.into();
    assert_eq!(machine.post("phone", "", &wanted).await.status, 200);
    machine.thread("one", &runs(2)).await;
    machine.passes(1).await;
    machine.thread("one", &ends(3, "r1", "completed")).await;
    machine.passes(7).await;
    let got = machine.push.hears_only(1, "done").await;
    assert_eq!(
        (got[0].phone.as_str(), got[0].kind()),
        ("tablet", "finished")
    );
    machine.thread("two", &runs(10)).await;
    machine.passes(1).await;
    machine.thread("two", &ends(11, "r2", "failed")).await;
    machine.passes(1).await;
    machine.push.hears_only(3, "failed").await;
}

#[tokio::test]
async fn a_phone_that_shows_the_thread_is_not_called() {
    let machine = Machine::new().await;
    let looking = |thread: Option<&str>| json!({ "threadId": thread });
    let answer = machine
        .post("phone", "looking", &looking(Some("one")))
        .await;
    assert_eq!((answer.status, answer.reason().as_str()), (409, "off"));
    machine.on("phone").await;
    machine.on("tablet").await;
    let answer = machine
        .post("phone", "looking", &looking(Some("one")))
        .await;
    assert_eq!(answer.status, 200);
    machine.thread("one", &asks(3, "a1")).await;
    machine.passes(1).await;
    let got = machine.push.hears_only(1, "the tablet").await;
    assert_eq!(got[0].phone, "tablet");
    machine.thread("two", &asks(4, "b1")).await;
    machine.passes(1).await;
    machine.push.hears_only(3, "another thread").await;
    // The phone was put down, and could not say so.
    machine.passes(60).await;
    machine.thread("one", &asks(70, "a2")).await;
    machine.passes(1).await;
    machine.push.hears_only(5, "a minute later").await;
    machine
        .post("phone", "looking", &looking(Some("one")))
        .await;
    machine.post("phone", "looking", &looking(None)).await;
    machine.thread("one", &asks(72, "a3")).await;
    machine.passes(1).await;
    machine.push.hears_only(7, "it was closed").await;
    // It has to say what is open, if only that nothing is.
    let answer = machine.post("phone", "looking", &json!({})).await;
    assert_eq!(
        (answer.status, answer.reason().as_str()),
        (400, "malformed")
    );
}

#[tokio::test]
async fn it_is_tried_again_until_something_newer_comes() {
    let machine = Machine::new().await;
    machine.on("phone").await;
    machine.push.answers([500, 503, 201, 500, 201]);
    machine.thread("one", &asks(2, "a1")).await;
    machine.passes(1).await;
    machine.push.hears_only(1, "the first try").await;
    machine.passes(2).await;
    machine.push.hears_only(2, "after two seconds").await;
    machine.passes(9).await;
    machine.push.hears_only(2, "not yet").await;
    machine.passes(1).await;
    machine.push.hears_only(3, "after ten more").await;
    machine.passes(70).await;
    machine.push.hears_only(3, "it was taken").await;

    machine.thread("one", &asks(90, "a2")).await;
    machine.passes(1).await;
    machine.push.hears_only(4, "another one fails").await;
    machine.thread("one", &asks(91, "a3")).await;
    machine.passes(1).await;
    machine.push.hears_only(5, "and is overtaken").await;
    machine.passes(80).await;
    machine.push.hears_only(5, "so it is not sent").await;
}

/// Upstream asks the same before each delivery (`notificationStateIsCurrent`).
#[tokio::test]
async fn what_is_over_is_not_tried_again() {
    let nothing = json!(null);
    let mut archived = asks(4, "a1");
    archived["archivedAt"] = crate::support::at(4).into();
    let answered = runs(4);
    for (what, next) in [
        ("answered", &answered),
        ("archived", &archived),
        ("deleted", &nothing),
    ] {
        let machine = Machine::new().await;
        machine.on("phone").await;
        machine.push.answers([500]);
        machine.thread("one", &asks(2, "a1")).await;
        machine.passes(1).await;
        machine.push.hears_only(1, what).await;
        machine.thread("one", next).await;
        machine.passes(200).await;
        machine.push.hears_only(1, what).await;
    }
    // An end is over when the thread goes on.
    let machine = Machine::new().await;
    machine.on("phone").await;
    machine.push.answers([500]);
    machine.thread("one", &ends(2, "r1", "failed")).await;
    machine.passes(1).await;
    machine.push.hears_only(1, "failed").await;
    machine.thread("one", &runs(3)).await;
    machine.passes(200).await;
    machine.push.hears_only(1, "it goes on").await;
}

/// `TERMINAL_NOTIFICATION_FRESHNESS_MS`: a wait is told as long as it stands, an
/// end for two minutes.
#[tokio::test]
async fn an_end_is_not_tried_again_after_two_minutes() {
    for (thread, count) in [(asks(2, "a1"), 3), (ends(2, "r1", "failed"), 2)] {
        let machine = Machine::new().await;
        machine.on("phone").await;
        machine.push.answers_with(503, "retry-after", "100");
        machine.push.answers_with(503, "retry-after", "100");
        machine.thread("one", &thread).await;
        machine.passes(210).await;
        machine.push.hears_only(count, "two minutes").await;
    }
}

#[tokio::test]
async fn a_push_service_that_never_answers_holds_nothing_up() {
    let machine = Machine::new().await;
    machine.world.gives_up.store(true, Ordering::SeqCst);
    machine.on("phone").await;
    machine.push.is_silent(true);
    machine.thread("one", &asks(2, "a1")).await;
    machine.passes(1).await;
    machine.push.hears(1, "the first try").await;
    // Other threads go on meanwhile.
    machine.thread("two", &asks(3, "b1")).await;
    machine.passes(1).await;
    machine.push.hears(2, "another thread").await;
    machine.passes(ANSWERS.as_secs() + 3).await;
    machine.push.hears(4, "both once more").await;
    // Both wait for an answer, and the server stops all the same.
    machine.stop().await;
    machine.rests().await;
    assert_eq!(machine.world.clock.sleepers(), 0);
    machine.push.hears_only(4, "none after the stop").await;
}

#[tokio::test]
async fn a_push_service_says_when_and_after_four_tries_it_is_over() {
    let machine = Machine::new().await;
    machine.on("phone").await;
    machine.push.answers_with(429, "retry-after", "30");
    machine.push.answers([500, 500, 500]);
    machine.thread("one", &asks(2, "a1")).await;
    machine.passes(1).await;
    machine.push.hears_only(1, "the first try").await;
    machine.passes(28).await;
    machine.push.hears_only(1, "as it said").await;
    machine.passes(3).await;
    machine.push.hears_only(2, "after half a minute").await;
    machine.passes(15).await;
    machine.push.hears_only(3, "ten seconds later").await;
    machine.passes(65).await;
    machine.push.hears_only(4, "a minute later").await;
    machine.passes(200).await;
    machine.push.hears_only(4, "four in all").await;
}

#[tokio::test]
async fn no_other_way_is_taken() {
    let machine = Machine::new().await;
    machine.on("phone").await;
    let elsewhere = format!("{}/elsewhere", machine.push.origin);
    machine.push.answers_with(307, "location", &elsewhere);
    machine.thread("one", &asks(2, "a1")).await;
    machine.passes(100).await;
    let got = machine.push.hears_only(1, "a redirect").await;
    assert_eq!(got[0].phone, "phone");
    assert_eq!(machine.state("phone").await["on"], true);
}

#[tokio::test]
async fn a_signature_that_is_not_taken_is_asked_for_anew_once() {
    let machine = Machine::new().await;
    machine.on("phone").await;
    machine.thread("one", &asks(2, "a1")).await;
    machine.passes(61).await;
    machine.push.answers([403, 201, 401]);
    machine.thread("one", &asks(63, "a2")).await;
    machine.passes(1).await;
    let got = machine.push.hears_only(3, "two signatures").await;
    let signature = |at: usize| got[at].header("authorization");
    assert_eq!(signature(0), signature(1));
    assert_ne!(signature(1), signature(2));
    machine.thread("one", &asks(65, "a3")).await;
    machine.passes(100).await;
    machine.push.hears_only(4, "no third one").await;
    assert_eq!(machine.state("phone").await["on"], true);
}

/// The phones of a push service share its signature, and the account service
/// takes ten questions a minute.
#[tokio::test]
async fn a_phone_whose_address_is_never_taken_costs_the_others_nothing() {
    let machine = Machine::new().await;
    machine.on("phone").await;
    machine.on("tablet").await;
    machine.push.never_takes("phone");
    let signatures = || {
        let asked = machine.world.asked.lock().unwrap();
        asked.iter().filter(|audience| audience.is_some()).count()
    };
    for count in 0..20 {
        let id = format!("a{count}");
        machine.thread("one", &asks(3 + count, &id)).await;
        machine.passes(1).await;
    }
    machine.push.hears_only(40, "each once").await;
    assert_eq!(signatures(), 1);
}

#[tokio::test]
async fn an_address_of_another_key_waits_for_the_phone() {
    let machine = Machine::new().await;
    machine.on("phone").await;
    *machine.world.key.lock().unwrap() = Ok(OTHER_KEY);
    machine.thread("one", &asks(2, "a1")).await;
    machine.passes(1).await;
    machine.push.hears_only(0, "another key").await;
    // The page sees both, and subscribes anew.
    machine.passes(60).await;
    let state = machine.state("phone").await;
    assert_eq!(
        (&state["publicKey"], &state["on"]),
        (&json!(OTHER_KEY), &json!(true))
    );
    let mut wanted = machine.subscription("phone-anew");
    wanted["publicKey"] = OTHER_KEY.into();
    assert_eq!(machine.post("phone", "", &wanted).await.status, 200);
    machine.thread("one", &asks(65, "a2")).await;
    machine.passes(1).await;
    let got = machine.push.hears_only(1, "the new address").await;
    assert_eq!(got[0].phone, "phone-anew");
}

#[tokio::test]
async fn a_signature_is_used_until_an_hour_before_its_end() {
    let machine = Machine::new().await;
    machine.on("phone").await;
    let asked = || machine.world.asked.lock().unwrap().len();
    for (hours, count) in [(0, 2), (10, 2), (1, 3)] {
        let passed = Duration::from_secs(hours * 3600);
        machine.world.clock.advance(passed).await;
        machine.rests().await;
        let now = DateTimeUtc::now(&machine.world.clock).millis();
        machine.thread("one", &asks(3, &format!("at-{now}"))).await;
        machine.passes(1).await;
        crate::support::soon("it is sent", || asked() == count).await;
    }
    machine.push.hears_only(3, "three waits").await;
}

#[tokio::test]
async fn a_test_says_how_it_went() {
    let machine = Machine::new().await;
    let nothing = json!({});
    let test = || machine.post("phone", "test", &nothing);
    let answer = test().await;
    assert_eq!((answer.status, answer.reason().as_str()), (409, "off"));
    machine.on("phone").await;
    machine.on("tablet").await;
    assert_eq!(test().await.status, 200);
    let got = machine.push.hears_only(1, "this device alone").await;
    assert_eq!((got[0].phone.as_str(), got[0].kind()), ("phone", "test"));
    assert!(got[0].message["threadId"].is_null());
    assert!(!got[0].headers.contains_key("topic"));
    let answer = test().await;
    assert_eq!((answer.status, answer.reason().as_str()), (429, "tooSoon"));

    for (status, code, reason) in [
        (500, 503, "pushServiceAway"),
        (400, 503, "pushServiceRefused"),
        (410, 409, "gone"),
    ] {
        machine.passes(10).await;
        machine.push.answers([status]);
        let answer = test().await;
        assert_eq!((answer.status, answer.reason().as_str()), (code, reason));
    }
    assert_eq!(machine.state("phone").await["on"], false);
    assert_eq!(machine.state("tablet").await["on"], true);
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

thread_local! {
    static LOG: RefCell<Log> = RefCell::default();
}

/// The log of this thread. One subscriber serves all threads: with one for a single
/// thread, whichever test comes to a line first switches it off for all.
fn log_of_this_test() -> Log {
    static ONE: Once = Once::new();
    ONE.call_once(|| {
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(|| LOG.with_borrow(Log::clone))
            .finish();
        tracing::subscriber::set_global_default(subscriber).unwrap();
    });
    LOG.with_borrow(Log::clone)
}

/// Everything that can go wrong goes wrong, and the whole log is looked at.
#[tokio::test]
async fn no_log_holds_an_address_a_key_a_signature_or_a_title() {
    let log = log_of_this_test();
    let machine = Machine::new().await;
    machine.on("phone").await;
    machine.on("tablet").await;
    let mut wrong = machine.subscription("the-wrong-one");
    wrong["address"] = "https://example.com/the-wrong-one".into();
    machine.post("browser", "", &wrong).await;
    // The phone and the tablet in turn, and the phone's second try between them.
    machine.push.answers([500, 403, 403, 410, 400]);
    for count in 0..4 {
        let id = format!("a{count}");
        machine.thread("one", &asks(2 + count, &id)).await;
        machine.passes(3).await;
    }
    let away = NoPushSignature::Away { after: None };
    *machine.world.key.lock().unwrap() = Err(away);
    machine.passes(70).await;
    machine.thread("one", &asks(80, "a9")).await;
    machine.passes(100).await;
    // What the disk does not take, and what it gives back damaged.
    let file = machine.file();
    let folder = file.parent().unwrap().to_owned();
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::write(&folder, "in the way").unwrap();
    let answer = machine.post("tablet", "off", &json!({})).await;
    assert_eq!((answer.status, answer.reason().as_str()), (500, "unkept"));
    std::fs::remove_file(&folder).unwrap();
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(&file, format!("{{\"phones\":\"{AUTH}\"}}")).unwrap();
    let machine = machine.restarts(Duration::from_secs(1), |_| {}).await;
    machine.passes(1).await;

    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("a notice was not sent"), "{log}");
    assert!(log.contains("cannot be read"), "{log}");
    let phone = format!("{}/phone", machine.push.origin);
    let tablet = format!("{}/tablet", machine.push.origin);
    for secret in [
        phone.as_str(),
        &tablet,
        "the-wrong-one",
        AUTH,
        P256DH,
        "signature-",
        "A thread",
    ] {
        assert!(!log.contains(secret), "{secret} is in the log: {log}");
    }
}
