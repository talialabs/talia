//! What `route.json` cannot hold: a header on two lines, and a query that
//! claims a route.

use std::net::IpAddr;

use axum::http::HeaderMap;
use talia_app::{ClientSession, Route, route_of};

#[test]
fn the_last_line_of_a_repeated_header_counts() {
    let route = |lines: [&str; 2]| {
        let mut headers = HeaderMap::new();
        for line in lines {
            headers.append("x-forwarded-for", line.parse().expect("a header"));
        }
        route_of(&headers, Some(IpAddr::from([127, 0, 0, 1])))
    };
    assert_eq!(route(["100.64.0.1", "203.0.113.9"]), Route::Relayed);
    assert_eq!(route(["203.0.113.9", "100.64.0.1"]), Route::Direct);
}

#[test]
fn a_query_cannot_claim_a_route() {
    let mut session = ClientSession::default();
    session
        .query
        .insert("talia:route".to_owned(), "tailscale".to_owned());
    session.set_route(Route::Relayed);
    assert_eq!(session.route(), Route::Relayed);
    session.set_route(Route::Direct);
    assert_eq!(session.route(), Route::Direct);
}

#[test]
fn a_query_does_not_say_whether_it_came_to_the_port_at_home() {
    let mut session = ClientSession::default();
    session.set_via_home(true);
    assert!(session.is_via_home());
    let claimed = session.query.clone();
    let mut another = ClientSession {
        query: claimed,
        ..ClientSession::default()
    };
    another.set_via_home(false);
    assert!(!another.is_via_home());
}
