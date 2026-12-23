//! An agent in a scope of its own. The systemd is two scripts.

use std::sync::Arc;

use serde_json::json;
use talia_acp::session::{AcpAdapter, Host, Instance};
use talia_acp::testing::{Plain, open_input};
use talia_agent_scope::AgentScopes;
use talia_agent_scope::scripted::{Scripted, Unit};
use talia_claude_cli::{Command, ProcessSpawner};
use talia_kernel::Env;
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_provider::ProviderAdapter;

/// Greets, or ends in the middle of it.
const AGENT: &str = r#"#!/bin/sh
while read -r line; do
  id=${line#*'"id":'}
  case "$line" in
    *'"method":"initialize"'*)
      [ -n "$FAILS" ] && exit 1
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{}}}\n' "${id%%[,\}]*}" ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"native"}}\n' "${id%%[,\}]*}" ;;
  esac
done
"#;

struct World {
    _dir: tempfile::TempDir,
    systemd: Scripted,
    scopes: AgentScopes,
    adapter: Instance,
}

fn world(fails: bool) -> World {
    let dir = tempfile::tempdir().unwrap();
    let systemd = Scripted::new(dir.path()).unwrap();
    let clock = Arc::new(SystemClock::new());
    let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
    let env = Env {
        clock: clock.clone(),
        uuids: uuids.clone(),
    };
    let host = systemd.host(clock, uuids);
    let scopes = AgentScopes::on(move || host.clone());
    let mut environment = systemd.env();
    if fails {
        environment.insert("FAILS".into(), "1".into());
    }
    let program = systemd.program("agent", AGENT).unwrap();
    let flavor = Plain {
        command: Some(Command {
            program: program.display().to_string(),
            args: vec!["--acp".to_owned()],
            env: environment,
            cwd: Some(dir.path().to_owned()),
        }),
        ..Plain::default()
    };
    let host = Host {
        env,
        random: Arc::new(SystemRandom),
        spawner: Arc::new(ProcessSpawner::default()),
        attachments_dir: "/nowhere".into(),
        mcp: Arc::default(),
        continuations: Arc::default(),
        scopes: scopes.clone(),
    };
    let id = serde_json::from_value(json!("plain")).unwrap();
    World {
        _dir: dir,
        systemd,
        scopes,
        adapter: Instance(AcpAdapter::new(id, Arc::new(flavor), host)),
    }
}

impl World {
    /// The scope of the one agent that was started.
    fn unit(&self) -> String {
        let calls = self.systemd.calls().unwrap();
        let mut units = calls
            .iter()
            .flatten()
            .filter_map(|it| it.strip_prefix("--unit="))
            .filter(|unit| unit.starts_with("talia-acp-"));
        let unit = units.next().unwrap().to_owned();
        assert_eq!(units.next(), None);
        unit
    }

    fn was_stopped(&self, unit: &str) -> bool {
        let stop = ["systemctl", "--user", "stop", "--no-block", unit].map(str::to_owned);
        self.systemd.calls().unwrap().contains(&stop.to_vec())
    }
}

#[tokio::test]
async fn an_agent_runs_in_a_scope_that_ends_after_it() {
    let world = world(false);
    let opened = world.adapter.open_session(open_input("full-access", None));
    let opened = opened.await.unwrap();
    let unit = world.unit();
    let left = Unit {
        populated: Some(1),
        oom_kills: Some(0),
        ..Unit::default()
    };
    world.systemd.unit(&unit, &left).unwrap();
    assert!(!world.was_stopped(&unit));
    // It is the thread's own, so a force stop may end it.
    let calls = world.systemd.calls().unwrap();
    let launch = calls.iter().find(|call| call.last().unwrap() == "--acp");
    let policy = "--property=OOMPolicy=stop";
    assert!(launch.unwrap().iter().any(|word| word == policy));
    assert!(world.scopes.kill("thread-1").await);
    opened.runtime.close().await;
    world.scopes.close().await;
    assert!(world.was_stopped(&unit));
}

#[tokio::test]
async fn the_scope_of_an_agent_that_fails_at_once_ends_too() {
    let world = world(true);
    let opened = world.adapter.open_session(open_input("full-access", None));
    assert!(opened.await.is_err());
    // A scope that nothing is left of is only looked at.
    let unit = world.unit();
    world.scopes.close().await;
    let looked = |call: &Vec<String>| call[2] == "show" && call[3] == unit;
    assert!(world.systemd.calls().unwrap().iter().any(looked));
}
