//! The commands an agent has its client run. What is answered is compared with
//! what upstream's own code answered to the same steps.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_acp::js::Object;
use talia_acp::terminals::{Options, Terminals, resolve_embedded};
use talia_prims::{Clock as _, ManualClock, SystemRandom};

fn object(value: Value) -> Object {
    value.as_object().cloned().unwrap()
}

/// Lets time pass, at twice its pace, until the work is done.
async fn pass<T>(clock: &ManualClock, work: impl Future<Output = T>) -> T {
    pass_at(clock, 10, work).await
}

/// The same with so many milliseconds in five.
async fn pass_at<T>(clock: &ManualClock, pace: u64, work: impl Future<Output = T>) -> T {
    let mut work = std::pin::pin!(work);
    for _ in 0..6000 {
        tokio::select! {
            biased;
            done = &mut work => return done,
            () = tokio::time::sleep(Duration::from_millis(5)) => {
                clock.advance(Duration::from_millis(pace)).await;
            }
        }
    }
    panic!("the work does not end");
}

fn terminals(shell: bool, environment: &Value) -> (Arc<Terminals>, ManualClock) {
    let clock = ManualClock::default();
    let environment = environment.as_object().unwrap().iter();
    let options = Options {
        shell_commands: shell,
        environment: environment
            .map(|(name, value)| (name.into(), value.as_str().unwrap().into()))
            .collect(),
    };
    let random = Arc::new(SystemRandom);
    let made = Terminals::new(options, "/".into(), Arc::new(clock.clone()), random);
    (Arc::new(made), clock)
}

fn usual() -> (Arc<Terminals>, ManualClock) {
    terminals(true, &json!({"PATH": "/usr/bin:/bin"}))
}

