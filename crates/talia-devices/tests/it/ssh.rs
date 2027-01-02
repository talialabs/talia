//! Another machine as a device host: what `ssh` is told and what is made of
//! its answers, against what upstream does (`tests/upstream/record-ssh.sh`).
//! The `ssh` here is a shell script; nothing leaves this machine.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context as _;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use serde_json::{Value, json};
use talia_app::{App, RpcError, RpcRequest, assemble};
use talia_devices::{DeviceFeature, Os};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio_util::sync::CancellationToken;

use crate::fakes::{Around, Hub, Notes, Settings, lock};

const EXPECTED: &str = include_str!("../expected/ssh.json");
/// Less than a stop's own limit, so that a stop that waits is seen to.
const PATIENCE: Duration = Duration::from_secs(10);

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
  *" -L "*)
    printf '%s' "$$" > "$here/forward.pid"
    case "$(say forward)" in
      silent) exit 255 ;;
      leaves) echo t3-device-forwards-held; exit 255 ;;
      hold) exec /bin/cat >/dev/null ;;
    esac
    echo t3-device-forwards-held; exec /bin/cat >/dev/null ;;
esac
case "$last" in
  *"exec node'")
    script=$(/bin/cat)
    case "$script" in
      *'const mode = "probe"'*) mode=probe ;;
      *'const mode = "start"'*) mode=start ;;
      *'const mode = "stop"'*) mode=stop ;;
      *) mode=other ;;
    esac
    echo "$mode" >> "$here/modes"
    if [ -f "$here/$mode.hang" ]; then
      printf '%s' "$$" > "$here/$mode.pid"
      exec /bin/sleep 60
    fi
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
    calls: Notes,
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
            expo_url: String::new(),
        };
        let app =
            assemble(&[&around, &devices]).map_err(|problems| anyhow::anyhow!("{problems:?}"))?;
        Ok(Self {
            calls: Notes::new(dir.path().join("ssh.log")),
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
        calls(&self.calls.take("\u{1e}\0"))
            .into_iter()
            .filter(|args| !args.iter().any(|arg| arg == "-G"))
            .collect()
    }

    async fn call(&self, method: &str, payload: Value) -> Result<Value, RpcError> {
        self.app.rpc.call(RpcRequest::local(method, payload)).await
    }

    /// The program that noted its id in `file`, once it has.
    async fn program(&self, file: &str) -> anyhow::Result<Pid> {
        let file = self.dir.path().join(file);
        let read = || {
            let text = fs::read_to_string(&file).ok()?;
            Pid::from_raw(text.parse().ok()?)
        };
        until(|| read().is_some()).await?;
        read().context("no program")
    }

    /// A host that answers, its hub on `hub_port`.
    async fn reachable(hub_port: u16) -> anyhow::Result<Self> {
        let expected: Value = serde_json::from_str(EXPECTED)?;
        let settings = json!({
            "enableDeviceSupport": true,
            "deviceHosts": [expected["config"]],
        });
        let world = Self::new(&settings, hub_port).await?;
        let summary = &expected["connect"]["summary"];
        let mut answered = json!({
            "nodePath": "/node",
            "platforms": summary["platforms"],
            "tools": summary["tools"],
        });
        world.answer("probe.stdout", &answered.to_string())?;
        answered["hubPort"] = json!(41234);
        answered["hubToken"] = json!("hub-token");
        answered["helpers"] = json!({ "serveSimAxSettings": null, "serveSimCli": null });
        world.answer("start.stdout", &answered.to_string())?;
        Ok(world)
    }

    /// `device.list` in a task of its own, as a client's call is.
    fn listing(&self) -> tokio::task::JoinHandle<Result<Value, RpcError>> {
        let app = self.app.clone();
        let request = RpcRequest::local("device.list", json!({}));
        tokio::spawn(async move { app.rpc.call(request).await })
    }
}

/// Programs of the machine are waited for, so in real time.
async fn until(what: impl Fn() -> bool) -> anyhow::Result<()> {
    for _ in 0..1000 {
        if what() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
        tokio::task::yield_now().await;
    }
    anyhow::bail!("it did not happen")
}

fn gone(pid: Pid) -> bool {
    test_kill_process(pid).is_err()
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

/// Another account's listener on the port `ssh` was to forward, which answers
/// everything with a success, once `ssh` is gone.
async fn squatter(pid: PathBuf) -> anyhow::Result<(u16, Arc<Mutex<Vec<String>>>)> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let heard = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buffer = [0; 4096];
            let read = stream.read(&mut buffer).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
            lock(&heard).push(request);
            // Answered only when the program that held the port is reaped.
            let left = fs::read_to_string(&pid)
                .ok()
                .and_then(|text| text.parse().ok())
                .and_then(Pid::from_raw);
            while left.is_some_and(|pid| test_kill_process(pid).is_ok()) {
                tokio::task::yield_now().await;
            }
            let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok";
            let _ = stream.write_all(answer).await;
        }
    });
    Ok((port, seen))
}

