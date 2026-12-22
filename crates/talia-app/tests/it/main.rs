//! Which requests are direct, as upstream says of the same ones
//! (`tests/upstream/routes.sh`).

use std::net::{IpAddr, SocketAddr};

use axum::extract::ConnectInfo;
use axum::http::Request;
use serde_json::Value;
use talia_app::{ClientSession, is_direct_route};

#[test]
fn direct_routes_are_upstreams() {
    let cases: Value = serde_json::from_str(include_str!("../upstream/routes.json")).expect("JSON");
    let expected: Vec<bool> =
        serde_json::from_str(include_str!("../upstream/expected/routes.json")).expect("JSON");
    let cases = cases.as_array().expect("cases");
    assert_eq!(cases.len(), expected.len());
    for (case, expected) in cases.iter().zip(expected) {
        let mut request = Request::builder();
        for (name, value) in case["headers"].as_object().expect("headers") {
            request = request.header(name, value.as_str().expect("text"));
        }
        if let Some(peer) = case["peer"].as_str() {
            let peer: IpAddr = peer.parse().expect("an address");
            request = request.extension(ConnectInfo(SocketAddr::new(peer, 50_000)));
        }
        let (parts, ()) = request.body(()).expect("a request").into_parts();
        assert_eq!(is_direct_route(&parts), expected, "{case}");
    }
}

#[test]
fn a_query_cannot_claim_a_direct_route() {
    let mut session = ClientSession::default();
    session
        .query
        .insert("\0direct-route".to_owned(), String::new());
    session.set_direct_route(false);
    assert!(!session.direct_route());
    session.set_direct_route(true);
    assert!(session.direct_route());
}
