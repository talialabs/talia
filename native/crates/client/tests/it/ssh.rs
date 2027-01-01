//! A machine over SSH. No test makes a real connection to any machine and none reads the
//! person's `~/.ssh`: the hosts come from temporary folders, `ssh` is `fake_ssh.py`, and the one
//! test of the real program talks to an `sshd` of its own on `127.0.0.1` with keys made for it.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use talia_native_client::pairing::Pairing;
use talia_native_client::ssh::{
    From, Kind, Link, Opening, Options, Revived, Saved, SshError, Step, Target, discover, over_ssh,
};
use talia_native_client::{Store, http};
use talia_native_testing::{PATIENCE, server_program};

fn expected() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/ssh.json")).expect("the answers")
}

#[test]
fn the_hosts_are_those_upstream_finds() {
    for case in expected()["hosts"].as_array().expect("cases") {
        let home = tempfile::tempdir().expect("a folder");
        for (name, text) in case["files"].as_object().expect("files") {
            let path = home.path().join(".ssh").join(name);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
            std::fs::write(path, text.as_str().expect("text")).expect("a file");
        }
        let found: Vec<Value> = discover(home.path())
            .into_iter()
            .map(|host| {
                json!({
                    "alias": host.alias,
                    "hostname": host.hostname,
                    "username": null,
                    "port": host.port,
                    "source": match host.from {
                        From::Config => "ssh-config",
                        From::Known => "known-hosts",
                    },
                })
            })
            .collect();
        assert_eq!(Value::from(found), case["found"], "{}", case["files"]);
    }
}

#[test]
fn what_is_typed_is_read_as_upstream_reads_it() {
    for case in expected()["typed"].as_array().expect("cases") {
        let text = |name: &str| case[name].as_str().expect("text");
        let read = Target::typed(text("host"), text("username"), text("port"));
        match read {
            Ok(target) => assert_eq!(
                json!({
                    "alias": target.alias,
                    "hostname": target.hostname,
                    "username": target.username,
                    "port": target.port,
                }),
                case["target"],
                "{case}"
            ),
            Err(error) => assert_eq!(error.to_string(), case["error"], "{case}"),
        }
    }
}

#[test]
fn a_name_that_reads_as_an_option_is_refused() {
    for (host, user) in [
        ("-oProxyCommand=true", ""),
        ("host", "-l"),
        ("a host", ""),
        ("host", "a\nb"),
        ("ssh://%2Doption@host", ""),
    ] {
        let read = Target::typed(host, user, "");
        assert!(
            matches!(read, Err(SshError::Name(_))),
            "{host} {user}: {read:?}"
        );
    }
}

#[test]
fn a_machine_is_saved_under_no_address_and_without_a_secret() {
    let target = Target::typed("me@devbox", "", "2222").expect("a target");
    let origin = target.saved_origin();
    assert!(over_ssh(&origin), "{origin}");
    assert!(!over_ssh("http://127.0.0.1:4773"));

    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().join("store"));
    let name = Saved::launcher(&store).expect("a name");
    assert_eq!(name.len(), 32);
    Saved::change(&store, |saved| {
        saved
            .machines
            .insert("environment".to_owned(), target.clone());
    })
    .expect("kept");
    assert_eq!(Saved::launcher(&store).expect("a name"), name);
    assert_eq!(Saved::read(&store).machines["environment"], target);
    let file = folder.path().join("store/ssh.json");
    let mode = std::fs::metadata(file)
        .expect("the file")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

/// The scripted `ssh`, and the folder that is the other machine.
pub(crate) struct Scripted {
    folder: tempfile::TempDir,
}

impl Scripted {
    pub(crate) fn new(scenario: Value) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let home = folder.path().join("there");
        std::fs::create_dir_all(home.join(".local/share/talia-app")).expect("a folder");
        std::fs::create_dir_all(folder.path().join("temp")).expect("a folder");
        let ssh = folder.path().join("ssh");
        std::fs::write(&ssh, include_str!("fake_ssh.py")).expect("the script");
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).expect("a program");
        let mut scenario = scenario;
        scenario["home"] = json!(home);
        std::fs::write(folder.path().join("scenario.json"), scenario.to_string())
            .expect("the scenario");
        Self { folder }
    }

    pub(crate) fn there(&self) -> PathBuf {
        self.folder.path().join("there")
    }

    fn installed(self) -> Self {
        let link = self.there().join(".local/share/talia-app/talia");
        std::os::unix::fs::symlink(server_program(), link).expect("a link");
        self
    }

    pub(crate) fn options(&self) -> Options {
        Options {
            ssh: self.folder.path().join("ssh"),
            config: None,
            temp: self.folder.path().join("temp"),
            patience: PATIENCE,
        }
    }

    /// Each time `ssh` was run, with its arguments.
    pub(crate) fn runs(&self) -> Vec<Vec<String>> {
        self.calls()
            .lines()
            .map(|line| serde_json::from_str(line).expect("arguments"))
            .collect()
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.folder.path().join("calls")).unwrap_or_default()
    }

    /// The connection's folder, as the script that was asked a question had it.
    fn asked(&self) -> PathBuf {
        std::fs::read_to_string(self.folder.path().join("asked"))
            .expect("a question was asked")
            .into()
    }
}

