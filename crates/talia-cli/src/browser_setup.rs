//! `talia browser setup` (`cli/browser.ts`, `preview/PreviewBrowserHost.ts`):
//! what this Linux machine needs before the server's browser can run, and, as
//! root, doing it.
//!
//! **What changes the machine, and only as root**: an AppArmor profile is
//! written and loaded, and `apt-get` installs libraries and fonts. All of it is
//! in [`setup`], which shows the commands first and asks. Without root it only
//! says what is missing and the command to run; talia never runs `sudo`. What
//! to do comes from [`Host`] alone, which a test makes up.
//!
//! **What root runs before it has asked**: only programs of the system's
//! folders, by their whole path, with little of the environment. The
//! downloaded browser lies where its owner can write, so it runs as that
//! owner, in a session of its own ([`Host::theirs`]).

use std::ffi::OsString;
use std::io::{BufRead, IsTerminal as _, Write};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use talia_prims::Clock;
use tokio::process::Command;

use crate::Around;
use crate::failure::Failure;
use crate::spec::Line;

/// How long a question about the machine may take.
const ASKED: Duration = Duration::from_secs(5);
/// Set on Ubuntu 23.10+: unprivileged user namespaces need an AppArmor profile.
const USERNS_RESTRICTION: &str = "proc/sys/kernel/apparmor_restrict_unprivileged_userns";
const PROFILE: &str = "etc/apparmor.d/talia-chrome-headless-shell";
/// T3 Code's own setup covers talia's browser too: it names the same files. Two
/// profiles for one program confuse AppArmor, so talia's is not added to it.
const T3_PROFILE: &str = "etc/apparmor.d/t3-chrome-headless-shell";
const APT: &str = "usr/bin/apt-get";

/// Match Ubuntu's Chrome profile; unconfined adds nothing beyond userns.
const PROFILE_TEXT: &str = "\
# Written by `talia browser setup`: lets talia's headless browser use Chrome's sandbox.
abi <abi/4.0>,
include <tunables/global>

profile talia-chrome-headless-shell /**/tools/chrome-headless-shell/*/*/chrome-headless-shell flags=(unconfined) {
  userns,

  include if exists <local/talia-chrome-headless-shell>
}
";

/// Ubuntu 24.04 and Debian 13 use some t64 names; what apt offers is taken.
const PACKAGES: &[&[&str]] = &[
    &["libnss3"],
    &["libglib2.0-0t64", "libglib2.0-0"],
    &["libatk1.0-0t64", "libatk1.0-0"],
    &["libatk-bridge2.0-0t64", "libatk-bridge2.0-0"],
    &["libatspi2.0-0t64", "libatspi2.0-0"],
    &["libdbus-1-3"],
    &["libx11-6"],
    &["libxcb1"],
    &["libxcomposite1"],
    &["libxdamage1"],
    &["libxext6"],
    &["libxfixes3"],
    &["libxrandr2"],
    &["libxkbcommon0"],
    &["libgbm1"],
    &["libasound2t64", "libasound2"],
    &["libexpat1"],
];
const FONT_PACKAGES: &[&str] = &["fontconfig", "fonts-liberation"];

const AS_ROOT: &str = "talia server is running as root; Chrome's sandbox cannot start. Run talia as a nonroot user. Otherwise set `T3CODE_SERVER_BROWSER_SANDBOX=0` in the talia server's environment and restart the server; this disables Chrome's sandbox. Manual: `T3CODE_SERVER_BROWSER_SANDBOX=0 talia serve`. Systemd: add `Environment=T3CODE_SERVER_BROWSER_SANDBOX=0` under `[Service]`, reload systemd, then restart the service. `talia browser setup` cannot fix root sandboxing.";

