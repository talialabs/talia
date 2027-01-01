//! `talia service`: the server as a service of the user, which starts by itself
//! and comes back after a crash: of systemd, or of launchd on a Mac. Upstream:
//! `cli/service.ts` and `cloud/bootService.ts`.
//!
//! **What this changes on the machine**: one unit file, that it is enabled, and
//! whether it runs; `update` also the installed version, as `scripts/install`
//! does, and `talia update` fetches one first (`fetch.rs`). `talia install` adds a command and `talia uninstall` removes all of it.
//! Only `protect` uses `sudo` and adds settings to units of others, after
//! it has shown them.

mod ahead;
mod by_hand;
mod called;
mod command;
mod ensure;
mod feature;
mod fetch;
mod github;
mod journal;
mod launchd;
mod manager;
mod press;
mod progress;
mod protect;
mod release;
mod server;
mod staging;
mod systemd;
mod unit;
mod up;
mod update;
mod waiting;

use std::ffi::OsString;
use std::io::Write as _;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use talia_prims::{Clock, DateTimeUtc};

pub use crate::ahead::SPEAKS;
pub use crate::by_hand::{Process, Serves, Start, TakeOver};
pub use crate::called::Called;
pub use crate::command::misplaced;
pub use crate::ensure::{Ensured, ensure};
pub use crate::feature::SelfUpdateFeature;
pub use crate::fetch::Fetch;
pub use crate::github::Token;
use crate::manager::{Manager, State};
pub use crate::progress::Terminal;
pub use crate::protect::Protect;
pub use crate::release::Channel;
pub use crate::server::{Running, record as server_of};
use crate::systemd::Systemd;
pub use crate::systemd::is_inside;
use crate::unit::EVERYWHERE;
pub use crate::unit::{ENVIRONMENT_FILE, LABEL, UNIT, output_file};
pub use crate::up::{Choice, Connect, Doing, Link, Picked, Up};
pub use crate::update::PATIENCE as NEW_VERSION_PATIENCE;

/// Where `scripts/install` puts the version in use, below the home. It is a
/// link, and the service runs through it: a restart takes what it points to.
const APP: &str = ".local/share/talia-app";

/// What a talia is called with for the last migration that it brings: `update`
/// asks the new version before anything stops.
pub const LAST_MIGRATION: [&str; 2] = ["service", "last-migration"];

/// The look of the app's switch, of which only a version that watches Funnel
/// knows.
const TAILSCALE: [&str; 2] = ["service", "tailscale"];

/// How often a server that starts is looked at, and for how long. One that
/// changes a large database goes on after that.
const LOOK: Duration = Duration::from_millis(500);
const PATIENCE: u32 = 120;
/// How often in a row the manager may not answer meanwhile, on a machine that
/// has much to do. Each time takes up to 20 seconds.
const SILENCE: u32 = 30;

/// What agents and their tools read, and people export in a shell.
const OF_THE_SHELL: &[&str] = &[
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CODEX_HOME",
    "OPENAI_API_KEY",
    "GH_TOKEN",
    "NODE_EXTRA_CA_CERTS",
    "GITHUB_TOKEN",
    // Without it the proxies below are for the agents only.
    "NODE_USE_ENV_PROXY",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
];

/// Why nothing was done, or what went wrong, for the person who asked.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Refused(String);

/// The https port of `--tailscale-serve` that nobody has to name.
const USUAL_SERVE_PORT: u16 = 443;

/// What the service starts the server with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    pub base_dir: PathBuf,
    pub host: String,
    /// `--lan`: on every address, for the private network only. It takes the
    /// place of `host`, which then says where that listens.
    pub lan: bool,
    /// Always one port, so that the address stays the same.
    pub port: u16,
    /// `--tailscale-serve`: published over https on the tailnet, at this port.
    pub tailscale_serve: Option<u16>,
    /// As it was named, links unresolved: after an update it is the new
    /// version's folder.
    pub static_dir: Option<PathBuf>,
    pub log_level: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Install(Install),
    Status,
    /// Publishes the service that is installed for this data folder over https on
    /// the tailnet, at this port, or no longer, and restarts it. Nothing else of it
    /// changes. For the app on this computer.
    Tailscale {
        base_dir: PathBuf,
        port: Option<u16>,
    },
    Restart,
    Stop,
    Uninstall,
    /// To the package in this folder.
    Update(PathBuf),
    /// `talia update`: to the newest release.
    Fetch(Fetch),
    /// The end of the update with this id that somebody pressed for: only a
    /// server asks for it (`press.rs`).
    Finish(String),
    /// The same for a server that somebody started by hand, with this data
    /// folder (`by_hand.rs`).
    FinishByHand {
        id: String,
        base_dir: PathBuf,
    },
    /// The end of an update over SSH: only the app's script asks for it.
    TakeOver(TakeOver),
    /// The rest of an update of the server with this data folder, whose program
    /// was killed: the same.
    FinishLeft {
        base_dir: PathBuf,
    },
    /// Keep the server's memory when agents fill the machine's.
    Protect(Protect),
    /// `talia install`: the command `talia`.
    AddCommand,
    /// `talia uninstall`: the service, the command and every version.
    RemoveAll {
        yes: bool,
    },
    /// `talia up`: who can reach the service, and the service if there is none.
    Up(Up),
    /// `talia status`, for the data in this folder.
    Overview {
        base_dir: PathBuf,
        json: bool,
    },
}

/// What came of a question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Said(bool),
    /// Somebody was there and gave none.
    Left,
    /// There is no terminal.
    Nobody,
}

