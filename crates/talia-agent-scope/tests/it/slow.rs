//! A systemd that does not answer holds nothing up for long.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use talia_agent_scope::scripted::Unit;
use talia_agent_scope::{AgentScopes, names};
use talia_prims::{Clock as _, ManualClock, SystemRandom, Uuids};

use crate::support::{World, launch};

const SECOND: Duration = Duration::from_secs(1);

/// Scopes whose time only moves while one of the scripts hangs.
fn scopes(world: &World) -> (AgentScopes, ManualClock) {
    let clock = ManualClock::default();
    let shared = Arc::new(clock.clone());
    let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), shared.clone()));
    let host = world.systemd.host(shared, uuids);
    (AgentScopes::on(move || host.clone()), clock)
}

/// The answer, and how long it took. `hangs` are the calls that never answer.
async fn within<T>(
    world: &World,
    clock: &ManualClock,
    hangs: &[&str],
    asked: impl Future<Output = T>,
) -> (T, Duration) {
    let start = clock.monotonic();
    let mut asked = std::pin::pin!(asked);
    loop {
        tokio::select! {
            answer = &mut asked => return (answer, clock.monotonic() - start),
            () = tokio::time::sleep(Duration::from_millis(2)) => {
                let calls = world.systemd.calls().unwrap();
                let last = calls.last().map(|call| [call[0].clone(), call[2].clone()]);
                let hangs = |last: [String; 2]| last.iter().any(|it| hangs.contains(&&**it));
                if last.is_some_and(hangs) {
                    clock.advance(SECOND).await;
                }
            }
        }
    }
}

fn hang(world: &World, what: &[&str]) {
    for what in what {
        world.systemd.fail(&format!("hang-{what}")).unwrap();
    }
}

#[tokio::test]
async fn the_start_of_the_server_waits_only_so_long() {
    let world = World::new();
    let hangs = ["systemd-run", "stop"];
    hang(&world, &hangs);
    let owned = names::owned_slice(&world.systemd.state_dir().display().to_string());
    let left = Unit {
        populated: Some(1),
        ..Unit::default()
    };
    world.systemd.unit(&owned, &left).unwrap();
    crate::leftovers::other_server(&world, 76, 5, |_| {});
    let (scopes, clock) = scopes(&world);
    let ((), took) = within(&world, &clock, &hangs, scopes.start()).await;
    assert_eq!(took, 15 * SECOND);
    assert_eq!(world.verbs("stop").len(), 1);
    // From then on nobody asks again.
    let calls = world.systemd.calls().unwrap().len();
    let launched = scopes.wrap(launch(&world.systemd.env(), "a")).await;
    assert_eq!((&*launched.command, launched.unit), ("agent", None));
    assert_eq!(world.systemd.calls().unwrap().len(), calls);
}

#[tokio::test]
async fn an_agent_waits_only_so_long_for_its_scope() {
    let world = World::new();
    let (scopes, clock) = scopes(&world);
    scopes.start().await;
    // More memory, so that the limits are set again.
    world.systemd.memory(33_554_432, 0).unwrap();
    let hangs = ["systemd-run", "set-property"];
    hang(&world, &hangs);
    let env = world.systemd.env();
    // Two at once: they wait for the same limits.
    let both = async {
        tokio::join!(
            scopes.wrap(launch(&env, "a")),
            scopes.wrap(launch(&env, "b"))
        )
    };
    let ((a, b), took) = within(&world, &clock, &hangs, both).await;
    assert_eq!((a.unit, b.unit), (None, None));
    assert_eq!(a.command, "agent");
    assert!(took <= 6 * SECOND, "{took:?}");
}

#[tokio::test]
async fn the_reason_of_an_end_is_looked_for_only_so_long() {
    let world = World::new();
    let (scopes, clock) = scopes(&world);
    let env = world.systemd.env();
    assert!(scopes.wrap(launch(&env, "a")).await.unit.is_some());
    hang(&world, &["show"]);
    let (killed, took) = within(&world, &clock, &["show"], scopes.oom_killed("a")).await;
    assert!(!killed);
    assert!(took <= 6 * SECOND, "{took:?}");
}

/// Each answer comes in time, but always that the scope is still stopping.
#[tokio::test]
async fn a_scope_that_goes_on_stopping_is_watched_only_so_long() {
    let world = World::new();
    let (scopes, clock) = scopes(&world);
    let launched = scopes.wrap(launch(&world.systemd.env(), "a")).await;
    let stopping = Unit {
        active_state: "deactivating".to_owned(),
        ..Unit::default()
    };
    let unit = launched.unit.expect("a scope");
    world.systemd.unit(&unit, &stopping).unwrap();
    let start = clock.monotonic();
    let mut asked = std::pin::pin!(scopes.oom_killed("a"));
    let killed = loop {
        tokio::select! {
            killed = &mut asked => break killed,
            () = tokio::time::sleep(Duration::from_millis(2)) => clock.advance(SECOND / 4).await,
        }
    };
    let took = clock.monotonic() - start;
    assert!(!killed);
    assert!((5 * SECOND..=6 * SECOND).contains(&took), "{took:?}");
}
