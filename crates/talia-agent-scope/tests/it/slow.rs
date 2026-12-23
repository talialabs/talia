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