/// What the commands see of the machine.
#[derive(Clone)]
pub struct Around {
    /// The services are launchd's: a Mac.
    pub launchd: bool,
    pub clock: Arc<dyn Clock>,
    /// The kernel's monotonic clock, which systemd's times are of.
    pub since_boot: fn() -> Duration,
    pub home: PathBuf,
    /// `XDG_CONFIG_HOME`, if it is a full path.
    pub config_home: Option<PathBuf>,
    /// `XDG_RUNTIME_DIR`. None: the usual one, if it is there.
    pub runtime_dir: Option<PathBuf>,
    pub uid: u32,
    /// `/`, below which are the machine's units, `/proc` and `/sys`.
    pub root: PathBuf,
    /// Run with `sudo` by another user.
    pub sudo: bool,
    /// Whether the control group of this process is the service's. launchd has
    /// none: there its parents say it.
    pub inside: bool,
    /// The server that an update replaces, when no service manager runs it.
    pub by_hand: Option<Arc<Process>>,
    /// Where `systemctl`, `launchctl` and the like are looked for. None: the `PATH` of
    /// this process.
    pub path: Option<OsString>,
    /// `SHELL` and `ZDOTDIR`.
    pub shell: Option<PathBuf>,
    pub zdotdir: Option<PathBuf>,
    /// The names of the variables that are set.
    pub variables: Vec<String>,
    /// `NODE_OPTIONS` switches the environment's proxy on, as
    /// `NODE_USE_ENV_PROXY=1` does.
    pub proxy_by_option: bool,
    /// What the package of a program says it is.
    pub version_of: fn(&Path) -> String,
    /// How Talia Connect is for a data folder; None in a talia without it.
    pub connect: fn(&Path) -> Option<Connect>,
    /// Turns that on and off, for `talia up`.
    pub link: Arc<dyn Link>,
    /// The address other devices reach a server at, by its host, its port and
    /// whether it serves the private network (`--lan`).
    pub address: fn(&str, u16, bool) -> String,
    /// What to know when others than this machine reach a server, by its host
    /// and `--lan`.
    pub exposure: fn(&str, bool) -> Option<String>,
    /// Hears what is waited for.
    pub progress: fn(&str),
    /// Asks a question, with the answer of an empty line.
    pub ask: fn(&str, bool) -> Answer,
    /// Asks which of some ways are to be open.
    pub choose: fn(&str, &[Choice]) -> Picked,
    /// How often a new version is looked at before it counts as one that does
    /// not get ready: [`NEW_VERSION_PATIENCE`], but in tests.
    pub patience: u32,
    /// The system and the processor, by Rust's names.
    pub machine: (&'static str, &'static str),
    /// What the package of this program says it is, and the program's file.
    pub own: String,
    pub program_file: Option<PathBuf>,
    /// Where progress is drawn, and how.
    pub write: fn(&str),
    pub terminal: Option<Terminal>,
    /// Ends when somebody wants this to stop, with Ctrl+C for example. It
    /// counts from when it is asked for.
    pub interrupted: fn() -> Interrupted,
    /// SECURITY: for tests alone: a server in the place of GitHub, over plain
    /// HTTP. No option and no variable sets it.
    pub stand_in: Option<String>,
}

pub type Interrupted = Pin<Box<dyn Future<Output = ()>>>;

impl Around {
    fn program(&self) -> PathBuf {
        self.home.join(APP).join("talia")
    }

    /// A command of the installed talia, or of this one where none is, as
    /// somebody would type it. `words` has the data folder where that is needed.
    fn command(&self, words: &str) -> String {
        let path = command::search_path(self);
        let program = called::installed_or(&self.home, &path, self.program_file.as_deref());
        format!("{program} {words}")
    }

    /// Whether this is not `sudo`.
    ///
    /// # Errors
    /// When it is: every command here refuses that.
    pub fn refuse_root(&self) -> Result<(), Refused> {
        match self.sudo {
            false => Ok(()),
            true => Err(Refused(
                "Run this as yourself, without sudo: what it makes would be root's otherwise."
                    .to_owned(),
            )),
        }
    }

    /// The options as somebody would type them, for `serve` or for `service
    /// install`.
    pub(crate) fn words(&self, options: &Install) -> String {
        let mut words = format!(" --port {}", options.port);
        if options.lan {
            words.push_str(" --lan");
        } else if options.host != "127.0.0.1" {
            words.push_str(&format!(" --host {}", options.host));
        }
        if let Some(port) = options.tailscale_serve {
            words.push_str(" --tailscale-serve");
            if port != USUAL_SERVE_PORT {
                words.push_str(&format!(" --tailscale-serve-port {port}"));
            }
        }
        words.push_str(&self.folder_words(options));
        if let Some(folder) = &options.static_dir {
            words.push_str(&format!(" --static-dir {}", shown(&self.home, folder)));
        }
        if let Some(level) = &options.log_level {
            words.push_str(&format!(" --log-level {level}"));
        }
        words
    }

    /// What to add when the service serves a web app from beside the versions
    /// that was built for another upstream than the version in `version`.
    pub(crate) fn web_app_note(&self, options: &Install, version: &Path) -> String {
        let pin = |folder: &Path| {
            let text = std::fs::read_to_string(folder.join(".talia-upstream-commit")).ok()?;
            Some(text.trim().to_owned()).filter(|pin| !pin.is_empty())
        };
        let app = self.home.join(APP);
        let outside = options.static_dir.as_deref();
        let outside = outside.filter(|folder| !folder.starts_with(&app));
        match outside.and_then(|web| Some((web, pin(web)?, pin(&version.join("web"))?))) {
            Some((web, theirs, ours)) if theirs != ours => format!(
                "Note: the web app in {} was built for another version of upstream than this \
                 talia, and an update does not renew it.\n",
                shown(&self.home, web)
            ),
            _ => String::new(),
        }
    }

    /// The option that names the data folder, unless it is the usual one.
    fn folder_words(&self, options: &Install) -> String {
        folder_option(&self.home, &options.base_dir)
    }
}

