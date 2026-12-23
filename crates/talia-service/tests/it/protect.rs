use std::path::{Path, PathBuf};

use talia_service::{Answer, Command, Protect};

use crate::machine::{Machine, told};

const YES: Command = Command::Protect(Protect {
    undo: false,
    yes: true,
});
const UNDO: Command = Command::Protect(Protect {
    undo: true,
    yes: true,
});
const DROP_IN: &str = "90-talia-protect.conf";

/// A service that runs, on a machine that is reached by ssh. `scopes`: its
/// agents are in groups of their own.
async fn machine(scopes: bool) -> Machine {
    let machine = Machine::new();
    machine.set(
        "remote",
        "Id=tailscaled.service\nLoadState=not-found\n\nId=ssh.service\nLoadState=loaded\n\n\
         Id=ssh.service\nLoadState=loaded\n",
    );
    machine.run(machine.install()).await.unwrap();
    let group = "/user.slice/user-1000.slice/talia.service";
    let state = std::fs::read_to_string(machine.bin().join("state")).unwrap();
    machine.set("state", &format!("{state}ControlGroup={group}\n"));
    let root = &machine.around.root;
    let own = std::process::id();
    let mut environ = b"A=b\0".to_vec();
    if scopes {
        environ.extend(b"TALIA_AGENT_SCOPES=1\0");
        put(&on(&machine), format!("{own} 500").as_bytes());
        let zeros = "0 ".repeat(18);
        let stat = format!("{own} (a) b) S {zeros}500 0\n");
        put(&root.join(format!("proc/{own}/stat")), stat.as_bytes());
    } else {
        environ.extend(b"TALIA_AGENT_SCOPES=0\0");
    }
    put(&root.join(format!("proc/{own}/environ")), &environ);
    put(&root.join(format!("proc/{own}/oom_score_adj")), b"100\n");
    // The process that the scripted systemd names for every unit.
    put(&root.join("proc/7/oom_score_adj"), b"0\n");
    let groups = root.join("sys/fs/cgroup");
    put(&groups.join("cgroup.controllers"), b"cpu io memory pids\n");
    for part in Path::new(group)
        .ancestors()
        .filter(|one| one.parent().is_some())
    {
        let folder = groups.join(part.strip_prefix("/").unwrap());
        put(&folder.join("memory.low"), b"0\n");
        put(&folder.join("memory.min"), b"0\n");
    }
    told();
    machine
}

/// What the server leaves when its agents are in groups of their own.
fn on(machine: &Machine) -> PathBuf {
    machine.base_dir().join("userdata/agent-scopes/on")
}

fn put(path: &Path, text: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The files that `protect` made below `folder`, and what is in them.
fn drop_ins(folder: &Path) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten() {
        let file = entry.unwrap().path().join(DROP_IN);
        if let Ok(text) = std::fs::read_to_string(&file) {
            found.push((file.strip_prefix(folder).unwrap().to_owned(), text));
        }
    }
    found.sort();
    found
}

fn names(all: &[(PathBuf, String)]) -> Vec<String> {
    let name = |(path, _): &(PathBuf, String)| {
        let folder = path.parent().unwrap().display().to_string();
        folder.trim_end_matches(".d").to_owned()
    };
    all.iter().map(name).collect()
}

fn units(machine: &Machine) -> PathBuf {
    machine.around.root.join("etc/systemd/system")
}

#[tokio::test]
async fn it_writes_the_files_and_removes_them() {
    let machine = machine(true).await;
    let status = machine.run(Command::Status).await.unwrap();
    assert!(
        status.contains("Memory protection: off, user.slice grants none.")
            && status.contains("OOM score: 100\n"),
        "{status}"
    );
    let done = machine.run(YES).await.unwrap();
    assert!(done.contains("talia is protected."), "{done}");
    let of_machine = [
        "ssh.service",
        "system.slice",
        "user-1000.slice",
        "user.slice",
        "user@1000.service",
    ];
    assert_eq!(names(&drop_ins(&units(&machine))), of_machine);
    let own = ["app.slice", "init.scope", "talia.service"];
    assert_eq!(names(&drop_ins(&machine.units())), own);
    let defaults = machine.bin().join("systemd/user.conf.d").join(DROP_IN);
    assert!(defaults.exists());
    // Every file was shown.
    let shown = told();
    assert_eq!(shown.matches(DROP_IN).count(), 9, "{shown}");
    let score = machine.around.root.join("proc/7/oom_score_adj");
    assert_eq!(std::fs::read_to_string(score).unwrap(), "-900\n");
    let mut calls = machine.calls();
    calls.retain(|call| call == "sudo" || call.ends_with("daemon-reload"));
    let order = ["sudo", "daemon-reload", "--user daemon-reload"];
    assert_eq!(calls[calls.len() - 3..], order);

    let groups = machine.around.root.join("sys/fs/cgroup/user.slice");
    put(&groups.join("memory.low"), b"2147483648\n");
    put(&groups.join("user-1000.slice/memory.min"), b"1\n");
    let status = machine.run(Command::Status).await.unwrap();
    assert!(
        status.contains("off, talia.service grants none"),
        "{status}"
    );
    let own = groups.join("user-1000.slice/talia.service/memory.low");
    put(&own, b"1610612736\n");
    let status = machine.run(Command::Status).await.unwrap();
    assert!(
        status.contains("Memory protection: on (talia service protect)\n"),
        "{status}"
    );
    let gone = machine.run(Command::Uninstall).await.unwrap();
    assert!(gone.contains("service protect --undo"), "{gone}");

    // Another user of the machine is protected too.
    let other = units(&machine).join("user@7.service.d");
    put(&other.join(DROP_IN), b"");
    machine.run(UNDO).await.unwrap();
    let left = [
        "ssh.service",
        "system.slice",
        "user.slice",
        "user@7.service",
    ];
    assert_eq!(names(&drop_ins(&units(&machine))), left);
    assert_eq!(drop_ins(&machine.units()), []);
    assert!(!defaults.exists());
    let again = machine.run(UNDO).await.unwrap();
    assert!(again.contains("is not protected"), "{again}");
    std::fs::remove_dir_all(other).unwrap();
    machine.run(UNDO).await.unwrap();
    assert_eq!(std::fs::read_dir(units(&machine)).unwrap().count(), 0);
}