/// Where root's programs are taken from. `/usr/local` is left out: some
/// machines let a user write there.
const SYSTEM_PATHS: &[&str] = &["/usr/sbin", "/usr/bin", "/sbin", "/bin"];
/// What root's programs get of the environment: nothing that tells apt or a
/// loader what else to run, as `APT_CONFIG` and `LD_PRELOAD` would.
const KEPT: &[&str] = &[
    "HOME",
    "TERM",
    "LANG",
    "LANGUAGE",
    "DEBIAN_FRONTEND",
    "http_proxy",
    "https_proxy",
    "ftp_proxy",
    "all_proxy",
    "no_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "FTP_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
];

/// Where `sudo` looks for programs.
const ROOT_PATHS: &[&str] = &[
    "/usr/local/sbin",
    "/usr/local/bin",
    "/usr/sbin",
    "/usr/bin",
    "/sbin",
    "/bin",
];

/// The machine the command runs on.
struct Host<'a> {
    linux: bool,
    root: bool,
    /// Whether a person can type into what the steps run.
    terminal: bool,
    /// The command's environment.
    env: Vec<(OsString, OsString)>,
    /// `/`, but for a test.
    top: PathBuf,
    /// This program.
    executable: PathBuf,
    clock: &'a dyn Clock,
}

/// An account of the machine.
struct Account {
    uid: u32,
    gid: u32,
    home: PathBuf,
}

/// Why a question about the machine has no answer.
enum Unasked {
    /// There is no such program.
    NotThere,
    Failed(String),
}

impl std::fmt::Display for Unasked {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotThere => out.write_str("there is no such program"),
            Self::Failed(why) => out.write_str(why),
        }
    }
}