/// Does what was asked and gives what to tell.
pub async fn run(command: Command, around: &Around) -> Result<String, Refused> {
    around.refuse_root()?;
    match command {
        Command::AddCommand => return command::put(around),
        Command::RemoveAll { yes } => return command::uninstall(around, yes).await,
        Command::Fetch(fetch) => return fetch::run(&fetch, around).await,
        Command::Finish(id) => return press::finish(&id, around).await,
        Command::FinishByHand { id, base_dir } => {
            return by_hand::finish(&id, &base_dir, around).await;
        }
        Command::TakeOver(ask) => return by_hand::take_over(&ask, around).await,
        Command::FinishLeft { base_dir } => return by_hand::finish_left(&base_dir, around).await,
        _ => {}
    }
    let installs = matches!(command, Command::Install(_) | Command::Up(_));
    let reached = Manager::reach_or_wake(around, installs).await;
    let manager = match (reached, &command) {
        (Ok(manager), _) => manager,
        (Err(why), Command::Up(up)) => return up::up_without(up, around, &why.why).await,
        (Err(why), Command::Overview { base_dir, json }) => {
            return up::status_without(base_dir, *json, around, &why);
        }
        (Err(why), _) => return Err(why.why),
    };
    let service = Service::new(around, manager).await;
    match command {
        Command::Up(up) => service.up(&up).await,
        Command::Overview { base_dir, json } => service.overview(&base_dir, json).await,
        Command::Install(options) => service.install(&options, true).await,
        Command::Status => service.status().await,
        Command::Tailscale { base_dir, port } => service.tailscale(&base_dir, port).await,
        Command::Restart => service.restart().await,
        Command::Stop => service.stop().await,
        Command::Uninstall => service.uninstall().await,
        Command::Update(package) => service.update(&package).await,
        Command::Protect(protect) => service.protect(protect).await,
        // Above: they do not need a manager.
        Command::AddCommand
        | Command::RemoveAll { .. }
        | Command::Fetch(_)
        | Command::Finish(_)
        | Command::FinishByHand { .. }
        | Command::FinishLeft { .. }
        | Command::TakeOver(_) => Ok(String::new()),
    }
}

/// What there is to know before [`Command::Tailscale`] for this data folder:
/// what becomes of lines of the unit file that are somebody's own. Nothing for a
/// server that no service runs. It changes nothing.
///
/// # Errors
/// Why the service may not be published, if it is to be.
pub async fn before_tailscale(
    base_dir: &Path,
    publishes: bool,
    around: &Around,
) -> Result<Option<String>, Refused> {
    let Ok(manager) = Manager::reach(around).await else {
        return Ok(None);
    };
    let service = Service::new(around, manager).await;
    let installed = service.installed().ok().flatten();
    let Some(before) = installed.filter(|it| it.base_dir == base_dir) else {
        return Ok(None);
    };
    if publishes {
        service.check_watches_funnel().await?;
    }
    let old = std::fs::read_to_string(service.manager.unit()).unwrap_or_default();
    Ok(service.rewritten(&before, &old))
}

/// How a start ended.
enum Started {
    Ready(server::Running),
    /// Not ready when the patience was over.
    Slow,
    Failed(Vec<String>),
}

struct Service<'a> {
    around: &'a Around,
    manager: Manager<'a>,
    /// Whether this process is part of the service, and ends with it.
    inside: bool,
    /// The program of a job that launchd has from a file elsewhere.
    elsewhere: Option<PathBuf>,
}

/// ` --base-dir …` for `base_dir`, or nothing when it is the usual one.
fn folder_option(home: &Path, base_dir: &Path) -> String {
    match base_dir == home.join(".talia") {
        true => String::new(),
        false => format!(" --base-dir {}", shown(home, base_dir)),
    }
}