/// No server of a test outlives it.
impl Drop for Scripted {
    fn drop(&mut self) {
        stop_recorded(&self.there());
    }
}

fn stop_recorded(home: &Path) {
    let base = home.join(".talia");
    if let Some(record) = talia_native_client::first_run::record(&base) {
        let _ = std::process::Command::new("kill")
            .arg(record.pid.to_string())
            .status();
    }
}

/// Goes on until it is connected or not, answering each question with what `answer` says.
pub(crate) fn connect(
    options: &Options,
    target: &Target,
    mut answer: impl FnMut(Kind, &str) -> String,
) -> Result<Link, SshError> {
    let mut opening = Opening::start(options, target)?;
    let started = Instant::now();
    let mut heard = Vec::new();
    loop {
        assert!(
            started.elapsed() < PATIENCE,
            "no end of connecting: {heard:?}"
        );
        match opening.step() {
            Step::Waiting => std::thread::sleep(Duration::from_millis(5)),
            Step::Asks(question) => {
                heard.push(question.words.clone());
                let said = answer(question.kind, &question.words);
                opening.answer(question.id, &said)?;
            }
            Step::Ready(link) => return Ok(link),
            Step::Failed(error) => return Err(error),
        }
    }
}

const HOST_KEY: &str = "The authenticity of host 'devbox' can't be established.\n\
    ED25519 key fingerprint is SHA256:abc.\n\
    Are you sure you want to continue connecting (yes/no/[fingerprint])?";
const PASSWORD: &str = "me@devbox's password: ";
const SECRET: &str = "it's \"$HOME\" `true` \\ secret";

fn folder_is_empty(folder: &Path) -> bool {
    std::fs::read_dir(folder)
        .expect("a folder")
        .next()
        .is_none()
}

/// The server there listens to its own machine only and has the person's own umask, which its
/// agents inherit; this app's folder and log there are private.
fn as_it_should_run(home: &Path, launcher: &str) {
    let own = home.join(".talia/ssh-launch").join(launcher);
    let mode = |path: PathBuf| {
        let data = std::fs::metadata(path).expect("it");
        data.permissions().mode() & 0o777
    };
    assert_eq!(mode(own.clone()), 0o700);
    assert_eq!(mode(own.join("server.log")), 0o600);
    if cfg!(target_os = "linux") {
        let record = talia_native_client::first_run::record(&home.join(".talia"));
        let pid = record.expect("a server").pid;
        let umask = |of: &str| {
            let status = std::fs::read_to_string(format!("/proc/{of}/status")).expect("status");
            let mut lines = status.lines();
            lines
                .find(|line| line.starts_with("Umask:"))
                .map(str::to_owned)
        };
        assert_eq!(umask(&pid.to_string()), umask("self"));
        let command = std::fs::read(format!("/proc/{pid}/cmdline")).expect("its command");
        let command = String::from_utf8_lossy(&command).replace('\0', " ");
        assert!(command.contains("--host 127.0.0.1"), "{command}");
    }
}

/// What keeps the sign-in from being used for more than it is for.
#[test]
fn ssh_is_told_to_do_nothing_but_what_is_asked_of_it() {
    let scripted = Scripted::new(json!({})).installed();
    let target = Target::typed("devbox", "", "").expect("a target");
    let link = connect(&scripted.options(), &target, |_, _| String::new()).expect("connected");
    let port = link.server("ab", false).expect("a server");
    let door = link.door(port).expect("a door");
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    runtime
        .block_on(http::environment(&door.origin()))
        .expect("through the door");
    let option = |run: &[String], value: &str| {
        run.windows(2)
            .any(|pair| pair[0] == "-o" && pair[1] == value)
    };
    let runs = scripted.runs();
    for run in &runs {
        let dashes = run.iter().position(|arg| arg == "--").expect("--");
        assert_eq!(run[dashes + 1], "devbox", "{run:?}");
        if run.iter().any(|arg| arg == "-M") {
            for value in [
                "StrictHostKeyChecking=ask",
                "ClearAllForwardings=yes",
                "PermitLocalCommand=no",
            ] {
                assert!(option(run, value), "{value}: {run:?}");
            }
        } else if !run.iter().any(|arg| arg == "-G") {
            assert!(option(run, "ProxyCommand=false"), "{run:?}");
        }
    }
    assert!(runs.len() >= 3);
    drop(door);
    link.stop_server("ab").expect("stopped");

    let strict = Scripted::new(json!({ "strict": "true" }));
    drop(connect(&strict.options(), &target, |_, _| String::new()).expect("connected"));
    let master = strict.runs();
    let master = master.iter().find(|run| run.iter().any(|arg| arg == "-M"));
    assert!(option(
        master.expect("a master"),
        "StrictHostKeyChecking=yes"
    ));
}

/// `ssh` counts a question for a machine on the way as time in which the connection is not there.
#[test]
fn a_question_for_a_machine_on_the_way_has_longer_than_a_connection() {
    let target = Target::typed("devbox", "", "").expect("a target");
    for (settings, limit) in [
        (json!({}), "ConnectTimeout=10"),
        (json!({ "proxycommand": "none" }), "ConnectTimeout=10"),
        (json!({ "proxyjump": "gate" }), "ConnectTimeout=20"),
        (
            json!({ "proxycommand": "gate -W %h:%p" }),
            "ConnectTimeout=20",
        ),
    ] {
        let scripted = Scripted::new(json!({ "settings": settings }));
        drop(connect(&scripted.options(), &target, |_, _| String::new()).expect("connected"));
        let runs = scripted.runs();
        let master = runs.iter().find(|run| run.iter().any(|arg| arg == "-M"));
        let master = master.expect("a master");
        assert!(master.iter().any(|arg| arg == limit), "{master:?}");
    }
}

