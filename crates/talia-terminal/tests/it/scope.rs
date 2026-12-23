//! A terminal in a scope of its own. The systemd is two scripts.

use std::sync::Arc;

use talia_agent_scope::scripted::Scripted;
use talia_agent_scope::{AgentScopes, names};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_terminal::{AttachRequest, CloseRequest};

use crate::support::{Follow, Server, config, gone, terminals};

#[tokio::test]
async fn a_shell_runs_in_a_scope_that_nobody_stops() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let systemd = Scripted::new(home.path())?;
    let clock = Arc::new(SystemClock::new());
    let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
    let host = systemd.host(clock, uuids);
    let scopes = AgentScopes::on(move || host.clone());
    let mut config = config(home.path());
    config.base_env.extend(systemd.env());
    config.scopes = scopes.clone();
    let server = Server {
        terminals: terminals(config),
        home,
    };
    let script = "echo pid=$$ switch=${TALIA_AGENT_SCOPES-none}; read x; echo got-$x; read x";
    let request = server.open_script("t1", script)?;
    let opened = serde_json::to_value(server.terminals.open(request).await?)?;
    let attach = AttachRequest {
        thread_id: "t1".into(),
        terminal_id: "term-1".into(),
        ..AttachRequest::default()
    };
    let mut follow = Follow::new(server.terminals.attach(attach, "v1").await?);
    // The shell took the place of what started it, and has the terminal.
    let pid = opened["pid"].as_i64().unwrap_or_default();
    follow.expect(&format!("pid={pid} switch=none")).await?;
    server.type_line("t1", "typed\n").await?;
    follow.expect("got-typed").await?;

    let calls = systemd.calls()?;
    let is_terminal = |word: &String| word.starts_with("--unit=talia-terminal-");
    let started = calls.iter().find(|call| call.iter().any(is_terminal));
    let started = started.ok_or_else(|| anyhow::anyhow!("no scope: {calls:?}"))?;
    // Of all servers, so that a restart leaves it alone.
    let slice = format!("--slice={}", names::AGENTS_SLICE);
    assert!(started.contains(&slice), "{started:?}");
    let close = CloseRequest {
        thread_id: "t1".into(),
        ..CloseRequest::default()
    };
    server.terminals.close(close).await?;
    server.terminals.shutdown().await;
    gone(&[i32::try_from(pid)?])?;
    scopes.close().await;
    let ends = ["stop", "kill"];
    let calls = systemd.calls()?;
    assert!(
        !calls.iter().any(|call| ends.contains(&&*call[2])),
        "{calls:?}"
    );
    Ok(())
}
