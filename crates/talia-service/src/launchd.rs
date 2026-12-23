//! What is asked of launchd: always the session of the user who is signed in to
//! the Mac (`gui/<uid>`), never the machine's, and nothing with `sudo`.
//! Upstream: `launchdManager` in `cloud/bootService.ts`. What launchd answers was
//! measured on macOS 15.

use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use talia_prims::timeout;

use crate::manager::{SHORT, STOP, State, Unreachable, last_sentences, run, usual_unit};
use crate::unit::{self, LABEL, UPDATER_LABEL};
use crate::{Around, Install, Refused};

/// How often it is looked at whether the job is gone, and how many times.
const LOOK: Duration = Duration::from_millis(200);
const LOOKS: u32 = 600;

/// How long an error of `bootout` stands before it is believed.
const DOUBT: u32 = 25;

/// Takes the job out and in again, because launchd reads its file only then.
/// The part in brackets has left everything that ends with the server, which can
/// have asked for this: it goes on when that is gone, and when somebody has left
/// it with Ctrl+C. So it starts talia only while the note says that this is
/// still wanted: a stop removes it, and a newer restart writes its own.
/// Enabled first, because launchd does not take a disabled job and says 5 for
/// that, as it does for one that is not quite gone. So 5 is tried again.
const RESTART: &str = r#"(
  domain=$1 job=$1/$2 plist=$3 note=$4 id=$5
  there() { launchctl print "$job" >/dev/null 2>&1; }
  wanted() { [ -f "$plist" ] && [ "$(cat "$note" 2>/dev/null)" = "$id" ]; }
  launchctl enable "$job"
  looks=0
  if there; then
    launchctl bootout "$job"
    while wanted && there && [ $looks -lt 600 ]; do
      sleep 0.2
      looks=$((looks + 1))
    done
  fi
  tries=0
  while wanted; do
    if said=$(launchctl bootstrap "$domain" "$plist" 2>&1); then
      if wanted; then echo started; exit; fi
      launchctl bootout "$job"
      break
    fi
    tries=$((tries + 1))
    if [ $tries -ge 50 ]; then echo "$said"; exit; fi
    sleep 0.2
  done
  echo "called off"
) </dev/null 2>&1 &
"#;

/// Runs what follows it in a session of its own. A terminal of talia ends all
/// that is in its session, and macOS has no `setsid`.
const PERL: &str = "/usr/bin/perl";
const APART: &str = "POSIX::setsid(); exec @ARGV";

pub struct Launchd<'a> {
    around: &'a Around,
    domain: String,
    target: String,
}

/// The value of `name = value`, one level in.
fn field<'a>(said: &'a str, name: &str) -> Option<&'a str> {
    said.lines().find_map(|line| {
        let rest = line.strip_prefix('\t')?.strip_prefix(name)?;
        rest.strip_prefix(" = ").map(str::trim)
    })
}

/// What `launchctl print` says of a job, without when it was started and
/// whether it is disabled.
fn state_of(said: &str) -> State {
    let field = |name| field(said, name);
    let pid = field("pid").and_then(|pid| pid.parse().ok());
    let runs: u32 = field("runs")
        .and_then(|runs| runs.parse().ok())
        .unwrap_or(0);
    let (active, sub) = match (pid, runs) {
        (Some(_), _) => ("active", "running"),
        (None, 0) => ("activating", ""),
        // Its state is `spawn scheduled`: it ended, or could not be run.
        (None, _) => ("activating", "auto-restart"),
    };
    let exit = field("last exit code").unwrap_or_default();
    let digits = exit.split(|c: char| !c.is_ascii_digit()).next();
    State {
        active: active.to_owned(),
        sub: sub.to_owned(),
        pid,
        exit_status: digits.unwrap_or_default().to_owned(),
        // A restart takes the job out, so all of these are its own.
        restarts: runs.saturating_sub(1),
        ..State::default()
    }
}

