use std::time::Duration;

use talia_tunnel::{Failure, State};

use crate::support::{Bench, HOST, PORT, RECONFIGURED, REGISTERED, mode, token, until};

fn connected(state: &State) -> bool {
    *state == State::Connected
}

#[tokio::test]
async fn the_program_is_told_of_one_way_in_and_keeps_the_token_to_itself() {
    let mut bench = Bench::new().await;
    bench.start();
    bench.reaches(connected).await;

    let configuration = bench.read("cloudflared.yml");
    let expected = format!(
        "ingress:\n  - hostname: \"{HOST}\"\n    service: http://127.0.0.1:{PORT}\n  \
         - service: http_status:404\n"
    );
    assert!(configuration.ends_with(&expected), "{configuration}");
    let starts = bench.read("starts");
    let named = format!("run --token-file {}\n", bench.token_file().display());
    assert!(starts.ends_with(&named), "{starts}");
    let config = format!(
        "tunnel --config {} ",
        bench.path("cloudflared.yml").display()
    );
    assert!(starts.starts_with(&config), "{starts}");

    // Not the user's own tunnels: neither their folder nor their variables.
    let environment = bench.read("environment");
    let home = format!("HOME={}", bench.path("").display());
    let home = home.trim_end_matches('/');
    assert!(
        environment
            .lines()
            .any(|line| line.trim_end_matches('/') == home)
    );
    assert!(environment.contains("TUNNEL_POST_QUANTUM=true"));
    assert!(environment.contains("TUNNEL_REGION=us"));
    for others in ["TUNNEL_TOKEN", "TUNNEL_URL"] {
        assert!(!environment.contains(others), "{environment}");
    }
    for text in [&configuration, &starts, &environment] {
        assert!(!text.contains(&token()));
    }
    assert_eq!(mode(&bench.path("cloudflared.yml")), 0o600);

    bench.stop().await;
    assert_eq!(bench.read("ends"), "ended\n");
    let recorded = bench.folder.path().join("relay-clients");
    assert_eq!(std::fs::read_dir(recorded).unwrap().count(), 0);
}

#[tokio::test]
async fn one_that_ends_is_started_again_with_growing_pauses() {
    let mut bench = Bench::new().await;
    bench.says(&["ERR something is wrong"]);
    bench.quits();
    bench.start();
    // The second start comes at once, the next ones after 1, 2, 4 seconds.
    until("two starts", || bench.starts() == 2).await;
    for (starts, pause) in [(3, 1), (4, 2), (5, 4)] {
        let pause = Duration::from_secs(pause);
        until("a pause", || bench.clock.sleepers() == 1).await;
        bench
            .clock
            .advance(pause.checked_sub(Duration::from_millis(1)).unwrap())
            .await;
        assert_eq!(bench.starts(), starts - 1);
        bench.clock.advance(Duration::from_millis(1)).await;
        until("another start", || bench.starts() == starts).await;
    }
    until("a pause", || bench.clock.sleepers() == 1).await;
    assert_eq!(*bench.state.borrow(), State::NoConnection);
    bench.stop().await;
}

fn elsewhere(state: &State) -> bool {
    matches!(state, State::Failed(Failure::Elsewhere(_)))
}

#[tokio::test]
async fn one_that_would_serve_anything_else_is_ended_for_good() {
    for service in ["ssh://127.0.0.1:22", "http://127.0.0.1:4774"] {
        let mut bench = Bench::new().await;
        bench.metrics.leads_to(service);
        bench.start();
        let state = bench.reaches(elsewhere).await;
        let State::Failed(failure) = state else {
            panic!("{state:?}");
        };
        let said = failure.to_string();
        assert!(said.contains(&format!("{HOST} to {service}")), "{said}");
        bench.clock.advance(Duration::from_secs(3600)).await;
        assert_eq!(bench.starts(), 1);
        bench.stop().await;
    }
}

/// A tunnel whose settings are at Cloudflare gets them after it has connected.
#[tokio::test]
async fn settings_from_cloudflare_are_looked_at_when_they_come() {
    let mut bench = Bench::new().await;
    // There is no name yet.
    bench.metrics.leads("");
    bench.says(&[REGISTERED, RECONFIGURED]);
    bench.start();
    bench.reaches(|state| *state == State::Unrouted).await;
    // Now there is one, and it leads here.
    bench.metrics.leads_to(&format!("http://127.0.0.1:{PORT}"));
    until("a check to come", || bench.clock.sleepers() >= 2).await;
    bench.clock.advance(Duration::from_secs(30)).await;
    bench.reaches(connected).await;
    // And then another one that leads to a printer.
    bench.metrics.leads_to("http://127.0.0.1:631");
    until("a check to come", || bench.clock.sleepers() >= 2).await;
    bench.clock.advance(Duration::from_secs(30)).await;
    bench.reaches(elsewhere).await;
    bench.stop().await;
    assert_eq!(bench.starts(), 1);

    // One that has changed and does not say to what is not trusted.
    let mut bench = Bench::new().await;
    bench.metrics.answers("/config", 500, "");
    bench.says(&[REGISTERED, RECONFIGURED]);
    bench.start();
    bench.reaches(elsewhere).await;
    bench.stop().await;
}