/// `path` as somebody would type it.
fn shown(home: &Path, path: &Path) -> String {
    let text = match path.strip_prefix(home) {
        Ok(below) => format!("~/{}", below.display()),
        Err(_) => path.display().to_string(),
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+:@~".contains(c);
    if text.chars().all(plain) {
        text
    } else {
        format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
    }
}

/// Whether `host` stands for every address of the machine.
fn is_everywhere(host: &str) -> bool {
    host.is_empty() || [EVERYWHERE, "::"].contains(&host)
}

fn age(millis: i64) -> String {
    let hours = millis / 3_600_000;
    let (count, what) = match hours {
        ..1 => return "less than an hour old".to_owned(),
        1..48 => (hours, "hour"),
        _ => (hours / 24, "day"),
    };
    format!("{count} {what}{} old", if count == 1 { "" } else { "s" })
}

fn one_line(version: &str) -> String {
    version.lines().collect::<Vec<_>>().join(", ")
}

fn indented(lines: &[String]) -> String {
    lines.iter().map(|line| format!("\n  {line}")).collect()
}

impl<'a> Service<'a> {
    async fn new(around: &'a Around, manager: Manager<'a>) -> Self {
        let inside = around.inside || manager.has_below(std::process::id()).await;
        let elsewhere = manager.of_another_home().await;
        Self {
            around,
            manager,
            inside,
            elsewhere,
        }
    }
}

impl Service<'_> {
    /// Whether the process ends with the service.
    async fn has(&self, pid: u32) -> bool {
        let cgroup = self.around.root.join(format!("proc/{pid}/cgroup"));
        std::fs::read_to_string(cgroup).is_ok_and(|cgroup| is_inside(&cgroup))
            || self.manager.has_below(pid).await
            || self
                .manager
                .state()
                .await
                .is_ok_and(|state| state.pid == Some(pid))
    }

    fn program(&self) -> PathBuf {
        self.around.program()
    }

    fn command(&self, words: &str) -> String {
        self.around.command(words)
    }

    /// The command that starts talia again when it has ended.
    fn start_command(&self) -> String {
        match &self.manager {
            Manager::ByHand(detached) => self.command(&detached.command()),
            _ => self.command("service restart"),
        }
    }

    /// The command that says how it is.
    fn status_command(&self) -> String {
        match &self.manager {
            Manager::ByHand(_) => self.command("status"),
            _ => self.command("service status"),
        }
    }

    /// The command that prints a way in to this service.
    fn pair(&self, options: &Install) -> String {
        let folder = self.around.folder_words(options);
        self.command(&format!("pair{folder}"))
    }

    fn installed_version(&self) -> Option<String> {
        let program = self.program().canonicalize().ok()?;
        Some(one_line(&(self.around.version_of)(&program)))
    }

    /// The program of a service that belongs to another home. The manager is the
    /// user's, whatever `HOME` says: a talia that is tried with a home of its own
    /// sees the real service.
    fn of_another_home(&self) -> Option<PathBuf> {
        if self.elsewhere.is_some() {
            return self.elsewhere.clone();
        }
        let text = std::fs::read_to_string(self.manager.unit()).ok()?;
        unit::read(&text)?;
        let program = unit::program(&text)?;
        let real = |program: &Path| {
            let home = program.ancestors().nth(4)?;
            home.canonicalize().ok()
        };
        let own = self.program();
        let is_same = program == own || real(&program).is_some_and(|it| Some(it) == real(&own));
        (!is_same).then_some(program)
    }

    fn refuse_other_home(&self) -> Result<(), Refused> {
        let Some(program) = self.of_another_home() else {
            return Ok(());
        };
        let home = program.ancestors().nth(4).unwrap_or(&program);
        Err(Refused(format!(
            "The talia service of this user belongs to another home: it runs {}, and HOME is {}. \
             Nothing was changed. If that home was moved or is gone, this removes the service: \
             `HOME={} {} service uninstall`",
            program.display(),
            self.around.home.display(),
            protect::quoted(home),
            protect::quoted(self.program()),
        )))
    }

    /// The installed unit. An error for one that `install` did not write, and for
    /// one of another home.
    fn installed(&self) -> Result<Option<Install>, Refused> {
        if let Manager::ByHand(detached) = &self.manager {
            return Ok(Some(detached.options()));
        }
        self.refuse_other_home()?;
        let path = self.manager.unit();
        match std::fs::read_to_string(&path) {
            Ok(text) => unit::read(&text).map(Some).ok_or_else(|| {
                Refused(format!(
                    "{} was not written by this version of `talia service install`, or was \
                     changed since. It is left as it is: remove it yourself if you do not need it.",
                    path.display()
                ))
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Refused(format!(
                "Could not read {}: {error}",
                path.display()
            ))),
        }
    }

    /// The same service, published on the tailnet at `port` or not at all.
    async fn tailscale(&self, base_dir: &Path, port: Option<u16>) -> Result<String, Refused> {
        let before = self.installed()?.ok_or_else(|| self.not_installed())?;
        let options = Install {
            tailscale_serve: port,
            ..before.clone()
        };
        if before.base_dir != base_dir {
            let now = Install {
                base_dir: base_dir.to_owned(),
                ..options
            };
            return Err(self.other_folder(&before, &now, "service status"));
        }
        if port.is_some() {
            self.check_watches_funnel().await?;
        }
        self.install(&options, true).await
    }

    /// Refuses to have a server published that would go on when Tailscale Funnel
    /// opens it to the internet. The installed program may be older than this one,
    /// which is the app's: it is asked for the words that came with that watch.
    async fn check_watches_funnel(&self) -> Result<(), Refused> {
        let program = self.program();
        let asked = program.to_string_lossy();
        let ran = manager::run(self.around, &asked, &TAILSCALE, update::PRINTING).await;
        let version = self.installed_version();
        let version = version.as_deref().unwrap_or("another version of talia");
        let ended = match ran {
            Ok(Some(ran)) if ran.ok && ran.said.trim_start().starts_with('{') => return Ok(()),
            // As every version ends that does not know the words.
            Ok(Some(ran)) if ran.ok || ran.status.code() == Some(1) => {
                return Err(Refused(format!(
                    "Update the server first. The service runs {version}, which does not see when \
                     Tailscale Funnel opens it to the whole internet."
                )));
            }
            Ok(Some(ran)) => format!("It ended with {}.", ran.status),
            Ok(None) => format!("There is no {}.", program.display()),
            Err(why) => why.to_string(),
        };
        Err(Refused(format!(
            "Nothing was changed: the program of the service, {version}, did not answer whether it \
             sees when Tailscale Funnel opens it to the whole internet. {ended} Try again."
        )))
    }

    /// `words` is the command that was meant for `before`'s folder, maybe.
    fn other_folder(&self, before: &Install, now: &Install, words: &str) -> Refused {
        let folder = self.around.folder_words(before);
        Refused(format!(
            "The service has its data in {}. To change that one: `{}`. There is one service for \
             each user: only to give up that one and use {} instead, run `{}` first; the data \
             stays.",
            before.base_dir.display(),
            self.command(&format!("{words}{folder}")),
            now.base_dir.display(),
            self.command("service uninstall")
        ))
    }

    fn not_installed(&self) -> Refused {
        Refused(format!(
            "talia is not installed as a service. `{}` does that.",
            self.command("service install")
        ))
    }

    /// Refuses while the update that somebody pressed for is at work, which
    /// would take a stop for a new version that does not start.
    pub(crate) async fn check_update(&self, options: &Install) -> Result<(), Refused> {
        let record = journal::read(&journal::path(&options.base_dir));
        let Some(record) = record.filter(|record| record.status.is_open()) else {
            return Ok(());
        };
        if !self.manager.has_handed_over().await? {
            return Ok(());
        }
        Err(Refused(format!(
            "talia {} is being installed, because somebody pressed for it in a client. Try \
             again when that is done, in half an hour at most.",
            record.release
        )))
    }

    /// The server with this record is the service's.
    fn of_service(state: &State, running: &server::Running) -> bool {
        state.pid == Some(running.pid)
    }

    /// Refuses what the service could not start with.
    fn check_files(&self, options: &Install) -> Result<(), Refused> {
        let program = self.program();
        if !program.is_file() {
            return Err(Refused(format!(
                "There is no {}, which the service runs. Install a package first \
                 (`scripts/install <package>`, see docs/running.md).",
                program.display()
            )));
        }
        if let Some(folder) = &options.static_dir
            && !folder.join("index.html").is_file()
        {
            return Err(Refused(format!(
                "{} has no web app: there is no index.html in it. Name another folder with \
                 --static-dir, or `{}` without it for the usual one.",
                folder.display(),
                self.command(&format!(
                    "service install{}",
                    self.around.folder_words(options)
                ))
            )));
        }
        Ok(())
    }

    /// Refuses when somebody else has the data folder or the port, or when the
    /// machine lacks the address. `ours` is what the service's own server runs
    /// with, if it is up.
    fn check_free(
        &self,
        options: &Install,
        state: &State,
        ours: Option<&Install>,
    ) -> Result<(), Refused> {
        let base_dir = &options.base_dir;
        let record = server::record(base_dir);
        let is_ours = ours.is_some()
            && record
                .as_ref()
                .is_none_or(|record| Self::of_service(state, record));
        if !is_ours && server::has_owner(base_dir)? {
            let who = record.map_or_else(
                || "Another talia".to_owned(),
                |record| {
                    format!(
                        "Another talia (process {}, {}, since {})",
                        record.pid, record.origin, record.started_at
                    )
                },
            );
            return Err(Refused(format!(
                "{who} already uses {}. Stop it first: press Ctrl+C in its terminal (`tmux -L \
                 talia attach` if you followed docs/running.md). Turns that run go on when the \
                 service has started.",
                base_dir.display()
            )));
        }
        // It is started again where it is. One that still changes the database has
        // the port, and no record of it yet.
        if is_ours && matches!(self.manager, Manager::ByHand(_)) {
            return Ok(());
        }
        // Our own server has the port. Where its address and the new one have a
        // part in common, only whether the machine has the new one can be tried.
        let mut port = options.port;
        if let Some(ours) = ours
            && is_ours
            && record.is_some_and(|record| record.port == port)
        {
            if ours.host == options.host {
                return Ok(());
            }
            if [ours, options].iter().any(|one| is_everywhere(&one.host)) {
                port = 0;
            }
        }
        match TcpListener::bind((options.host.as_str(), port)) {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => Err(Refused(format!(
                "Port {} is taken by another program. Stop that, or choose another port: `{}`.",
                options.port,
                self.command(&format!(
                    "service install{}",
                    self.words(&Install {
                        port: options.port.checked_add(1).unwrap_or(4773),
                        ..options.clone()
                    })
                ))
            ))),
            // A network that is not up now can be when the machine has started.
            Err(error) if error.kind() == std::io::ErrorKind::AddrNotAvailable => {
                Err(Refused(format!(
                    "This machine does not have the address {} now, so talia could not start. \
                     Bring that network up first, or name another --host.",
                    options.host
                )))
            }
            Err(error) => Err(Refused(format!(
                "talia could not listen on {} port {}: {error}",
                options.host, options.port
            ))),
        }
    }

    /// Refuses what [`Self::install`] or a start would refuse at once. `before` is
    /// what is installed.
    async fn check(&self, options: &Install, before: Option<&Install>) -> Result<(), Refused> {
        self.check_files(options)?;
        self.check_update(options).await?;
        let state = self.manager.state().await?;
        self.check_free(options, &state, before.filter(|_| state.is_up()))
    }

    fn write_unit(&self, text: &str) -> Result<(), Refused> {
        let path = self.manager.unit();
        let write = || -> std::io::Result<()> {
            let folder = path.parent().unwrap_or(Path::new("/"));
            std::fs::create_dir_all(folder)?;
            // Never seen half written, also not after a power cut.
            let mut file = tempfile::Builder::new()
                .prefix(".talia-service-")
                .tempfile_in(folder)?;
            file.write_all(text.as_bytes())?;
            file.as_file().sync_all()?;
            file.persist(&path)?;
            std::fs::File::open(folder)?.sync_all()
        };
        write().map_err(|error| Refused(format!("Could not write {}: {error}", path.display())))
    }

    /// The lines of a unit file that this version would not write, and those that
    /// somebody took out.
    fn own_lines(&self, before: &Install, old: &str) -> (String, String) {
        let Ok(written) = self.manager.render(&self.program(), before) else {
            return Default::default();
        };
        let says = |line: &&str| !line.is_empty() && !line.starts_with(['#', ';', '[']);
        let lines = |text: &str, other: &str| {
            let there: Vec<&str> = other.lines().map(str::trim).collect();
            let own = text.lines().map(str::trim).filter(says);
            let own: Vec<&str> = own.filter(|line| !there.contains(line)).collect();
            own.join(", ")
        };
        (lines(old, &written), lines(&written, old))
    }

    /// What a new unit file does to them. None: nothing.
    fn rewritten(&self, before: &Install, old: &str) -> Option<String> {
        let (gone, back) = self.own_lines(before, old);
        if gone.is_empty() && back.is_empty() {
            return None;
        }
        let part = |what: &str, lines: String| match lines.as_str() {
            "" => String::new(),
            lines => format!(" {what}: {lines}."),
        };
        Some(format!(
            "Note: the unit file is written anew.{}{} {}",
            part("Lines that go", gone),
            part("Lines that come", back),
            self.manager.own_lines()
        ))
    }

    /// The version that the service's server runs, if that can be seen.
    fn version_that_runs(&self, state: &State) -> Option<String> {
        let program = state.pid.and_then(server::program_of)?;
        Some(one_line(&(self.around.version_of)(&program)))
    }

    /// Writes the unit and makes the manager take it. When that fails, everything
    /// is as before: a unit that says something else than what runs would be
    /// believed later.
    async fn take_up(&self, unit: &str, old: Option<&str>) -> Result<(), Refused> {
        self.write_unit(unit)?;
        let taken = match self.manager.reload().await {
            Ok(()) => self.manager.enable().await,
            failed => failed,
        };
        let Err(why) = taken else {
            return Ok(());
        };
        let back = match old {
            Some(old) => self.write_unit(old),
            None => std::fs::remove_file(self.manager.unit()).map_err(|error| {
                Refused(format!(
                    "Could not remove {}: {error}",
                    self.manager.unit().display()
                ))
            }),
        };
        let _ = self.manager.reload().await;
        Err(Refused(match back {
            Ok(()) => format!("{why}\nNothing was changed or restarted. Try again."),
            Err(error) => {
                format!("{why}\nNothing was restarted, but the unit file is changed: {error}")
            }
        }))
    }

    /// Makes the user's services run while nobody is signed in.
    async fn keep_running(&self) -> Result<(), Refused> {
        if self.manager.lingers().await? {
            return Ok(());
        }
        let turned = Systemd::linger(self.around).await;
        if turned.is_ok() && self.manager.lingers().await? {
            (self.around.progress)(
                "Turned lingering on (loginctl enable-linger): your services start with the \
                 machine and run while you are not signed in.",
            );
            return Ok(());
        }
        let why = turned
            .err()
            .map_or_else(String::new, |why| format!(" ({why})"));
        Err(Refused(format!(
            "The services of your user stop when you sign out and do not start with the machine, \
             because lingering is off, and it could not be turned on without your password{why}. \
             Turn it on with this command, then run this one again:\n\n    sudo loginctl \
             enable-linger \"$(id -un)\""
        )))
    }

    /// `tells`: says first what becomes of lines of the unit file.
    async fn install(&self, options: &Install, tells: bool) -> Result<String, Refused> {
        self.check_files(options)?;
        let unit = self.manager.render(&self.program(), options)?;
        let before = self.installed()?;
        if let Some(before) = &before
            && before.base_dir != options.base_dir
        {
            return Err(self.other_folder(before, options, "service install"));
        }
        self.check_update(options).await?;
        let state = self.manager.state().await?;
        let ours = before.as_ref().filter(|_| state.is_up());
        self.check_free(options, &state, ours)?;
        self.keep_running().await?;
        // A new data folder there is refused where the options are read.
        if let Some(misplaced) = misplaced(&self.around.home, &options.base_dir, true) {
            (self.around.progress)(&misplaced);
        }

        let old = std::fs::read_to_string(self.manager.unit()).unwrap_or_default();
        if tells
            && let Some(before) = &before
            && let Some(note) = self.rewritten(before, &old)
        {
            (self.around.progress)(&note);
        }
        let ran = self.version_that_runs(&state);
        self.take_up(&unit, before.as_ref().map(|_| old.as_str()))
            .await?;
        let started = self.start(options, &state).await?;

        let mut said = match started {
            Started::Failed(why) if let Some(before) = ours => {
                return Err(self.put_back(before, &old, &why, ran).await?);
            }
            Started::Failed(why) => {
                // Not left to try four times more while somebody reads why.
                self.manager.stop().await?;
                return Err(Refused(format!(
                    "The service is installed, but talia does not start:{}\nIt was stopped. When \
                     that is repaired, run this again; `{}` takes the service away.",
                    indented(&why),
                    self.command("service uninstall")
                )));
            }
            Started::Slow => format!("The service is installed. {}\n", self.slow()),
            Started::Ready(running) => format!(
                "talia runs as a service now. It starts {} and comes back after a crash.\n{}",
                self.manager.starts(),
                self.facts(options, &running)
            ),
        };
        if let Some(warning) = (self.around.exposure)(&options.host, options.lan) {
            said.push_str(&format!("\n{warning}"));
        }
        if let Some(before) = &before {
            said.push_str(&self.changes(before, options));
        }
        said.push_str(&format!(
            "\nSign in a browser:   {}\nHow it is:           {}\nA newer version:     {}\n",
            self.pair(options),
            self.command("service status"),
            self.command("update"),
        ));
        if let Some(note) = self.unseen_variables(options) {
            said.push('\n');
            said.push_str(&note);
        }
        if let Some(version) = self.around.installed_folder() {
            said.push_str(&self.around.web_app_note(options, &version));
        }
        Ok(said)
    }

    /// After new options with which talia does not start, in the place of ones
    /// with which it ran: those again.
    async fn put_back(
        &self,
        before: &Install,
        old: &str,
        why: &[String],
        ran: Option<String>,
    ) -> Result<Refused, Refused> {
        self.manager.stop().await?;
        self.write_unit(old)?;
        self.manager.reload().await?;
        let state = self.manager.state().await?;
        let now = match self.start(before, &state).await? {
            Started::Ready(_) => "talia runs with the options from before again.".to_owned(),
            Started::Slow => self.slow(),
            Started::Failed(_) => {
                self.manager.stop().await?;
                let other = ran.zip(self.installed_version());
                let version = other
                    .filter(|(ran, installed)| ran != installed)
                    .map_or_else(String::new, |(ran, installed)| {
                        format!(
                            " It is probably the version, not the options: {ran} ran before, and this was \
                             the first start of {installed}. To go back, run the command that \
                             `scripts/install` printed."
                        )
                    });
                format!(
                    "The options from before are back, but with those it does not start either, \
                     and it was stopped.{version} When that is repaired: `{}`.",
                    self.command("service restart")
                )
            }
        };
        Ok(Refused(format!(
            "talia does not start with these options:{}\n{now}",
            indented(why)
        )))
    }

    fn facts(&self, options: &Install, running: &server::Running) -> String {
        let version = server::program_of(running.pid)
            .map(|program| one_line(&(self.around.version_of)(&program)))
            .or_else(|| self.installed_version())
            .unwrap_or_default();
        let address =
            (self.around.address)(running.host(), running.port, running.private_network_only);
        let mut facts = format!("  Address:  {address}\n");
        if address != running.origin {
            facts.push_str(&format!("  Here:     {}\n", running.origin));
        }
        facts.push_str(&format!(
            "  Version:  {version}\n  Data:     {}\n",
            options.base_dir.display()
        ));
        if let Some(folder) = &options.static_dir {
            facts.push_str(&format!("  Web app:  {}\n", folder.display()));
        }
        facts.push_str(&format!(
            "  Log:      {}\n",
            server::log_file(&options.base_dir).display()
        ));
        facts
    }

    /// An install says everything anew, so what it dropped has to be seen.
    fn changes(&self, before: &Install, now: &Install) -> String {
        let folder = |options: &Install| {
            let named = options.static_dir.as_ref();
            named.map_or_else(
                || "the one of the package".to_owned(),
                |folder| folder.display().to_string(),
            )
        };
        let host = |options: &Install| match options.lan {
            true => "the private network (--lan)".to_owned(),
            false => options.host.clone(),
        };
        let serves = |options: &Install| match options.tailscale_serve {
            Some(port) => format!("on, port {port}"),
            None => "off".to_owned(),
        };
        let level = |options: &Install| options.log_level.clone().unwrap_or("info".to_owned());
        let both = [
            ("port", before.port.to_string(), now.port.to_string()),
            ("host", host(before), host(now)),
            ("Tailscale HTTPS", serves(before), serves(now)),
            ("web app", folder(before), folder(now)),
            ("log level", level(before), level(now)),
        ];
        both.iter()
            .filter(|(_, before, now)| before != now)
            .map(|(what, before, now)| format!("Changed {what}: {now} (was {before}).\n"))
            .collect()
    }

    fn unseen_variables(&self, options: &Install) -> Option<String> {
        let file = options.base_dir.join(ENVIRONMENT_FILE);
        let there = std::fs::read_to_string(&file).unwrap_or_default();
        let has = |name: &str| {
            there
                .lines()
                .any(|line| line.trim_start().starts_with(&format!("{name}=")))
        };
        let mut missing: Vec<&str> = OF_THE_SHELL
            .iter()
            .copied()
            .filter(|name| self.around.variables.iter().any(|set| set == name) && !has(name))
            .collect();
        let switch = "NODE_USE_ENV_PROXY";
        if self.around.proxy_by_option && !has(switch) && !missing.contains(&switch) {
            missing.push("NODE_USE_ENV_PROXY=1");
        }
        if missing.is_empty() {
            return None;
        }
        Some(format!(
            "Note: this shell sets {}, and a service does not see that. If your agents need it, \
             write a line NAME=value for each into {} (chmod 600 it) and run `{}`.\n",
            missing.join(", "),
            shown(&self.around.home, &file),
            self.command("service restart")
        ))
    }

    fn slow(&self) -> String {
        format!(
            "talia is still starting after a minute, as it does when it changes a large database. \
             `{}` says when it is ready.",
            self.status_command()
        )
    }

    /// Restarts and waits until the new server is ready.
    async fn start(&self, options: &Install, before: &State) -> Result<Started, Refused> {
        self.start_within(options, before, PATIENCE).await
    }

    /// `patience`: how often it is looked at.
    async fn start_within(
        &self,
        options: &Install,
        before: &State,
        patience: u32,
    ) -> Result<Started, Refused> {
        let asked = self.around.clock.now_millis();
        let restarting = before.pid.is_some();
        if self.inside && restarting {
            (self.around.progress)(
                "This runs inside talia, so it ends when talia stops. The restart goes on without \
                 it: look with `service status` afterwards.",
            );
        }
        (self.around.progress)(if restarting {
            "Restarting talia ..."
        } else {
            "Starting talia ..."
        });
        self.manager.restart().await?;
        self.look_after(options, Some(asked), patience).await
    }

    /// Waits until a server that was started, at `asked`, is ready.
    async fn look_after(
        &self,
        options: &Install,
        asked: Option<i64>,
        patience: u32,
    ) -> Result<Started, Refused> {
        let mut first = None;
        let mut silent = 0;
        for look in 0..patience {
            if look == PATIENCE {
                (self.around.progress)(
                    "Still starting, as it does when it changes a large database. This waits up to \
                     half an hour. Ctrl+C ends only the waiting, and then nobody goes back to the \
                     version before if this one fails.",
                );
            }
            let state = match self.manager.state().await {
                Err(error) if silent == SILENCE => return Err(error),
                Err(_) => {
                    silent += 1;
                    self.around.clock.sleep(LOOK).await;
                    continue;
                }
                Ok(state) => state,
            };
            silent = 0;
            let failed = !state.is_up()
                || state.sub == "auto-restart"
                || first.is_some_and(|first| state.pid.is_some_and(|pid| pid != first));
            if failed {
                return Ok(Started::Failed(self.why(options, asked).await));
            }
            first = first.or(state.pid);
            if let Some(running) = server::record(&options.base_dir)
                && Self::of_service(&state, &running)
            {
                return Ok(Started::Ready(running));
            }
            self.around.clock.sleep(LOOK).await;
        }
        Ok(Started::Slow)
    }

    /// What the log says of a server that ended.
    async fn why(&self, options: &Install, since: Option<i64>) -> Vec<String> {
        let at = since.and_then(DateTimeUtc::from_millis);
        let at = at.map(DateTimeUtc::format_iso);
        let mut why = server::last_errors(&options.base_dir, at.as_deref());
        if why.is_empty() {
            why = self.manager.last_words(options, since).await;
        }
        if why.is_empty() {
            why.push(format!(
                "Nothing says why. {}",
                self.manager.look(self.around, options)
            ));
        }
        why
    }

    async fn restart(&self) -> Result<String, Refused> {
        let options = self.installed()?.ok_or_else(|| self.not_installed())?;
        self.check_update(&options).await?;
        // Before anything stops: a server that runs is better than none.
        self.check_files(&options)?;
        let state = self.manager.state().await?;
        self.check_free(&options, &state, state.is_up().then_some(&options))?;
        let before = state
            .pid
            .and_then(server::program_of)
            .map(|program| one_line(&(self.around.version_of)(&program)));
        match self.start(&options, &state).await? {
            Started::Failed(why) => Err(Refused(format!(
                "talia does not start:{}\n`{}` says more. To go back to the version before, run \
                 the command that `scripts/install` printed, then this one again.",
                indented(&why),
                self.command("service status")
            ))),
            Started::Slow => Ok(format!("{}\n", self.slow())),
            Started::Ready(running) => {
                let facts = self.facts(&options, &running);
                let changed = before
                    .filter(|before| !facts.contains(before.as_str()))
                    .map_or_else(String::new, |before| format!("  Before:   {before}\n"));
                Ok(format!("talia runs again.\n{facts}{changed}"))
            }
        }
    }

    async fn stop(&self) -> Result<String, Refused> {
        let Some(options) = self.installed()? else {
            if self.manager.is_without_file().await {
                self.manager.stop().await?;
                return Ok(
                    "talia is stopped. The file of its service was gone, so it does not \
                           start again by itself.\n"
                        .to_owned(),
                );
            }
            return Err(self.not_installed());
        };
        self.check_update(&options).await?;
        let was = self.manager.state().await?.is_up();
        if was {
            (self.around.progress)("Stopping talia ...");
        }
        // Also when it is down: the manager may be about to start it again.
        self.manager.stop().await?;
        Ok(format!(
            "{} It starts again {}, or with `{}`. Turns that ran go on then.\n",
            if was {
                "talia is stopped."
            } else {
                "talia did not run."
            },
            self.manager.starts(),
            self.command("service restart")
        ))
    }

    /// Stops the service and removes it, without a word of what then.
    async fn take_out(&self, options: &Install) -> Result<(), Refused> {
        let old = std::fs::read_to_string(self.manager.unit()).unwrap_or_default();
        let (gone, _) = self.own_lines(options, &old);
        if !gone.is_empty() {
            (self.around.progress)(&format!("Lines of your own go with the unit file: {gone}."));
        }
        if self.manager.state().await?.is_up() {
            (self.around.progress)("Stopping talia ...");
        }
        self.manager.disable().await?;
        let path = self.manager.unit();
        std::fs::remove_file(&path)
            .map_err(|error| Refused(format!("Could not remove {}: {error}", path.display())))?;
        self.manager.reload().await?;
        self.manager.forget().await;
        Ok(())
    }

    async fn uninstall(&self) -> Result<String, Refused> {
        if self.inside {
            return Err(Refused(
                "This runs inside talia, and would end before it is done. Run it in a terminal of \
                 your own, over SSH for example."
                    .to_owned(),
            ));
        }
        let Some(options) = self.installed()? else {
            if self.manager.is_without_file().await {
                self.manager.stop().await?;
                return Ok(
                    "The service is gone: talia is stopped and does not start by itself \
                           any more. Its file was gone before. Your data stays where it is.\n"
                        .to_owned(),
                );
            }
            return Ok("talia is not installed as a service. Nothing was changed.\n".to_owned());
        };
        self.check_update(&options).await?;
        self.take_out(&options).await?;
        let protected = match self.is_protected() {
            true => format!(
                "\nThe settings of `service protect` are still there. `{}` removes them.\n",
                self.command("service protect --undo")
            ),
            false => String::new(),
        };
        Ok(format!(
            "The service is gone: talia is stopped and does not start by itself any more. Your \
             data stays in {}. To start talia by hand:\n\n    {}\n{protected}",
            options.base_dir.display(),
            self.command(&format!("serve{}", self.words(&options)))
        ))
    }

    /// [`Around::words`].
    fn words(&self, options: &Install) -> String {
        self.around.words(options)
    }

    async fn status(&self) -> Result<String, Refused> {
        let Some(options) = self.installed()? else {
            let mut said = format!("{}\n", self.not_installed());
            let base_dir = self.around.home.join(".talia");
            if let Some(running) = server::running(&base_dir)? {
                said.push_str(&running.by_hand());
            }
            return Ok(said);
        };
        let state = self.manager.state().await?;
        let record = server::record(&options.base_dir);
        let ours = record.filter(|record| Self::of_service(&state, record));
        let log = server::log_file(&options.base_dir);
        let since = |state: &State| match state.since.as_str() {
            "" => String::new(),
            since => format!(" since {since}"),
        };
        let mut said = match &ours {
            Some(running) => {
                let answers = server::answers(self.around, running).await;
                let but = if answers {
                    ""
                } else {
                    ", but it does not answer at its address"
                };
                format!(
                    "talia runs{}{but}.\n{}",
                    since(&state),
                    self.facts(&options, running)
                )
            }
            None => {
                let mut said = self.not_running(&options, &state).await?;
                said.push_str(&format!(
                    "  Data:     {}\n  Log:      {}\n",
                    options.base_dir.display(),
                    log.display()
                ));
                said
            }
        };
        if state.restarts > 0 && state.is_up() {
            said.push_str(&format!(
                "It ended by itself and was started again {} time{}; the log says why.\n",
                state.restarts,
                if state.restarts == 1 { "" } else { "s" }
            ));
        }
        if let Some(running) = &ours
            && let Some(program) = server::program_of(running.pid)
            && let Some(installed) = self.installed_version()
            && installed != one_line(&(self.around.version_of)(&program))
        {
            said.push_str(&format!(
                "Another version is installed: {installed}. To use it: `{}`.\n",
                self.command("service restart")
            ));
        }
        if !state.enabled {
            said.push_str(&format!(
                "It does not start {}: somebody has disabled it. `{}` puts that right.\n",
                self.manager.starts(),
                self.command(&format!("service install{}", self.words(&options)))
            ));
        } else if !self.manager.lingers().await? {
            said.push_str(
                "It stops when you sign out and does not start with the machine, because lingering \
                 is off: sudo loginctl enable-linger \"$(id -un)\"\n",
            );
        }
        said.push_str(&self.kept(&options));
        if let Some(running) = &ours {
            said.push_str(&self.protection(&options, running).await);
            said.push_str(&format!("Sign in a browser: {}\n", self.pair(&options)));
        }
        Ok(said)
    }

    /// The databases that are kept beside the one in use.
    fn kept(&self, options: &Install) -> String {
        let now = self.around.clock.now_millis();
        let line = |one: &talia_store::Kept| {
            let made = one.made.duration_since(std::time::UNIX_EPOCH);
            let made = made.map_or(now, |made| i64::try_from(made.as_millis()).unwrap_or(now));
            let what = match one.before {
                Some(_) => "database from before an update",
                None => "database of an update that failed, which talia does not use",
            };
            format!(
                "Kept: the {what}, {}, {}: {}\n",
                talia_store::format_bytes(one.bytes),
                age(now.saturating_sub(made)),
                shown(&self.around.home, &one.path)
            )
        };
        match talia_store::kept(&server::state(&options.base_dir)) {
            Ok(kept) => kept.iter().map(line).collect(),
            Err(error) => format!("{error}\n"),
        }
    }

    /// The first lines of the status of a service that is not ready.
    async fn not_running(&self, options: &Install, state: &State) -> Result<String, Refused> {
        let restart = self.command("service restart");
        if state.sub == "auto-restart" {
            // launchd has no exit status after which it leaves it.
            if state.exit_status == "78" && server::has_owner(&options.base_dir)? {
                return Ok(
                    "talia does not run as a service: another talia has the data folder. Stop \
                     that one, and the service starts within seconds.\n"
                        .to_owned(),
                );
            }
            let why = self.why(options, state.since_millis).await;
            return Ok(format!(
                "talia ended and is started again in a few seconds. The last errors:{}\n",
                indented(&why)
            ));
        }
        match state.active.as_str() {
            "deactivating" => return Ok("talia is stopping.\n".to_owned()),
            "" | "inactive" | "failed" => {}
            _ => {
                let since = &state.since;
                // launchd keeps how the last one ended, and this one looks at the folder first.
                let or_waits = if state.exit_status == "78" {
                    ", or it waits for another talia that has the data folder"
                } else {
                    ""
                };
                return Ok(format!(
                    "talia is starting (since {since}){or_waits}. With a large database that can take \
                     minutes after an update; the log says what it does.\n"
                ));
            }
        }
        // It ended with that status and is, by the unit, not started again.
        if state.exit_status == "78"
            || (state.active == "failed" && server::has_owner(&options.base_dir)?)
        {
            return Ok(format!(
                "talia does not run as a service: another talia had the data folder when it \
                 started. Stop that one, then: `{restart}`.\n"
            ));
        }
        if state.active == "failed" {
            let why = self.why(options, state.since_millis).await;
            return Ok(format!(
                "talia does not run. It ended several times in a row, so systemd has given up \
                 starting it. The last errors:{}\nWhen that is repaired: `{restart}`.\n",
                indented(&why)
            ));
        }
        Ok(format!("talia is stopped. To start it: `{restart}`.\n"))
    }
}