/// Whether `server` is a parent of `process`, or a parent of one, by a list of
/// each process and its parent.
fn is_below(all: &str, process: u32, server: u32) -> bool {
    let parents: std::collections::HashMap<u32, u32> = all
        .lines()
        .filter_map(|line| {
            let (process, parent) = line.trim().split_once(' ')?;
            Some((process.parse().ok()?, parent.trim().parse().ok()?))
        })
        .collect();
    let mut at = process;
    // The list is not of one moment, so it could have a circle.
    for _ in 0..parents.len() {
        match parents.get(&at) {
            Some(parent) if *parent == server => return true,
            Some(parent) => at = *parent,
            None => return false,
        }
    }
    false
}

/// Whether `launchctl print-disabled` has the job.
fn is_disabled(said: &str) -> bool {
    said.lines().any(|line| {
        let is = line.trim().strip_prefix(&format!("\"{LABEL}\" => "));
        is.is_some_and(|is| is == "disabled" || is == "true")
    })
}

impl<'a> Launchd<'a> {
    pub async fn reach(around: &'a Around) -> Result<Self, Unreachable> {
        let because = |why, has_manager| Unreachable { why, has_manager };
        let domain = format!("gui/{}", around.uid);
        let ran = run(around, "launchctl", &["print", &domain], SHORT).await;
        let Some(ran) = ran.map_err(|why| because(why, true))? else {
            let why = "There is no launchctl on the PATH, and `talia service` needs it.";
            return Err(because(Refused(why.to_owned()), false));
        };
        if !ran.ok {
            return Err(because(
                Refused(
                    "You are not signed in to this Mac at its screen, and launchd runs services of \
                     a user only then. Sign in there (screen sharing will do) and try again, or \
                     start talia by hand, in tmux."
                        .to_owned(),
                ),
                true,
            ));
        }
        Ok(Self {
            around,
            target: format!("{domain}/{LABEL}"),
            domain,
        })
    }

    pub fn unit(&self) -> PathBuf {
        usual_unit(self.around)
    }

    pub fn home(&self) -> &Path {
        &self.around.home
    }

    /// None: launchd does not have the job.
    async fn print(&self) -> Result<Option<String>, Refused> {
        let asked = ["print", &self.target];
        let ran = run(self.around, "launchctl", &asked, SHORT).await?;
        match ran {
            Some(ran) if ran.ok => Ok(Some(ran.said)),
            Some(ran) if ran.complained.contains("Could not find service") => Ok(None),
            Some(ran) => Err(Refused(format!(
                "`launchctl {}` failed: {}",
                asked.join(" "),
                ran.complained
            ))),
            None => Err(Refused("launchctl is gone.".to_owned())),
        }
    }

    pub async fn state(&self) -> Result<State, Refused> {
        let mut state = match self.print().await? {
            Some(said) => state_of(&said),
            None => State {
                active: "inactive".to_owned(),
                ..State::default()
            },
        };
        if let Some(pid) = state.pid {
            let ask = ["-o", "lstart=", "-p", &pid.to_string()];
            let ran = run(self.around, "ps", &ask, SHORT).await?;
            state.since = ran.map_or_else(String::new, |ran| ran.said.trim().to_owned());
        }
        let ask = ["print-disabled", &self.domain];
        let ran = run(self.around, "launchctl", &ask, SHORT).await?;
        state.enabled = self.unit().is_file() && !ran.is_some_and(|ran| is_disabled(&ran.said));
        Ok(state)
    }

    /// `XPC_SERVICE_NAME` says nothing: only the job's first process has it.
    pub async fn has_below(&self, process: u32) -> bool {
        let Ok(Some(said)) = self.print().await else {
            return false;
        };
        let Some(server) = state_of(&said).pid else {
            return false;
        };
        let ask = ["-axo", "pid=,ppid="];
        let ran = run(self.around, "ps", &ask, SHORT).await;
        let said = ran.ok().flatten().map_or_else(String::new, |ran| ran.said);
        is_below(&said, process, server)
    }

