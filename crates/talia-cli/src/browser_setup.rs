//! `talia browser setup` (`cli/browser.ts`, `preview/PreviewBrowserHost.ts`):
//! what this Linux machine needs before the server's browser can run, and, as
//! root, doing it.
//!
//! **What changes the machine, and only as root**: an AppArmor profile is
//! written and loaded, and `apt-get` installs libraries and fonts. All of it is
//! in [`setup`], which shows the commands first and asks. Without root it only
//! says what is missing and the command to run; talia never runs `sudo`. What
//! to do comes from [`Host`] alone, which a test makes up.

use std::ffi::OsString;
use std::io::{BufRead as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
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
    /// The command's environment, which is also that of what it runs.
    env: Vec<(OsString, OsString)>,
    /// `/`, but for a test.
    top: PathBuf,
    /// This program.
    executable: PathBuf,
    clock: &'a dyn Clock,
}

impl Host<'_> {
    fn var(&self, name: &str) -> Option<&str> {
        let found = self.env.iter().find(|(known, _)| known == name);
        found.and_then(|(_, value)| value.to_str())
    }

    /// `program` with the command's environment. As root, one named without a
    /// folder comes from the system's: the command `sudo` is given may carry
    /// the user's `PATH`.
    fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .envs(self.env.iter().map(|(name, value)| (name, value)));
        if self.root {
            let system = ROOT_PATHS
                .iter()
                .map(|folder| self.top.join(folder.trim_start_matches('/')));
            if let Ok(path) = std::env::join_paths(system) {
                command.env("PATH", path);
            }
        }
        command
    }

    /// [`Self::command`] for what needs no root and reads the user's files:
    /// under `sudo` it runs as whoever called it.
    fn as_caller(&self, program: &str, args: &[&str]) -> Command {
        let mut command = self.command(program, args);
        let id = |name: &str| self.var(name)?.parse::<u32>().ok();
        if let (true, Some(uid), Some(gid)) = (self.root, id("SUDO_UID"), id("SUDO_GID")) {
            command.uid(uid).gid(gid);
        }
        command
    }

    /// What a program prints, whatever it ends with; nothing when it cannot be
    /// run or takes too long.
    async fn output(&self, mut command: Command, with_errors: bool) -> String {
        command.stdin(Stdio::null()).kill_on_drop(true);
        if !with_errors {
            command.stderr(Stdio::null());
        }
        let ran = talia_prims::timeout(self.clock, ASKED, command.output()).await;
        let Some(Ok(output)) = ran else {
            return String::new();
        };
        let mut said = String::from_utf8_lossy(&output.stdout).into_owned();
        if with_errors {
            said.push_str(&String::from_utf8_lossy(&output.stderr));
        }
        said
    }

    /// Runs a step that changes the machine, on this terminal.
    async fn run(&self, step: &Step) -> Result<(), Failure> {
        let Step {
            name,
            program,
            args,
        } = step;
        let failed = |detail: String| Failure::new(format!("Could not {name}: {detail}"));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let status = self.command(program, &args).status().await;
        match status {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(failed(match status.code() {
                Some(code) => format!("{program} exited with {code}"),
                None => format!("{program} was ended by a signal"),
            })),
            Err(error) => Err(failed(error.to_string())),
        }
    }

    /// `false` without fontconfig too: there is no `fc-match` then.
    async fn font_available(&self) -> bool {
        let command = self.command("fc-match", &["--format=%{file}", "sans-serif"]);
        !talia_prims::js::trim(&self.output(command, false).await).is_empty()
    }

    /// The libraries the browser does not find. Asked of the browser itself:
    /// `ldd` can report misses that a loader of its own provides.
    async fn missing_libraries(&self, browser: &Path) -> Vec<String> {
        let Some(program) = browser.to_str() else {
            return Vec::new();
        };
        let said = self
            .output(self.as_caller(program, &["--version"]), true)
            .await;
        let marker = "error while loading shared libraries: ";
        let Some((_, after)) = said.split_once(marker) else {
            return Vec::new();
        };
        let first = after
            .split(|at: char| at == ':' || at.is_whitespace())
            .next()
            .unwrap_or_default();
        if first.is_empty() {
            return Vec::new();
        }
        let listed = self.output(self.as_caller("ldd", &[program]), true).await;
        let missing: Vec<String> = listed
            .lines()
            .filter_map(|line| line.trim_start().strip_suffix(" => not found"))
            .filter(|name| !name.is_empty() && !name.contains(char::is_whitespace))
            .map(str::to_owned)
            .collect();
        if missing.is_empty() {
            vec![first.to_owned()]
        } else {
            missing
        }
    }

    /// The names among `names` that apt has a version of.
    async fn apt_offers(&self, names: &[&str]) -> Vec<String> {
        let mut args = vec!["policy"];
        args.extend(names);
        let mut command = self.command("apt-cache", &args);
        command.env("LC_ALL", "C");
        let policy = self.output(command, false).await;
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
    program: &'static str,
    args: Vec<String>,
}

