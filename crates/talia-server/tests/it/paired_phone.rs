//! A phone that is paired directly with this machine, and asks it for a link with another account
//! service, as T3's phone app does when Live Activities are switched on. It is refused, and stays
//! paired. With the real binary; Talia Connect is the stand-in of `connect_request.rs`.
#![allow(clippy::unwrap_used)]

use std::io::ErrorKind;

use serde_json::{Value, json};

use crate::client::Client;
use crate::connect_hooks::opens;
use crate::connect_request::{KEY, Service};
use crate::server::Server;
use crate::sign_in::{Answer, http_with};
use crate::tunnel::{Bench, exchange, proof};

/// Its key signs each request, as `apps/mobile` has it since it pairs without a bearer token.
struct Phone<'a> {
    server: &'a Server,
    token: String,
    proofs: u32,
}

impl<'a> Phone<'a> {
    async fn pairs(server: &'a Server, code: &str) -> Self {
        let form = format!(
            "grant_type=urn:ietf:params:oauth:grant-type:token-exchange&subject_token={code}\
             &subject_token_type=urn:t3:params:oauth:token-type:environment-bootstrap\
             &requested_token_type=urn:ietf:params:oauth:token-type:access_token"
        );
        let host = server.origin.strip_prefix("http://").unwrap();
        let url = format!("{}/oauth/token", server.origin);
        let request = format!(
            "POST /oauth/token HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nDPoP: {}\r\n\
             Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{form}",
            proof("POST", &url, "pairs", None),
            form.len(),
        );
        let answer = exchange(host, &request).await;
        assert_eq!(answer.status, 200, "{}", answer.head);
        let answer = talia_json::parse(&answer.body).unwrap();
        Self {
            server,
            token: answer["access_token"].as_str().unwrap().to_owned(),
            proofs: 0,
        }
    }

    /// A proof counts once.
    fn proof(&mut self, method: &str, path: &str, token: &str) -> String {
        self.proofs += 1;
        let (url, id) = (format!("{}{path}", self.server.origin), self.proofs);
        proof(method, &url, &format!("proof-{id}"), Some(token))
    }

    async fn asks(&mut self, method: &str, path: &str, body: Option<&Value>) -> Answer {
        let token = self.token.clone();
        let proof = self.proof(method, path, &token);
        let headers = format!("Authorization: DPoP {token}\r\nDPoP: {proof}\r\n");
        http_with(self.server, &format!("{method} {path}"), &headers, body).await
    }

    async fn opens_a_socket(&mut self) -> Client {
        let ticket = "/api/auth/websocket-ticket/rpc";
        let ticket = self.asks("POST", ticket, Some(&json!({}))).await;
        assert_eq!(ticket.status, 200, "{}", ticket.head);
        let ticket = ticket.body["ticket"].as_str().unwrap();
        // A phone's socket has no headers of its own.
        let proof = self.proof("GET", "/ws", ticket);
        Client::connect_with_ticket(self.server, &format!("{ticket}&dpop={proof}")).await
    }

    /// What the machine says of its link: not what it found out about its tunnel meanwhile.
    async fn link(&mut self) -> Value {
        let state = self.asks("GET", "/api/connect/link-state", None).await;
        assert_eq!(state.status, 200, "{}", state.body);
        // It has the rights without which the phone would not ask for a link.
        assert_eq!(state.body["linkableHere"], true, "{}", state.body);
        ["linked", "relayUrl", "relayIssuer", "cloudUserId"]
            .map(|name| state.body[name].clone())
            .into()
    }

