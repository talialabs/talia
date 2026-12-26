//! The signatures for notices on phones: what the account service is asked, and
//! what its answers mean.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use talia_connect::{NoPushSignature, PushSignature, PushSignatures};
use talia_prims::DateTimeUtc;

use crate::apps::{ID, server};
use crate::linking::text;
use crate::service::{Linked, a_moment};
use crate::support::START;

const PUSH: &str = "https://fcm.googleapis.com";
const KEY: &str = "the-public-key";

fn port(server: &Linked) -> Arc<dyn PushSignatures> {
    Arc::clone(server.signatures.as_ref().unwrap())
}

fn token(claims: &Value) -> String {
    let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
    format!("{}.{}.c2lnbmVk", part(&json!({})), part(claims))
}

fn refused(asked: Result<PushSignature, NoPushSignature>) -> NoPushSignature {
    asked.err().expect("it did not sign")
}

async fn linked() -> Linked {
    let server = server().await;
    server.app_links().await;
    a_moment().await;
    server.service.got();
    server
}

#[tokio::test]
async fn the_service_hears_of_a_push_service_and_of_nothing_else() {
    let mut server = linked().await;
    let port = port(&server);
    assert_eq!(port.environment_id().as_deref(), Some(ID));
    let until = START / 1000 + 12 * 3600;
    let signature = token(&json!({ "aud": PUSH, "exp": until }));
    server.service.answers([
        json!({ "body": { "publicKey": KEY } }),
        json!({ "body": { "publicKey": KEY, "signature": signature } }),
    ]);
    let key = port.sign(None).await.ok().unwrap();
    assert_eq!((key.public_key.as_str(), key.token.is_none()), (KEY, true));
    let signed = port.sign(Some(PUSH)).await.ok().unwrap();
    let got = signed.token.unwrap();
    assert_eq!(got.token, signature);
    assert_eq!(got.until, DateTimeUtc::from_millis(until * 1000).unwrap());
    assert_eq!(port.account().await.unwrap(), Some(signed.account));

    let got = server.service.got();
    let bodies: Vec<&Value> = got.iter().map(|got| &got.body).collect();
    assert_eq!(bodies, [&json!({}), &json!({ "audience": PUSH })]);
    for got in &got {
        assert_eq!(got.method, "POST");
        assert_eq!(
            got.path,
            format!("/v1/environments/{ID}/web-push-signature")
        );
        let bearer = "Bearer the-credential-of-user_1";
        assert_eq!(got.authorization.as_deref(), Some(bearer));
    }
    server.stop().await;
}

#[tokio::test]
async fn each_refusal_means_what_the_page_says() {
    let mut server = linked().await;
    let port = port(&server);
    let away = |seconds| NoPushSignature::Away {
        after: Option::map(seconds, Duration::from_secs),
    };
    let tagged = |status: u16, tag: &str| json!({ "status": status, "body": { "_tag": tag } });
    let signed = json!({ "body": { "publicKey": KEY, "signature": "a.b.c" } });
    let limited = json!({
        "status": 429, "headers": { "retry-after": "60" },
        "body": { "_tag": "RelayWebPushRateLimitedError" },
    });
    let far = json!({
        "status": 401, "headers": { "date": "Fri, 02 Jan 2026 09:00:00 GMT" }, "body": {},
    });
    for (answer, why) in [
        (
            tagged(503, "RelayWebPushNotConfiguredError"),
            NoPushSignature::NoKey,
        ),
        (json!({ "status": 404, "body": {} }), NoPushSignature::NoKey),
        (
            tagged(503, "RelayEnvironmentLinkUnavailableError"),
            NoPushSignature::Closed,
        ),
        (
            tagged(401, "RelayAuthInvalidError"),
            NoPushSignature::NotLinked,
        ),
        // Whatever the clock here says: the question holds no time.
        (far, NoPushSignature::NotLinked),
        (json!({ "status": 502, "body": "a page" }), away(None)),
        (tagged(400, "RelayWebPushAudienceInvalidError"), away(None)),
        (limited, away(Some(60))),
        (json!({ "body": { "publicKey": KEY } }), away(None)),
        (signed, away(None)),
        (json!({ "body": "not that" }), away(None)),
    ] {
        server.service.answers([answer.clone()]);
        assert_eq!(refused(port.sign(Some(PUSH)).await), why, "{answer}");
    }
    server.stop().await;
}

#[tokio::test]
async fn a_machine_in_no_account_asks_nobody() {
    let mut server = server().await;
    let port = port(&server);
    assert_eq!(port.account().await, Ok(None));
    assert_eq!(refused(port.sign(None).await), NoPushSignature::NotLinked);

    server.app_links().await;
    let first = port.account().await.unwrap().unwrap();
    // The same account, but the link was ended in between.
    let ended = server.asks("unlink", &Value::Null).await;
    assert_eq!(ended.status, 200, "{ended:?}");
    assert_eq!(port.account().await, Ok(None));
    server.app_links().await;
    let second = port.account().await.unwrap().unwrap();
    assert_ne!(first, second);

    // The service has said that it does not know it any more.
    let path = server.path("secrets/connect-link.bin");
    let text_of = std::fs::read_to_string(&path).unwrap();
    let mut link: Value = serde_json::from_str(&text_of).unwrap();
    assert_eq!(text(&link["user"]), "user_1");
    link["revoked"] = true.into();
    server.write("secrets/connect-link.bin", &link);
    assert_eq!(port.account().await, Ok(None));
    server.service.got();
    assert_eq!(refused(port.sign(None).await), NoPushSignature::NotLinked);
    assert_eq!(server.service.got(), []);

    // One that cannot be read says nothing about who is linked.
    std::fs::write(&path, "{").unwrap();
    assert!(port.account().await.is_err());
    server.stop().await;
}