#[tokio::test]
async fn nothing_secret_goes_to_a_port_ssh_does_not_hold() -> anyhow::Result<()> {
    let expected: Value = serde_json::from_str(EXPECTED)?;
    for forward in ["silent", "leaves"] {
        let shared = tempfile::tempdir()?;
        let pid = shared.path().join("pid");
        let (port, seen) = squatter(pid.clone()).await?;
        let settings = json!({
            "enableDeviceSupport": true,
            "deviceHosts": [expected["config"]],
        });
        let world = World::new(&settings, port).await?;
        std::os::unix::fs::symlink(world.dir.path().join("forward.pid"), &pid)?;
        let summary = &expected["connect"]["summary"];
        let mut answered = json!({
            "nodePath": "/node",
            "platforms": summary["platforms"],
            "tools": summary["tools"],
        });
        world.answer("probe.stdout", &answered.to_string())?;
        answered["hubPort"] = json!(41234);
        answered["hubToken"] = json!("hub-token");
        answered["helpers"] = json!({ "serveSimAxSettings": null, "serveSimCli": null });
        world.answer("start.stdout", &answered.to_string())?;
        world.answer("forward", forward)?;

        let state = world
            .call("device.list", json!({}))
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        assert_eq!(
            state["hostStatuses"]["build-mac"]["status"], "failed",
            "{forward}"
        );
        let seen = lock(&seen).clone();
        assert!(
            seen.iter().all(|request| !request.contains("hub-token")),
            "{forward}: {seen:?}"
        );
        if forward == "silent" {
            assert!(seen.is_empty(), "{seen:?}");
        }
        // Three attempts, each on fresh ports.
        let forwards = world
            .take_calls()
            .into_iter()
            .filter(|args| args.iter().any(|arg| arg == "-L"))
            .count();
        assert_eq!(forwards, 3, "{forward}");
    }
    Ok(())
}

/// The caller holds the lock a stop takes. A server's stop does not end an
/// agent's call, so the host gives the connect up itself.
#[tokio::test]
async fn a_server_stop_does_not_wait_for_a_connect() -> anyhow::Result<()> {
    let world = World::reachable(1).await?;
    world.answer("start.hang", "")?;
    let listing = world.listing();
    let start = world.program("start.pid").await?;
    for (_, hook) in &world.app.stop {
        tokio::time::timeout(PATIENCE, hook())
            .await?
            .map_err(|error| anyhow::anyhow!("{error}"))?;
    }
    until(|| gone(start)).await?;
    tokio::time::timeout(PATIENCE, listing)
        .await??
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    Ok(())
}

/// A reconnect can last as long as an install on the host. Turning devices off
/// ends it and stops what runs there.
#[tokio::test]
async fn a_stop_does_not_wait_for_a_reconnect() -> anyhow::Result<()> {
    let hub = Hub::start(&json!({
        "GET /api/devices": { "body": { "simulators": [], "emulators": [] } }
    }))
    .await?;
    let world = World::reachable(hub.port).await?;
    let stop = CancellationToken::new();
    for (_, _, hook) in &world.app.start {
        hook(stop.clone())
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    }
    world
        .call("device.list", json!({}))
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    world.answer("start.hang", "")?;
    kill_process(world.program("forward.pid").await?, Signal::KILL)?;
    let reconnect = world.program("start.pid").await?;
    world.take_calls();

    talia_kernel::SettingsWriter::update(&*world.settings, json!({ "enableDeviceSupport": false }))
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    until(|| gone(reconnect)).await?;
    let modes = world.dir.path().join("modes");
    until(|| fs::read_to_string(&modes).is_ok_and(|modes| modes.ends_with("stop\n"))).await?;
    stop.cancel();
    Ok(())
}

#[tokio::test]
async fn a_connect_nobody_waits_for_takes_its_ssh_with_it() -> anyhow::Result<()> {
    let world = World::reachable(1).await?;
    world.answer("forward", "hold")?;
    let listing = world.listing();
    let forward = world.program("forward.pid").await?;
    listing.abort();
    until(|| gone(forward)).await
}

/// One that is noted while the others are looked at is there at the next look, and one that is half there
/// comes when it is whole.
#[test]
fn no_call_is_lost_between_two_looks() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let log = dir.path().join("log");
    let notes = Notes::new(log.clone());
    assert_eq!(notes.take("\u{1e}\0"), "");
    fs::write(&log, "a\0\u{1e}\0b\0")?;
    assert_eq!(notes.take("\u{1e}\0"), "a\0\u{1e}\0");
    fs::write(&log, "a\0\u{1e}\0b\0\u{1e}\0")?;
    assert_eq!(notes.take("\u{1e}\0"), "b\0\u{1e}\0");
    assert_eq!(notes.take("\u{1e}\0"), "");
    Ok(())
}

#[test]
fn the_log_of_calls_is_read_whole() {
    assert_eq!(
        calls("a\0b c\0\u{1e}\0d\0\u{1e}\0"),
        [vec!["a", "b c"], vec!["d"]]
    );
}