    /// Both are refused, in a shape that the phone reads: `EnvironmentHttpBadRequestError`.
    async fn is_refused(&mut self, another: &str) {
        let wanted = json!({
            "challenge": "the-challenge", "relayIssuer": another,
            "endpoint": {
                "httpBaseUrl": self.server.origin, "wsBaseUrl": self.server.origin,
                "providerKind": "manual",
            },
            "origin": { "localHttpHost": "127.0.0.1", "localHttpPort": 3773 },
        });
        let config = json!({
            "relayUrl": another, "relayIssuer": another, "cloudUserId": "user_elsewhere",
            "environmentCredential": "another-credential", "cloudMintPublicKey": KEY,
            "endpointRuntime": null,
        });
        for (path, body) in [("link-proof", wanted), ("relay-config", config)] {
            let path = format!("/api/connect/{path}");
            let answer = self.asks("POST", &path, Some(&body)).await;
            assert_eq!(answer.status, 400, "{path}: {}", answer.body);
            assert_eq!(answer.body["_tag"], "EnvironmentHttpBadRequestError");
            let said = answer.body["message"].as_str().unwrap();
            assert!(said.contains("only with the account service"), "{said}");
        }
    }
}

async fn answers(socket: &mut Client) {
    let id = socket.request("server.getConfig", json!({})).await;
    let exit = socket.next(&id).await["exit"].take();
    assert_eq!(exit["_tag"], "Success", "{exit}");
}

#[tokio::test]
async fn a_paired_phone_that_may_not_link_the_machine_elsewhere_stays_paired() {
    let bench = Bench::new().await;
    let state = bench.home.state_dir();
    let service = Service::open(&state.join("environment-id")).await;
    let variables = service.variables();
    let variables = variables
        .each_ref()
        .map(|(name, value)| (*name, value.as_str()));
    let ask = ["connect", "--for", "theo@example.com"];
    let (well, said) = bench.talia(&ask, &variables).await;
    assert!(well, "{said}");
    // The other account service. It would see who calls.
    let elsewhere = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    elsewhere.set_nonblocking(true).unwrap();
    let another = format!("https://{}", elsewhere.local_addr().unwrap());

    let (server, _) = bench.start().await;
    let (well, said) = bench.talia(&["pair", "--administrative"], &[]).await;
    assert!(well, "{said}");
    let code = said.lines().find_map(|line| line.strip_prefix("Token: "));
    let mut phone = Phone::pairs(&server, code.expect("a code")).await;
    let mut socket = phone.opens_a_socket().await;
    answers(&mut socket).await;

    // Not linked: what the phone asks on its way to a link, in its order.
    let on = json!({ "liveActivitiesEnabled": true });
    let live = "/api/connect/live-activity-preference";
    let answer = phone.asks("POST", live, Some(&on)).await;
    assert_eq!((answer.status, &answer.body["ok"]), (200, &json!(false)));
    let publish = json!({ "publishAgentActivity": true });
    let preferences = "/api/connect/preferences";
    let answer = phone.asks("POST", preferences, Some(&publish)).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    phone.is_refused(&another).await;
    assert_eq!(phone.link().await, json!([false, null, null, null]));
    answers(&mut socket).await;

    // Linked with Talia Connect.
    *service.status.lock().unwrap() = "approved";
    opens(&bench, &server).await;
    let kept = state.join("secrets/connect-link.bin");
    let before = (phone.link().await, std::fs::read(&kept).unwrap());
    let address = service.address.as_str();
    let linked = json!([true, address, address, "user_who_said_yes"]);
    assert_eq!(before.0, linked);
    let answer = phone.asks("POST", live, Some(&on)).await;
    assert_eq!((answer.status, &answer.body["ok"]), (200, &json!(true)));
    let answer = phone.asks("POST", preferences, Some(&publish)).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    phone.is_refused(&another).await;
    let after = (phone.link().await, std::fs::read(&kept).unwrap());
    assert!(after == before, "the link changed: {}", after.0);

    // The connection of before is still open, and the session good for the next one.
    answers(&mut socket).await;
    let session = phone.asks("GET", "/api/auth/session", None).await;
    assert_eq!(session.body["authenticated"], true, "{}", session.body);
    answers(&mut phone.opens_a_socket().await).await;
    answers(&mut socket).await;

    let nobody = elsewhere.accept().map(|(_, caller)| caller);
    assert_eq!(nobody.unwrap_err().kind(), ErrorKind::WouldBlock);
    server.stop().await;
}
