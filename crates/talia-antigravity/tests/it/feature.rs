//! The driver as the server puts it together.

use std::sync::{Arc, Mutex};

use serde_json::json;
use talia_acp::testing::{open_input, soon};
use talia_antigravity::AntigravityFeature;
use talia_app::{Feature, Need, Registry, ServerOptions, assemble};
use talia_kernel::{DriverList, Env};
use talia_prims::{SystemClock, SystemRandom, Uuids};

use crate::session::program;

/// What the driver needs of the server, and a look at what it adds.
struct Server {
    options: ServerOptions,
    drivers: Mutex<Option<Need<DriverList>>>,
}

impl Feature for Server {
    fn name(&self) -> &'static str {
        "test"
    }

    fn register(&self, app: &mut Registry) {
        let clock = Arc::new(SystemClock::new());
        let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
        app.provides(Arc::new(Env { clock, uuids }));
        app.provides(Arc::new(self.options.clone()));
        app.slot::<DriverList>();
        *self.drivers.lock().unwrap() = Some(app.needs::<DriverList>());
    }
}

/// A Mac has no `setsid` program; `perl` does what it does.
const SETSID: &str = if cfg!(target_os = "macos") {
    "setsid() { exec /usr/bin/perl -MPOSIX -e 'setsid; exec @ARGV' \"$@\"; }\n"
} else {
    ""
};

/// What `agy` starts in a group of its own ends with it.
#[tokio::test]
async fn the_drivers_agent_takes_what_it_started_along() {
    let folder = tempfile::tempdir().unwrap();
    let left = folder.path().join("left");
    let script = format!(
        "#!/bin/sh\n{SETSID}setsid sh -c 'echo $$ > \"$1\"; exec sleep 600' sh '{}' &\nexec sleep 600\n",
        left.display()
    );
    let config = json!({
        "environment": [{"name": "HOME", "value": folder.path()}],
        "config": {"binaryPath": program(folder.path(), &script)},
    });
    let server = Server {
        options: ServerOptions {
            host: None,
            port: 0,
            base_dir: folder.path().to_owned(),
            state_dir: folder.path().join("userdata"),
            cwd: folder.path().to_owned(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        },
        drivers: Mutex::default(),
    };
    assemble(&[&server, &AntigravityFeature]).unwrap();
    let drivers = server.drivers.lock().unwrap().take().unwrap();
    let id = "antigravity".to_owned().try_into().unwrap();
    let adapter = drivers.get().0[0].adapter(&id, &config).unwrap();
    let mut input = open_input("full-access", None);
    input.runtime_policy.cwd = Some(folder.path().display().to_string());
    let opening = tokio::spawn(async move { adapter.open_session(input).await.is_ok() });

    let pid: i32 = soon("the command to start", async {
        loop {
            let said = std::fs::read_to_string(&left).unwrap_or_default();
            if let Ok(pid) = said.trim().parse() {
                return pid;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    // The script never answers; giving the opening up ends the agent.
    opening.abort();
    let pid_text = pid.to_string();
    // A killed process can be a zombie for a moment.
    let gone = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while runs(&pid_text) {
            tokio::task::yield_now().await;
        }
    })
    .await;
    if gone.is_err() {
        // Do not leave it running when the test fails.
        let pid = rustix::process::Pid::from_raw(pid);
        let _ = pid.map(|pid| rustix::process::kill_process(pid, rustix::process::Signal::KILL));
    }
    assert!(gone.is_ok(), "what the agent started is still there");
}

/// Whether the process is there and has not ended.
fn runs(pid: &str) -> bool {
    let said = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .expect("ps");
    let state = String::from_utf8_lossy(&said.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}