impl Host<'_> {
    fn var(&self, name: &str) -> Option<&str> {
        let found = self.env.iter().find(|(known, _)| known == name);
        found.and_then(|(_, value)| value.to_str())
    }

    /// The system's folders, in this machine.
    fn system(&self) -> impl Iterator<Item = PathBuf> {
        let folders = SYSTEM_PATHS.iter();
        folders.map(|folder| self.top.join(folder.trim_start_matches('/')))
    }

    /// The program called `name`: by that name for a user, and for root the
    /// whole path of the system's.
    fn program(&self, name: &str) -> Option<PathBuf> {
        if !self.root {
            return Some(name.into());
        }
        let mut found = self.system().map(|folder| folder.join(name));
        found.find(|file| file.is_file())
    }

    /// `program` with the command's environment, of which root's programs get
    /// only what they need.
    fn command(&self, program: &Path, args: &[&str]) -> Command {
        let kept = |name: &OsString| {
            !self.root
                || name
                    .to_str()
                    .is_some_and(|name| KEPT.contains(&name) || name.starts_with("LC_"))
        };
        let env = self.env.iter().filter(|(name, _)| kept(name));
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .envs(env.map(|(name, value)| (name, value)));
        if self.root
            && let Ok(path) = std::env::join_paths(self.system())
        {
            command.env("PATH", path);
        }
        command
    }

    /// A program that needs no root, and that its user can change or tell what
    /// to do. As root it runs as `user`, with no further groups, in a session
    /// of its own, so that it holds no terminal of root's.
    fn theirs(
        &self,
        user: Option<&Account>,
        program: &Path,
        args: &[&str],
    ) -> Result<Command, Unasked> {
        let Some(user) = user else {
            return Ok(self.command(program, args));
        };
        let setsid = self.program("setsid").ok_or_else(|| {
            Unasked::Failed("setsid, which keeps it off root's terminal, is not there".to_owned())
        })?;
        let mut command = self.command(&setsid, &["--wait"]);
        command
            .arg(program)
            .args(args)
            .env("HOME", &user.home)
            .current_dir("/")
            // With a uid, std also drops root's further groups.
            .uid(user.uid)
            .gid(user.gid);
        Ok(command)
    }

    async fn passwd(&self, who: &str) -> Result<String, Unasked> {
        let getent = self.program("getent").ok_or(Unasked::NotThere)?;
        let command = self.command(&getent, &["passwd", who]);
        self.output(Ok(command), false).await
    }

    /// The account `uid` names.
    async fn account(&self, uid: u32) -> Result<Account, Unasked> {
        if uid == 0 {
            let home = "/root".into();
            return Ok(Account { uid, gid: 0, home });
        }
        let entry = self.passwd(&uid.to_string()).await?;
        let mut fields = talia_prims::js::trim(&entry).split(':').skip(2);
        let found = fields.next().and_then(|field| field.parse::<u32>().ok());
        let gid = fields.next().and_then(|field| field.parse::<u32>().ok());
        let home = fields.nth(1).filter(|home| !home.is_empty());
        match (found, gid, home) {
            (Some(found), Some(gid), Some(home)) if found == uid => Ok(Account {
                uid,
                gid,
                home: home.into(),
            }),
            _ => Err(Unasked::Failed(format!(
                "user {uid} of this machine is not known"
            ))),
        }
    }

    /// Whom the program at `file` runs as, when talia is root: its owner. One
    /// of root's runs only if nobody else can have put it there.
    async fn runs_as(&self, file: &Path) -> Result<Option<Account>, Unasked> {
        if !self.root {
            return Ok(None);
        }
        let found = std::fs::metadata(file);
        let owner = found
            .map_err(|error| Unasked::Failed(error.to_string()))?
            .uid();
        if owner == 0 && !only_roots(file) {
            return Err(Unasked::Failed(
                "it is root's, but others can write where it is".to_owned(),
            ));
        }
        self.account(owner).await.map(Some)
    }

    /// Whom `fc-match` runs as, when talia is root: whoever the server's data
    /// is of, or else whoever called.
    async fn data_owner(&self, data: &Path) -> Result<Option<Account>, Unasked> {
        if !self.root {
            return Ok(None);
        }
        let there = data.ancestors().find_map(|path| path.metadata().ok());
        let mut uid = there.map_or(0, |found| found.uid());
        if uid == 0 {
            let caller = self.var("SUDO_UID").and_then(|uid| uid.parse().ok());
            uid = caller.unwrap_or(0);
        }
        self.account(uid).await.map(Some)
    }

    /// What a program prints, whatever it ends with.
    async fn output(
        &self,
        command: Result<Command, Unasked>,
        with_errors: bool,
    ) -> Result<String, Unasked> {
        let mut command = command?;
        command.stdin(Stdio::null()).kill_on_drop(true);
        if !with_errors {
            command.stderr(Stdio::null());
        }
        let ran = talia_prims::timeout(self.clock, ASKED, command.output()).await;
        let output = match ran {
            Some(Ok(output)) => output,
            Some(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(Unasked::NotThere);
            }
            Some(Err(error)) => return Err(Unasked::Failed(error.to_string())),
            None => return Err(Unasked::Failed("it did not answer in time".to_owned())),
        };
        let mut said = String::from_utf8_lossy(&output.stdout).into_owned();
        if with_errors {
            said.push_str(&String::from_utf8_lossy(&output.stderr));
        }
        Ok(said)
    }

    /// The step `name`, of a program that must be there.
    fn step(&self, name: &'static str, program: &str, args: &[&str]) -> Result<Step, Failure> {
        let found = self.program(program).ok_or_else(|| {
            let folders = SYSTEM_PATHS.join(", ");
            Failure::new(format!(
                "Could not {name}: {program} is in none of {folders}."
            ))
        })?;
        Ok(Step {
            name,
            program: found,
            args: args.iter().map(|&arg| arg.to_owned()).collect(),
        })
    }

    /// Runs a step that changes the machine, on this terminal.
    async fn run(&self, step: &Step) -> Result<(), Failure> {
        let Step {
            name,
            program,
            args,
        } = step;
        let failed = |detail: String| Failure::new(format!("Could not {name}: {detail}"));
        let shown = program.file_name().unwrap_or_default().to_string_lossy();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut command = self.command(program, &args);
        if !self.terminal {
            // Whatever answers this command's questions, as `yes |` does, is
            // not to answer dpkg's about the machine's settings files.
            command
                .stdin(Stdio::null())
                .env("DEBIAN_FRONTEND", "noninteractive");
        }
        match command.status().await {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(failed(match status.code() {
                Some(code) => format!("{shown} exited with {code}"),
                None => format!("{shown} was ended by a signal"),
            })),
            Err(error) => Err(failed(error.to_string())),
        }
    }

    /// `false` without fontconfig too: there is no `fc-match` then.
    async fn font_available(&self, user: Option<&Account>) -> Result<bool, Unasked> {
        let Some(program) = self.program("fc-match") else {
            return Ok(false);
        };
        let command = self.theirs(user, &program, &["--format=%{file}", "sans-serif"]);
        match self.output(command, false).await {
            Ok(said) => Ok(!talia_prims::js::trim(&said).is_empty()),
            Err(Unasked::NotThere) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// The libraries the browser does not find. Asked of the browser itself:
    /// `ldd` can report misses that a loader of its own provides.
    async fn missing_libraries(&self, browser: &Path) -> Result<Vec<String>, Unasked> {
        let user = self.runs_as(browser).await?;
        let user = user.as_ref();
        let command = self.theirs(user, browser, &["--version"]);
        let said = self.output(command, true).await?;
        // `setsid` did not start it: that is not a browser that lacks nothing.
        if user.is_some() && said.starts_with("setsid: ") {
            let why = said.lines().next().unwrap_or_default();
            return Err(Unasked::Failed(why.to_owned()));
        }
        let marker = "error while loading shared libraries: ";
        let Some((_, after)) = said.split_once(marker) else {
            return Ok(Vec::new());
        };
        let first = after
            .split(|at: char| at == ':' || at.is_whitespace())
            .next()
            .unwrap_or_default();
        if first.is_empty() {
            return Ok(Vec::new());
        }
        // Without an answer of `ldd`, the loader's one name stands for them.
        let listed = match (self.program("ldd"), browser.to_str()) {
            (Some(ldd), Some(browser)) => {
                let command = self.theirs(user, &ldd, &[browser]);
                self.output(command, true).await.unwrap_or_default()
            }
            _ => String::new(),
        };
        let missing: Vec<String> = listed
            .lines()
            .filter_map(|line| line.trim_start().strip_suffix(" => not found"))
            .filter(|name| !name.is_empty() && !name.contains(char::is_whitespace))
            .map(str::to_owned)
            .collect();
        Ok(if missing.is_empty() {
            vec![first.to_owned()]
        } else {
            missing
        })
    }

    /// The names among `names` that apt has a version of.
    async fn apt_offers(&self, names: &[&str]) -> Vec<String> {
        let Some(program) = self.program("apt-cache") else {
            return Vec::new();
        };
        let mut args = vec!["policy"];
        args.extend(names);
        let mut command = self.command(&program, &args);
        command.env("LC_ALL", "C");
        // Without an answer every package is asked for by its first name.
        let policy = self.output(Ok(command), false).await.unwrap_or_default();
        let mut offered = Vec::new();
        let mut current = None;
        for line in policy.lines() {
            let header = line
                .strip_suffix(':')
                .filter(|header| !header.is_empty() && !header.contains(char::is_whitespace));
            if let Some(header) = header {
                // `libx11-6:amd64:` is the package before the second colon.
                current = header.split(':').next();
                continue;
            }
            let candidate = line
                .starts_with(char::is_whitespace)
                .then(|| line.trim_start().strip_prefix("Candidate:"))
                .flatten()
                .and_then(|rest| rest.split_whitespace().next());
            if let (Some(package), Some(candidate)) = (current, candidate)
                && candidate != "(none)"
            {
                offered.push(package.to_owned());
            }
        }
        offered
    }

    /// The command that runs this setup as root, as the server's machine would
    /// type it: `sudo` forgets the user's `PATH`.
    fn root_command(&self, args: &[&str]) -> String {
        let under = |directory: &str| self.executable.starts_with(directory);
        let system = ROOT_PATHS.iter().any(|directory| under(directory));
        let path = self.var("PATH").unwrap_or_default();
        let on_path = std::env::split_paths(path)
            .map(|directory| directory.join("talia"))
            .find(|file| {
                std::fs::metadata(file)
                    .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
            });
        let ours = on_path.filter(|found| {
            let real = |file: &Path| std::fs::canonicalize(file).ok();
            real(found).is_some_and(|found| Some(found) == real(&self.executable))
        });
        let (program, launcher) = match ours {
            Some(found) => {
                let relative = !path.is_empty()
                    && path.split(':').any(|entry| !Path::new(entry).is_absolute());
                let hidden = system
                    && !ROOT_PATHS
                        .iter()
                        .any(|directory| found.parent() == Some(Path::new(directory)));
                if relative || hidden {
                    let found = std::path::absolute(&found).unwrap_or(found);
                    (shell_word(&found.to_string_lossy()), false)
                } else {
                    ("talia".to_owned(), false)
                }
            }
            None => (shell_word(&self.executable.to_string_lossy()), true),
        };
        let mut command = format!("{program} browser setup");
        for arg in args {
            command.push(' ');
            command.push_str(&shell_word(arg));
        }
        if launcher || system {
            format!("sudo {command}")
        } else {
            format!("sudo env \"PATH=$PATH\" {command}")
        }
    }
}

/// One command that changes the machine: what is shown is what is run.
struct Step {
    /// What it does, for when it fails.
    name: &'static str,
    program: PathBuf,
    args: Vec<String>,
}

impl Step {
    fn shown(&self) -> String {
        let mut line = shell_word(&self.program.to_string_lossy());
        for arg in &self.args {
            line.push(' ');
            line.push_str(&shell_word(arg));
        }
        line
    }
}

/// Says what is about to be done as root, and asks. Anything but a yes ends the
/// command with `refused`.
fn agreed(
    changes: Vec<String>,
    say: &mut (dyn FnMut(String) + Send),
    confirm: &mut (dyn FnMut() -> bool + Send),
    refused: &str,
) -> Result<(), Failure> {
    let listed = changes.join("\n  ");
    say(format!("Setup runs these as root:\n\n  {listed}\n"));
    if confirm() {
        Ok(())
    } else {
        Err(Failure::new(refused))
    }
}

/// Asks in the terminal. No answer at all is a no, so a script has to say yes.
fn answered(input: &mut dyn BufRead, out: &mut dyn Write) -> bool {
    let _ = write!(out, "Go on? [y/N] ");
    let _ = out.flush();
    let mut answer = String::new();
    let read = input.read_line(&mut answer);
    read.is_ok_and(|read| read > 0) && crate::doctor::yes(&answer, false)
}

/// Whether nobody but root can have put `file` where it is: every part of its
/// path, and of what that leads to, is root's, and only root can write it.
fn only_roots(file: &Path) -> bool {
    let kept = |path: &Path| {
        std::fs::symlink_metadata(path).is_ok_and(|part| {
            // A link's own mode says nothing.
            part.uid() == 0 && (part.is_symlink() || part.mode() & 0o022 == 0)
        })
    };
    std::fs::canonicalize(file).is_ok_and(|real| file.ancestors().chain(real.ancestors()).all(kept))
}

/// `value` as one word of a POSIX shell.
fn shell_word(value: &str) -> String {
    let plain = |at: char| at.is_ascii_alphanumeric() || "_@%+=:,./-".contains(at);
    if !value.is_empty() && value.chars().all(plain) {
        return value.to_owned();
    }
    format!("'{}'", value.replace('\'', r#"'"'"'"#))
}

/// The first browser installed below the server's data.
fn installed_browser(base_dir: &Path) -> Result<Option<PathBuf>, String> {
    let sorted = |folder: &Path| -> Result<Vec<PathBuf>, String> {
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(format!("{}: {error}", folder.display())),
        };
        let mut found: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        found.retain(|path| path.is_dir());
        found.sort();
        Ok(found)
    };
    for platform in sorted(&base_dir.join("tools/chrome-headless-shell"))? {
        for version in sorted(&platform)? {
            let browser = version.join("chrome-headless-shell");
            if browser.exists() {
                return Ok(Some(browser));
            }
        }
    }
    Ok(None)
}

/// Does what [`Host`] needs. `base_dir` is the data the server's browser is in,
/// `named` whether the command line named it.
async fn setup(
    host: &Host<'_>,
    base_dir: &Path,
    named: bool,
    say: &mut (dyn FnMut(String) + Send),
    confirm: &mut (dyn FnMut() -> bool + Send),
) -> Result<(), Failure> {
    if !host.linux {
        say("Nothing to set up: talia's browser runs as is on this system.".to_owned());
        return Ok(());
    }
    let folder = base_dir.to_string_lossy();
    // sudo resets the environment, so a chosen home has to be on the command line.
    let args: &[&str] = if named { &["--base-dir", &folder] } else { &[] };
    let command = host.root_command(args);
    // Root, unless sudo came from another user, is likely the server's own account.
    let own_root = host.root && host.var("SUDO_USER").unwrap_or("root") == "root";
    let sandbox_off = host.var("T3CODE_SERVER_BROWSER_SANDBOX") == Some("0");
    let root_warning = (own_root && !sandbox_off).then_some(AS_ROOT);

    let restricted = std::fs::read_to_string(host.top.join(USERNS_RESTRICTION))
        .is_ok_and(|value| talia_prims::js::trim(&value) == "1");
    let ours = host.top.join(PROFILE);
    let theirs = host.top.join(T3_PROFILE);
    // A write that broke off leaves a part of the text, which is written anew.
    let broken = std::fs::read(&ours).is_ok_and(|text| {
        text.len() < PROFILE_TEXT.len() && PROFILE_TEXT.as_bytes().starts_with(&text)
    });
    let ours_there = ours.exists() && !broken;
    let on_disk = ours_there || theirs.exists();
    let profile = if !ours_there && theirs.exists() {
        theirs
    } else {
        ours
    };
    let shown = profile.display();
    // The kernel can lack a profile that is on disk, as on a host restored from
    // an image, and only root can read the loaded list, so root reloads it on
    // every run.
    let needs_profile = restricted && (host.root || !on_disk);
    let reload_hint = if restricted && !host.root {
        format!(
            "\nIf the browser still reports a blocked sandbox, the AppArmor profile at {shown} is \
             not loaded. To load it, run:\n\n  {command}\n"
        )
    } else {
        String::new()
    };

    // What cannot be checked is said, and the host then not called ready.
    let mut unchecked = Vec::new();
    let browser = installed_browser(base_dir).unwrap_or_else(|why| {
        unchecked.push(format!("for the browser, {why}"));
        None
    });
    let mut missing = Vec::new();
    if let Some(browser) = &browser {
        match host.missing_libraries(browser).await {
            Ok(found) => missing = found,
            Err(why) => {
                unchecked.push(format!("the browser at {}: {why}", browser.display()));
            }
        }
    }
    let user = host
        .data_owner(browser.as_deref().unwrap_or(base_dir))
        .await;
    let font = match &user {
        Ok(user) => host.font_available(user.as_ref()).await,
        Err(why) => Err(Unasked::Failed(why.to_string())),
    };
    let needs_fonts = match font {
        Ok(found) => !found,
        Err(why) => {
            unchecked.push(format!("for fonts: {why}"));
            false
        }
    };
    for what in &unchecked {
        say(format!("Could not check {what}."));
    }
    let unchecked = !unchecked.is_empty();
    let has_apt = host.top.join(APT).exists();
    let listed = missing.join(", ");

    if !needs_profile && missing.is_empty() && !needs_fonts {
        let ready = if browser.is_some() {
            "This host is ready for talia's browser."
        } else {
            "Chrome's sandbox is allowed here. talia's browser installs on first use; if it then \
             reports missing libraries, run this again."
        };
        let ready = format!("{ready}{reload_hint}");
        return verdict(say, root_warning, ready, unchecked);
    }

    if !host.root {
        if needs_profile {
            say(format!(
                "This host blocks the sandbox talia's browser runs in. Setup installs an \
                 AppArmor profile at {shown} that allows it."
            ));
        }
        if !missing.is_empty() {
            say(format!(
                "talia's browser is missing {listed}; setup installs them."
            ));
        }
        if needs_fonts {
            say(
                "talia's browser needs fontconfig and system fonts; setup installs them."
                    .to_owned(),
            );
        }
        say(format!("\nThis needs root. Run:\n\n  {command}\n"));
        return Ok(());
    }

    let install = !missing.is_empty() || needs_fonts;
    let load = if needs_profile {
        let path = profile.to_string_lossy();
        let args = ["-r", &path];
        Some(host.step("load the AppArmor profile", "apparmor_parser", &args)?)
    } else {
        None
    };
    let update = if install && has_apt {
        Some(host.step("refresh the package lists", "apt-get", &["update"])?)
    } else {
        None
    };

    if load.is_some() || update.is_some() {
        let mut changes = Vec::new();
        // A profile that is there may carry an administrator's edits, so it is
        // loaded as it is.
        if needs_profile && !on_disk {
            changes.push(format!("write {shown}:"));
            changes.extend(PROFILE_TEXT.lines().map(|line| format!("    {line}")));
        }
        changes.extend(load.iter().chain(&update).map(Step::shown));
        agreed(changes, say, confirm, "Nothing was changed.")?;
    }

    if let Some(load) = &load {
        if !on_disk {
            write_profile(&profile)
                .map_err(|error| Failure::new(format!("Could not write {shown}: {error}")))?;
        }
        if let Err(failure) = host.run(load).await {
            // A profile this run wrote and nobody can load would be taken for
            // an administrator's by the next.
            if !on_disk {
                let _ = std::fs::remove_file(&profile);
            }
            return Err(failure);
        }
        let done = if on_disk {
            "Reloaded"
        } else {
            "Wrote and loaded"
        };
        say(format!(
            "{done} the AppArmor profile at {shown} that allows Chrome's sandbox for talia's \
             browser."
        ));
    }

    if install && !has_apt {
        if !missing.is_empty() {
            say(format!(
                "talia's browser is missing {listed}. Install them with your package manager, \
                 then run this again."
            ));
        }
        if needs_fonts {
            say(
                "talia's browser needs fontconfig and system fonts. Install them with your \
                 package manager, then run this again."
                    .to_owned(),
            );
        }
        return Ok(());
    }

    if let Some(update) = &update {
        host.run(update).await?;
        let flags = ["install", "-y", "--no-install-recommends"];
        let libraries = if missing.is_empty() {
            None
        } else {
            let either: Vec<&str> = PACKAGES
                .iter()
                .filter(|names| names.len() > 1)
                .flat_map(|names| names.iter().copied())
                .collect();
            let offered = host.apt_offers(&either).await;
            let mut args = flags.to_vec();
            args.extend(PACKAGES.iter().filter_map(|names| {
                let offers = |name: &&&str| offered.iter().any(|package| package == **name);
                names.iter().find(offers).or(names.first()).copied()
            }));
            Some(host.step("install the browser's libraries", "apt-get", &args)?)
        };
        let fonts = if needs_fonts {
            let mut args = flags.to_vec();
            args.extend(FONT_PACKAGES);
            Some(host.step("install the browser's fonts", "apt-get", &args)?)
        } else {
            None
        };
        let changes = libraries.iter().chain(&fonts).map(Step::shown).collect();
        agreed(changes, say, confirm, "Nothing was installed.")?;

        if let Some(libraries) = &libraries {
            host.run(libraries).await?;
            say("Installed the browser's libraries.".to_owned());
        }
        if let Some(fonts) = &fonts {
            host.run(fonts).await?;
            // The data's owner was read before the install.
            let user = user.as_ref().ok().and_then(Option::as_ref);
            let found = host
                .font_available(user)
                .await
                .map_err(|why| Failure::new(format!("Could not check for fonts: {why}.")))?;
            if !found {
                say(
                    "Font packages are installed, but Fontconfig still finds no system font. \
                     Check its configuration and run setup again."
                        .to_owned(),
                );
                return Ok(());
            }
            say(
                "Installed the browser's fonts. Restart the talia server if browser tabs were \
                 already open."
                    .to_owned(),
            );
        }
    }

    let ready = "This host is ready for talia's browser.".to_owned();
    verdict(say, root_warning, ready, unchecked)
}

/// How a setup that leaves nothing to install ends.
fn verdict(
    say: &mut (dyn FnMut(String) + Send),
    root_warning: Option<&str>,
    ready: String,
    unchecked: bool,
) -> Result<(), Failure> {
    if let Some(warning) = root_warning {
        say(warning.to_owned());
    }
    if unchecked {
        return Err(Failure::new(
            "Not everything could be checked, so this host may not be ready.",
        ));
    }
    if root_warning.is_none() {
        say(ready);
    }
    Ok(())
}

/// Writes talia's profile whole or not at all. AppArmor passes over a name that
/// starts with a dot.
fn write_profile(profile: &Path) -> std::io::Result<()> {
    let new = profile.with_file_name(".talia-chrome-headless-shell.new");
    let written = std::fs::write(&new, PROFILE_TEXT).and_then(|()| std::fs::rename(&new, profile));
    if written.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    written
}

/// Under `sudo`, data that was not named is the invoking user's.
async fn sudo_base_dir(host: &Host<'_>) -> Result<Option<PathBuf>, Failure> {
    let Some(user) = host.var("SUDO_USER") else {
        return Ok(None);
    };
    let entry = host.passwd(user).await.unwrap_or_default();
    let home = talia_prims::js::trim(&entry).split(':').nth(5);
    // Root's own data would be looked at, and called ready, in its place.
    let home = home.filter(|home| !home.is_empty()).ok_or_else(|| {
        Failure::new(format!(
            "Could not look up {user}'s home. Run this again with --base-dir <the server's data>."
        ))
    })?;
    Ok(Some(Path::new(home).join(".talia")))
}

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    let executable = std::env::current_exe()
        .map_err(|error| Failure::new(format!("Could not find this program: {error}")))?;
    let host = Host {
        linux: cfg!(target_os = "linux"),
        root: rustix::process::getuid().is_root(),
        terminal: std::io::stdin().is_terminal(),
        env: std::env::vars_os().collect(),
        top: PathBuf::from("/"),
        executable,
        clock: &*around.env.clock,
    };
    let named = line.get("base-dir");
    let invoking = match named {
        None => sudo_base_dir(&host).await?,
        Some(_) => None,
    };
    let base_dir = match invoking {
        Some(base_dir) => base_dir,
        None => crate::server::data_dir(around, named)?,
    };
    let mut say = |said: String| crate::print(&said);
    let mut confirm = || answered(&mut std::io::stdin().lock(), &mut std::io::stdout());
    setup(&host, &base_dir, named.is_some(), &mut say, &mut confirm).await
}

#[cfg(test)]
mod tests;