/// An undo that ended when root had removed the manager's file, and nothing else.
#[tokio::test]
async fn an_undo_that_ended_half_way_is_ended_by_the_next() {
    let machine = machine(true).await;
    machine.run(YES).await.unwrap();
    let all = units(&machine);
    std::fs::remove_dir_all(all.join("user@1000.service.d")).unwrap();
    std::fs::remove_dir_all(all.join("user-1000.slice.d")).unwrap();
    let score = machine.around.root.join("proc/7/oom_score_adj");
    std::fs::write(&score, "x").unwrap();
    machine.run(UNDO).await.unwrap();
    assert_eq!(std::fs::read_to_string(score).unwrap(), "-900\n");
    assert_eq!(names(&drop_ins(&all)), Vec::<String>::new());
}

#[tokio::test]
async fn it_changes_nothing_that_was_not_agreed_to() {
    let mut machine = machine(true).await;
    let nothing = |machine: &Machine| {
        assert_eq!(drop_ins(&units(machine)), []);
        assert_eq!(drop_ins(&machine.units()), []);
        assert!(!machine.bin().join("systemd/user.conf.d").exists());
    };
    let ask = Command::Protect(Protect {
        undo: false,
        yes: false,
    });
    let refused = machine.run(ask.clone()).await.unwrap_err();
    assert!(refused.to_string().contains("no terminal"), "{refused}");
    nothing(&machine);
    machine.around.ask = |_, _| Answer::Said(false);
    let said = machine.run(ask.clone()).await.unwrap();
    assert_eq!(said, "Nothing was changed.\n");
    nothing(&machine);
    // Without what is reached from elsewhere.
    machine.around.ask = |question, _| Answer::Said(!question.contains("protect ssh"));
    machine.run(ask).await.unwrap();
    let of_machine = ["user-1000.slice", "user.slice", "user@1000.service"];
    assert_eq!(names(&drop_ins(&units(&machine))), of_machine);
    machine.run(UNDO).await.unwrap();
    nothing(&machine);
    // sudo refuses.
    machine.set("no-sudo", "");
    let refused = machine.run(YES).await.unwrap_err();
    assert!(
        refused.to_string().contains("sudo ended with 1"),
        "{refused}"
    );
    nothing(&machine);
}

#[tokio::test]
async fn nothing_need_be_set_for_the_groups_of_the_agents() {
    let machine = machine(true).await;
    let environ = format!("proc/{}/environ", std::process::id());
    put(&machine.around.root.join(environ), b"A=b\0");
    machine.run(YES).await.unwrap();
    assert_ne!(drop_ins(&units(&machine)), []);
    let status = machine.run(Command::Status).await.unwrap();
    assert!(status.contains("Memory protection: "), "{status}");
}

#[tokio::test]
async fn it_does_not_protect_agents() {
    let machine = machine(false).await;
    let environ = machine
        .around
        .root
        .join(format!("proc/{}/environ", std::process::id()));
    for off in ["0", "", "true"] {
        put(
            &environ,
            format!("A=b\0TALIA_AGENT_SCOPES={off}\0").as_bytes(),
        );
        let refused = machine.run(YES).await.unwrap_err().to_string();
        assert!(refused.contains("TALIA_AGENT_SCOPES=1"), "{off}: {refused}");
    }
    assert_eq!(drop_ins(&units(&machine)), []);
    let status = machine.run(Command::Status).await.unwrap();
    assert!(!status.contains("protect"), "{status}");
    // Switched off later.
    put(&machine.units().join("talia.service.d").join(DROP_IN), b"");
    let status = machine.run(Command::Status).await.unwrap();
    let warning = "keeps memory for the agents as well";
    assert!(status.contains(warning), "{status}");

    // Asked for, but the one that could do it was an earlier server.
    let machine = self::machine(true).await;
    let own = std::process::id();
    for earlier in ["1 500".to_owned(), format!("{own} 400"), format!("{own}")] {
        put(&on(&machine), earlier.as_bytes());
        let refused = machine.run(YES).await.unwrap_err().to_string();
        assert!(refused.contains("could not start its agents"), "{refused}");
    }
    // An older server, whose terminals are not.
    put(&on(&machine), format!("{own} 500 part").as_bytes());
    let refused = machine.run(YES).await.unwrap_err().to_string();
    assert!(refused.contains("but not its terminals"), "{refused}");
    assert_eq!(drop_ins(&units(&machine)), []);

    let mac = Machine::mac();
    mac.run(mac.install()).await.unwrap();
    let refused = mac.run(YES).await.unwrap_err().to_string();
    assert!(refused.contains("needs Linux with systemd"), "{refused}");
}