/// Starts a command and waits until it has said something with `ready` in it.
async fn started(terminals: &Arc<Terminals>, command: &str) -> (Object, String) {
    let asked = object(json!({"sessionId": "one", "command": command}));
    let created = terminals.create(&asked, Vec::new(), terminals.epoch());
    let id = created.await.unwrap()["terminalId"].clone();
    let id = id.as_str().unwrap().to_owned();
    loop {
        let said = terminals.snapshot("one", &id).unwrap();
        if said.contains("ready") {
            return (object(json!({"sessionId": "one", "terminalId": id})), said);
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// A Mac has no `setsid` program; `perl` does what it does.
const SETSID: &str = if cfg!(target_os = "macos") {
    "setsid() { exec /usr/bin/perl -MPOSIX -e 'setsid; exec @ARGV' \"$@\"; }\n"
} else {
    ""
};

/// The file that `sleeps` writes once it runs. Without it that is no test.
const ASLEEP: &str = "TALIA_TEST_TERMINALS_ASLEEP";

/// What detaches itself from a terminal: this binary, as it is not Apple's. A
/// Mac with System Integrity Protection on hides the mark of its own programs,
/// so one of those (`sleep`, `sh`) in a session of its own is not found there.
#[test]
#[ignore = "what another test starts"]
fn sleeps() {
    if let Some(file) = std::env::var_os(ASLEEP) {
        std::fs::write(file, "").unwrap();
        loop {
            std::thread::park();
        }
    }
}

/// Whether the process is there and has not ended.
fn alive(pid: &str) -> bool {
    if cfg!(target_os = "macos") {
        let ps = std::process::Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", pid])
            .output();
        let state = String::from_utf8(ps.unwrap().stdout).unwrap();
        return !state.trim().is_empty() && !state.trim().starts_with('Z');
    }
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
    stat.is_ok_and(|stat| !stat.rsplit(") ").next().unwrap().starts_with('Z'))
}

/// Ends what a test has left running on purpose.
fn end_process(pid: &str) {
    let pid = rustix::process::Pid::from_raw(pid.parse().unwrap()).unwrap();
    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
}

async fn until_gone(pid: &str) {
    for _ in 0..2000 {
        if !alive(pid) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("process {pid} is still there");
}

#[tokio::test]
async fn commands_are_run_and_answered_as_upstream_does() {
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/terminals.json")).unwrap();
    for case in recorded["cases"].as_array().unwrap() {
        let shell = case["shellCommands"].as_bool().unwrap();
        let (terminals, clock) = terminals(shell, &recorded["environment"]);
        for step in case["steps"].as_array().unwrap() {
            let params = object(step["params"].clone());
            let of = |key: &str| params[key].as_str().unwrap();
            let own = recorded["own"].as_object().unwrap().iter();
            let own = own.map(|(name, value)| (name.into(), value.as_str().unwrap().into()));
            let own = match of("sessionId") {
                "known" => own.collect(),
                _ => Vec::new(),
            };
            let operation = step["operation"].as_str().unwrap();
            let work = async {
                match operation {
                    "create" => terminals.create(&params, own, terminals.epoch()).await,
                    "output" => terminals.output(&params),
                    "wait_for_exit" => terminals.wait_for_exit(&params).await,
                    "kill" => terminals.kill(&params).await,
                    "release" => terminals.release(&params).await,
                    "snapshot" => Ok(json!(terminals.snapshot(of("sessionId"), of("terminalId")))),
                    "line" => Ok(json!(
                        terminals.command_line(of("sessionId"), of("terminalId"))
                    )),
                    "until" => loop {
                        let said = terminals.snapshot(of("sessionId"), of("terminalId"));
                        if said.unwrap().contains(of("text")) {
                            return Ok(Value::Null);
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    },
                    other => panic!("no such step: {other}"),
                }
            };
            let name = format!("{}: {operation} {params:?}", case["name"]);
            match pass(&clock, work).await {
                Ok(result) => assert_eq!(result, step["result"], "{name}"),
                Err(error) => {
                    let told = &step["error"];
                    assert_eq!(json!(error.code()), told["code"], "{name}");
                    let message = told["message"].as_str().unwrap();
                    assert!(error.to_string().contains(message), "{name}: {error}");
                }
            }
        }
        pass(&clock, terminals.dispose(true)).await;
    }
}

#[tokio::test]
async fn a_request_that_makes_no_sense_runs_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let (terminals, _) = usual();
    let touch = format!("touch {}/ran", folder.path().display());
    for wrong in [
        json!({"command": touch}),
        json!({"sessionId": "one"}),
        json!({"sessionId": "one", "command": [touch]}),
        json!({"sessionId": "one", "command": touch, "args": "x"}),
        json!({"sessionId": "one", "command": touch, "args": [1]}),
        json!({"sessionId": "one", "command": touch, "env": [{"name": "A"}]}),
        json!({"sessionId": "one", "command": touch, "cwd": 1}),
        json!({"sessionId": "one", "command": touch, "outputByteLimit": -1}),
    ] {
        let wrong = object(wrong);
        let asked = terminals.create(&wrong, Vec::new(), terminals.epoch());
        assert_eq!(asked.await.unwrap_err().code(), Some(-32602));
    }
    assert!(!folder.path().join("ran").exists());
}

/// Nothing of a command is left, not what it started in a group of its own and
/// not what does not listen. One thing stays: what left the group of a command
/// that has ended by itself, when its terminal is released.
#[tokio::test]
async fn a_whole_tree_ends_with_its_terminal() {
    let folder = tempfile::tempdir().unwrap();
    let asleep = folder.path().join("asleep");
    let tree = format!(
        "{SETSID}export {ASLEEP}='{asleep}'; sleep 300 & echo $!; \
        setsid '{sleeper}' terminals::sleeps --exact --ignored >/dev/null 2>&1 & echo $!; \
        sh -c 'trap \"\" TERM; echo $$; while :; do sleep 0.05; done' & \
        while ! [ -e '{asleep}' ]; do sleep 0.05; done; sleep 0.3; echo ready",
        asleep = asleep.display(),
        sleeper = std::env::current_exe().unwrap().display(),
    );
    for (how, tail) in [
        ("kill", "; wait"),
        ("release", "; wait"),
        // The command itself is over, and what it left is not.
        ("release", ""),
        ("stop", "; wait"),
        ("stop", ""),
        ("dispose", "; wait"),
        ("end_now", "; wait"),
        ("end_now", ""),
        ("drop", "; wait"),
    ] {
        let (terminals, clock) = usual();
        let (id, said) = started(&terminals, &format!("{tree}{tail}")).await;
        std::fs::remove_file(&asleep).unwrap();
        let pids: Vec<&str> = said.lines().filter(|line| *line != "ready").collect();
        assert_eq!(pids.len(), 3, "{said}");
        for pid in &pids {
            assert!(alive(pid), "{how}{tail}: {pid} is not there");
        }
        // The second of the three has a session of its own.
        let over = how == "release" && tail.is_empty();
        if over {
            pass(&clock, terminals.wait_for_exit(&id)).await.unwrap();
        }
        let ended = async {
            match how {
                "kill" => drop(terminals.kill(&id).await.unwrap()),
                "release" => drop(terminals.release(&id).await.unwrap()),
                "dispose" => terminals.dispose(false).await,
                "stop" => {
                    terminals.stop();
                    for pid in &pids {
                        until_gone(pid).await;
                    }
                    // The agent can still ask what became of it.
                    terminals.output(&id).unwrap();
                    terminals.wait_for_exit(&id).await.unwrap();
                    terminals.release(&id).await.unwrap();
                }
                "end_now" => terminals.end_now(),
                _ => drop(terminals),
            }
        };
        pass_at(&clock, 50, ended).await;
        for (at, pid) in pids.iter().enumerate() {
            if over && at == 1 {
                assert!(alive(pid), "{how}{tail}: what left the group was ended");
                end_process(pid);
            }
            until_gone(pid).await;
        }
    }
}

/// What stands before a command and watches over it is none of its children.
#[tokio::test]
async fn a_program_that_waits_for_all_its_children_ends() {
    let (terminals, clock) = usual();
    let command =
        "exec perl -e '$| = 1; if (!fork) { exit 0 } 1 while wait() != -1; print \"ready\"'";
    let (at, _) = started(&terminals, command).await;
    let ended = pass(&clock, terminals.wait_for_exit(&at)).await.unwrap();
    assert_eq!(ended, json!({"exitCode": 0, "signal": null}));
}

#[tokio::test]
async fn a_command_that_was_allowed_before_a_stop_does_not_begin() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("ran");
    let (terminals, clock) = usual();
    let touch = |to: &Path| {
        object(json!({
            "sessionId": "one", "command": format!("touch '{}'", to.display()),
        }))
    };
    let allowed = terminals.epoch();
    terminals.stop();
    let late = terminals.create(&touch(&file), Vec::new(), allowed).await;
    assert!(late.unwrap_err().to_string().contains("does not allow"));
    let allowed = terminals.epoch();
    pass(&clock, terminals.dispose(false)).await;
    let late = terminals.create(&touch(&file), Vec::new(), allowed).await;
    late.unwrap_err();
    // One that is allowed after it does.
    let other = folder.path().join("other");
    let asked = touch(&other);
    let ran = terminals.create(&asked, Vec::new(), terminals.epoch());
    let id = ran.await.unwrap()["terminalId"].clone();
    let id = object(json!({"sessionId": "one", "terminalId": id}));
    pass(&clock, terminals.wait_for_exit(&id)).await.unwrap();
    assert!(other.exists());
    // And none once the session is over.
    pass(&clock, terminals.dispose(true)).await;
    let asked = touch(&file);
    let over = terminals.create(&asked, Vec::new(), terminals.epoch());
    over.await.unwrap_err();
    assert!(!file.exists());
}

#[tokio::test]
async fn a_tool_call_shows_what_its_terminal_wrote() {
    let (terminals, clock) = usual();
    let (id, _) = started(&terminals, "echo ready").await;
    pass(&clock, terminals.release(&id)).await.unwrap();
    let text = |text: &str| json!({"type": "content", "content": {"type": "text", "text": text}});
    let mut update = object(json!({
        "sessionId": "one",
        "update": {
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call",
            "content": [
                text("before"),
                {"type": "terminal", "terminalId": "t3-term-1"},
                {"type": "terminal", "terminalId": "t3-term-9"},
            ],
        },
    }));
    let mut others = update.clone();
    let lines = resolve_embedded(&mut update, &terminals);
    assert_eq!(lines, Some(vec!["echo ready".to_owned()]));
    assert_eq!(
        update["update"]["content"],
        json!([
            text("before"),
            text("ready\n"),
            text("[terminal t3-term-9]")
        ])
    );
    // It is not another session's to read.
    others["sessionId"] = json!("two");
    assert_eq!(resolve_embedded(&mut others, &terminals), Some(Vec::new()));
    assert_eq!(others["update"]["content"][1], text("[terminal t3-term-1]"));
}

/// What a command that ended well left running on purpose, in a session of its
/// own (a server, `tmux`, `gpg-agent`), is not the terminal's any more.
/// Upstream signals the process group only, and `release` leaves it alone:
/// `tests/oracle/terminals-detached.mjs` shows it.
#[tokio::test]
async fn a_server_that_detached_itself_outlives_the_release_of_its_terminal() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("pid");
    let command = format!(
        "{SETSID}setsid sh -c 'echo $$ > {0}; exec sleep 60' >/dev/null 2>&1 </dev/null & \
            while ! [ -s {0} ]; do sleep 0.05; done; echo ready",
        file.display()
    );
    let (terminals, clock) = usual();
    let (id, _) = started(&terminals, &command).await;
    let ended = pass(&clock, terminals.wait_for_exit(&id)).await.unwrap();
    assert_eq!(json!(ended)["exitCode"], 0);
    let pid = std::fs::read_to_string(&file).unwrap();
    let pid = pid.trim();
    assert!(alive(pid));
    pass(&clock, terminals.release(&id)).await.unwrap();
    let outlived = alive(pid);
    // The terminal is gone, so neither Stop nor the end of the session looks for
    // it, as upstream's `disposeAll` does not (the same oracle).
    terminals.stop();
    pass(&clock, terminals.dispose(true)).await;
    terminals.end_now();
    drop(terminals);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let stayed = alive(pid);
    if stayed {
        end_process(pid);
    }
    assert!(outlived, "the server was ended with the terminal");
    assert!(stayed, "the server was ended after the release");
}

/// What a command that ended left in its own group ends with the release, also
/// what does not listen to TERM and what has cleared its environment, and so
/// has no mark.
#[tokio::test]
async fn what_stayed_in_the_group_ends_with_the_release() {
    let left = "sleep 300 & echo $!; env -i /bin/sleep 300 & echo $!; \
        env -i /bin/sh -c 'trap \"\" TERM; echo $$; while :; do /bin/sleep 0.05; done' & \
        sleep 0.3; echo ready";
    let (terminals, clock) = usual();
    let (id, said) = started(&terminals, left).await;
    let pids: Vec<&str> = said.lines().filter(|line| *line != "ready").collect();
    assert_eq!(pids.len(), 3, "{said}");
    pass(&clock, terminals.wait_for_exit(&id)).await.unwrap();
    for pid in &pids {
        assert!(alive(pid), "{pid} is not there");
    }
    let before = clock.monotonic();
    pass_at(&clock, 50, terminals.release(&id)).await.unwrap();
    // The one that does not listen is given its five seconds.
    let waited = clock.monotonic() - before;
    for pid in &pids {
        until_gone(pid).await;
    }
    assert!(waited >= Duration::from_secs(5), "{waited:?}");
}

/// What a command left in its group may close properly before it is killed, and
/// is not waited for once it has.
#[tokio::test]
async fn what_closes_when_it_is_asked_to_has_the_time_for_it() {
    let folder = tempfile::tempdir().unwrap();
    for (how, tail) in [("kill", "; wait"), ("release", "; wait"), ("release", "")] {
        let closed = folder.path().join(format!("{how}{}", tail.len()));
        let server = format!(
            "(trap \"sleep 0.3; echo closed > '{0}'; exit\" TERM; echo ready; \
                while :; do sleep 0.05; done) &{1}",
            closed.display(),
            tail.trim_start_matches(';'),
        );
        let (terminals, clock) = usual();
        let (id, _) = started(&terminals, &server).await;
        if tail.is_empty() {
            pass(&clock, terminals.wait_for_exit(&id)).await.unwrap();
        }
        let before = clock.monotonic();
        let ended = async {
            match how {
                "kill" => drop(terminals.kill(&id).await.unwrap()),
                _ => drop(terminals.release(&id).await.unwrap()),
            }
        };
        pass(&clock, ended).await;
        let waited = clock.monotonic() - before;
        let said = std::fs::read_to_string(&closed).unwrap_or_default();
        assert_eq!(said, "closed\n", "{how}{tail}");
        assert!(waited < Duration::from_secs(5), "{how}{tail}: {waited:?}");
    }
}
