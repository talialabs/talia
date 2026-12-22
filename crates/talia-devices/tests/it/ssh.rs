//! Another machine as a device host: what `ssh` is told and what is made of
//! its answers, against what upstream does (`tests/upstream/record-ssh.sh`).
//! The `ssh` here is a shell script; nothing leaves this machine.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::Context as _;
use serde_json::{Value, json};
use talia_app::{App, RpcError, RpcRequest, assemble};
use talia_devices::{DeviceFeature, Os};
use tokio_util::sync::CancellationToken;

use crate::fakes::{Around, Hub, Settings};

const EXPECTED: &str = include_str!("../expected/ssh.json");

/// `ssh`, as far as talia asks anything of it. It notes its arguments and
/// answers from files beside it.
const SSH: &str = r#"#!/bin/sh
here=${0%/*/*}
printf '%s\0' "$@" "$(printf '\036')" >> "$here/ssh.log"
for last; do :; done
say() { [ -f "$here/$1" ] && /bin/cat "$here/$1"; }
case " $* " in
  *" -G "*)
    case "$*" in
      *me@mac.example*) printf 'hostname 192.0.2.7\nport 22\n' ;;
      *) printf 'hostname 127.0.0.1\nport 22\n' ;;
    esac
    exit 0 ;;
  *" -L "*) echo t3-device-forwards-held; exec /bin/cat >/dev/null ;;
esac
case "$last" in
  *"exec node'")
    script=$(/bin/cat)
    case "$script" in
      *'const mode = "probe"'*) mode=probe ;;
      *'const mode = "start"'*) mode=start ;;
      *) mode=other ;;
    esac
    say "$mode.stdout"
    say "$mode.stderr" >&2
    [ -f "$here/$mode.code" ] && exit "$(say "$mode.code")"
    exit 0 ;;
  "echo %OS% \$env:OS") say os ;;
  process.platform) say platform ;;
esac
exit 0
"#;

struct World {
    dir: tempfile::TempDir,
    app: Arc<App>,
    settings: Arc<Settings>,
}

impl World {
    async fn new(settings: &Value, hub_port: u16) -> anyhow::Result<Self> {
        let dir = tempfile::tempdir()?;
        let base = dir.path().to_owned();
        let bin = base.join("bin");
        fs::create_dir_all(&bin)?;
        fs::create_dir_all(base.join("userdata"))?;
        fs::write(base.join("ssh.tmp"), SSH)?;
        fs::set_permissions(base.join("ssh.tmp"), fs::Permissions::from_mode(0o755))?;
        fs::rename(base.join("ssh.tmp"), bin.join("ssh"))?;
        let environment: Vec<(OsString, OsString)> = vec![
            ("HOME".into(), base.join("home").into()),
            ("PATH".into(), bin.into()),
        ];
        let settings = Settings::new(settings);
        let around = Around {
            options: talia_app::ServerOptions {
                host: None,
                port: 0,
                state_dir: base.join("userdata"),
                cwd: base.clone(),
                base_dir: base.clone(),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            },
            settings: settings.clone(),
        };
        // The hub's forward first, then the agent daemon's, which is not used.
        let taken = AtomicUsize::new(0);
        let devices = DeviceFeature {
            environment,
            os: Os::Linux,
            ports: Arc::new(move || {
                Ok(if taken.fetch_add(1, Ordering::Relaxed).is_multiple_of(2) {
                    hub_port
                } else {
                    1
                })
            }),
            working_directory: base,
        };
        let app =
            assemble(&[&around, &devices]).map_err(|problems| anyhow::anyhow!("{problems:?}"))?;
        Ok(Self {
            dir,
            app: Arc::new(app),
            settings,
        })
    }

    fn answer(&self, name: &str, text: &str) -> anyhow::Result<()> {
        Ok(fs::write(self.dir.path().join(name), text)?)
    }

    /// The arguments of every `ssh` run since the last look, `-G` ones left out.
    fn take_calls(&self) -> Vec<Vec<String>> {
        let log = self.dir.path().join("ssh.log");
        let text = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_file(log);
        calls(&text)
            .into_iter()
            .filter(|args| !args.iter().any(|arg| arg == "-G"))
            .collect()
    }

    async fn call(&self, method: &str, payload: Value) -> Result<Value, RpcError> {
        self.app.rpc.call(RpcRequest::local(method, payload)).await
    }
}

fn calls(log: &str) -> Vec<Vec<String>> {
    let mut calls = Vec::new();
    let mut args = Vec::new();
    for part in log.split_terminator('\0') {
        if part == "\u{1e}" {
            calls.push(std::mem::take(&mut args));
        } else {
            args.push(part.to_owned());
        }
    }
    calls
}

/// Ports differ between runs, and the owner between state folders.
fn timeless(args: &[String]) -> Vec<String> {
    let mut forward = false;
    args.iter()
        .map(|arg| {
            let shown = match arg.rsplit_once(":127.0.0.1:") {
                Some((_, there)) if forward => format!("127.0.0.1:{{port}}:127.0.0.1:{there}"),
                _ => arg.clone(),
            };
            forward = arg == "-L";
            shown
        })
        .collect()
}

fn recorded(calls: &Value) -> Vec<Vec<String>> {
    calls
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|call| serde_json::from_value(call["args"].clone()).ok())
        .collect()
}

#[tokio::test]
async fn a_host_that_cannot_be_asked_is_told_as_upstream_tells_it() -> anyhow::Result<()> {
    let expected: Value = serde_json::from_str(EXPECTED)?;
    for case in expected["errors"].as_array().context("no errors")? {
        let name = case["name"].as_str().context("no name")?;
        let world = World::new(&json!({}), 1).await?;
        let answer = &case["answer"];
        for (key, file) in [("stdout", "probe.stdout"), ("stderr", "probe.stderr")] {
            if let Some(text) = answer[key].as_str() {
                world.answer(file, text)?;
            }
        }
        if let Some(code) = answer["code"].as_i64() {
            // A shell's exit status is one byte; 9009 is Windows' own.
            if code > 255 {
                continue;
            }
            world.answer("probe.code", &code.to_string())?;
        }
        if let Some(os) = case["os"].as_str() {
            world.answer("os", os)?;
        }
        if let Some(platform) = case["platform"].as_str() {
            world.answer("platform", platform)?;
        }
        let said = world
            .call("device.testHost", expected["config"].clone())
            .await;
        let Err(RpcError::Fail(wire)) = said else {
            anyhow::bail!("{name}: {said:?}");
        };
        assert_eq!(wire.to_string(), case["wire"].to_string(), "{name}");
        assert_eq!(world.take_calls(), recorded(&case["calls"]), "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn a_host_is_connected_to_and_let_go_as_upstream_does() -> anyhow::Result<()> {
    let expected: Value = serde_json::from_str(EXPECTED)?;
    let hub = Hub::start(&json!({
        "GET /api/devices": { "body": { "simulators": [
            { "id": "A1", "name": "iPhone 17", "version": "iOS 26.0",
              "platform": "ios", "booted": true, "physical": false }
        ], "emulators": [] } }
    }))
    .await?;
    let settings = json!({
        "enableDeviceSupport": true,
        "deviceHosts": [expected["config"]],
    });
    let world = World::new(&settings, hub.port).await?;
    let probe = expected["connect"]["summary"].clone();
    let answered = json!({
        "nodePath": "/opt/homebrew/bin/node",
        "platforms": probe["platforms"],
        "tools": probe["tools"],
    });
    let mut started = answered.clone();
    started["hubPort"] = json!(41234);
    started["hubToken"] = json!("hub-token");
    started["helpers"] = json!({ "serveSimAxSettings": null, "serveSimCli": "/h/serve-sim.js" });
    world.answer("probe.stdout", &answered.to_string())?;
    world.answer("start.stdout", &started.to_string())?;

    let stop = CancellationToken::new();
    for (_, _, hook) in &world.app.start {
        hook(stop.clone())
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    }
    let state = world
        .call("device.list", json!({}))
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let remote = state["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|host| host["id"] == "build-mac")
        .context("the host is not listed")?;
    assert_eq!(remote, &probe);
    assert_eq!(state["hostStatuses"]["build-mac"]["status"], "ready");
    let listed: Vec<&Value> = state["devices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|device| device["hostId"] == "build-mac")
        .collect();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["id"], "A1");

    let made: Vec<Vec<String>> = world.take_calls().iter().map(|a| timeless(a)).collect();
    let upstream = recorded(&expected["connect"]["calls"]);
    // Its probe, its start and its forward; then `run` and the stop.
    for (at, what) in [(0, "probe"), (1, "start"), (2, "forward")] {
        assert!(made.contains(&upstream[at]), "{what}: {made:#?}");
    }

    // Taking the host out of the settings stops what was started there.
    talia_kernel::SettingsWriter::update(&*world.settings, json!({ "deviceHosts": [] }))
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let stopping = upstream.last().context("no stop")?;
    let mut after = Vec::new();
    for _ in 0..500 {
        after.extend(world.take_calls());
        if after.contains(stopping) {
            break;
        }
        // Waits for programs of the machine, so in real time.
        std::thread::sleep(Duration::from_millis(10));
        tokio::task::yield_now().await;
    }
    assert!(after.contains(stopping), "{after:#?}");
    stop.cancel();
    Ok(())
}

#[test]
fn the_log_of_calls_is_read_whole() {
    assert_eq!(
        calls("a\0b c\0\u{1e}\0d\0\u{1e}\0"),
        [vec!["a", "b c"], vec!["d"]]
    );
}
