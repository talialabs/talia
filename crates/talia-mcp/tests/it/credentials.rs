//! `McpSessionRegistry.test.ts`, asked over the endpoint, and what
//! `prepareMcpSession` keeps and replaces.

use std::time::Duration;

use serde_json::json;
use talia_kernel::testing::id;

use crate::support::{World, names};

const T: &str = "thread-claude";
const HOUR: Duration = Duration::from_secs(60 * 60);

#[tokio::test]
async fn a_credential_works_until_its_last_lease_ends() {
    let world = World::new();
    let (first, lease) = world.sign_in(T).await;
    assert_eq!(first.endpoint, "http://127.0.0.1:3773/mcp");
    assert_eq!(first.authorization.reveal().len(), "Bearer ".len() + 43);
    assert!(world.takes(&first).await);
    let (second, other_lease) = world.sign_in(T).await;
    assert_eq!(second, first);
    drop(lease);
    assert!(world.takes(&first).await);
    drop(other_lease);
    assert!(!world.takes(&first).await);
    assert!(world.sessions.read(&id(T)).is_none());
}

#[tokio::test]
async fn capabilities_follow_the_settings_and_the_provider() {
    let world = World::new();
    let every = ["Issues", "Orchestration", "PullRequests", "Worktree"];
    let with = |more: &[&str]| {
        every
            .iter()
            .chain(more)
            .map(|it| (*it).to_owned())
            .collect()
    };
    let (claude, _claude) = world.sign_in(T).await;
    assert_eq!(names(&claude), with(&["BackgroundWait", "Preview"]));
    let (codex, _codex) = world.sign_in("thread-codex").await;
    assert_eq!(names(&codex), with(&["Preview"]));

    world.set(json!({
        "enableDeviceSupport": true,
        "enableAgentDeviceAccess": true,
        "enableAgentBrowserAccess": false,
    }));
    let (changed, _changed) = world.sign_in(T).await;
    assert_eq!(names(&changed), with(&["BackgroundWait", "Device"]));
    assert_ne!(changed.credential_id, claude.credential_id);
    assert!(!world.takes(&claude).await);
    assert!(world.takes(&changed).await);
}

#[tokio::test]
async fn an_idle_credential_expires_and_a_turn_revives_it() {
    let world = World::new();
    let (session, _lease) = world.sign_in(T).await;
    let (other, _other) = world.sign_in("thread-codex").await;
    for _ in 0..3 {
        world.clock.advance(23 * HOUR).await;
        assert!(world.takes(&session).await);
    }
    // Another thread's turn does not count.
    assert!(!world.takes(&other).await);
    world.credentials.touch(&id(T));
    assert!(!world.takes(&other).await);

    world.clock.advance(24 * HOUR).await;
    assert!(world.takes(&session).await);
    world
        .clock
        .advance(24 * HOUR + Duration::from_millis(1))
        .await;
    assert!(!world.takes(&session).await);
    assert!(!world.takes(&session).await);
    world.credentials.touch(&id(T));
    assert!(world.takes(&session).await);
}

#[tokio::test]
async fn setting_the_clock_back_neither_extends_nor_revives() {
    let world = World::new();
    world.clock.set_millis(1_000 * 3_600_000).await;
    let (session, _lease) = world.sign_in(T).await;
    world.clock.advance(20 * HOUR).await;
    world.clock.set_millis(1_000 * 3_600_000).await;
    world.clock.advance(5 * HOUR).await;
    assert!(!world.takes(&session).await);
    world.clock.set_millis(0).await;
    assert!(!world.takes(&session).await);
}

#[tokio::test]
async fn the_users_servers_come_along() {
    let world = World::new();
    let server =
        |url: &str| json!({ "enabled": true, "transport": { "type": "http", "url": url } });
    world.set(json!({ "mcpServers": {
        "docs": server("https://example.com/${SET}"),
        "lost": server("https://example.com/${UNSET}"),
    } }));
    let (session, _lease) = world.sign_in(T).await;
    let servers: Vec<_> = (session.tools.servers.iter())
        .map(|server| {
            (
                server.name.clone(),
                serde_json::to_value(&server.transport).unwrap(),
            )
        })
        .collect();
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].0, "docs");
    assert_eq!(servers[0].1["url"], "https://example.com/value");
}
