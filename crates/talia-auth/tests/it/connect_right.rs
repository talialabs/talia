//! Who is given `relay:configure` by asking for it, and that nobody else is.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use talia_app::ServerOptions;
use talia_auth::{
    CommandSessions, ConnectDevice, administrative_client_scopes, standard_client_scopes,
};
use talia_contracts::{AuthEnvironmentScope as Scope, AuthMcpClientAccess as Access};
use talia_kernel::Env;

use crate::devices::revoke;
use crate::proofs::Phone;
use crate::support::{Answer, Server, SignedIn, post};

const ASK: &str = "/api/talia/connect-right";
const TOKEN: &str = "/oauth/token";
const RIGHT: &str = "relay:configure";
const CONFIGURE: Scope = Scope::RelayConfigure;
const CODES: &str = "/api/auth/pairing-token";
/// The one of these that is no field of the form but a header.
const AGENT: &str = "user-agent";
/// What the app says of itself.
const APP: [(&str, &str); 3] = [
    ("client_label", "talia desktop"),
    ("client_device_type", "desktop"),
    (AGENT, "talia-desktop (Linux)"),
];

/// A code of the kind that "Create pairing link" makes: with the standard scopes.
async fn code(server: &Server, owner: &SignedIn, body: Value) -> String {
    let shown = [("cookie", owner.cookie.as_str())];
    let answer = { server.send(post(CODES, &body, &shown)) }.await;
    let answer = read(&answer);
    answer["credential"].as_str().unwrap().to_owned()
}

fn read(answer: &Answer) -> Value {
    assert_eq!(answer.status, 200, "{}", answer.body);
    serde_json::from_str(&answer.body).unwrap()
}

async fn traded(server: &Server, form: &[(&str, &str)], proof: Option<String>) -> String {
    const ACCESS: &str = "urn:ietf:params:oauth:token-type:access_token";
    let mut body = url::form_urlencoded::Serializer::new(String::new());
    body.append_pair(
        "grant_type",
        "urn:ietf:params:oauth:grant-type:token-exchange",
    );
    body.append_pair("requested_token_type", ACCESS);
    let mut request =
        Request::post(TOKEN).header("content-type", "application/x-www-form-urlencoded");
    for (name, value) in form {
        if *name == AGENT {
            request = request.header(AGENT, *value);
        } else {
            body.append_pair(name, value);
        }
    }
    if let Some(proof) = proof {
        request = request.header("dpop", proof);
    }
    let answer = server.send(request.body(Body::from(body.finish())).unwrap());
    let answer = read(&answer.await);
    answer["access_token"].as_str().unwrap().to_owned()
}

/// A code redeemed by a client that says `about` of itself.
async fn paired(
    server: &Server,
    code: &str,
    about: &[(&str, &str)],
    proof: Option<String>,
) -> String {
    let kind = "urn:t3:params:oauth:token-type:environment-bootstrap";
    let mut form = vec![("subject_token", code), ("subject_token_type", kind)];
    form.extend(about);
    traded(server, &form, proof).await
}