#[tokio::test]
async fn a_token_others_can_read_is_not_used() {
    let mut bench = Bench::new().await;
    bench.write_token(0o640);
    bench.start();
    let state = bench
        .reaches(|state| matches!(state, State::Failed(_)))
        .await;
    let State::Failed(Failure::Token(why)) = state else {
        panic!("{state:?}");
    };
    assert!(why.contains("chmod 600"), "{why}");
    assert!(!why.contains(&token()));
    assert_eq!(bench.starts(), 0);

    // Corrected, it is taken without a restart of talia.
    bench.write_token(0o600);
    until("a pause", || bench.clock.sleepers() == 1).await;
    bench.clock.advance(Duration::from_secs(30)).await;
    bench.reaches(connected).await;
    bench.stop().await;
}

#[tokio::test]
async fn a_program_without_a_connection_is_started_anew() {
    let mut bench = Bench::new().await;
    bench.start();
    bench.reaches(connected).await;
    bench
        .metrics
        .answers("/ready", 503, r#"{"status":503,"readyConnections":0}"#);
    for _ in 0..6 {
        until("a check to come", || bench.clock.sleepers() == 2).await;
        bench.clock.advance(Duration::from_secs(30)).await;
        bench.reaches(|state| *state == State::NoConnection).await;
        // The check asks over the network, and only then waits again.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    until("another start", || bench.starts() == 2).await;
    bench.stop().await;
}

/// Cloudflare's settings come a moment after the connection. Until then the
/// program shows talia's own, which say nothing.
#[tokio::test]
async fn it_is_not_open_before_its_settings_can_have_come() {
    let mut bench = Bench::new().await;
    bench.says(&[REGISTERED]);
    bench.start();
    until("the wait for settings", || bench.clock.sleepers() == 3).await;
    bench.clock.advance(Duration::from_millis(4999)).await;
    assert_eq!(*bench.state.borrow(), State::Starting);
    // None came: the tunnel has none at Cloudflare, and goes by talia's.
    bench.clock.advance(Duration::from_millis(1)).await;
    bench.reaches(connected).await;
    bench.stop().await;
}

#[tokio::test]
async fn a_token_cloudflare_refuses_is_named() {
    let refused = r#"ERR Register tunnel error from server side error="Unauthorized: Invalid tunnel secret" connIndex=0"#;
    let mut bench = Bench::new().await;
    // A new tunnel's can be refused at first.
    bench.says(&[refused; 3]);
    bench.start();
    until("a program", || bench.clock.sleepers() == 2).await;
    bench.clock.advance(Duration::from_secs(1)).await;
    assert_eq!(*bench.state.borrow(), State::Starting);
    bench.stop().await;

    let mut bench = Bench::new().await;
    bench.says(&[refused; 4]);
    bench.start();
    let state = bench
        .reaches(|state| matches!(state, State::Failed(_)))
        .await;
    let State::Failed(Failure::Token(why)) = state else {
        panic!("{state:?}");
    };
    assert!(why.contains("does not accept the run token"), "{why}");
    // It stays so while the program has no connection.
    bench
        .metrics
        .answers("/ready", 503, r#"{"status":503,"readyConnections":0}"#);
    until("a check to come", || bench.clock.sleepers() == 2).await;
    bench.clock.advance(Duration::from_secs(30)).await;
    until("the next check", || bench.clock.sleepers() == 2).await;
    assert_eq!(*bench.state.borrow(), State::Failed(Failure::Token(why)));
    bench.stop().await;
}

/// A deleted tunnel never gets as far as registering when post-quantum is on.
#[tokio::test]
async fn a_token_cloudflare_refuses_before_the_registration_is_named() {
    let refused =
        r#"WRN Bootstrap request failed; retrying error="/v1/bootstrap returned HTTP 401""#;
    let mut bench = Bench::new().await;
    bench.says(&[refused; 4]);
    bench.start();
    let state = bench
        .reaches(|state| matches!(state, State::Failed(_)))
        .await;
    assert!(
        matches!(state, State::Failed(Failure::Token(_))),
        "{state:?}"
    );
    bench.stop().await;
}

/// What is named as the program can be a script that starts the real one.
#[tokio::test]
async fn nothing_the_program_started_outlives_it() {
    let recorded = |bench: &Bench| {
        let folder = bench.folder.path().join("relay-clients");
        std::fs::read_dir(folder).unwrap().count()
    };
    let mut bench = Bench::new().await;
    bench.wrapped("\"$0.real\" \"$@\"\nexit $?");
    bench.start();
    bench.reaches(connected).await;
    bench.stop().await;
    assert_eq!(bench.read("ends"), "ended\n");
    assert_eq!(recorded(&bench), 0);

    // The script ends by itself, once the real one runs.
    let mut bench = Bench::new().await;
    bench.wrapped("\"$0.real\" \"$@\" &\nuntil [ -s starts ]; do sleep 0.01; done\nexit 1");
    bench.start();
    until("the end of the first", || bench.read("ends") == "ended\n").await;
    bench.stop().await;
    assert_eq!(bench.read("ends").lines().count(), bench.starts());
    assert_eq!(recorded(&bench), 0);
}
