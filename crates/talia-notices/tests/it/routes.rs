//! What a page may ask, and what it hears.

use std::time::Duration;

use axum::body::Body;
use axum::extract::Request;
use serde_json::{Value, json};
use talia_connect::NoPushSignature;

use crate::support::{AUTH, KEY, Machine, NOTICES, OTHER_KEY, P256DH, account};

const ALL: [(&str, &str); 5] = [
    ("GET", ""),
    ("POST", ""),
    ("POST", "/off"),
    ("POST", "/test"),
    ("POST", "/looking"),
];

fn off() -> Value {
    json!({ "publicKey": KEY, "on": false, "onlyWhenNeeded": false })
}

#[tokio::test]
async fn a_device_sees_and_changes_its_own() {
    let machine = Machine::new().await;
    assert_eq!(machine.state("phone").await, off());
    let mut wanted = machine.subscription("phone");
    wanted["onlyWhenNeeded"] = true.into();
    let answer = machine.post("phone", "", &wanted).await;
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(answer.headers["cache-control"], "no-store");
    let on = json!({ "publicKey": KEY, "on": true, "onlyWhenNeeded": true });
    assert_eq!(machine.state("phone").await, on);
    // The same device in its next session.
    assert_eq!(machine.state("phone-again").await, on);
    assert_eq!(machine.state("tablet").await, off());

    // Another one cannot turn it off.
    let answer = machine.post("tablet", "off", &json!({})).await;
    assert_eq!(answer.status, 200);
    assert_eq!(machine.state("phone").await, on);
    let answer = machine.post("phone", "off", &json!({})).await;
    assert_eq!(answer.status, 200);
    assert_eq!(machine.state("phone").await, off());
    assert!(!machine.file().exists());
}

#[tokio::test]
async fn nobody_else_gets_in() {
    let machine = Machine::new().await;
    for (method, name) in ALL {
        let path = format!("{NOTICES}{name}");
        let request = |session: Option<&str>| {
            let mut request = Request::builder().method(method).uri(&path);
            if let Some(session) = session {
                request = request.header("x-session", session);
            }
            let request = request.header("content-type", "application/json");
            request.body(Body::from("{}")).unwrap()
        };
        let nobody = machine.send(request(None)).await;
        assert_eq!(nobody.status, 401, "{path}");
        let narrow = machine.send(request(Some("narrow"))).await;
        assert_eq!(narrow.status, 403, "{path}");
        // An agent, a linked server, or a session that has just ended.
        let agent = machine.send(request(Some("mcp"))).await;
        assert_eq!((agent.status, agent.reason().as_str()), (403, "notAllowed"));
    }
    assert!(machine.world.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn what_the_account_service_says_no_with() {
    for (why, status, reason) in [
        (NoPushSignature::NotLinked, 409, "notLinked"),
        (NoPushSignature::NoKey, 503, "noKey"),
        (NoPushSignature::Closed, 503, "closed"),
        (NoPushSignature::Away { after: None }, 503, "serviceAway"),
    ] {
        let machine = Machine::new().await;
        *machine.world.key.lock().unwrap() = Err(why);
        let state = machine.state("phone").await;
        let expected = json!({
            "publicKey": null, "reason": reason, "on": false, "onlyWhenNeeded": false,
        });
        assert_eq!(state, expected);
        let wanted = machine.subscription("phone");
        let answer = machine.post("phone", "", &wanted).await;
        assert_eq!((answer.status, answer.reason().as_str()), (status, reason));
        assert!(!machine.file().exists());
    }
}

#[tokio::test]
async fn the_service_is_asked_for_its_key_once_a_minute() {
    let machine = Machine::new().await;
    let asked = || machine.world.asked.lock().unwrap().len();
    *machine.world.account.lock().unwrap() = Ok(None);
    assert_eq!(machine.state("phone").await["reason"], "notLinked");
    assert_eq!(asked(), 0);
    // Once it is linked nobody waits for that minute to be over.
    *machine.world.account.lock().unwrap() = Ok(Some(account("first")));
    for session in ["phone", "tablet", "browser"] {
        assert_eq!(machine.state(session).await["publicKey"], KEY);
    }
    assert_eq!(asked(), 1);
    machine.world.clock.advance(Duration::from_secs(60)).await;
    machine.state("phone").await;
    assert_eq!(asked(), 2);
    *machine.world.account.lock().unwrap() = Ok(Some(account("second")));
    machine.state("phone").await;
    assert_eq!(asked(), 3);
}

#[tokio::test]
async fn only_a_browsers_address_is_taken() {
    let machine = Machine::new().await;
    let good = machine.subscription("phone");
    let with = |change: &dyn Fn(&mut Value)| {
        let mut changed = good.clone();
        change(&mut changed);
        changed
    };
    for wrong in [
        with(&|it| it["address"] = "http://127.0.0.1:1/x".into()),
        with(&|it| it["address"] = "https://example.com/x".into()),
        with(&|it| it["address"] = "".into()),
        with(&|it| it["keys"]["p256dh"] = AUTH.into()),
        with(&|it| it["keys"]["auth"] = P256DH.into()),
    ] {
        let answer = machine.post("phone", "", &wrong).await;
        assert_eq!(
            (answer.status, answer.reason().as_str()),
            (400, "addressRefused")
        );
    }
    for key in [OTHER_KEY, "", "x"] {
        let wrong = with(&|it| it["publicKey"] = key.into());
        let answer = machine.post("phone", "", &wrong).await;
        assert_eq!((answer.status, answer.reason().as_str()), (409, "otherKey"));
    }
    for wrong in [
        json!({}),
        json!([good]),
        json!(null),
        with(&|it| it["onlyWhenNeeded"] = Value::Null),
        with(&|it| it["address"] = "x".repeat(9000).into()),
    ] {
        let answer = machine.post("phone", "", &wrong).await;
        assert_eq!(
            (answer.status, answer.reason().as_str()),
            (400, "malformed")
        );
        // It does not tell what it was sent.
        assert!(!answer.text.contains(AUTH));
    }
    // What a form of another site can send.
    let request = Request::post(NOTICES)
        .header("x-session", "phone")
        .header("content-type", "text/plain");
    let request = request.body(Body::from(good.to_string())).unwrap();
    assert_eq!(machine.send(request).await.status, 415);
    assert_eq!(machine.state("phone").await, off());
    assert!(!machine.file().exists());
}

#[tokio::test]
async fn a_machine_calls_twenty_devices() {
    use talia_auth::Owner;

    let machine = Machine::new().await;
    for count in 0..21 {
        let name = format!("device-{count}");
        let owner = Owner::Key(name.clone());
        let mut owners = machine.world.owners.lock().unwrap();
        owners.insert(name, owner);
    }
    for count in 0..20 {
        machine.on(&format!("device-{count}")).await;
    }
    let one_more = machine.subscription("device-20");
    let answer = machine.post("device-20", "", &one_more).await;
    assert_eq!((answer.status, answer.reason().as_str()), (409, "tooMany"));
    // A new address of one that has one already.
    let new = machine.subscription("device-3-new");
    assert_eq!(machine.post("device-3", "", &new).await.status, 200);
    // A browser that is another device by now takes its address along.
    let same = machine.subscription("device-7");
    assert_eq!(machine.post("device-20", "", &same).await.status, 200);
    assert_eq!(machine.state("device-7").await, off());
    assert_eq!(machine.state("device-20").await["on"], true);
}