impl Step {
    fn new(name: &'static str, program: &'static str, args: &[&str]) -> Self {
        let args = args.iter().map(|&arg| arg.to_owned()).collect();
        Self {
            name,
            program,
            args,
        }
    }

    fn shown(&self) -> String {
        let mut line = self.program.to_owned();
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

/// `value` as one word of a POSIX shell.
fn shell_word(value: &str) -> String {
    let plain = |at: char| at.is_ascii_alphanumeric() || "_@%+=:,./-".contains(at);
    if !value.is_empty() && value.chars().all(plain) {
        return value.to_owned();
    }
    format!("'{}'", value.replace('\'', r#"'"'"'"#))
}

/// The first browser installed below the server's data.
fn installed_browser(base_dir: &Path) -> Option<PathBuf> {
    let sorted = |folder: &Path| {
        let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default();
        found.retain(|path| path.is_dir());
        found.sort();
        found
    };
    sorted(&base_dir.join("tools/chrome-headless-shell"))
        .iter()
        .flat_map(|platform| sorted(platform))
        .map(|version| version.join("chrome-headless-shell"))
        .find(|browser| browser.exists())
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
    let on_disk = ours.exists() || theirs.exists();
    let profile = if !ours.exists() && theirs.exists() {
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
    let browser = installed_browser(base_dir);
    let missing = match &browser {
        Some(browser) => host.missing_libraries(browser).await,
        None => Vec::new(),
    };
    let needs_fonts = !host.font_available().await;
    let has_apt = host.top.join(APT).exists();
    let listed = missing.join(", ");

    if !needs_profile && missing.is_empty() && !needs_fonts {
        say(match root_warning {
            Some(warning) => warning.to_owned(),
            None => {
                let ready = if browser.is_some() {
                    "This host is ready for talia's browser."
                } else {
                    "Chrome's sandbox is allowed here. talia's browser installs on first use; if \
                     it then reports missing libraries, run this again."
                };
                format!("{ready}{reload_hint}")
            }
        });
        return Ok(());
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
    let load = needs_profile.then(|| {
        let path = profile.to_string_lossy();
        Step::new(
            "load the AppArmor profile",
            "apparmor_parser",
            &["-r", &path],
        )
    });
    let update = (install && has_apt)
        .then(|| Step::new("refresh the package lists", "apt-get", &["update"]));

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
            std::fs::write(&profile, PROFILE_TEXT)
                .map_err(|error| Failure::new(format!("Could not write {shown}: {error}")))?;
        }
        host.run(load).await?;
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
            Some(Step::new(
                "install the browser's libraries",
                "apt-get",
                &args,
            ))
        };
        let fonts = needs_fonts.then(|| {
            let mut args = flags.to_vec();
            args.extend(FONT_PACKAGES);
            Step::new("install the browser's fonts", "apt-get", &args)
        });
        let changes = libraries.iter().chain(&fonts).map(Step::shown).collect();
        agreed(changes, say, confirm, "Nothing was installed.")?;

        if let Some(libraries) = &libraries {
            host.run(libraries).await?;
            say("Installed the browser's libraries.".to_owned());
        }
        if let Some(fonts) = &fonts {
            host.run(fonts).await?;
            if !host.font_available().await {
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

    say(root_warning
        .unwrap_or("This host is ready for talia's browser.")
        .to_owned());
    Ok(())
}

/// Under `sudo`, data that was not named is the invoking user's.
async fn sudo_base_dir(host: &Host<'_>) -> Option<PathBuf> {
    let user = host.var("SUDO_USER")?;
    let entry = host
        .output(host.command("getent", &["passwd", user]), false)
        .await;
    let home = talia_prims::js::trim(&entry).split(':').nth(5);
    let home = home.filter(|home| !home.is_empty())?;
    Some(Path::new(home).join(".talia"))
}

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    let executable = std::env::current_exe()
        .map_err(|error| Failure::new(format!("Could not find this program: {error}")))?;
    let host = Host {
        linux: cfg!(target_os = "linux"),
        root: rustix::process::getuid().is_root(),
        env: std::env::vars_os().collect(),
        top: PathBuf::from("/"),
        executable,
        clock: &*around.env.clock,
    };
    let named = line.get("base-dir");
    let invoking = match named {
        None => sudo_base_dir(&host).await,
        Some(_) => None,
    };
    let base_dir = match invoking {
        Some(base_dir) => base_dir,
        None => crate::server::data_dir(around, named)?,
    };
    let mut say = |said: String| crate::print(&said);
    // No answer at all is a no, so a script has to say yes: `yes | …`.
    let mut confirm = || {
        let mut out = std::io::stdout();
        let _ = write!(out, "Go on? [y/N] ");
        let _ = out.flush();
        let mut answer = String::new();
        let read = std::io::stdin().lock().read_line(&mut answer);
        read.is_ok_and(|read| read > 0) && crate::doctor::yes(&answer, false)
    };
    setup(&host, &base_dir, named.is_some(), &mut say, &mut confirm).await
}

#[cfg(test)]
mod tests;
