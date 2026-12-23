//! talia ends only what talia has named.

use talia_agent_scope::names::{agent_of, may_end, owned_slice, scope};
use talia_agent_scope::scripted::Unit;

use crate::support::World;

#[test]
fn only_talias_own_units_may_be_ended() {
    let own = scope("preview-browser", "0a1b2c3d-1111-4111-8111-111111111111");
    assert_eq!(own, "talia-preview-browser-0a1b2c3d.scope");
    assert_eq!(agent_of(&own), Some("preview-browser"));
    assert!(may_end(&own));
    assert!(may_end(&owned_slice("/home/someone/.talia/userdata")));
    for other in [
        "",
        "*",
        "talia-*",
        "talia-claude-*.scope",
        "talia-claude-????????.scope",
        "talia-claude-[0-9a]1b2c3d.scope",
        "talia-claude-0a1b2c3d.scope other.scope",
        "talia-claude-0a1b2c3d.service",
        "talia-claude-0A1B2C3D.scope",
        "talia-claude-0a1b2c3.scope",
        "talia--0a1b2c3d.scope",
        "talia-0a1b2c3d.scope",
        "talia-../x-0a1b2c3d.scope",
        "talia-Claude-0a1b2c3d.scope",
        "talia.service",
        "-talia-claude-0a1b2c3d.scope",
        "t3code-claude-0a1b2c3d.scope",
        "app-t3code.slice",
        "app-t3code-agents.slice",
        "app-t3code-agents-0123456789ab.slice",
        "app-talia.slice",
        "app-talia-agents.slice",
        "app-talia-agents-.slice",
        "app-talia-agents-0123456789a.slice",
        "app-talia-agents-0123456789ab-x.slice",
        "app-talia-agents-*.slice",
        "app.slice",
        "user.slice",
        "session-2.scope",
        "init.scope",
    ] {
        assert!(!may_end(other), "{other}");
    }
}

#[tokio::test]
async fn a_foreign_name_does_not_even_ask_systemd() {
    let world = World::new();
    world.scopes.start().await;
    let before = world.systemd.calls().unwrap();
    for name in [
        "t3code-claude-0a1b2c3d.scope",
        "app-t3code-agents-0123456789ab.slice",
        "talia-claude-*.scope",
    ] {
        let unit = Unit {
            populated: Some(1),
            oom_kills: Some(0),
            ..Unit::default()
        };
        world.systemd.unit(name, &unit).unwrap();
        world.scopes.stop(name).await;
    }
    assert_eq!(world.systemd.calls().unwrap(), before);
}

/// The kernel would kill everything below the folder it is told, so what
/// systemd answers is not believed as it is.
#[tokio::test]
async fn a_control_group_with_another_name_is_not_killed() {
    let world = World::new();
    let unit = world.agent("a").await.unit.unwrap();
    let theirs = "/app-t3code.slice/app-t3code-agents.slice".to_owned();
    for group in [theirs.clone(), format!("{theirs}/../{unit}")] {
        let folder = world.systemd.cgroups().join(&group[1..]);
        std::fs::create_dir_all(&folder).unwrap();
        let state = Unit {
            group: Some(group),
            populated: Some(1),
            oom_kills: Some(0),
            ..Unit::default()
        };
        world.systemd.unit(&unit, &state).unwrap();
        assert!(world.scopes.kill("a").await);
        assert_eq!(std::fs::read(folder.join("cgroup.kill")).unwrap(), b"");
    }
    // systemd was asked instead, by the scope's own name.
    let kills = world.verbs("kill");
    assert_eq!(kills.len(), 2);
    assert!(kills.iter().all(|call| *call.last().unwrap() == unit));
}
