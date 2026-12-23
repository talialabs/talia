//! A systemd for tests: two shell scripts in a temporary folder that write down
//! how they were called, with a folder each in place of `/sys/fs/cgroup` and
//! `/proc`. Its `PATH` holds that folder only, so a test never gets to the real
//! systemd, whatever is missing.

use std::fs;
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use talia_prims::{Clock, UuidSource};

use crate::{Env, Host};

const SCRIPT: &str = include_str!("scripted.sh");
/// This process, as the folder in place of `/proc` has it.
pub const PID: u32 = 4242;

pub struct Scripted {
    dir: PathBuf,
}

/// What systemd and the kernel say about a unit.
#[derive(Clone, Debug)]
pub struct Unit {
    pub active_state: String,
    pub result: String,
    pub oom_policy: String,
    /// Below the root of the control groups; `/<unit>` if None.
    pub group: Option<String>,
    pub populated: Option<u64>,
    pub oom_kills: Option<u64>,
    /// Whether the kernel can kill a whole group.
    pub kill_file: bool,
}

impl Default for Unit {
    fn default() -> Self {
        Self {
            active_state: "active".to_owned(),
            result: "success".to_owned(),
            oom_policy: "stop".to_owned(),
            group: None,
            populated: None,
            oom_kills: None,
            kill_file: true,
        }
    }
}

impl Scripted {
    /// `dir` is an empty folder of the test.
    pub fn new(dir: &Path) -> io::Result<Self> {
        for folder in [
            "bin",
            "units",
            "fail",
            "cgroup",
            "proc/self/ns",
            "proc/sys/kernel/random",
        ] {
            fs::create_dir_all(dir.join(folder))?;
        }
        let this = Self {
            dir: dir.to_path_buf(),
        };
        for name in ["systemctl", "systemd-run"] {
            let script = SCRIPT
                .replace("SELF", name)
                .replace("DIR", &dir.display().to_string());
            this.program(name, &script)?;
        }
        fs::write(dir.join("calls"), "")?;
        // There only in the unified tree of control groups.
        fs::write(dir.join("cgroup/cgroup.controllers"), "cpu memory pids\n")?;
        fs::write(dir.join("proc/sys/kernel/random/boot_id"), "this-boot\n")?;
        fs::write(dir.join("proc/self/cgroup"), "0::/user.slice/shell.scope\n")?;
        symlink("pid:[1]", dir.join("proc/self/ns/pid"))?;
        this.memory(16_777_216, 2_097_152)?;
        this.process(PID, "S", 100)?;
        Ok(this)
    }

    /// A program on the only `PATH` there is.
    pub fn program(&self, name: &str, script: &str) -> io::Result<PathBuf> {
        let path = self.bin().join(name);
        fs::write(&path, script)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        Ok(path)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn bin(&self) -> PathBuf {
        self.dir.join("bin")
    }

    pub fn state_dir(&self) -> PathBuf {
        self.dir.join("state")
    }

    pub fn cgroups(&self) -> PathBuf {
        self.dir.join("cgroup")
    }

    pub fn proc(&self) -> PathBuf {
        self.dir.join("proc")
    }

    pub fn env(&self) -> Env {
        [
            ("PATH".into(), self.bin().into_os_string()),
            ("XDG_RUNTIME_DIR".into(), "/run/user/1".into()),
        ]
        .into()
    }

    pub fn host(&self, clock: Arc<dyn Clock>, uuids: Arc<dyn UuidSource>) -> Host {
        Host {
            env: self.env(),
            state_dir: self.state_dir(),
            cgroups: self.cgroups(),
            proc: self.proc(),
            pid: PID,
            clock,
            uuids,
        }
    }

    /// Every call so far: the name of the program, then its arguments.
    pub fn calls(&self) -> io::Result<Vec<Vec<String>>> {
        let text = fs::read_to_string(self.dir.join("calls"))?;
        let words = |line: &str| line.split('\t').map(str::to_owned).collect();
        Ok(text.lines().map(words).collect())
    }

    /// Makes calls fail: a verb of systemctl, `run` for systemd-run, or
    /// `oom-policy` for a systemd-run that does not know that property. After
    /// `hang-` a verb or the name of a program: that one never answers.
    pub fn fail(&self, what: &str) -> io::Result<()> {
        fs::write(self.dir.join("fail").join(what), "")
    }

    /// Shell code for `systemctl kill`, which does nothing otherwise.
    pub fn on_kill(&self, code: &str) -> io::Result<()> {
        fs::write(self.dir.join("on-kill"), code)
    }

    pub fn works(&self, what: &str) -> io::Result<()> {
        fs::remove_file(self.dir.join("fail").join(what))
    }

    pub fn memory(&self, total_kb: u64, swap_kb: u64) -> io::Result<()> {
        let text = format!("MemTotal:       {total_kb} kB\nSwapTotal:      {swap_kb} kB\n");
        fs::write(self.proc().join("meminfo"), text)
    }

    /// A process that started at a time, as `/proc/<pid>/stat` has it.
    pub fn process(&self, pid: u32, state: &str, started: u64) -> io::Result<()> {
        let folder = self.proc().join(pid.to_string());
        fs::create_dir_all(&folder)?;
        let between = "0 ".repeat(18);
        let text = format!("{pid} (a (name) of it) {state} {between}{started} 0 0\n");
        fs::write(folder.join("stat"), text)
    }

    pub fn unit(&self, name: &str, unit: &Unit) -> io::Result<()> {
        let own = format!("/{name}");
        let group = unit.group.as_ref().unwrap_or(&own);
        let folder = self.cgroups().join(group.trim_start_matches('/'));
        fs::create_dir_all(&folder)?;
        let file = |name: &str, text: Option<String>| match text {
            Some(text) => fs::write(folder.join(name), text),
            None => fs::remove_file(folder.join(name)).or(Ok(())),
        };
        let populated = unit.populated;
        file(
            "cgroup.events",
            populated.map(|it| format!("populated {it}\nfrozen 0\n")),
        )?;
        file(
            "memory.events",
            unit.oom_kills
                .map(|it| format!("low 0\noom {it}\noom_kill {it}\noom_group_kill 0\n")),
        )?;
        file("cgroup.kill", unit.kill_file.then(String::new))?;
        let Unit {
            active_state,
            result,
            oom_policy,
            ..
        } = unit;
        let text = format!(
            "LoadState=loaded\nActiveState={active_state}\nResult={result}\n\
             OOMPolicy={oom_policy}\nControlGroup={group}\n"
        );
        fs::write(self.dir.join("units").join(name), text)
    }
}