fn bearer(token: &str) -> [(&'static str, String); 1] {
    [("authorization", format!("Bearer {token}"))]
}

fn proven(
    server: &Server,
    phone: &Phone,
    line: (&str, &str),
    token: &str,
) -> [(&'static str, String); 2] {
    let proof = phone.proof(server, &format!("{line:?} {token}"), line, Some(token));
    [("authorization", format!("DPoP {token}")), ("dpop", proof)]
}

fn shown<'a>(headers: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    let headers = headers.iter();
    headers
        .map(|(name, value)| (*name, value.as_str()))
        .collect()
}

async fn ask(server: &Server, headers: &[(&'static str, String)]) -> Answer {
    server.send(post(ASK, &json!({}), &shown(headers))).await
}

/// Asks for a code that hands these scopes to another client.
async fn hand_on(server: &Server, headers: &[(&'static str, String)], scopes: &[Scope]) -> Answer {
    let body = json!({ "scopes": scopes });
    server.send(post(CODES, &body, &shown(headers))).await
}

fn is_not_handed_on(answer: &Answer) {
    assert_eq!(answer.status, 403, "{}", answer.body);
    let answer: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(answer["requiredPermission"], RIGHT);
}

/// Whether the session has the right, as the server itself says.
async fn has(server: &Server, headers: &[(&'static str, String)]) -> bool {
    let me = server.who_is(&shown(headers)).await;
    assert_eq!(me["authenticated"], true, "{me}");
    me["permissions"]
        .as_array()
        .unwrap()
        .contains(&json!(RIGHT))
}

/// How many sessions have the right.
async fn how_many(server: &Server) -> i64 {
    let rows = server
        .store
        .read(|conn| -> Result<_, talia_store::Error> {
            let sql =
                "SELECT COUNT(*) FROM auth_sessions WHERE scopes LIKE '%\"relay:configure\"%'";
            Ok(conn.query_row(sql, [], |row| row.get(0))?)
        })
        .await;
    rows.unwrap()
}

async fn changed(server: &Server, session: &str, change: String) {
    let id = session.to_owned();
    let changed = server
        .store
        .write(move |tx| -> Result<_, talia_store::Error> {
            let sql = format!("UPDATE auth_sessions SET {change} WHERE session_id = ?1");
            Ok(tx.execute(&sql, [id])?)
        })
        .await;
    assert_eq!(changed.unwrap(), 1);
}

async fn id_of(server: &Server, headers: &[(&'static str, String)]) -> String {
    let me = server.who_is(&shown(headers)).await;
    me["sessionId"].as_str().unwrap().to_owned()
}

/// The program's own commands, beside the running server.
async fn commands(server: &Server) -> CommandSessions {
    let env = Env {
        clock: Arc::new(server.clock.clone()),
        uuids: server.script.clone(),
    };
    let state_dir = server.state();
    let options = ServerOptions {
        host: None,
        port: 0,
        base_dir: state_dir.parent().unwrap().to_owned(),
        cwd: state_dir.clone(),
        state_dir,
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    };
    let sessions = CommandSessions::open(env, server.script.clone(), &options);
    sessions.await.unwrap()
}

#[tokio::test]
async fn the_app_is_given_it_for_the_session_it_asks_with_and_loses_it_with_that() {
    let server = Server::unscripted().await;
    let owner = server.sign_in().await;
    let first = code(&server, &owner, json!({})).await;
    let mine = bearer(&paired(&server, &first, &APP, None).await);
    let second = code(&server, &owner, json!({})).await;
    let other = bearer(&paired(&server, &second, &APP, None).await);
    // Pairing gives what it always gave.
    assert!(!has(&server, &mine).await);
    assert_eq!(how_many(&server).await, 1, "the owner's");

    let answer = ask(&server, &mine).await;
    assert_eq!(answer.body, r#"{"connectRight":"has"}"#);
    assert!(has(&server, &mine).await);
    assert!(!has(&server, &other).await);
    // Nothing is given twice.
    assert_eq!(ask(&server, &mine).await.status, 200);
    let id = id_of(&server, &mine).await;
    // What Authorized clients is made of.
    let listed = commands(&server).await.sessions().await.unwrap();
    let row = listed.iter().find(|row| row.session_id == id).unwrap();
    let given = row.scopes.iter().filter(|scope| **scope == CONFIGURE);
    assert_eq!(given.count(), 1);

    // It is in the row, so a restart keeps it, and ending the session ends it.
    let server = server.restart().await;
    assert!(has(&server, &mine).await);
    let body = json!({ "sessionId": id });
    let seen = [("cookie", owner.cookie.as_str())];
    let revoked = { server.send(post("/api/auth/clients/revoke", &body, &seen)) }.await;
    assert_eq!(revoked.body, "{\"revoked\":true}");
    assert_eq!(ask(&server, &mine).await.status, 401);
}

#[tokio::test]
async fn a_key_is_proven_as_always_and_a_renewal_keeps_the_right() {
    let server = Server::unscripted().await;
    let (owner, phone) = (server.sign_in().await, Phone::new());
    let code = code(&server, &owner, json!({})).await;
    let proof = phone.proof(&server, "pair", ("POST", TOKEN), None);
    let token = paired(&server, &code, &APP, Some(proof)).await;

    // A copied token gets nothing.
    assert_eq!(ask(&server, &bearer(&token)).await.status, 401);
    let bare = [("authorization", format!("DPoP {token}"))];
    assert_eq!(ask(&server, &bare).await.status, 401);
    assert_eq!(how_many(&server).await, 1);

    let mine = proven(&server, &phone, ("POST", ASK), &token);
    assert_eq!(ask(&server, &mine).await.status, 200);
    server.clock.advance(Duration::from_hours(2)).await;
    let kind = "urn:ietf:params:oauth:token-type:access_token";
    let form = [
        ("subject_token", token.as_str()),
        ("subject_token_type", kind),
    ];
    let proof = phone.proof(&server, "renew", ("POST", TOKEN), None);
    let token = traded(&server, &form, Some(proof)).await;
    let line = ("GET", "/api/auth/session");
    assert!(has(&server, &proven(&server, &phone, line, &token)).await);
    // It is still known that it came from the press.
    let mine = proven(&server, &phone, ("POST", CODES), &token);
    is_not_handed_on(&hand_on(&server, &mine, &[CONFIGURE]).await);
}

/// The name of a link takes the place of what the client calls itself.
#[tokio::test]
async fn the_app_is_known_whatever_its_link_was_called() {
    let server = Server::unscripted().await;
    let owner = server.sign_in().await;
    let mut codes = vec![code(&server, &owner, json!({ "label": "somebody's" })).await];
    let commands = commands(&server).await;
    // The first is what the command says without `--label`, the second what the app gives over SSH.
    for name in ["talia pair", "talia over SSH"] {
        let link = commands.create_pairing_link(standard_client_scopes(), Some(name.into()), None);
        codes.push(link.await.unwrap().credential);
    }
    for (index, code) in (2..).zip(&codes) {
        let mine = bearer(&paired(&server, code, &APP, None).await);
        assert!(!has(&server, &mine).await);
        let answer = ask(&server, &mine).await;
        assert_eq!(answer.body, r#"{"connectRight":"has"}"#);
        assert!(has(&server, &mine).await);
        assert_eq!(how_many(&server).await, index);
    }
}

#[tokio::test]
async fn what_the_press_gave_is_not_handed_on_and_what_a_link_gave_is() {
    let server = Server::unscripted().await;
    let owner = server.sign_in().await;
    let plain = code(&server, &owner, json!({})).await;
    let pressed = bearer(&paired(&server, &plain, &APP, None).await);
    assert_eq!(ask(&server, &pressed).await.status, 200);
    let every = administrative_client_scopes();
    let standard = standard_client_scopes();
    for scopes in [&every[..], &[CONFIGURE]] {
        is_not_handed_on(&hand_on(&server, &pressed, scopes).await);
    }
    // All else is as before.
    let next = hand_on(&server, &pressed, &standard).await;
    let next = read(&next)["credential"].as_str().unwrap().to_owned();
    let next = bearer(&paired(&server, &next, &APP, None).await);
    assert!(!has(&server, &next).await);

    // Of whom made the link or the sign-in with it. A press changes nothing for them.
    let link = code(&server, &owner, json!({ "scopes": every })).await;
    let linked = bearer(&paired(&server, &link, &APP, None).await);
    assert_eq!(ask(&server, &linked).await.status, 200);
    let commands = commands(&server).await;
    let issued = commands.issue_session(every.clone(), None, None, None);
    let issued = bearer(&issued.await.unwrap().token);

    // A restart forgets nothing of it.
    let server = server.restart().await;
    is_not_handed_on(&hand_on(&server, &pressed, &every).await);
    for given in [linked, issued] {
        let code = hand_on(&server, &given, &every).await;
        let code = read(&code)["credential"].as_str().unwrap().to_owned();
        let next = bearer(&paired(&server, &code, &APP, None).await);
        assert!(has(&server, &next).await);
    }
}

#[tokio::test]
async fn no_other_kind_of_session_is_given_it() {
    let server = Server::unscripted().await;
    let (owner, phone) = (server.sign_in().await, Phone::new());
    let mut refused = Vec::new();

    // A browser, also by a link that somebody named after the app, and one that says it is the app.
    for (body, headers) in [
        (json!({}), &[][..]),
        (json!({ "label": "talia desktop" }), &[APP[2]][..]),
    ] {
        let code = code(&server, &owner, body).await;
        let path = "/api/auth/browser-session";
        let answer = { server.send(post(path, &json!({ "credential": code }), headers)) }.await;
        let cookie = answer.headers["set-cookie"].to_str().unwrap();
        let cookie = cookie.split(';').next().unwrap().to_owned();
        refused.push(("a browser", vec![("cookie", cookie)]));
    }

    // Others that were paired with a link.
    for (name, about) in [
        ("nobody knows what", &[][..]),
        (
            "a phone",
            &[APP[0], ("client_device_type", "mobile"), APP[2]],
        ),
        (
            "a program",
            &[APP[0], ("client_device_type", "bot"), APP[2]],
        ),
        ("another app", &[APP[0], APP[1]]),
        (
            "another app that names this one",
            &[APP[0], APP[1], (AGENT, "Other/1.0 talia-desktop (Linux)")],
        ),
    ] {
        let code = code(&server, &owner, json!({})).await;
        let token = paired(&server, &code, about, None).await;
        refused.push((name, bearer(&token).to_vec()));
    }

    // A linked server had the code made. That is said also when that server's words are not there.
    let links = &server.links;
    let asks = Request::new(Body::empty()).into_parts().0;
    let made = links.issue(
        &asks,
        "T3 Code · a machine",
        Access::FullAccess,
        links.revocations(),
    );
    let token = made.await.unwrap().token;
    let asks = Request::builder().header("authorization", format!("Bearer {token}"));
    let asks = asks.body(Body::empty()).unwrap().into_parts().0;
    let caller = links.authenticate(&asks).await.unwrap();
    let standard = standard_client_scopes();
    for label in ["talia desktop · via a machine", "talia desktop"] {
        let code = links.client_code(&caller, &standard, label);
        let code = code.await.unwrap().unwrap().credential;
        let token = paired(&server, &code, &APP, None).await;
        refused.push(("by a linked server", bearer(&token).to_vec()));
    }

    // Over the account.
    let key = phone.thumbprint();
    let device = ConnectDevice {
        key: &key,
        label: "Talia Connect",
        ask: false,
        link: "a link",
    };
    let code = server.connect.connect_code(device).await.unwrap();
    let proof = phone.proof(&server, "account", ("POST", TOKEN), None);
    let token = paired(&server, &code.credential, &APP, Some(proof)).await;
    let account = proven(&server, &phone, ("POST", ASK), &token);
    refused.push(("over the account", account.to_vec()));

    // The commands of the program, one of them with the app's name.
    let commands = commands(&server).await;
    let command = commands.client("talia desktop", &standard).await.unwrap();
    refused.push(("a command", bearer(&command.token).to_vec()));
    let label = Some("talia desktop".to_owned());
    let issued = commands.issue_session(standard, None, label, None).await;
    let issued = bearer(&issued.unwrap().token);
    refused.push(("a sign-in issued by a command", issued.to_vec()));

    let before = how_many(&server).await;
    for (name, headers) in &refused {
        let answer = ask(&server, headers).await;
        assert_eq!(answer.status, 403, "{name}: {}", answer.body);
    }

    // These are no sign-ins for this route at all.
    let agent = links
        .issue_agent(
            &Request::new(Body::empty()).into_parts().0,
            "talia desktop",
            Access::FullAccess,
            links.revocations(),
        )
        .await
        .unwrap();
    for headers in [bearer(&agent.token).to_vec(), bearer("x").to_vec(), vec![]] {
        assert_eq!(ask(&server, &headers).await.status, 401);
    }
    assert_eq!(how_many(&server).await, before);
}

#[tokio::test]
async fn whoever_may_do_less_than_the_standard_is_never_given_it() {
    let server = Server::unscripted().await;
    let owner = server.sign_in().await;
    let code = code(&server, &owner, json!({})).await;
    let mine = bearer(&paired(&server, &code, &APP, None).await);
    let id = id_of(&server, &mine).await;
    let standard = standard_client_scopes();
    for lacks in &standard {
        let left: Vec<_> = standard.iter().filter(|scope| *scope != lacks).collect();
        let left = serde_json::to_string(&left).unwrap();
        changed(&server, &id, format!("scopes = '{left}'")).await;
        let answer = ask(&server, &mine).await;
        assert_eq!(answer.status, 403, "{lacks:?}: {}", answer.body);
        let answer: Value = serde_json::from_str(&answer.body).unwrap();
        // The one that is missing, and the name of it that an older client knows.
        let known = match lacks {
            Scope::FilesystemRead | Scope::DiagnosticsRead => Scope::OrchestrationRead,
            Scope::SettingsWrite
            | Scope::ProvidersManage
            | Scope::EnvironmentMaintain
            | Scope::PreviewOperate
            | Scope::SourceControlWrite
            | Scope::FilesystemWrite => Scope::OrchestrationOperate,
            Scope::TerminalRead => Scope::TerminalOperate,
            other => *other,
        };
        let said = (&answer["requiredScope"], &answer["requiredPermission"]);
        assert_eq!(said, (&json!(known), &json!(lacks)), "{answer}");
    }
    assert_eq!(how_many(&server).await, 1);
}

/// A session that is over gets nothing, and neither does one that is not the app's by any part of
/// the rule.
#[tokio::test]
async fn the_row_decides() {
    let changes = [
        ("subject = 'cli-issued-session'", 403),
        ("subject = 'cloud-connect'", 403),
        ("client_device_type = 'tablet'", 403),
        ("client_user_agent = NULL", 403),
        ("client_label = 'talia desktop · via a machine'", 403),
        ("client_label = NULL", 200),
        ("revoked_at = '2026-01-01T00:00:00.000Z'", 401),
        ("expires_at = '2026-01-01T00:00:00.000Z'", 401),
    ];
    for (change, status) in changes {
        let server = Server::unscripted().await;
        let owner = server.sign_in().await;
        let code = code(&server, &owner, json!({})).await;
        let mine = bearer(&paired(&server, &code, &APP, None).await);
        let id = id_of(&server, &mine).await;
        changed(&server, &id, change.to_owned()).await;
        let answer = ask(&server, &mine).await;
        assert_eq!(answer.status, status, "{change}: {}", answer.body);
        let with_the_owner = if status == 200 { 2 } else { 1 };
        assert_eq!(how_many(&server).await, with_the_owner, "{change}");
    }
}

/// What a machine that was paired before this route has in its database: rows as every version
/// before wrote them. Those of the app are given it, without pairing again.
#[tokio::test]
async fn a_session_from_before_is_given_it_too() {
    let server = Server::unscripted().await;
    let owner = server.sign_in().await;
    let code = code(&server, &owner, json!({})).await;
    let mine = bearer(&paired(&server, &code, &APP, None).await);
    let id = id_of(&server, &mine).await;
    let standard = serde_json::to_string(&standard_client_scopes()).unwrap();
    // No system: the app did not say one. The method as rows without a key have it.
    let old = format!(
        "scopes = '{standard}', method = 'bearer-access-token', client_os = NULL, \
         client_browser = NULL, last_connected_at = NULL"
    );
    changed(&server, &id, old).await;
    let server = server.restart().await;
    assert!(!has(&server, &mine).await, "nothing is given by itself");
    assert_eq!(ask(&server, &mine).await.status, 200);
    assert!(has(&server, &mine).await);
}

/// What a client left here for notices goes by the session's end or its key's
/// (`owners.rs`), and the right by the session's row: a press changes neither who
/// it is nor that both end, however it ends.
#[tokio::test]
async fn the_right_and_what_was_left_here_end_together() {
    for ends in ["revoked", "revoked with all others", "expired"] {
        for with_a_key in [false, true] {
            let what = format!("{ends}, key: {with_a_key}");
            let server = Server::unscripted().await;
            let owner = server.sign_in().await;
            let code = code(&server, &owner, json!({})).await;
            let phone = Phone::new();
            let proof = with_a_key.then(|| phone.proof(&server, "pairs", ("POST", TOKEN), None));
            let token = paired(&server, &code, &APP, proof).await;
            // A proof is good once.
            let headers = |line, id: &str| {
                if !with_a_key {
                    return bearer(&token).to_vec();
                }
                let proof = phone.proof(&server, id, line, Some(&token));
                vec![("authorization", format!("DPoP {token}")), ("dpop", proof)]
            };
            let id = id_of(&server, &headers(("GET", "/api/auth/session"), "looks")).await;
            let left_by = server.owners.owner(&id).await.unwrap().unwrap();
            assert_eq!(
                ask(&server, &headers(("POST", ASK), "presses"))
                    .await
                    .status,
                200
            );
            assert_eq!(how_many(&server).await, 2, "{what}");
            let after = server.owners.owner(&id).await.unwrap();
            assert_eq!(after.as_ref(), Some(&left_by), "{what}");
            let gone = server.owners.gone(vec![left_by.clone()]).await.unwrap();
            assert!(gone.is_empty(), "{what}");

            match ends {
                "revoked" => revoke(&server, &owner, &id).await,
                "expired" => server.clock.advance(Duration::from_hours(24 * 60)).await,
                _ => {
                    let seen = [("cookie", owner.cookie.as_str())];
                    let path = "/api/auth/clients/revoke-others";
                    let answer = server.send(post(path, &json!({}), &seen)).await;
                    assert_eq!(answer.status, 200, "{what}: {}", answer.body);
                }
            }
            let answer = ask(&server, &headers(("POST", ASK), "again")).await;
            assert_eq!(answer.status, 401, "{what}: {}", answer.body);
            assert_eq!(server.owners.owner(&id).await.unwrap(), None, "{what}");
            let gone = server.owners.gone(vec![left_by.clone()]).await.unwrap();
            assert_eq!(gone, [left_by], "{what}");
        }
    }
}
