//! A CLI in a scope of its own. The systemd is two scripts.

use std::sync::Arc;

use serde_json::json;
use talia_agent_scope::AgentScopes;
use talia_agent_scope::scripted::{Scripted, Unit};
use talia_prims::{SystemClock, SystemRandom, Uuids};

use crate::session::{Scripts, Session, Setup};

const CLAUDE: &str = r#"#!/bin/sh
echo $$ > ../pid
read -r score </proc/self/oom_score_adj
echo "$score" > ../score
for word in "$@"; do case "$word" in --session-id=*) session=${word#--session-id=} ;; esac; done
while read -r line; do
  case "$line" in
    *'"type":"control_request"'*)
      id=${line#*'"request_id":"'}
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{}}}\n' "${id%%'"'*}" ;;
    *'"type":"user"'*)
      printf '{"type":"system","subtype":"init","session_id":"%s","uuid":"u1","permissionMode":"bypassPermissions"}\n' "$session"
      printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","uuid":"u3","result":""}\n' "$session" ;;
  esac
done
"#;

fn real() -> talia_claude::Spawners {
    Arc::new(|marker| {
        Arc::new(talia_claude_cli::ProcessSpawner {
            marker: Some(marker),
            ..talia_claude_cli::ProcessSpawner::default()
        })
    })
}

#[tokio::test]
async fn a_cli_runs_in_a_scope_that_ends_after_it() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    std::fs::create_dir(dir.join("systemd")).unwrap();
    let systemd = Scripted::new(&dir.join("systemd")).unwrap();
    let clock = Arc::new(SystemClock::new());
    let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
    let host = systemd.host(clock, uuids);
    let scopes = AgentScopes::on(move || host.clone());
    let setup = Setup {
        config: json!({ "binaryPath": systemd.program("claude", CLAUDE).unwrap() }),
        scopes: scopes.clone(),
        ..Setup::default()
    };
    let mut session = Session::with(&dir, setup, Scripts::default(), Some(real())).await;
    session.start(&json!({"text": "Hello"})).await;
    assert_eq!(session.terminal().await["status"], "completed");

    let calls = systemd.calls().unwrap();
    let launches: Vec<_> = calls
        .iter()
        .filter(|call| {
            call.iter()
                .any(|word| word.starts_with("--unit=talia-claude-"))
        })
        .collect();
    assert_eq!(launches.len(), 1, "{calls:?}");
    let unit = launches[0].iter().find_map(|it| it.strip_prefix("--unit="));
    let unit = unit.unwrap().to_owned();
    // Two limits: the scope for its end, and the slice for its memory.
    assert!(
        launches[0]
            .iter()
            .any(|it| it == "--property=OOMPolicy=stop")
    );
    assert!(launches[0].iter().any(|it| it.starts_with("--session-id=")));

    // Nothing is stopped while it runs, and what it left when it has ended.
    let stop = ["systemctl", "--user", "stop", "--no-block", &unit].map(str::to_owned);
    assert!(!systemd.calls().unwrap().contains(&stop.to_vec()));
    let left = Unit {
        populated: Some(1),
        oom_kills: Some(0),
        ..Unit::default()
    };
    systemd.unit(&unit, &left).unwrap();
    session.runtime.close().await;
    scopes.close().await;
    assert!(systemd.calls().unwrap().contains(&stop.to_vec()));
    session.rest().await;
}

/// systemd makes no scope while memory is short. The CLI must not have the score
/// of a server that `talia service protect` spares then.
#[tokio::test]
async fn a_cli_without_a_scope_is_not_spared_with_the_server() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    std::fs::create_dir(dir.join("systemd")).unwrap();
    let systemd = Scripted::new(&dir.join("systemd")).unwrap();
    let clock = Arc::new(SystemClock::new());
    let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
    let host = systemd.host(clock, uuids);
    std::fs::write(systemd.proc().join("4242/oom_score_adj"), "-900\n").unwrap();
    let scopes = AgentScopes::on(move || host.clone());
    scopes.start().await;
    systemd.fail("run").unwrap();
    let setup = Setup {
        config: json!({ "binaryPath": systemd.program("claude", CLAUDE).unwrap() }),
        scopes: scopes.clone(),
        ..Setup::default()
    };
    let mut session = Session::with(&dir, setup, Scripts::default(), Some(real())).await;
    session.start(&json!({"text": "Hello"})).await;
    assert_eq!(session.terminal().await["status"], "completed");
    let score = std::fs::read_to_string(dir.join("score")).unwrap();
    // A Mac has no OOM score: that the CLI started is all there is to see.
    let theirs = if cfg!(target_os = "macos") {
        "\n"
    } else {
        "300\n"
    };
    assert_eq!(score, theirs);
    session.runtime.close().await;
    scopes.close().await;
    session.rest().await;
}