    /// The program of the job when its file is not [`Self::unit`]. The job is the
    /// user's, and the file is looked for in `HOME`: a talia that is tried with a
    /// home of its own would take the real one out.
    pub async fn of_another_home(&self) -> Option<PathBuf> {
        let said = self.print().await.ok()??;
        let path = Path::new(field(&said, "path")?);
        let real = |path: &Path| Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?));
        let own = self.unit();
        if path == own || real(path).is_some_and(|it| Some(it) == real(&own)) {
            return None;
        }
        Some(field(&said, "program").map_or_else(|| path.to_owned(), PathBuf::from))
    }

    /// Whether launchd still has the job while somebody has removed its file.
    pub async fn is_without_file(&self) -> bool {
        !self.unit().exists() && self.print().await.is_ok_and(|said| said.is_some())
    }

    /// The note of the restart that is wanted, beside the output of the server.
    fn note(options: &Install) -> PathBuf {
        unit::output_file(&options.base_dir).with_file_name("service.restart")
    }

    fn options(&self) -> Option<Install> {
        unit::read(&std::fs::read_to_string(self.unit()).ok()?)
    }

    async fn tell(&self, arguments: &[&str]) -> Result<(), Refused> {
        match run(self.around, "launchctl", arguments, STOP).await? {
            Some(ran) if ran.ok => Ok(()),
            Some(ran) => Err(Refused(format!(
                "`launchctl {}` failed: {}",
                arguments.join(" "),
                ran.complained
            ))),
            None => Err(Refused("launchctl is gone.".to_owned())),
        }
    }

    pub async fn restart(&self) -> Result<(), Refused> {
        let plist = self.unit();
        let options = self
            .options()
            .ok_or_else(|| Refused(format!("Could not read {}.", plist.display())))?;
        // launchd makes the file, but not its folder, and only adds to it.
        let output = unit::output_file(&options.base_dir);
        let note = Self::note(&options);
        let id = format!("{} {}", std::process::id(), self.around.clock.now_millis());
        let made = output.parent().map_or(Ok(()), std::fs::create_dir_all);
        made.and_then(|()| std::fs::write(&output, ""))
            .and_then(|()| std::fs::write(&note, &id))
            .map_err(|error| Refused(format!("Could not write {}: {error}", output.display())))?;
        let mut command = match Path::new(PERL).exists() {
            true => {
                let mut command = std::process::Command::new(PERL);
                command.args(["-MPOSIX", "-e", APART, "/bin/sh"]);
                command
            }
            false => {
                let mut command = std::process::Command::new("/bin/sh");
                // launchd kills what is left of the server's group.
                command.process_group(0);
                command
            }
        };
        // Nothing that says whose it is: the server ends its agents by that.
        command.env_clear();
        let path = self.around.path.clone();
        if let Some(path) = path.or_else(|| std::env::var_os("PATH")) {
            command.env("PATH", path);
        }
        command
            .args(["-c", RESTART, "sh", &self.domain, LABEL])
            .args([&plist, &note])
            .arg(&id)
            .current_dir("/")
            .stdin(Stdio::null());
        // Ends when the part in brackets has ended.
        let output = tokio::process::Command::from(command).output();
        let limit = STOP + SHORT;
        let Some(output) = timeout(&*self.around.clock, limit, output).await else {
            return Err(Refused(format!(
                "launchd did not restart talia in {} seconds.",
                limit.as_secs()
            )));
        };
        let output =
            output.map_err(|error| Refused(format!("Could not run launchctl: {error}")))?;
        let said = String::from_utf8_lossy(&output.stdout);
        if said.trim_end().ends_with("started") {
            return Ok(());
        }
        if said.trim_end().ends_with("called off") {
            return Err(Refused(
                "Another command of `talia service` came in between, so this one did not start \
                 talia. Look with `service status`."
                    .to_owned(),
            ));
        }
        Err(Refused(format!(
            "launchd does not take {}: {}",
            plist.display(),
            said.trim()
        )))
    }

    /// Runs `program` outside the service, once, as a job whose file is in
    /// `folder`, where launchd does not find it at the next sign-in. When it is
    /// killed launchd starts it again.
    pub async fn hand_over(
        &self,
        program: &str,
        words: &[&str],
        folder: &Path,
    ) -> Result<(), Refused> {
        let path = self
            .around
            .path
            .clone()
            .or_else(|| std::env::var_os("PATH"));
        let path = path.unwrap_or_default();
        let plist = folder.join("update.plist");
        let text = unit::render_updater(
            program,
            words,
            &path.to_string_lossy(),
            &folder.join("update.log"),
            &self.around.home,
        )?;
        std::fs::create_dir_all(folder)
            .and_then(|()| std::fs::write(&plist, text))
            .map_err(|error| Refused(format!("Could not write {}: {error}", plist.display())))?;
        let plist = plist.to_string_lossy().into_owned();
        // The one of the last update, which is over.
        let job = format!("{}/{UPDATER_LABEL}", self.domain);
        let _ = run(self.around, "launchctl", &["bootout", &job], STOP).await?;
        let mut told = Ok(());
        // 5 also stands for a job that is not quite gone.
        for _ in 0..DOUBT {
            told = self.tell(&["bootstrap", &self.domain, &plist]).await;
            if !told.as_ref().is_err_and(|why| why.0.contains(": 5:")) {
                break;
            }
            self.around.clock.sleep(LOOK).await;
        }
        told
    }

    /// Whether that program runs, or is about to be started again.
    pub async fn has_handed_over(&self) -> Result<bool, Refused> {
        let job = format!("{}/{UPDATER_LABEL}", self.domain);
        let Some(ran) = run(self.around, "launchctl", &["print", &job], SHORT).await? else {
            return Ok(false);
        };
        let state = state_of(&ran.said);
        Ok(ran.ok && (state.pid.is_some() || state.exit_status != "0"))
    }

    /// It is gone when it is so twice: a restart that was left alone can have
    /// been about to start it when its note went.
    pub async fn stop(&self) -> Result<(), Refused> {
        if let Some(options) = self.options() {
            let _ = std::fs::remove_file(Self::note(&options));
        }
        let (mut told, mut gone) = (Ok(()), 0);
        for look in 0..LOOKS {
            if self.print().await?.is_none() {
                gone += 1;
                if gone == 2 {
                    return Ok(());
                }
            } else {
                if look == 0 || gone > 0 {
                    told = self.tell(&["bootout", &self.target]).await;
                }
                gone = 0;
                // "Operation now in progress": the server takes its time.
                let is_final = |why: &Refused| !why.0.contains("in progress");
                if look > DOUBT && told.as_ref().is_err_and(is_final) {
                    return told;
                }
            }
            self.around.clock.sleep(LOOK).await;
        }
        Err(Refused(
            "launchd has not stopped talia in two minutes.".to_owned(),
        ))
    }

    pub fn last_words(&self, options: &Install) -> Vec<String> {
        let said = std::fs::read(unit::output_file(&options.base_dir)).unwrap_or_default();
        last_sentences(&String::from_utf8_lossy(&said))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_of_a_child_is_inside() {
        let all = "    1     0\n  300     1\n  310   300\n12345   310\n    7     8\n    8     7\n";
        assert!(is_below(all, 12345, 300));
        assert!(is_below(all, 310, 300));
        assert!(!is_below(all, 300, 300));
        assert!(!is_below(all, 300, 310));
        assert!(!is_below(all, 7, 300));
        assert!(!is_below(all, 9, 300));
    }

    /// As macOS 15 prints them, shortened.
    #[test]
    fn a_job_is_understood() {
        let running = "gui/501/x = {\n\tactive count = 1\n\tpath = /x.plist\n\tstate = running\n\n\
                       \tprogram = /x\n\tendpoints = {\n\t\tpid = 7\n\t}\n\truns = 3\n\tpid = 1267\n\
                       \tlast exit code = (never exited)\n}\n";
        let state = state_of(running);
        assert_eq!((state.active.as_str(), state.pid), ("active", Some(1267)));
        assert_eq!((state.exit_status.as_str(), state.restarts), ("", 2));
        let failed =
            "x = {\n\tstate = spawn scheduled\n\truns = 1\n\tlast exit code = 78: EX_CONFIG\n}\n";
        let state = state_of(failed);
        assert!(state.is_up());
        assert_eq!((state.sub.as_str(), state.pid), ("auto-restart", None));
        assert_eq!((state.exit_status.as_str(), state.restarts), ("78", 0));
    }

    #[test]
    fn a_job_that_somebody_disabled_is_seen() {
        let line = |is: &str| format!("\tdisabled services = {{\n\t\t\"{LABEL}\" => {is}\n\t}}\n");
        assert!(is_disabled(&line("disabled")) && is_disabled(&line("true")));
        assert!(!is_disabled(&line("enabled")) && !is_disabled(""));
        assert!(!is_disabled("\"another\" => disabled"));
    }
}
