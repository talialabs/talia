//! The commands on a Mac, against a scripted `launchctl` that answers as the one
//! of macOS 15 does.

use talia_service::{Command, Install};
use talia_store::{OwnerLock, StateDir};

use crate::machine::{Machine, told};
use crate::options;

/// What was asked of launchd that changes something.
fn changes(machine: &Machine) -> Vec<String> {
    let calls = machine.calls().into_iter();
    calls.filter(|call| !call.starts_with("print")).collect()
}

#[tokio::test]
async fn install_and_everything_after_it() {
    let machine = Machine::mac();
    let said = machine.run(machine.install()).await.unwrap();
    assert!(
        said.contains("It starts when you sign in to this Mac"),
        "{said}"
    );
    let expected = include_str!("talia.plist")
        .replace("HOME", &machine.home().display().to_string())
        .replace("PORT", &machine.port.to_string());
    assert_eq!(std::fs::read_to_string(machine.plist()).unwrap(), expected);
    let job = "gui/1000/dev.talialabs.talia.service";
    let bootstrap = format!("bootstrap gui/1000 {}", machine.plist().display());
    assert_eq!(
        changes(&machine),
        [format!("enable {job}"), bootstrap.clone()]
    );

    let said = machine.run(Command::Status).await.unwrap();
    assert!(said.starts_with("talia runs since "), "{said}");
    assert!(
        !said.contains("systemd") && !said.contains("It does not start"),
        "{said}"
    );
    machine.set("disabled", "");
    let said = machine.run(Command::Status).await.unwrap();
    assert!(
        said.contains("It does not start when you sign in to this Mac: somebody"),
        "{said}"
    );
    std::fs::remove_file(machine.bin().join("disabled")).unwrap();

    machine.run(Command::Restart).await.unwrap();
    assert_eq!(
        changes(&machine)[2..],
        [format!("bootout {job}"), bootstrap.clone()]
    );
    // A terminal of talia, where this can be typed, ends all of its session.
    #[cfg(target_os = "linux")]
    {
        let started_by = std::fs::read_to_string(machine.bin().join("bootstrapper")).unwrap();
        let own = rustix::process::getsid(None).unwrap().to_string();
        assert_ne!(started_by.split(' ').nth(3), Some(own.as_str()));
    }
    let said = machine.run(Command::Stop).await.unwrap();
    assert!(
        said.contains("starts again when you sign in to this Mac, or with"),
        "{said}"
    );
    let said = machine.run(Command::Status).await.unwrap();
    assert!(said.starts_with("talia is stopped."), "{said}");
    machine.run(Command::Restart).await.unwrap();
    assert_eq!(
        changes(&machine)[4..],
        [format!("bootout {job}"), bootstrap]
    );

    // The server is what started this process.
    let job = std::fs::read_to_string(machine.bin().join("job")).unwrap();
    let pid = |pid: u32| format!("pid = {pid}\n");
    let above = pid(std::os::unix::process::parent_id());
    machine.set("job", &job.replace(&pid(std::process::id()), &above));
    let refused = machine.run(Command::Uninstall).await.unwrap_err();
    assert!(refused.to_string().contains("inside talia"), "{refused}");
    machine.set("job", &job);
    machine.run(Command::Uninstall).await.unwrap();
    assert!(!machine.plist().exists() && !machine.bin().join("job").exists());
}

#[tokio::test]
async fn options_that_do_not_work_leave_the_ones_before() {
    let machine = Machine::mac();
    machine.run(machine.install()).await.unwrap();
    let before = std::fs::read_to_string(machine.plist()).unwrap();
    let own = before.replace("<integer>5<", "<integer>9<");
    std::fs::write(machine.plist(), own).unwrap();
    machine.set("bad", "debug");
    told();
    let debug = Command::Install(Install {
        log_level: Some("debug".to_owned()),
        ..options(&machine)
    });
    let refused = machine.run(debug).await.unwrap_err().to_string();
    assert!(
        refused.contains("with these options:\n  it is broken\n"),
        "{refused}"
    );
    assert!(refused.ends_with("from before again."), "{refused}");
    let note = told();
    assert!(
        note.contains("Lines that go: <key>ThrottleInterval</key> <integer>9</integer>."),
        "{note}"
    );
    let now = std::fs::read_to_string(machine.plist()).unwrap();
    assert!(now.contains("<integer>9<") && !now.contains("debug"));
}

#[tokio::test]
async fn it_says_what_is_wrong() {
    let machine = Machine::mac();
    machine.run(machine.install()).await.unwrap();
    // Another talia was first, and launchd tries again for ever.
    std::fs::remove_file(machine.base_dir().join("userdata/server-runtime.json")).unwrap();
    machine.set(
        "job",
        "x = {\n\tstate = spawn scheduled\n\truns = 4\n\tlast exit code = 78: EX_CONFIG\n}\n",
    );
    let said = machine.run(Command::Status).await.unwrap();
    assert!(
        said.starts_with("talia ended and is started again"),
        "{said}"
    );
    assert!(
        said.contains("Look into ~/.talia/userdata/logs/service.log."),
        "{said}"
    );
    let state = StateDir::new(machine.base_dir().join("userdata"));
    let lock = OwnerLock::acquire(&state).unwrap();
    let said = machine.run(Command::Status).await.unwrap();
    assert!(said.contains("another talia has the data folder"), "{said}");
    drop(lock);

    machine.set("no-bus", "");
    let refused = machine.run(Command::Restart).await.unwrap_err().to_string();
    assert!(
        refused.contains("not signed in to this Mac at its screen"),
        "{refused}"
    );
}