/// Runs the question's script with a moment of time after it has killed its guard. There bash sees
/// by itself that the guard has ended, before the script waits for it: else only on a busy machine.
const KILLED_IS_SEEN: &str = r#"
[ "$(grep -c '^ *kill -9 ' "$0")" = 1 ] || echo "no place for the moment" >&2
eval "$(awk '{ print } /^ *kill -9 / { print "sleep 0.1" }' "$0")"
"#;

/// A Mac's `sh` is bash, which tells of a program that was killed as soon as it sees it.
#[test]
fn the_question_s_script_adds_no_words_to_those_of_ssh() {
    for shell in [json!(["bash"]), json!(["bash", "-c", KILLED_IS_SEEN])] {
        let scripted = Scripted::new(json!({ "asks": [[PASSWORD, "right"]], "shell": shell }));
        let target = Target::typed("devbox", "", "").expect("a target");
        let wrong = connect(&scripted.options(), &target, |_, _| "wrong".to_owned());
        let Err(SshError::SignIn(said)) = wrong else {
            panic!("not refused");
        };
        assert_eq!(said, "devbox: Permission denied (publickey,password).");
    }
}

/// Ended from outside, as `ssh` ends what it asked: the script takes its pipe with it.
#[test]
fn a_question_s_script_that_is_ended_leaves_nothing() {
    let scripted = Scripted::new(json!({ "asks": [[PASSWORD, "right"]] }));
    let target = Target::typed("devbox", "", "").expect("a target");
    let mut opening = Opening::start(&scripted.options(), &target).expect("started");
    let started = Instant::now();
    let script = loop {
        assert!(started.elapsed() < PATIENCE, "no question");
        if let Step::Asks(question) = opening.step() {
            break question.id;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let pipe = scripted.asked().join(format!("q.{script}"));
    let asking = || pipe.exists();
    assert!(asking());
    let ended = std::process::Command::new("kill")
        .arg(script.to_string())
        .status()
        .expect("kill");
    assert!(ended.success());
    while asking() {
        assert!(started.elapsed() < PATIENCE, "the question stayed");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// ssh asks for the touch of a security key by the script, ends it by a signal, waits for it and
/// goes on. Often, as a signal that comes just before the script waits is the one that got lost.
#[test]
fn a_touch_of_a_key_ends_its_question_at_once_and_without_a_word() {
    let target = Target::typed("devbox", "", "").expect("a target");
    for shell in ["sh", "bash"] {
        let scripted = Scripted::new(json!({
            "touches": 150, "says": "Permission denied (publickey).\n", "shell": [shell],
        }));
        let mut opening = Opening::start(&scripted.options(), &target).expect("started");
        let mut notices = 0;
        let said = loop {
            match opening.step() {
                Step::Asks(question) => {
                    assert_eq!(question.kind, Kind::Notice);
                    notices += 1;
                }
                Step::Failed(error) => break error.to_string(),
                Step::Ready(_) => panic!("connected"),
                Step::Waiting => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        assert_eq!(said, "Permission denied (publickey).", "{shell}");
        assert!(notices > 0, "{shell}");
    }
}

/// The question's number is its script's, which must end when nobody waits for its answer.
#[test]
fn a_question_nobody_answers_ends_with_its_script() {
    let scripted = Scripted::new(json!({ "asks": [[PASSWORD, "right"]] }));
    let target = Target::typed("devbox", "", "").expect("a target");
    for given_up in [true, false] {
        let options = Options {
            patience: if given_up {
                PATIENCE
            } else {
                Duration::from_millis(500)
            },
            ..scripted.options()
        };
        let mut opening = Opening::start(&options, &target).expect("started");
        let started = Instant::now();
        let script = loop {
            assert!(started.elapsed() < PATIENCE, "no question");
            if let Step::Asks(question) = opening.step() {
                break question.id;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        if !given_up {
            loop {
                assert!(started.elapsed() < PATIENCE, "waited for ever");
                if let Step::Failed(error) = opening.step() {
                    assert!(error.to_string().contains("too long"), "{error}");
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        drop(opening);
        let running = || {
            std::process::Command::new("kill")
                .args(["-0", &script.to_string()])
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        };
        while running() {
            assert!(started.elapsed() < PATIENCE, "the script stayed");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn signed_in_the_server_there_is_started_paired_with_and_stopped() {
    let scripted = Scripted::new(json!({ "asks": [
        [HOST_KEY, "yes"],
        [PASSWORD, SECRET],
        ["(me@devbox) Verification code: ", "123456"],
    ]}))
    .installed();
    let target = Target::typed("me@devbox", "", "").expect("a target");
    let mut asked = Vec::new();
    let link = connect(&scripted.options(), &target, |kind, words| {
        asked.push(kind);
        match kind {
            Kind::HostKey => {
                assert!(words.contains("SHA256:abc"), "{words}");
                "yes".to_owned()
            }
            Kind::Password => SECRET.to_owned(),
            _ => "123456".to_owned(),
        }
    })
    .expect("connected");
    assert_eq!(asked, [Kind::HostKey, Kind::Password, Kind::Code]);
    assert!(link.alive());

    let launcher = "0123456789abcdef";
    let port = link.server(launcher, false).expect("a server");
    as_it_should_run(&scripted.there(), launcher);
    let door = link.door(port).expect("a door");
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let environment = runtime
        .block_on(http::environment(&door.origin()))
        .expect("the server, through the door");
    let code = link.code(launcher).expect("a code");
    let session = http::pair_blocking(&Pairing {
        origin: door.origin(),
        code,
    })
    .expect("paired through the door");
    assert_eq!(session.environment_id, environment.environment_id);
    // Not bound to this device's key.
    assert!(!talia_native_testing::token_of(&session).starts_with("DPoP"));
    // The one that runs is used again.
    assert_eq!(link.server(launcher, false).expect("the same"), port);

    // Another app's name stops nothing.
    link.stop_server("ffff").expect("asked");
    runtime
        .block_on(http::environment(&door.origin()))
        .expect("still there");
    link.stop_server(launcher).expect("stopped");
    let base = scripted.there().join(".talia");
    let started = Instant::now();
    while talia_native_client::first_run::record(&base).is_some() {
        assert!(started.elapsed() < PATIENCE, "the server did not end");
        std::thread::sleep(Duration::from_millis(20));
    }

    // Nothing that was answered went onto a command line or stays in a file.
    assert!(!scripted.calls().contains("secret"), "{}", scripted.calls());
    let address = door.origin().replace("http://", "");
    drop(door);
    // A program that another test starts at this moment holds the listener too until it runs.
    let started = Instant::now();
    while std::net::TcpStream::connect(&address).is_ok() {
        assert!(started.elapsed() < PATIENCE, "the door is not shut");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(link);
    assert!(folder_is_empty(&scripted.folder.path().join("temp")));
    assert!(!scripted.asked().exists(), "the connection's folder stayed");
}

#[test]
fn a_wrong_password_a_key_that_changed_and_a_machine_without_talia_are_said() {
    let target = Target::typed("devbox", "", "").expect("a target");
    let scripted = Scripted::new(json!({ "asks": [[PASSWORD, "right"]] }));
    let wrong = connect(&scripted.options(), &target, |_, _| "wrong".to_owned());
    let Err(SshError::SignIn(said)) = wrong else {
        panic!("not refused");
    };
    assert!(said.contains("Permission denied"), "{said}");

    let changed = Scripted::new(json!({ "says":
        "@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @\nHost key verification failed.\n" }));
    let Err(SshError::HostKey(said)) = connect(&changed.options(), &target, |_, _| String::new())
    else {
        panic!("connected");
    };
    assert!(
        said.starts_with("The host key for devbox has changed"),
        "{said}"
    );

    let bare = Scripted::new(json!({}));
    let link = connect(&bare.options(), &target, |_, _| String::new()).expect("connected");
    assert_eq!(
        link.server("ab", false),
        Err(SshError::NoProgram("devbox".to_owned()))
    );
}

/// The number of the server there. None once it has taken its record away.
fn recorded(scripted: &Scripted) -> Option<u32> {
    talia_native_client::first_run::record(&scripted.there().join(".talia")).map(|it| it.pid)
}

fn ends(pid: u32, how: &str) {
    let pid = pid.to_string();
    let done = std::process::Command::new("kill")
        .args([how, &pid])
        .status();
    assert!(done.expect("kill").success());
    // Nobody may have asked for its end yet, and then it is still in the list.
    let started = Instant::now();
    loop {
        let ps = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid])
            .output()
            .expect("ps");
        let state = String::from_utf8_lossy(&ps.stdout).trim().to_owned();
        if state.is_empty() || state.starts_with('Z') {
            return;
        }
        assert!(started.elapsed() < PATIENCE, "the server did not end");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The server's process number there becomes another one.
fn renumber(scripted: &Scripted, launcher: &str, from: u32, to: u32) {
    let base = scripted.there().join(".talia");
    let file = base.join("userdata/server-runtime.json");
    let record = std::fs::read_to_string(&file).expect("the record");
    let new = record.replace(&format!("\"pid\":{from}"), &format!("\"pid\":{to}"));
    assert_ne!(record, new);
    std::fs::write(file, new).expect("the record");
    let own = base.join("ssh-launch").join(launcher).join("server.pid");
    std::fs::write(own, format!("{to}\n")).expect("its number");
}

#[test]
fn only_a_server_that_surely_crashed_is_started_again() {
    let scripted = Scripted::new(json!({})).installed();
    let target = Target::typed("devbox", "", "").expect("a target");
    let link = connect(&scripted.options(), &target, |_, _| String::new()).expect("connected");
    let port = link.server("ab", false).expect("a server");
    assert_eq!(link.revive("ab"), Ok(Revived::Runs(port)));

    let first = recorded(&scripted).expect("a server");
    ends(first, "-9");
    assert_eq!(
        recorded(&scripted),
        Some(first),
        "a crash leaves the record"
    );
    // To another app it is not its own.
    assert_eq!(link.revive("cd"), Ok(Revived::NotOwn));
    assert_eq!(recorded(&scripted), Some(first), "it was started");
    let Ok(Revived::Started { port, .. }) = link.revive("ab") else {
        panic!("not started");
    };
    let second = recorded(&scripted).expect("a server");
    assert_ne!(first, second);
    assert!(link.owns());
    // The other one follows.
    assert_eq!(link.revive("cd"), Ok(Revived::Runs(port)));

    // Its number is another program's: this test's.
    ends(second, "-9");
    renumber(&scripted, "ab", second, std::process::id());
    assert!(matches!(link.revive("ab"), Ok(Revived::Started { .. })));

    // Killed while it stopped.
    let third = recorded(&scripted).expect("a server");
    ends(third, "-9");
    let log = scripted.there().join(".talia/ssh-launch/ab/server.log");
    let was = std::fs::read_to_string(&log).expect("the log");
    assert!(was.contains("listening on "), "{was}");
    assert!(was.contains("ready on "), "{was}");
    std::fs::write(&log, format!("{was}INFO talia_server::run: stopping\n")).expect("the log");
    assert_eq!(link.revive("ab"), Ok(Revived::Stopped));
    std::fs::write(&log, &was).expect("the log");

    // A start that failed before it was ready says so too, and nobody stopped anything.
    let failed = "INFO talia_server::run: listening on http://127.0.0.1:1\n\
                  INFO talia_server::run: stopping\nINFO talia_server::run: stopped\n\
                  2026-12-31T08:00:00Z ERROR talia: Could not start\n";
    std::fs::write(&log, format!("{was}{failed}")).expect("the log");
    assert!(matches!(link.revive("ab"), Ok(Revived::Started { .. })));

    // Nor was it stopped where it said so of an agent while it was well.
    ends(recorded(&scripted).expect("a server"), "-9");
    let agents = "WARN talia_acp::session::turns: an ACP agent did not close its session on Stop; it is stopped\n\
                  WARN talia_acp::session::turns: an ACP agent is stopping\n";
    std::fs::write(&log, format!("{was}{agents}")).expect("the log");
    assert!(matches!(link.revive("ab"), Ok(Revived::Started { .. })));

    // It was ready only after this app had stopped waiting for it, and is this app's all the same.
    let own = scripted.there().join(".talia/ssh-launch/ab");
    std::fs::rename(own.join("server.pid"), own.join("starting.pid")).expect("its number");
    ends(recorded(&scripted).expect("a server"), "-9");
    assert!(matches!(link.revive("ab"), Ok(Revived::Started { .. })));
    assert!(!own.join("starting.pid").exists());
    ends(recorded(&scripted).expect("a server"), "-9");

    // An update is under way.
    let base = scripted.there().join(".talia");
    let updates = Updates::begin();
    std::fs::write(
        base.join("ssh-launch/ab/update.pid"),
        updates.0.id().to_string(),
    )
    .expect("its number");
    assert_eq!(
        link.revive("ab"),
        Err(SshError::Updating("devbox".to_owned()))
    );
    drop(updates);
    assert!(matches!(link.revive("ab"), Ok(Revived::Started { .. })));

    // Stopped as one stops it.
    ends(recorded(&scripted).expect("a server"), "-TERM");
    assert_eq!(recorded(&scripted), None, "a stop takes the record away");
    assert_eq!(link.revive("ab"), Ok(Revived::Stopped));
    assert_eq!(recorded(&scripted), None, "it was started");
}

/// Stands in for a server that is never ready. It says what the real one says when it is stopped, or,
/// once the file `fails` is there, when its start fails.
const NEVER_READY: &str = r#"#!/bin/sh
says() { echo "2026-12-31T08:00:00.000000Z $1" >&2; }
ends() { says " INFO talia_server::run: stopping"; says " INFO talia_server::run: stopped"; }
trap 'ends; exit 0' TERM
says " INFO talia_server::run: listening on http://127.0.0.1:1"
if [ -e "$HOME/fails" ]; then
  ends
  says "ERROR talia: No space left on device"
  exit 1
fi
echo $$ >"$HOME/begun.part" && mv "$HOME/begun.part" "$HOME/begun"
left=300
while [ $left -gt 0 ]; do sleep 0.1; left=$((left - 1)); done
"#;

impl Scripted {
    /// The program there is [`NEVER_READY`], and a server that this app had started has crashed.
    fn never_ready(self) -> Self {
        let there = self.there();
        let program = there.join(".local/share/talia-app/talia");
        std::fs::write(&program, NEVER_READY).expect("the program");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("a program");
        let mut gone = std::process::Command::new("true").spawn().expect("true");
        gone.wait().expect("its end");
        let own = there.join(".talia/ssh-launch/ab");
        std::fs::create_dir_all(&own).expect("a folder");
        std::fs::create_dir_all(there.join(".talia/userdata")).expect("a folder");
        let record = json!({"pid": gone.id(), "port": 1}).to_string();
        std::fs::write(there.join(".talia/userdata/server-runtime.json"), record)
            .expect("the record");
        std::fs::write(own.join("server.pid"), gone.id().to_string()).expect("its number");
        let log = "INFO talia_server::run: listening on http://127.0.0.1:1\n\
                   INFO talia_server::run: ready on http://127.0.0.1:1\n";
        std::fs::write(own.join("server.log"), log).expect("the log");
        self
    }
}

/// Somebody stops the server that was started after a crash, once, before it is ready.
#[test]
fn a_start_that_somebody_stops_is_told_from_one_that_fails() {
    let scripted = Scripted::new(json!({})).never_ready();
    let there = scripted.there();
    let target = Target::typed("devbox", "", "").expect("a target");
    let link = connect(&scripted.options(), &target, |_, _| String::new()).expect("connected");
    let begun = there.join("begun");
    std::thread::scope(|scope| {
        let revives = scope.spawn(|| link.revive("ab"));
        let started = Instant::now();
        while !begun.exists() {
            assert!(started.elapsed() < PATIENCE, "no start");
            std::thread::sleep(Duration::from_millis(20));
        }
        let pid = std::fs::read_to_string(&begun).expect("its number");
        ends(pid.trim().parse().expect("a number"), "-TERM");
        assert_eq!(revives.join().expect("an answer"), Ok(Revived::Stopped));
    });
    std::fs::remove_file(&begun).expect("its number");
    assert_eq!(link.revive("ab"), Ok(Revived::Stopped));
    assert!(!begun.exists(), "it was started");

    // One that fails by itself is started again and again.
    std::fs::write(there.join("fails"), "").expect("a file");
    assert!(matches!(link.server("ab", false), Err(SshError::Failed(_))));
    for _ in 0..2 {
        let failed = link.revive("ab");
        let Err(SshError::Failed(words)) = failed else {
            panic!("{failed:?}");
        };
        assert!(words.contains("No space left"), "{words}");
    }
}

/// After a restart of the machine the number of a start can be any program's.
#[test]
fn another_program_with_the_number_of_a_start_is_not_waited_for_nor_stopped() {
    let scripted = Scripted::new(json!({})).never_ready();
    let there = scripted.there();
    std::fs::write(there.join("fails"), "").expect("a file");
    let mut other = std::process::Command::new("sleep")
        .arg("300")
        .spawn()
        .expect("a program");
    let names = || {
        let starting = there.join(".talia/ssh-launch/ab/starting.pid");
        std::fs::write(starting, format!("{}\n", other.id())).expect("its number");
    };
    let target = Target::typed("devbox", "", "").expect("a target");
    let link = connect(&scripted.options(), &target, |_, _| String::new()).expect("connected");
    names();
    // A new one was begun, and nobody waited for a minute.
    let since = Instant::now();
    let failed = link.revive("ab");
    let is_new = matches!(&failed, Err(SshError::Failed(words)) if words.contains("No space left"));
    let took = since.elapsed();
    names();
    let stopped = link.stop_server("ab");
    let runs = matches!(other.try_wait(), Ok(None));
    let _ = other.kill();
    let _ = other.wait();
    assert!(is_new, "{failed:?}");
    assert!(took < Duration::from_secs(40), "{took:?}");
    assert_eq!(stopped, Ok(()));
    assert!(runs, "it was stopped");
}

/// Also when each comes over a connection of its own.
#[test]
fn a_start_that_runs_is_joined_and_no_second_one_is_begun() {
    let scripted = Scripted::new(json!({}));
    let there = scripted.there();
    let program = there.join(".local/share/talia-app/talia");
    let script = format!(
        "#!/bin/sh\ncd '{}' || exit 1\necho $$ >>starts\nleft=200\n\
         while [ ! -e goes ] && [ $left -gt 0 ]; do sleep 0.1; left=$((left - 1)); done\n\
         [ -e goes ] && exec '{}' \"$@\"\n",
        there.display(),
        server_program().display(),
    );
    std::fs::write(&program, script).expect("the program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("a program");
    let target = Target::typed("devbox", "", "").expect("a target");
    let connects = || connect(&scripted.options(), &target, |_, _| String::new());
    let links = [
        connects().expect("connected"),
        connects().expect("connected"),
    ];
    let [one, other] = &links;
    std::thread::scope(|scope| {
        let first = scope.spawn(|| one.server("ab", false));
        let started = Instant::now();
        while !there.join(".talia/ssh-launch/ab/starting.pid").exists()
            || !there.join("starts").exists()
        {
            assert!(started.elapsed() < PATIENCE, "no start");
            std::thread::sleep(Duration::from_millis(20));
        }
        let second = scope.spawn(|| other.revive("ab"));
        // Time for a second start, if there were one.
        std::thread::sleep(Duration::from_secs(1));
        std::fs::write(there.join("goes"), "").expect("a file");
        let port = first.join().expect("an answer").expect("a server");
        let revived = second.join().expect("an answer").expect("a server");
        let same = match revived {
            Revived::Started { port, .. } | Revived::Runs(port) => port,
            other => panic!("{other:?}"),
        };
        assert_eq!(same, port);
    });
    let starts = std::fs::read_to_string(there.join("starts")).expect("the starts");
    assert_eq!(starts.lines().count(), 1, "{starts}");
    assert!(one.owns());
}

/// A program that is called as the one that updates a server.
struct Updates(std::process::Child);

impl Updates {
    fn begin() -> Self {
        let mut sh = std::process::Command::new("sh");
        let sh = sh.args(["-c", "read end; :", "talia update 1"]);
        let child = sh.stdin(std::process::Stdio::piped()).spawn();
        Self(child.expect("a program"))
    }
}

impl Drop for Updates {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Nobody was there to answer, and nobody is asked again; a machine that says nothing is.
#[test]
fn a_question_that_nobody_answers_is_told_from_a_machine_that_does_not() {
    let scripted = Scripted::new(json!({ "asks": [[PASSWORD, "right"]] }));
    let target = Target::typed("devbox", "", "").expect("a target");
    let options = Options {
        patience: Duration::from_millis(400),
        ..scripted.options()
    };
    let mut opening = Opening::start(&options, &target).expect("started");
    let started = Instant::now();
    let mut asked = false;
    let error = loop {
        assert!(started.elapsed() < PATIENCE, "no end");
        match opening.step() {
            Step::Failed(error) => break error,
            Step::Asks(_) => asked = true,
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    // A slow computer may not come to the question in that time.
    match asked {
        true => assert!(matches!(error, SshError::Unanswered(_)), "{error:?}"),
        false => assert!(matches!(error, SshError::Away(_)), "{error:?}"),
    }

    let gone =
        Scripted::new(json!({ "says": "ssh: connect to host devbox port 22: No route to host\n" }));
    let error = connect(&gone.options(), &target, |_, _| String::new());
    assert!(matches!(error, Err(SshError::Away(_))));
}

/// The real program on this computer, against a port where nobody listens and a name of nobody.
#[test]
fn the_real_ssh_says_that_nobody_is_there() {
    let folder = tempfile::tempdir().expect("a folder");
    let config = folder.path().join("config");
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a port");
    let port = listener.local_addr().expect("its number").port();
    drop(listener);
    let hosts = format!(
        "Host shut\n  HostName 127.0.0.1\n  Port {port}\nHost nobody\n  HostName nobody.invalid\n"
    );
    std::fs::write(&config, hosts).expect("the settings");
    let options = Options {
        config: Some(config),
        temp: folder.path().to_owned(),
        ..Options::default()
    };
    if std::process::Command::new(&options.ssh)
        .arg("-V")
        .output()
        .is_err()
    {
        return;
    }
    for host in ["shut", "nobody"] {
        let target = Target::typed(host, "", "").expect("a target");
        match connect(&options, &target, |_, _| String::new()) {
            Err(SshError::Away(_)) => {}
            Err(other) => panic!("{host}: {other:?}"),
            Ok(_) => panic!("{host}: connected"),
        }
    }
}

#[test]
fn given_up_at_a_question_nothing_is_left() {
    let scripted = Scripted::new(json!({ "asks": [[PASSWORD, "right"]] }));
    let target = Target::typed("devbox", "", "").expect("a target");
    let mut opening = Opening::start(&scripted.options(), &target).expect("started");
    let started = Instant::now();
    loop {
        assert!(started.elapsed() < PATIENCE, "no question");
        if let Step::Asks(question) = opening.step() {
            assert_eq!(question.kind, Kind::Password);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let folder = scripted.asked();
    assert!(folder.exists());
    drop(opening);
    assert!(folder_is_empty(&scripted.folder.path().join("temp")));
    assert!(!folder.exists(), "the connection's folder stayed");
}

/// An `sshd` of this test's own, for the real `ssh`. It listens on `127.0.0.1` only.
pub(crate) struct Sshd {
    folder: tempfile::TempDir,
    server: std::process::Child,
    port: u16,
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
        stop_recorded(&self.folder.path().join("there"));
    }
}

pub(crate) const PHRASE: &str = "a phrase of the test";

impl Sshd {
    /// None where there is no `sshd`.
    pub(crate) fn start() -> Option<Self> {
        let program = Path::new("/usr/sbin/sshd");
        if !program.exists() {
            eprintln!("no sshd here: the real ssh is not tried");
            return None;
        }
        let folder = tempfile::tempdir().expect("a folder");
        let at = |name: &str| folder.path().join(name);
        std::fs::create_dir_all(at("there/.local/share/talia-app")).expect("a folder");
        std::fs::create_dir_all(at("temp")).expect("a folder");
        std::os::unix::fs::symlink(server_program(), at("there/.local/share/talia-app/talia"))
            .expect("a link");
        for (name, phrase) in [("host", ""), ("user", PHRASE)] {
            let made = std::process::Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", phrase, "-f"])
                .arg(at(name))
                .status()
                .expect("ssh-keygen");
            assert!(made.success());
        }
        // What would be run there is run with a home of the test's.
        let shell = at("forced");
        let there = at("there");
        std::fs::write(
            &shell,
            format!(
                "#!/bin/sh\ncd '{0}' && HOME='{0}' SHELL=/bin/sh PATH=/usr/bin:/bin TALIA_AGENT_SCOPES= \
                 exec /bin/sh -c \"$SSH_ORIGINAL_COMMAND\"\n",
                there.display()
            ),
        )
        .expect("a script");
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700))
            .expect("a program");
        let free = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = free.local_addr().expect("a port").port();
        drop(free);
        let user_key = std::fs::read(at("user.pub")).expect("the key");
        std::fs::write(at("authorized"), user_key).expect("the keys");
        let settings = format!(
            "ListenAddress 127.0.0.1\nPort {port}\nHostKey {host}\nPidFile {pid}\n\
             AuthorizedKeysFile {keys}\nStrictModes no\nUsePAM no\nPasswordAuthentication no\n\
             KbdInteractiveAuthentication no\nForceCommand {forced}\n",
            host = at("host").display(),
            pid = at("pid").display(),
            keys = at("authorized").display(),
            forced = shell.display(),
        );
        std::fs::write(at("sshd_config"), settings).expect("the settings");
        let settings = format!(
            "Host testbox\n HostName 127.0.0.1\n Port {port}\n IdentityFile {key}\n \
             IdentitiesOnly yes\n IdentityAgent none\n UserKnownHostsFile {known}\n \
             GlobalKnownHostsFile /dev/null\n",
            key = at("user").display(),
            known = at("known_hosts").display(),
        );
        std::fs::write(at("ssh_config"), settings).expect("the settings");
        let server = std::process::Command::new(program)
            .args(["-D", "-e", "-f"])
            .arg(at("sshd_config"))
            .stderr(std::fs::File::create(at("sshd.log")).expect("a log"))
            .spawn()
            .expect("sshd");
        let sshd = Self {
            folder,
            server,
            port,
        };
        let started = Instant::now();
        while std::net::TcpStream::connect(("127.0.0.1", sshd.port)).is_err() {
            assert!(started.elapsed() < PATIENCE, "sshd does not listen");
            std::thread::sleep(Duration::from_millis(20));
        }
        Some(sshd)
    }

    pub(crate) fn there(&self) -> PathBuf {
        self.folder.path().join("there")
    }

    pub(crate) fn options(&self) -> Options {
        Options {
            config: Some(self.folder.path().join("ssh_config")),
            temp: self.folder.path().join("temp"),
            ..Options::default()
        }
    }
}

#[test]
fn the_real_ssh_asks_about_the_key_and_the_phrase_and_leads_to_the_server() {
    let Some(sshd) = Sshd::start() else {
        return;
    };
    let target = Target::typed("testbox", "", "").expect("a target");

    // Not trusted: nothing is connected and nothing is written down.
    let refused = connect(&sshd.options(), &target, |kind, _| {
        assert_eq!(kind, Kind::HostKey);
        "no".to_owned()
    });
    let Err(SshError::HostKey(said)) = refused else {
        panic!("connected to a key that was not trusted");
    };
    assert!(said.contains("Host key verification failed"), "{said}");
    let known = sshd.folder.path().join("known_hosts");
    assert!(
        std::fs::read_to_string(&known)
            .unwrap_or_default()
            .is_empty()
    );

    let mut asked = Vec::new();
    let link = connect(&sshd.options(), &target, |kind, _| {
        asked.push(kind);
        match kind {
            Kind::HostKey => "yes".to_owned(),
            _ => PHRASE.to_owned(),
        }
    })
    .expect("connected");
    assert_eq!(asked, [Kind::HostKey, Kind::Passphrase]);
    let launcher = "0123456789abcdef";
    let port = link.server(launcher, false).expect("a server");
    let door = link.door(port).expect("a door");
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    runtime
        .block_on(http::environment(&door.origin()))
        .expect("the server, through the door");
    link.stop_server(launcher).expect("stopped");
    drop(door);
    drop(link);
    assert!(folder_is_empty(&sshd.folder.path().join("temp")));

    // Settings that refuse an unknown key are not weakened to asking about it.
    let settings = sshd.folder.path().join("ssh_config");
    let text = std::fs::read_to_string(&settings).expect("the settings");
    std::fs::write(&settings, format!("{text} StrictHostKeyChecking yes\n")).expect("settings");
    std::fs::write(&known, "").expect("forgotten");
    let refused = connect(&sshd.options(), &target, |kind, _| {
        panic!("asked: {kind:?}")
    });
    assert!(refused.is_err());
}

/// The shell here takes the line apart as it was meant, and gives the command on as it is.
#[test]
fn a_command_there_is_one_line_here() {
    let line = |host, user, port, command| {
        let target = Target::typed(host, user, port).expect("a target");
        target.runs(command)
    };
    let usual = "~/.local/share/talia-app/talia connect";
    assert_eq!(
        line("box", "", "", usual),
        format!("ssh -t box '{usual}'"),
        "no user and no port that nobody gave"
    );
    let odd = "'/srv/it'\\''s here/talia' connect --base-dir \"$HOME/x\"";
    // Nothing in a name becomes a second command, and one that reads as an option is no name.
    for (host, user) in [
        ("box;id", "me"),
        ("$(id)", "`id`"),
        ("box'id'", "me&&id"),
        ("box|id", "me>out"),
        ("~box", "$HOME"),
        ("[*]", "\\me\""),
    ] {
        let line = line(host, user, "2222", odd);
        let shell = std::process::Command::new("sh")
            .args(["-c", &format!("ssh() {{ printf '%s\\n' \"$@\"; }}; {line}")])
            .output()
            .expect("a shell");
        assert!(shell.stderr.is_empty(), "{line}: {shell:?}");
        let words = String::from_utf8(shell.stdout).expect("text");
        let words: Vec<&str> = words.lines().collect();
        let name = Target::typed(host, user, "").expect("a target");
        let to = name.destination();
        assert_eq!(words, ["-t", "-p", "2222", &to, odd], "{line}");
    }
}
