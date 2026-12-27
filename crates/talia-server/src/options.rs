//! The command line and environment, with upstream's names
//! (`cli/serverFlags.ts`, `cli/config.ts`).

use std::ffi::OsString;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf, absolute};
use std::sync::Arc;

use talia_app::{Desktop, DevWeb, ServerOptions};
use talia_import::Import;
use talia_store::StateDir;
use tracing::Level;
use url::Url;

use talia_prims::SystemClock;

use crate::bootstrap;
use crate::help;
use crate::tracefile::Recorder;

/// Not upstream's 3773: a talia beside an installed T3 Code would take the port
/// that app starts on, and its clients would reach the wrong server.
pub const DEFAULT_PORT: u16 = 4773;

/// The data directory below the home, unless `--base-dir` names another.
const DEFAULT_BASE_DIR: &str = ".talia";

/// Where an installed T3 Code keeps its data, below the home.
const OTHER_BASE_DIR: &str = ".t3";

/// The folder with the web app beside the program, as `scripts/package.sh`
/// lays it out.
const WEB_FOLDER: &str = "web";

/// Gives every client that shows this secret a session with all rights. For
/// tests of the server before and without real sign-in; loopback only.
pub const TEST_SESSION: &str = "TALIA_TEST_SESSION";

pub const USAGE: &str = "\
Usage: talia [start|serve] [options] [cwd]
       talia pair [--tailscale] [--ttl <time>] [--label <name>] [--base-dir <dir>]
       talia auth pairing create|list|revoke
       talia auth session issue|list|revoke
       talia auth connect-device list|approve|revoke
       talia <command> --help   what it does and its options, with examples
       talia import [--from <dir>] [--to <dir>] [--replace]
       talia methods [--missing] [--placeholder]
       talia service install [--port <port>] [--host <host>] [--lan]
                             [--tailscale-serve] [--tailscale-serve-port <port>]
                             [--static-dir <dir>] [--base-dir <dir>]
                             [--log-level <level>]
       talia service status|restart|stop|uninstall
       talia service update <package>
       talia service protect [--undo] [--yes]
       talia up [--connect|--no-connect] [--lan|--no-lan] [--yes] [--headless]
                [--base-dir <dir>]
       talia status [--json] [--base-dir <dir>]
       talia update [--channel <channel>] [--allow-downgrade] [--yes]
                    [--github-token <token>] [--base-dir <dir>]
       talia install
       talia uninstall [--yes]
       talia tunnel setup --token-file <file> --address https://<host>
       talia tunnel status|remove
       talia connect [login] [--headless|--browser] [--yes] [--base-dir <dir>]
       talia connect --for <email> [--json] [--base-dir <dir>]
       talia connect request status|cancel [--json]
       talia connect status [--json] | unlink | logout

  start  (default) opens a browser; `serve` does not, and creates no project
  pair   prints a link and a QR code that let a phone or another computer in to
         the running server
  auth   makes, lists and revokes pairing codes and signed-in clients, and lets
         in or revokes devices that come through Talia Connect

  --base-dir <dir>   data directory; state is stored under userdata. Default:
                     ~/.talia. T3CODE_HOME is not read and ~/.t3 refused
  --port <port>      port to listen on (T3CODE_PORT). Default: 4773 or, when it
                     is taken, a free one; 0 always takes a free one
  --host <host>      address to listen on (T3CODE_HOST). Default: 127.0.0.1
  --lan              listen on every address, but serve only connections from
                     this machine, the local network and the tailnet
                     (T3CODE_LAN). A --host of your own goes before it
  --tailscale-serve  publish this server over https on your tailnet with
                     `tailscale serve` (T3CODE_TAILSCALE_SERVE)
  --tailscale-serve-port <port>
                     the https port of that address. Default: 443
                     (T3CODE_TAILSCALE_SERVE_PORT)
  --log-websocket-events, --log-ws-events
                     log a line for each request, the web app's socket among
                     them (T3CODE_LOG_WS_EVENTS)
  --dev-url <url>    the web app is on a development server: browsers on this
                     machine are sent there, data goes to the folder dev unless
                     --base-dir is named (VITE_DEV_SERVER_URL)
  --mode <web|desktop>
                     desktop: a desktop app runs this server, on this machine
                     only and on a fixed port (T3CODE_MODE)
  --bootstrap-fd <n> read that app's settings and secrets, one line of JSON,
                     from this file descriptor (T3CODE_BOOTSTRAP_FD)
  --static-dir <dir> the built web app. Default: the folder `web` beside the
                     program; without either only the API is served
  --no-browser       do not open a browser (T3CODE_NO_BROWSER)
  --auto-bootstrap-project-from-cwd
                     create a project for cwd when missing. On by default
                     (T3CODE_AUTO_BOOTSTRAP_PROJECT_FROM_CWD)
  --log-level <level>  T3CODE_LOG_LEVEL. Default: info
  --service          how `talia service` starts it: prints no pairing link, logs
                     only to the file, and waits for an address of --host that
                     the machine does not have yet
  -h, --help
  --version          the commit and web app this package was built from
  --wizard           build a command by answering questions
  --completions <bash|zsh|fish|powershell|sh|pwsh>
                     print a script that completes these commands in a shell

  import     copies the projects, threads and settings of an installed app
  service    runs the installed talia as a service of your user
  up         sets how your other devices reach this machine, and runs talia in
             the background
  status     shows whether talia runs there and who can reach this machine
  update     installs the newest release and restarts the service with it
  install    makes the command `talia` for the installed version
  uninstall  removes the service, that command and every version; not your data
  tunnel     lets you reach talia through a Cloudflare tunnel of your own
  connect    lets you reach this machine from anywhere with an account of Talia
             Connect
  methods    lists the calls of the web app and what answers them

A boolean option may be followed by true or false, and --no-<option> is false.
A variable that is empty counts as not set.
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    /// [`DEFAULT_PORT`], or a free one when it is taken.
    Automatic,
    /// 0 is a free one.
    Fixed(u16),
}

#[derive(Clone, Debug)]
pub struct Options {
    /// `port` is set once the listener has one.
    pub server: ServerOptions,
    pub port: Port,
    /// Started with `serve`.
    pub headless: bool,
    /// Started by systemd, with nobody at its output.
    pub service: bool,
    /// `--lan`: connections from outside the private network are closed.
    pub private_network_only: bool,
    /// `--tailscale-serve`: the https port under which Tailscale Serve
    /// publishes this server.
    pub tailscale_serve: Option<u16>,
    /// `--log-websocket-events`: a line for each request answered.
    pub log_requests: bool,
    /// `--dev-url` and `T3CODE_DEV_ALLOWED_ORIGINS`.
    pub dev: Option<Arc<DevWeb>>,
    /// `--mode desktop`.
    pub desktop: Option<Arc<Desktop>>,
    /// A desktop app started this server with `--bootstrap-fd`: it goes when
    /// the app does.
    pub watch_parent: bool,
    /// The line of `--bootstrap-fd`, for the program's next run.
    pub envelope: Option<bootstrap::Line>,
    pub log_level: Level,
    /// The secret of [`TEST_SESSION`].
    pub test_session: Option<String>,
    /// Where the log's warnings go for the diagnostics page.
    pub recorder: Recorder,
    /// What to say of data that is where an update does not leave it.
    pub misplaced: Option<String>,
}

#[derive(Debug)]
pub enum Command {
    Run(Box<Options>),
    Import(Import),
    Methods(crate::listing::Show),
    Service(talia_service::Command),
    /// Whether this data folder's server may be published on the tailnet at this
    /// https port; without one only whether the administrator lets it be.
    LookAtTailscale {
        base_dir: PathBuf,
        port: Option<u16>,
    },
    /// With the state directory of the server it is for.
    Tunnel(talia_tunnel::command::Command, PathBuf),
    /// As above.
    Connect(talia_connect::command::Command, PathBuf),
    /// This text.
    Help(&'static str),
    Version,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct UsageError(String);

/// What the command line is read against.
pub struct Surroundings<'a> {
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub home: Option<PathBuf>,
    pub cwd: PathBuf,
    /// The program's own file, links resolved.
    pub program: Option<PathBuf>,
}

/// Variables of upstream that ask for what is not built. Ignoring one would be
/// worse than refusing it. A variable that is blank asks for nothing.
/// `T3CODE_DEV_AUTH_TOKEN` is a fixed credential that lets anyone who knows it
/// in; talia's tests have [`TEST_SESSION`], which is for loopback only.
const UNBUILT_VARIABLES: &[&str] = &[
    "T3CODE_DEV_AUTH_TOKEN",
    "T3CODE_TRACE_FILE",
    "T3CODE_TRACE_MIN_LEVEL",
    "T3CODE_TRACE_TIMING_ENABLED",
    "T3CODE_TRACE_MAX_BYTES",
    "T3CODE_TRACE_MAX_FILES",
    "T3CODE_TRACE_BATCH_WINDOW_MS",
];
/// The flags of `T3CODE_FEATURE_FLAGS` that turn on what is not built: none
/// now.
const UNBUILT_FLAGS: &[&str] = &[];

/// The words of Effect's `Config.Boolean`.
fn truth(word: &str) -> Option<bool> {
    match word {
        "true" | "yes" | "on" | "1" | "y" => Some(true),
        "false" | "no" | "off" | "0" | "n" => Some(false),
        _ => None,
    }
}

fn boolean(name: &str, value: &str) -> Result<bool, UsageError> {
    truth(value).ok_or_else(|| UsageError(format!("{name}: {value} is not true or false")))
}

fn unbuilt(what: &str) -> UsageError {
    UsageError(format!("{what} is not available on this server yet"))
}

/// The address of `--dev-url` and its origin. Only a web address: the origin
/// of anything else is `null`, which any sandboxed page can claim.
fn dev_url(name: &str, value: &str) -> Result<(String, String), UsageError> {
    let url = Url::parse(value)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .ok_or_else(|| UsageError(format!("{name}: {value} is not a web address")))?;
    let origin = url.origin().ascii_serialization();
    Ok((url.into(), origin))
}

fn port(name: &str, value: &str) -> Result<Port, UsageError> {
    value
        .parse()
        .map(Port::Fixed)
        .map_err(|_| UsageError(format!("{name}: {value} is not a port")))
}

fn level(name: &str, value: &str) -> Result<Level, UsageError> {
    Ok(match value.trim().to_ascii_lowercase().as_str() {
        "all" | "trace" => Level::TRACE,
        "debug" => Level::DEBUG,
        "info" => Level::INFO,
        "warn" | "warning" => Level::WARN,
        "error" | "fatal" | "none" => Level::ERROR,
        _ => return Err(UsageError(format!("{name}: {value} is not a log level"))),
    })
}

/// Ignoring a variable is as bad as ignoring its option: somebody who sets
/// `T3CODE_LAN` believes that connections are filtered.
fn refuse_unbuilt(env: &dyn Fn(&str) -> Option<String>) -> Result<(), UsageError> {
    let set = |name: &str| env(name).filter(|value| !value.trim().is_empty());
    let refused = |what: &str| Err(unbuilt(what));
    for name in UNBUILT_VARIABLES {
        if set(name).is_some() {
            return refused(name);
        }
    }
    // A bare name turns a flag on; the last entry of a name counts.
    let list = set("T3CODE_FEATURE_FLAGS").unwrap_or_default();
    for flag in UNBUILT_FLAGS {
        let value = list.split(',').rev().find_map(|entry| {
            let (name, value) = entry.split_once('=').unwrap_or((entry, "true"));
            (name.trim() == *flag).then(|| value.trim())
        });
        if value.is_some_and(|value| boolean(flag, value) == Ok(true)) {
            return refused(&format!("T3CODE_FEATURE_FLAGS: {flag}"));
        }
    }
    Ok(())
}

/// `resolveServerConfig` binds and announces one address, so `localhost`,
/// which may be either loopback family, becomes the IPv4 one.
fn host(value: &str) -> String {
    let bare = value
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(value);
    if bare.eq_ignore_ascii_case("localhost") {
        return "127.0.0.1".to_owned();
    }
    bare.to_owned()
}

/// Whether only this machine can reach a server listening on `host`.
pub(crate) fn is_loopback(host: Option<&str>) -> bool {
    host.is_none_or(|host| {
        host.parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
    })
}

/// Whether `host` stands for every address of the machine.
pub(crate) fn is_wildcard(host: &str) -> bool {
    host.is_empty()
        || host.parse::<IpAddr>().is_ok_and(|address| {
            address == Ipv4Addr::UNSPECIFIED || address == Ipv6Addr::UNSPECIFIED
        })
}

/// The options that take a value.
const VALUES: &[&str] = &[
    "base-dir",
    "port",
    "host",
    "static-dir",
    "log-level",
    "mode",
    "dev-url",
    "bootstrap-fd",
    "tailscale-serve-port",
];
const SWITCHES: &[&str] = &[
    "no-browser",
    "auto-bootstrap-project-from-cwd",
    "lan",
    "tailscale-serve",
    "service",
    // Off, or the program would have asked its questions instead.
    "wizard",
    "log-websocket-events",
    "log-ws-events",
];

struct Flags {
    command: Option<String>,
    cwd: Option<String>,
    help: bool,
    version: bool,
    values: Vec<(&'static str, String)>,
}

impl Flags {
    fn read(arguments: impl IntoIterator<Item = OsString>) -> Result<Self, UsageError> {
        let mut flags = Self {
            command: None,
            cwd: None,
            help: false,
            version: false,
            values: Vec::new(),
        };
        let mut arguments = arguments
            .into_iter()
            .map(|argument| {
                argument
                    .into_string()
                    .map_err(|raw| UsageError(format!("{} is not UTF-8", raw.display())))
            })
            .peekable();
        // The switch a name stands for, and whether it is its negation.
        let switch = |name: &str| {
            let known = |name: &str| SWITCHES.iter().copied().find(|known| *known == name);
            known(name)
                .map(|name| (name, false))
                .or_else(|| Some((known(name.strip_prefix("no-")?)?, true)))
        };
        let mut only_cwd = false;
        while let Some(argument) = arguments.next().transpose()? {
            let option = argument.strip_prefix("--").filter(|_| !only_cwd);
            let Some(option) = option else {
                match argument.as_str() {
                    "-h" if !only_cwd => flags.help = true,
                    "start" | "serve"
                        if !only_cwd && flags.command.is_none() && flags.cwd.is_none() =>
                    {
                        flags.command = Some(argument);
                    }
                    _ if flags.cwd.is_none() && (only_cwd || !argument.starts_with('-')) => {
                        flags.cwd = Some(argument);
                    }
                    _ => return Err(UsageError(format!("unexpected argument {argument}"))),
                }
                continue;
            };
            let (name, inline) = match option.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (option, None),
            };
            if let Some(name) = VALUES.iter().find(|known| **known == name) {
                let value = match inline {
                    Some(value) => value,
                    None => arguments
                        .next()
                        .transpose()?
                        .ok_or_else(|| UsageError(format!("--{name} needs a value")))?,
                };
                flags.values.push((name, value));
            } else if let Some((name, negated)) = switch(name) {
                let word = match inline {
                    Some(word) => Some(word),
                    // As upstream: a word that reads as a boolean belongs to
                    // the switch, not to what follows it.
                    None => arguments
                        .next_if(|next| matches!(next, Ok(word) if truth(word).is_some()))
                        .transpose()?,
                };
                let value = match word {
                    Some(word) if negated => {
                        return Err(UsageError(format!("--no-{name} takes no value: {word}")));
                    }
                    Some(word) => word,
                    None => (!negated).to_string(),
                };
                let name = if name == "log-ws-events" {
                    "log-websocket-events"
                } else {
                    name
                };
                flags.values.push((name, value));
            } else {
                match name {
                    "" => only_cwd = true,
                    "help" => flags.help = true,
                    "version" => flags.version = true,
                    _ => return Err(UsageError(format!("unknown option --{name}"))),
                }
            }
        }
        Ok(flags)
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .rfind(|(known, _)| *known == name)
            .map(|(_, value)| value.as_str())
    }
}

impl Surroundings<'_> {
    fn path(&self, value: &str) -> Result<PathBuf, UsageError> {
        let expanded = match (value.strip_prefix('~'), &self.home) {
            (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
                home.join(rest.trim_start_matches('/'))
            }
            _ => self.cwd.join(value),
        };
        absolute(expanded).map_err(|error| UsageError(format!("{value}: {error}")))
    }

    /// The data directory a `--base-dir`, or none, stands for.
    pub fn base_dir(&self, named: Option<&str>) -> Result<PathBuf, UsageError> {
        // Upstream falls back to T3CODE_HOME and ~/.t3. A shell of an agent
        // that T3 Code runs has the first set to the home of that live server,
        // and talia is not ready to work on the data of either.
        let base_dir = match (
            named.map(str::trim).filter(|value| !value.is_empty()),
            &self.home,
        ) {
            (Some(named), _) => self.path(named)?,
            (None, Some(home)) if home.is_absolute() => home.join(DEFAULT_BASE_DIR),
            (None, _) => {
                return Err(UsageError(
                    "--base-dir is needed: there is no home directory to keep data in".to_owned(),
                ));
            }
        };
        self.refuse_the_other_home(&base_dir)?;
        Ok(base_dir)
    }

    /// As upstream (`runDefaultServerCommand`): a word that is no command and no folder is a
    /// mistake, and starts nothing. A new folder is named by its path.
    fn refuse_wrong_command(&self, word: &str) -> Result<(), UsageError> {
        let is_path = [".", "..", "~"].contains(&word) || word.contains('/');
        if is_path || self.cwd.join(word).is_dir() {
            return Ok(());
        }
        Err(UsageError(format!(
            "there is no command and no folder {word}. To start talia in a new folder, name its \
             path, as in ./{word}"
        )))
    }

    /// Refuses new data among the versions of talia, which come and go. What is
    /// there already still starts: gives what to say of it.
    fn misplaced(&self, base_dir: &Path, state_dir: &Path) -> Result<Option<String>, UsageError> {
        let Some(home) = &self.home else {
            return Ok(None);
        };
        let state = StateDir::new(state_dir);
        let is_there = |database: PathBuf| std::fs::symlink_metadata(database).is_ok();
        let has_data = is_there(state.database()) || is_there(state.legacy_database());
        match talia_service::misplaced(home, base_dir, has_data) {
            Some(why) if !has_data => Err(UsageError(why)),
            why => Ok(why),
        }
    }

    /// Two servers on one database lose data, and T3 Code's own may not even
    /// run now. Only the folder it uses by default: tests open other homes of
    /// its server on purpose.
    fn refuse_the_other_home(&self, base_dir: &Path) -> Result<(), UsageError> {
        let Some(home) = &self.home else {
            return Ok(());
        };
        let theirs = home.join(OTHER_BASE_DIR);
        let is_theirs = |ours: &Path, theirs: &Path| {
            let real = |path: &Path| path.canonicalize().ok();
            ours == theirs || real(ours).is_some_and(|ours| Some(ours) == real(theirs))
        };
        if is_theirs(base_dir, &theirs)
            || ["userdata", "dev"]
                .iter()
                .any(|name| is_theirs(&base_dir.join(name), &theirs.join(name)))
        {
            return Err(UsageError(format!(
                "{} is the data of T3 Code, and talia would change it. Run `talia import` to \
                 copy it to ~/{DEFAULT_BASE_DIR}, then start talia without --base-dir.",
                base_dir.display()
            )));
        }
        Ok(())
    }
}

/// The arguments after `import`.
fn import(
    mut arguments: impl Iterator<Item = OsString>,
    around: &Surroundings<'_>,
) -> Result<Command, UsageError> {
    let (mut from, mut to, mut replace) = (None, None, false);
    while let Some(argument) = arguments.next() {
        let argument = argument.to_string_lossy().into_owned();
        let (name, inline) = match argument.split_once('=') {
            Some((name, value)) => (name, Some(OsString::from(value))),
            None => (argument.as_str(), None),
        };
        let folder = match name {
            "--from" => &mut from,
            "--to" => &mut to,
            "--replace" if inline.is_none() => {
                replace = true;
                continue;
            }
            "-h" | "--help" => return Ok(Command::Help(help::IMPORT)),
            _ => return Err(UsageError(format!("import does not take {argument}"))),
        };
        let value = inline.or_else(|| arguments.next());
        let value = value.and_then(|value| value.into_string().ok());
        let value = value.filter(|value| !value.trim().is_empty());
        let value = value.ok_or_else(|| UsageError(format!("{name} needs a folder")))?;
        *folder = Some(around.path(&value)?);
    }
    let below_home = |named: Option<PathBuf>, option: &str, name: &str| {
        let home = around.home.as_ref().filter(|home| home.is_absolute());
        named
            .or_else(|| Some(home?.join(name)))
            .ok_or_else(|| UsageError(format!("{option} is needed: there is no home directory")))
    };
    let to = below_home(to, "--to", DEFAULT_BASE_DIR)?;
    around.misplaced(&to, &to.join("userdata"))?;
    Ok(Command::Import(Import {
        from: below_home(from, "--from", OTHER_BASE_DIR)?,
        to,
        replace,
    }))
}

/// The arguments after `service`.
fn service(
    mut arguments: impl Iterator<Item = OsString>,
    around: &Surroundings<'_>,
) -> Result<Command, UsageError> {
    const TAKEN: &[&str] = &[
        "base-dir",
        "port",
        "host",
        "lan",
        "static-dir",
        "log-level",
        "tailscale-serve",
        "tailscale-serve-port",
    ];
    let what = arguments.next().unwrap_or_default();
    let arguments: Vec<OsString> = arguments.collect();
    let command = match what.to_string_lossy().as_ref() {
        "install" => None,
        "status" => Some(talia_service::Command::Status),
        "restart" => Some(talia_service::Command::Restart),
        "stop" => Some(talia_service::Command::Stop),
        "uninstall" => Some(talia_service::Command::Uninstall),
        "update" => return update(&arguments, around),
        // Not in the help: a server asks systemd or launchd to run it.
        "finish-update" => return finish(&arguments),
        // The same for a server without them (`by_hand.rs` in talia-service).
        "finish-by-hand" => return finish_by_hand(&arguments, around),
        "take-over" => return take_over(&arguments),
        "finish-left" => return finish_left(&arguments, around),
        // The same for the app on this computer, before and after its switch.
        "tailscale" => return tailscale(&arguments, around),
        "protect" => return protect(&arguments),
        "" | "-h" | "--help" => return Ok(Command::Help(help::SERVICE)),
        "start" => {
            return Err(UsageError(
                "service has no start: `talia service restart` also starts it when it is stopped"
                    .to_owned(),
            ));
        }
        other => return Err(UsageError(format!("there is no `talia service {other}`"))),
    };
    let flags = Flags::read(arguments.iter().cloned())?;
    if flags.help {
        return Ok(Command::Help(help::SERVICE));
    }
    let unknown = flags.values.iter().find(|(name, _)| match command {
        Some(_) => true,
        None => !TAKEN.contains(name),
    });
    if let Some((name, _)) = unknown {
        let what = what.to_string_lossy();
        return Err(UsageError(format!("service {what} does not take --{name}")));
    }
    if let Some(argument) = flags.command.iter().chain(&flags.cwd).next() {
        return Err(UsageError(format!("unexpected argument {argument}")));
    }
    if let Some(command) = command {
        return Ok(Command::Service(command));
    }
    Ok(Command::Service(talia_service::Command::Install(
        install_options(arguments, &flags, around)?,
    )))
}

/// The arguments after `service tailscale`: `on` or `off`, or a look at what `on`
/// would do.
fn tailscale(arguments: &[OsString], around: &Surroundings<'_>) -> Result<Command, UsageError> {
    let wrong = || UsageError("service tailscale is for talia's app alone".to_owned());
    let (mut turns, mut port, mut base_dir) = (None, None, None);
    let mut arguments = arguments.iter().map(|word| word.to_string_lossy());
    while let Some(word) = arguments.next() {
        match word.as_ref() {
            "on" | "off" if turns.is_none() => turns = Some(word == "on"),
            "--port" => {
                let named = arguments.next().and_then(|port| port.parse().ok());
                port = Some(named.filter(|port| *port > 0).ok_or_else(wrong)?);
            }
            "--base-dir" => base_dir = Some(arguments.next().ok_or_else(wrong)?),
            _ => return Err(wrong()),
        }
    }
    let base_dir = around.base_dir(base_dir.as_deref())?;
    let port = match (turns, port) {
        (None, port) => return Ok(Command::LookAtTailscale { base_dir, port }),
        (Some(false), Some(_)) => return Err(wrong()),
        (Some(false), None) => None,
        (Some(true), port) => Some(port.unwrap_or(talia_tailscale::DEFAULT_SERVE_PORT)),
    };
    Ok(Command::Service(talia_service::Command::Tailscale {
        base_dir,
        port,
    }))
}

/// The arguments after `service protect`.
fn protect(arguments: &[OsString]) -> Result<Command, UsageError> {
    let mut protect = talia_service::Protect {
        undo: false,
        yes: false,
    };
    for argument in arguments {
        match argument.to_string_lossy().as_ref() {
            "--undo" => protect.undo = true,
            "--yes" => protect.yes = true,
            "-h" | "--help" => return Ok(Command::Help(help::SERVICE)),
            other => {
                return Err(UsageError(format!("service protect does not take {other}")));
            }
        }
    }
    Ok(Command::Service(talia_service::Command::Protect(protect)))
}

fn is_id(id: &&str) -> bool {
    (1..=64).contains(&id.len())
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// The arguments after `service finish-by-hand`: the id and the data folder.
fn finish_by_hand(
    arguments: &[OsString],
    around: &Surroundings<'_>,
) -> Result<Command, UsageError> {
    match arguments {
        [id, folder]
            if let (Some(id), Some(folder)) = (id.to_str().filter(is_id), folder.to_str()) =>
        {
            Ok(Command::Service(talia_service::Command::FinishByHand {
                id: id.to_owned(),
                base_dir: around.path(folder)?,
            }))
        }
        _ => Err(UsageError(
            "service finish-by-hand is for the server alone".to_owned(),
        )),
    }
}

/// The argument after `service finish-left`: the data folder.
fn finish_left(arguments: &[OsString], around: &Surroundings<'_>) -> Result<Command, UsageError> {
    match arguments {
        [folder] if let Some(folder) = folder.to_str().filter(|it| !it.starts_with('-')) => {
            let base_dir = around.path(folder)?;
            let left = talia_service::Command::FinishLeft { base_dir };
            Ok(Command::Service(left))
        }
        _ => Err(UsageError(
            "service finish-left is for talia's app alone".to_owned(),
        )),
    }
}

/// The arguments after `service take-over`: the app, the release, the id and the
/// name of the version's folder that was installed.
fn take_over(arguments: &[OsString]) -> Result<Command, UsageError> {
    let words: Vec<&str> = arguments.iter().filter_map(|word| word.to_str()).collect();
    match words.as_slice() {
        [launcher, goal, id, installed]
            if arguments.len() == 4
                && (1..=64).contains(&launcher.len())
                && launcher.bytes().all(|byte| byte.is_ascii_hexdigit())
                && is_id(id)
                && !installed.starts_with('.')
                && !installed.contains('/') =>
        {
            let ask = talia_service::TakeOver {
                launcher: (*launcher).to_owned(),
                goal: (*goal).to_owned(),
                id: (*id).to_owned(),
                installed: (*installed).to_owned(),
            };
            Ok(Command::Service(talia_service::Command::TakeOver(ask)))
        }
        _ => Err(UsageError(
            "service take-over is for talia's app alone".to_owned(),
        )),
    }
}

/// The arguments after `service finish-update`: the id that a server gave.
fn finish(arguments: &[OsString]) -> Result<Command, UsageError> {
    match arguments {
        [id] if let Some(id) = id.to_str().filter(is_id) => Ok(Command::Service(
            talia_service::Command::Finish(id.to_owned()),
        )),
        _ => Err(UsageError(
            "service finish-update is for the server alone".to_owned(),
        )),
    }
}

/// The arguments after `service update`.
fn update(arguments: &[OsString], around: &Surroundings<'_>) -> Result<Command, UsageError> {
    let words: Vec<_> = arguments
        .iter()
        .map(|word| word.to_string_lossy())
        .collect();
    // The wizard puts it before what is not an option.
    let words = words.strip_prefix(&["--".into()]).unwrap_or(&words);
    match words {
        [] => Err(UsageError(
            "service update needs the folder of a package: `scripts/package.sh` in a checkout \
             makes one, in target/package. `talia update` fetches the newest release"
                .to_owned(),
        )),
        [word] if ["-h", "--help"].contains(&word.as_ref()) => Ok(Command::Help(help::SERVICE)),
        [option, ..] if option.starts_with('-') => {
            Err(UsageError(format!("service update does not take {option}")))
        }
        [package] => Ok(Command::Service(talia_service::Command::Update(
            around.path(package)?,
        ))),
        [_, more, ..] => Err(UsageError(format!("unexpected argument {more}"))),
    }
}

/// The arguments after `talia update`. What is wrong is told without the value,
/// which can be a token.
fn fetch(
    mut arguments: impl Iterator<Item = OsString>,
    around: &Surroundings<'_>,
) -> Result<Command, UsageError> {
    let mut fetch = talia_service::Fetch {
        channel: None,
        allow_downgrade: false,
        yes: false,
        token: None,
        base_dir: None,
    };
    while let Some(argument) = arguments.next() {
        let argument = argument.to_string_lossy().into_owned();
        let (name, inline) = match argument.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (argument.as_str(), None),
        };
        match (name, &inline) {
            ("-h" | "--help", None) => return Ok(Command::Help(help::UPDATE)),
            ("--yes" | "-y", None) => fetch.yes = true,
            ("--allow-downgrade", None) => fetch.allow_downgrade = true,
            ("--channel" | "--github-token" | "--base-dir", _) => {
                let next = || arguments.next().and_then(|value| value.into_string().ok());
                let value = inline.or_else(next);
                let value = value.filter(|value| !value.starts_with("--"));
                let value = value.ok_or_else(|| UsageError(format!("{name} needs a value")))?;
                match name {
                    "--channel" => {
                        let channel = talia_service::Channel::named(&value);
                        fetch.channel = Some(channel.ok_or_else(|| {
                            UsageError("--channel is stable, nightly or preview".to_owned())
                        })?);
                    }
                    "--github-token" => fetch.token = talia_service::Token::new(&value),
                    _ => fetch.base_dir = Some(around.base_dir(Some(&value))?),
                }
            }
            (name, _) if name.starts_with('-') => {
                return Err(UsageError(format!("update does not take {name}")));
            }
            _ => {
                return Err(UsageError(
                    "update takes no version: it installs the newest one of the channel".to_owned(),
                ));
            }
        }
    }
    let of_shell = |name: &str| talia_service::Token::new(&(around.env)(name)?);
    fetch.token = fetch
        .token
        .or_else(|| of_shell("GH_TOKEN"))
        .or_else(|| of_shell("GITHUB_TOKEN"));
    Ok(Command::Service(talia_service::Command::Fetch(fetch)))
}

/// What a service is installed with, by `arguments`, which `flags` has read.
fn install_options(
    arguments: Vec<OsString>,
    flags: &Flags,
    around: &Surroundings<'_>,
) -> Result<talia_service::Install, UsageError> {
    // Read as the server will read them, which sees none of these variables.
    let alone = Surroundings {
        env: &|_| None,
        home: around.home.clone(),
        cwd: around.cwd.clone(),
        program: None,
    };
    let serve = std::iter::once(OsString::from("serve")).chain(arguments);
    let Command::Run(options) = parse(serve, &alone)? else {
        return Err(UsageError("these are not options of a server".to_owned()));
    };
    let port = match options.port {
        Port::Automatic => DEFAULT_PORT,
        Port::Fixed(0) => {
            return Err(UsageError(
                "--port: a service needs one port, so that its address stays the same".to_owned(),
            ));
        }
        Port::Fixed(port) => port,
    };
    let static_dir = flags.get("static-dir").map(|named| around.path(named));
    Ok(talia_service::Install {
        base_dir: options.server.base_dir,
        host: options
            .server
            .host
            .unwrap_or_else(|| Ipv4Addr::LOCALHOST.to_string()),
        lan: options.private_network_only,
        port,
        tailscale_serve: options.tailscale_serve,
        static_dir: static_dir.transpose()?,
        log_level: flags.get("log-level").map(str::to_owned),
    })
}

/// The arguments after `up` or `status`.
fn access(
    up: bool,
    arguments: impl Iterator<Item = OsString>,
    around: &Surroundings<'_>,
) -> Result<Command, UsageError> {
    let what = if up { "up" } else { "status" };
    let own: &[&str] = match up {
        true => &["--yes", "-y", "--headless", "--connect", "--no-connect"],
        false => &["--json"],
    };
    let taken: &[&str] = if up {
        &["base-dir", "lan"]
    } else {
        &["base-dir"]
    };
    let (own, arguments): (Vec<_>, Vec<_>) =
        arguments.partition(|argument| argument.to_str().is_some_and(|it| own.contains(&it)));
    let has = |name: &str| own.iter().any(|argument| argument == name);
    let flags = Flags::read(arguments)?;
    if flags.help {
        return Ok(Command::Help(if up { help::UP } else { help::STATUS }));
    }
    if let Some((name, _)) = flags.values.iter().find(|(name, _)| !taken.contains(name)) {
        return Err(UsageError(format!("{what} does not take --{name}")));
    }
    if let Some(argument) = flags.command.iter().chain(&flags.cwd).next() {
        return Err(UsageError(format!("unexpected argument {argument}")));
    }
    let connect = match (has("--connect"), has("--no-connect")) {
        (true, true) => {
            return Err(UsageError("up takes --connect or --no-connect".to_owned()));
        }
        (false, false) => None,
        (connect, _) => Some(connect),
    };
    // Not the choice, which `lan` below says.
    let folder = flags.get("base-dir").into_iter();
    let folder = folder.flat_map(|folder| ["--base-dir".into(), folder.into()]);
    let fresh = install_options(folder.collect(), &flags, around)?;
    Ok(Command::Service(match up {
        true => talia_service::Command::Up(talia_service::Up {
            fresh,
            lan: flags
                .get("lan")
                .map(|value| boolean("--lan", value))
                .transpose()?,
            connect,
            yes: has("--yes") || has("-y"),
            headless: has("--headless"),
        }),
        false => talia_service::Command::Overview {
            base_dir: fresh.base_dir,
            json: has("--json"),
        },
    }))
}

/// The arguments after `tunnel`.
fn tunnel(
    mut arguments: impl Iterator<Item = OsString>,
    around: &Surroundings<'_>,
) -> Result<Command, UsageError> {
    use talia_tunnel::command::{ApiToken, Command as Tunnel, host_of};

    let (mut what, mut token_file, mut address, mut base_dir) = (None, None, None, None);
    let (mut domain, mut called, mut api_token) = (None, None, None);
    while let Some(argument) = arguments.next() {
        let argument = argument.to_string_lossy().into_owned();
        let (name, inline) = match argument.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(OsString::from(value))),
            _ => (argument.as_str(), None),
        };
        let value = match name {
            "--token-file" => &mut token_file,
            "--address" => &mut address,
            "--domain" => &mut domain,
            "--name" => &mut called,
            "--api-token-file" => &mut api_token,
            "--base-dir" => &mut base_dir,
            "-h" | "--help" => return Ok(Command::Help(help::TUNNEL)),
            "setup" | "status" | "remove" if what.is_none() => {
                what = Some(argument);
                continue;
            }
            _ => return Err(UsageError(format!("tunnel does not take {name}"))),
        };
        let given = inline.or_else(|| arguments.next());
        let given = given.and_then(|value| value.into_string().ok());
        let given = given.filter(|value| !value.trim().is_empty());
        *value = Some(given.ok_or_else(|| UsageError(format!("{name} needs a value")))?);
    }
    let base_dir = around.base_dir(base_dir.as_deref())?;
    let api_token = match api_token.as_deref() {
        None => None,
        Some("-") => Some(ApiToken::Stdin),
        Some(file) => Some(ApiToken::File(around.path(file)?)),
    };
    let takes_up = token_file.is_some() || address.is_some();
    let makes = domain.is_some() || called.is_some();
    if takes_up && (makes || api_token.is_some()) {
        return Err(UsageError(
            "tunnel setup takes up a tunnel (--token-file, --address) or makes one (--domain, \
             --name, --api-token-file)"
                .to_owned(),
        ));
    }
    let command = match what.as_deref() {
        Some("setup") if makes || api_token.is_some() => {
            let domain = domain.ok_or("tunnel setup needs --domain, such as example.org");
            let domain = domain.map_err(|error| UsageError(error.to_owned()))?;
            Tunnel::Make {
                domain: domain
                    .parse()
                    .map_err(|error| UsageError(format!("{error}")))?,
                name: called.unwrap_or_else(|| "talia".to_owned()),
                api_token: api_token.unwrap_or(ApiToken::Stdin),
            }
        }
        Some("setup") => Tunnel::Setup {
            host: address
                .as_deref()
                .map(host_of)
                .unwrap_or_else(|| Err("tunnel setup needs --address https://<host>".to_owned()))
                .map_err(UsageError)?,
            token_file: match token_file {
                Some(file) => around.path(&file)?,
                None => {
                    return Err(UsageError(
                        "tunnel setup needs --token-file, a file with the run token: on the \
                         command line others on this machine could read it"
                            .to_owned(),
                    ));
                }
            },
        },
        _ if takes_up || makes => {
            return Err(UsageError(
                "--token-file, --address, --domain and --name are for tunnel setup".to_owned(),
            ));
        }
        Some("remove") => Tunnel::Remove { api_token },
        Some("status") if api_token.is_none() => Tunnel::Status,
        Some("status") => {
            return Err(UsageError(
                "tunnel status needs no --api-token-file".to_owned(),
            ));
        }
        _ => return Err(UsageError("tunnel setup, status or remove?".to_owned())),
    };
    Ok(Command::Tunnel(command, base_dir.join("userdata")))
}

/// The arguments after `connect`.
fn connect(
    mut arguments: impl Iterator<Item = OsString>,
    around: &Surroundings<'_>,
) -> Result<Command, UsageError> {
    use talia_connect::NoAddress;
    use talia_connect::command::{Browser, Command as Connect};

    let refused = |why: String| Err(UsageError(why));
    let (mut what, mut browser, mut json, mut base_dir) = (None, None, false, None);
    let (mut address, mut act, mut yes) = (None, None, false);
    while let Some(argument) = arguments.next() {
        let argument = argument.to_string_lossy().into_owned();
        match argument.as_str() {
            "-h" | "--help" => return Ok(Command::Help(help::CONNECT)),
            "--json" => json = true,
            "--headless" | "--browser" if browser.is_some() => {
                return refused("connect takes --headless or --browser".to_owned());
            }
            "--headless" => browser = Some(Browser::Elsewhere),
            // Nothing is asked now. It may stand in a script.
            "--yes" | "-y" => yes = true,
            "--browser" => browser = Some(Browser::Here),
            "--base-dir" => {
                let given = arguments.next().and_then(|value| value.into_string().ok());
                let given = given.filter(|value| !value.trim().is_empty());
                let given = given.ok_or("--base-dir needs a value");
                base_dir = Some(given.map_err(|error| UsageError(error.to_owned()))?);
            }
            "--for" => {
                let given = arguments.next().and_then(|value| value.into_string().ok());
                address = Some(given.ok_or_else(|| UsageError("--for needs a value".to_owned()))?);
            }
            "link" | "login" | "status" | "unlink" | "logout" | "request" if what.is_none() => {
                what = Some(argument);
            }
            "status" | "cancel" if what.as_deref() == Some("request") && act.is_none() => {
                act = Some(argument);
            }
            other => match (
                other.strip_prefix("--base-dir="),
                other.strip_prefix("--for="),
            ) {
                (Some(given), _) if !given.trim().is_empty() => base_dir = Some(given.to_owned()),
                (_, Some(given)) => address = Some(given.to_owned()),
                _ => return refused(format!("connect does not take {other}")),
            },
        }
    }
    let links = matches!(what.as_deref(), None | Some("link"));
    if address.is_some() && (!links || browser.is_some()) {
        return refused("--for stands alone: it needs no sign-in here".to_owned());
    }
    let command = match what.as_deref() {
        _ if address.is_some() => Connect::Ask {
            // Without the address: what is refused ends up in logs.
            address: address
                .unwrap_or_default()
                .parse()
                .map_err(|error: NoAddress| UsageError(error.to_string()))?,
            json,
        },
        None | Some("link") => Connect::Link(browser),
        Some("request") => match act.as_deref() {
            Some("status") => Connect::RequestStatus { json },
            Some(_) => Connect::RequestCancel { json },
            None => return refused("connect request status or cancel?".to_owned()),
        },
        Some("login") => Connect::Login(browser),
        Some("status") => Connect::Status { json },
        Some("unlink") => Connect::Unlink,
        Some(_) => Connect::Logout,
    };
    let has_json = matches!(
        command,
        Connect::Status { .. }
            | Connect::Ask { .. }
            | Connect::RequestStatus { .. }
            | Connect::RequestCancel { .. }
    );
    if json && !has_json {
        return refused("--json is for connect status, --for and connect request".to_owned());
    }
    if browser.is_some() && !matches!(command, Connect::Link(_) | Connect::Login(_)) {
        return refused("--headless and --browser are for signing in".to_owned());
    }
    if yes && !matches!(command, Connect::Link(_) | Connect::Ask { .. }) {
        return refused("--yes is for connect alone and with --for".to_owned());
    }
    let base_dir = around.base_dir(base_dir.as_deref())?;
    Ok(Command::Connect(command, base_dir.join("userdata")))
}

pub fn parse(
    arguments: impl IntoIterator<Item = OsString>,
    around: &Surroundings<'_>,
) -> Result<Command, UsageError> {
    let mut arguments = arguments.into_iter().peekable();
    if arguments.next_if(|first| first == "import").is_some() {
        return import(arguments, around);
    }
    if arguments.next_if(|first| first == "service").is_some() {
        return service(arguments, around);
    }
    if let Some(what) = arguments.next_if(|first| first == "up" || first == "status") {
        return access(what == "up", arguments, around);
    }
    if arguments.next_if(|first| first == "install").is_some() {
        return match arguments.next() {
            None => Ok(Command::Service(talia_service::Command::AddCommand)),
            Some(help) if help == "-h" || help == "--help" => Ok(Command::Help(help::INSTALL)),
            Some(other) => Err(UsageError(format!(
                "install does not take {}: it makes the command `talia` for the installed \
                 version. `scripts/install <package>` installs one",
                other.to_string_lossy()
            ))),
        };
    }
    if arguments.next_if(|first| first == "uninstall").is_some() {
        let mut yes = false;
        for argument in arguments {
            match argument.to_string_lossy().as_ref() {
                "--yes" | "-y" => yes = true,
                "-h" | "--help" => return Ok(Command::Help(help::UNINSTALL)),
                other => return Err(UsageError(format!("uninstall does not take {other}"))),
            }
        }
        return Ok(Command::Service(talia_service::Command::RemoveAll { yes }));
    }
    if arguments.next_if(|first| first == "update").is_some() {
        return fetch(arguments, around);
    }
    if arguments.next_if(|first| first == "tunnel").is_some() {
        return tunnel(arguments, around);
    }
    if arguments.next_if(|first| first == "connect").is_some() {
        return connect(arguments, around);
    }
    if arguments.next_if(|first| first == "methods").is_some() {
        let show = crate::listing::flags(arguments).map_err(UsageError)?;
        return Ok(show.map_or(Command::Help(help::METHODS), Command::Methods));
    }
    let flags = Flags::read(arguments)?;
    if flags.help {
        return Ok(Command::Help(USAGE));
    }
    if flags.version {
        return Ok(Command::Version);
    }
    if let Some(word) = flags.cwd.as_deref().filter(|_| flags.command.is_none()) {
        around.refuse_wrong_command(word)?;
    }
    refuse_unbuilt(around.env)?;
    // Upstream does not start with an export setting it cannot read.
    talia_host::check_export_environment(around.env).map_err(|why| UsageError(why.to_owned()))?;
    // The option, else the variable, and the name to blame for a bad value.
    // An empty variable is not set, as upstream reads it; an empty option is
    // what it says (`--host ""` is every address).
    let given = |option: &str, variable: &str| {
        flags
            .get(option)
            .map(|value| (format!("--{option}"), value.to_owned()))
            .or_else(|| {
                let value = (around.env)(variable).filter(|value| !value.is_empty())?;
                Some((variable.to_owned(), value))
            })
    };
    let path = |value: &str| around.path(value);

    let envelope = match given("bootstrap-fd", "T3CODE_BOOTSTRAP_FD") {
        Some((name, value)) => {
            let fd = value
                .parse()
                .map_err(|_| UsageError(format!("{name}: {value} is not a file descriptor")))?;
            let fd = bootstrap::descriptor(fd, around.env);
            bootstrap::read(fd, bootstrap::WAIT, &SystemClock::new()).map_err(UsageError)?
        }
        None => None,
    };
    let (envelope, line) = envelope.unzip();
    let envelope = envelope.as_ref();
    let desktop = match given("mode", "T3CODE_MODE") {
        Some((name, mode)) => match mode.as_str() {
            "web" => false,
            "desktop" => true,
            _ => return Err(UsageError(format!("{name}: {mode} is not web or desktop"))),
        },
        None => envelope.is_some(),
    };
    let dev_url = given("dev-url", "VITE_DEV_SERVER_URL")
        .map(|(name, value)| dev_url(&name, &value))
        .transpose()?;
    // Upstream's order: the command line, the environment, the envelope.
    let named = flags
        .get("base-dir")
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let from_app = envelope.and_then(|envelope| envelope.t3_home.as_deref());
    let base_dir = around.base_dir(named.or(from_app))?;
    // A development server's data is kept apart, unless the folder is chosen.
    let state = if dev_url.is_some() && named.is_none() {
        "dev"
    } else {
        "userdata"
    };
    let state_dir = base_dir.join(state);
    let misplaced = around.misplaced(&base_dir, &state_dir)?;
    // Looked up once: a `talia-app` link that `scripts/install` switches later
    // must not change the files of a server that runs.
    let real = |folder: PathBuf| folder.canonicalize().unwrap_or(folder);
    let beside_program = || {
        let folder = around.program.as_deref()?.parent()?.join(WEB_FOLDER);
        folder.join("index.html").is_file().then(|| real(folder))
    };

    let headless = flags.command.as_deref() == Some("serve");
    let switch = |option: &str, variable: &str, default: bool| match given(option, variable) {
        Some((name, value)) => boolean(&name, &value),
        None => Ok(default),
    };
    let service = flags
        .get("service")
        .map_or(Ok(false), |value| boolean("--service", value))?;
    let no_browser = switch(
        "no-browser",
        "T3CODE_NO_BROWSER",
        envelope.map_or(desktop, |envelope| envelope.no_browser),
    )? || headless;
    let auto_bootstrap_project_from_cwd = switch(
        "auto-bootstrap-project-from-cwd",
        "T3CODE_AUTO_BOOTSTRAP_PROJECT_FROM_CWD",
        !desktop,
    )? && !headless;

    let explicit = given("host", "T3CODE_HOST")
        .map(|(_, value)| value)
        .or_else(|| Some(envelope?.host.clone()))
        .map(|value| host(&value));
    // As upstream: an address of one's own choosing is not filtered, and a
    // desktop app's server is not opened to the network by `--lan`.
    let lan = switch("lan", "T3CODE_LAN", false)?;
    let private_network_only = lan && explicit.is_none() && !desktop;
    let host = explicit
        .or_else(|| private_network_only.then(|| "0.0.0.0".to_owned()))
        .or_else(|| desktop.then(|| "127.0.0.1".to_owned()));
    // As upstream, the port is read and checked whether or not Serve is on.
    let serve_port = match given("tailscale-serve-port", "T3CODE_TAILSCALE_SERVE_PORT") {
        Some((name, value)) => match value.parse() {
            Ok(port) if port > 0 => port,
            _ => return Err(UsageError(format!("{name}: {value} is not a port"))),
        },
        None => envelope.map_or(talia_tailscale::DEFAULT_SERVE_PORT, |envelope| {
            envelope.tailscale_serve_port.get()
        }),
    };
    let from_app = envelope.is_some_and(|envelope| envelope.tailscale_serve_enabled);
    let tailscale_serve =
        switch("tailscale-serve", "T3CODE_TAILSCALE_SERVE", from_app)?.then_some(serve_port);

    let test_session = (around.env)(TEST_SESSION).filter(|secret| !secret.is_empty());
    // Tailscale Serve makes a loopback server reachable from the tailnet.
    if test_session.is_some() && (!is_loopback(host.as_deref()) || tailscale_serve.is_some()) {
        return Err(UsageError(format!(
            "{TEST_SESSION} is for tests and works only on a loopback host, without \
             --tailscale-serve"
        )));
    }

    let log_requests = switch(
        "log-websocket-events",
        "T3CODE_LOG_WS_EVENTS",
        dev_url.is_some(),
    )?;
    let allowed_origins: Vec<String> = (around.env)("T3CODE_DEV_ALLOWED_ORIGINS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|origin| !origin.is_empty())
        .map(str::to_owned)
        .collect();
    let dev = (dev_url.is_some() || !allowed_origins.is_empty()).then(|| {
        let (url, origin) = dev_url.clone().unzip();
        Arc::new(DevWeb {
            url,
            origin,
            allowed_origins,
        })
    });
    // Only in that mode does the app's word let anyone in.
    let app = desktop.then(|| {
        let held = |secret: Option<&String>| secret.filter(|held| !held.is_empty()).cloned();
        Arc::new(Desktop {
            token: held(envelope.map(|envelope| &envelope.desktop_bootstrap_token)),
            secret: held(envelope.and_then(|it| it.desktop_bootstrap_secret.as_ref())),
            readiness_secret: held(envelope.and_then(|it| it.desktop_readiness_secret.as_ref())),
        })
    });
    let watch_parent = desktop && envelope.is_some();

    Ok(Command::Run(Box::new(Options {
        server: ServerOptions {
            host,
            port: 0,
            state_dir,
            base_dir,
            cwd: match &flags.cwd {
                Some(cwd) => path(cwd)?,
                None => around.cwd.clone(),
            },
            static_dir: match flags.get("static-dir") {
                Some(named) => Some(real(path(named)?)),
                None => beside_program(),
            },
            no_browser,
            auto_bootstrap_project_from_cwd,
        },
        port: match given("port", "T3CODE_PORT") {
            Some((name, value)) => port(&name, &value)?,
            None => match envelope {
                Some(envelope) => Port::Fixed(envelope.port.get()),
                // The app has to know where to look.
                None if desktop => Port::Fixed(DEFAULT_PORT),
                None => Port::Automatic,
            },
        },
        headless,
        service,
        private_network_only,
        tailscale_serve,
        log_requests,
        dev,
        desktop: app,
        watch_parent,
        envelope: line,
        recorder: Recorder::default(),
        misplaced,
        log_level: match given("log-level", "T3CODE_LOG_LEVEL") {
            Some((name, value)) => level(&name, &value)?,
            None => Level::INFO,
        },
        test_session,
    })))
}

/// The folders upstream makes before anything runs (`ensureServerDirectories`).
pub(crate) fn create_folders(options: &ServerOptions) -> anyhow::Result<()> {
    StateDir::new(&options.state_dir).create()?;
    let make = |path: &Path| {
        std::fs::create_dir_all(path)
            .map_err(|error| anyhow::anyhow!("Could not create {}: {error}", path.display()))
    };
    make(&options.cwd)?;
    for name in ["caches", "worktrees"] {
        make(&options.base_dir.join(name))?;
    }
    for name in ["attachments", "logs/provider", "logs/terminals"] {
        make(&options.state_dir.join(name))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(arguments: &str, env: &[(&str, &str)]) -> Result<Options, String> {
        let around = Surroundings {
            env: &|name| {
                env.iter()
                    .find(|(known, _)| *known == name)
                    .map(|(_, value)| (*value).to_owned())
            },
            home: Some("/home/u".into()),
            cwd: "/work".into(),
            program: None,
        };
        match parse(arguments.split_whitespace().map(OsString::from), &around) {
            Ok(Command::Run(options)) => Ok(*options),
            Ok(Command::Help(_)) => Err("help".to_owned()),
            Ok(Command::Version) => Err("version".to_owned()),
            Ok(Command::Import(_)) => Err("import".to_owned()),
            Ok(Command::Methods(_)) => Err("methods".to_owned()),
            Ok(Command::Service(_) | Command::LookAtTailscale { .. }) => Err("service".to_owned()),
            Ok(Command::Tunnel(..)) => Err("tunnel".to_owned()),
            Ok(Command::Connect(..)) => Err("connect".to_owned()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// The completions and the wizard have their own list of these.
    #[test]
    fn completions_know_every_option() {
        let known: Vec<&str> = talia_cli::server_options().collect();
        for name in VALUES.iter().chain(SWITCHES) {
            // Of every command line, of `talia service` alone, or not built.
            if !["log-level", "service", "wizard"].contains(name) {
                assert!(known.contains(name), "{name}");
            }
        }
    }

    /// What they know is read here, and what the help shows is known to them.
    #[test]
    fn completions_know_the_commands_that_set_up_the_machine() {
        let around = Surroundings {
            env: &|_| None,
            home: Some("/home/u".into()),
            cwd: "/work".into(),
            program: None,
        };
        let all = talia_cli::setup_options();
        for (command, options) in &all {
            for (option, takes_value) in options {
                let mut words: Vec<OsString> = command.split(' ').map(OsString::from).collect();
                words.push(format!("--{option}").into());
                words.extend(takes_value.then(|| "5".into()));
                let Err(error) = parse(words, &around) else {
                    continue;
                };
                // Something else can be missing, or be wrong with that value.
                let error = error.to_string();
                for unknown in ["does not take", "unknown option", "there is no"] {
                    assert!(!error.contains(unknown), "{command} --{option}: {error}");
                }
            }
        }
        for own in help::OWN {
            let Ok(Command::Help(text)) = parse([own.into(), "--help".into()], &around) else {
                panic!("{own} has no help");
            };
            let known: Vec<&str> = { all.iter() }
                .filter(|(command, _)| command.split(' ').next() == Some(own))
                .flat_map(|(_, options)| options.iter().map(|(option, _)| *option))
                .collect();
            for word in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-') {
                let Some(option) = word.strip_prefix("--").filter(|it| !it.is_empty()) else {
                    continue;
                };
                let is_known = known.contains(&option)
                    || option
                        .strip_prefix("no-")
                        .is_some_and(|it| known.contains(&it));
                // Of every command line.
                assert!(
                    is_known || ["help", "log-level"].contains(&option),
                    "{own} {word}"
                );
            }
        }
    }

    #[test]
    fn a_word_that_is_no_command_starts_nothing() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("here")).unwrap();
        let around = Surroundings {
            env: &|_| None,
            home: Some("/home/u".into()),
            cwd: folder.path().into(),
            program: None,
        };
        let cwd = |arguments: &str| {
            let read = parse(arguments.split(' ').map(OsString::from), &around);
            match read.map_err(|error| error.to_string())? {
                Command::Run(options) => Ok(options.server.cwd),
                _ => Err("another command".to_owned()),
            }
        };
        for (typed, below) in [
            ("here", "here"),
            ("./conect", "conect"),
            ("--port 0 here", "here"),
            // Its own command takes any folder, as upstream's.
            ("serve conect", "conect"),
        ] {
            assert_eq!(cwd(typed), Ok(folder.path().join(below)), "{typed}");
        }
        for typed in ["conect", "--port 0 conect", "-- conect"] {
            let error = cwd(typed).unwrap_err();
            assert!(error.contains("no command and no folder conect"), "{error}");
        }
    }

    #[test]
    fn an_export_setting_that_cannot_be_read_stops_the_start() {
        for (name, value) in [
            ("T3CODE_OTLP_PROTOCOL", "grpc"),
            ("T3CODE_OTLP_HEADERS", "a-key-without-a-name"),
            ("T3CODE_OTLP_EXPORT_INTERVAL_MS", "soon"),
        ] {
            let error = read("--base-dir t", &[(name, value)]).unwrap_err();
            assert!(error.starts_with(name), "{error}");
            assert!(!error.contains(value), "{error}");
        }
        // An empty one is not set.
        assert!(read("--base-dir t", &[("T3CODE_OTLP_PROTOCOL", "")]).is_ok());
    }

    #[test]
    fn options_win_over_variables() {
        let env = [("T3CODE_PORT", "4000"), ("T3CODE_HOST", "0.0.0.0")];
        let options = read("--base-dir ~/t --port=5000 ./sub", &env).unwrap();
        assert_eq!(options.port, Port::Fixed(5000));
        assert_eq!(options.server.host.as_deref(), Some("0.0.0.0"));
        assert_eq!(options.server.state_dir, Path::new("/home/u/t/userdata"));
        assert_eq!(options.server.cwd, Path::new("/work/sub"));
        assert!(options.server.auto_bootstrap_project_from_cwd);
        assert!(!options.server.no_browser);
        assert_eq!(read("--base-dir t", &env).unwrap().port, Port::Fixed(4000));
        assert_eq!(read("--base-dir t", &[]).unwrap().port, Port::Automatic);
    }

    #[test]
    fn data_goes_below_the_home_and_never_to_a_live_server() {
        // What an agent's shell says of the server it runs in.
        let live = [("T3CODE_HOME", "/home/u/.t3")];
        let options = read("", &live).unwrap();
        assert_eq!(options.server.base_dir, Path::new("/home/u/.talia"));
        let around = Surroundings {
            env: &|_| None,
            home: None,
            cwd: "/work".into(),
            program: None,
        };
        let error = parse([], &around).unwrap_err().to_string();
        assert!(error.starts_with("--base-dir is needed"), "{error}");
    }

    #[test]
    fn the_data_of_t3_code_is_not_opened() {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path();
        let start = |base_dir: &str| {
            let around = Surroundings {
                env: &|_| None,
                home: Some(home.into()),
                cwd: home.into(),
                program: None,
            };
            let arguments = ["serve", "--base-dir", base_dir].map(OsString::from);
            parse(arguments, &around).map(|_| ())
        };
        let refused = |base_dir: &str| {
            let error = start(base_dir).unwrap_err().to_string();
            assert!(error.contains("Run `talia import`"), "{error}");
        };
        // Also before it is there: T3 Code would then find talia's data.
        refused("~/.t3");
        refused(".t3/");
        std::fs::create_dir_all(home.join(".t3/userdata")).unwrap();
        refused(".t3/userdata/..");
        std::os::unix::fs::symlink(home.join(".t3"), home.join("link")).unwrap();
        refused("link");
        std::fs::create_dir(home.join("own")).unwrap();
        start("own").unwrap();
        std::os::unix::fs::symlink(home.join(".t3/userdata"), home.join("own/userdata")).unwrap();
        refused("own");
        // A home of its server that is not the installed one's.
        std::fs::create_dir_all(home.join("test/userdata")).unwrap();
        start("test").unwrap();
        start("~/.t3/worktrees/talia/target/home").unwrap();
    }

    #[test]
    fn new_data_is_not_put_among_the_versions() {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path();
        let share = home.join(".local/share");
        std::fs::create_dir_all(share.join("talia-apps/1111111")).unwrap();
        std::os::unix::fs::symlink("talia-apps/1111111", share.join("talia-app")).unwrap();
        std::os::unix::fs::symlink(share.join("talia-app"), home.join("link")).unwrap();
        let read = |line: &str| {
            let around = Surroundings {
                env: &|_| None,
                home: Some(home.into()),
                cwd: home.into(),
                program: None,
            };
            parse(line.split_whitespace().map(OsString::from), &around)
        };
        let commands = [
            "serve --base-dir",
            "service install --base-dir",
            "import --to",
        ];
        for command in commands {
            for place in [
                "~/.local/share/talia-app/data",
                ".local/share/talia-apps/1111111/data/more",
                ".local/share/talia-apps",
                "link/data",
            ] {
                let error = read(&format!("{command} {place}")).unwrap_err().to_string();
                assert!(
                    error.contains("where the versions of talia are")
                        && error.ends_with("Name a folder elsewhere, or none for ~/.talia."),
                    "{error}"
                );
            }
            read(&format!("{command} .local/share/talia-data")).unwrap();
        }
        // What somebody has there still starts.
        let state = share.join("talia-apps/1111111/data/userdata");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join("statev2.sqlite"), "").unwrap();
        for command in commands {
            let command = read(&format!("{command} ~/.local/share/talia-app/data")).unwrap();
            if let Command::Run(options) = command {
                let said = options.misplaced.unwrap();
                let how = "`mv ~/.local/share/talia-app/data ~/talia-data`";
                assert!(said.contains(how), "{said}");
            }
        }
        let Command::Run(options) = read("serve").unwrap() else {
            panic!("not a server");
        };
        assert_eq!(options.misplaced, None);
    }

    #[test]
    fn import_takes_two_folders() {
        let read = |arguments: &str| {
            let around = Surroundings {
                env: &|_| None,
                home: Some("/home/u".into()),
                cwd: "/work".into(),
                program: None,
            };
            match parse(arguments.split_whitespace().map(OsString::from), &around) {
                Ok(Command::Import(import)) => Ok(import),
                Ok(_) => Err("another command".to_owned()),
                Err(error) => Err(error.to_string()),
            }
        };
        let import = |from: &str, to: &str, replace| Import {
            from: from.into(),
            to: to.into(),
            replace,
        };
        assert_eq!(
            read("import"),
            Ok(import("/home/u/.t3", "/home/u/.talia", false))
        );
        assert_eq!(
            read("import --replace --to=~/new --from old"),
            Ok(import("/work/old", "/home/u/new", true))
        );
        assert_eq!(
            read("import --from"),
            Err("--from needs a folder".to_owned())
        );
        assert_eq!(
            read("import here"),
            Err("import does not take here".to_owned())
        );
        // The folder of that name.
        assert_eq!(read("serve import"), Err("another command".to_owned()));
    }

    #[test]
    fn the_web_app_is_found_beside_the_program() {
        let folder = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let read = |arguments: &[&str]| {
            let around = Surroundings {
                env: &|_| None,
                home: Some("/home/u".into()),
                cwd: "/work".into(),
                program: Some(folder.path().join("talia")),
            };
            match parse(arguments.iter().map(OsString::from), &around) {
                Ok(Command::Run(options)) => options.server.static_dir,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(read(&[]), None);
        let web = folder.path().join("web");
        std::fs::create_dir(&web).unwrap();
        assert_eq!(read(&[]), None);
        std::fs::write(web.join("index.html"), "").unwrap();
        assert_eq!(read(&[]), Some(web));
        let named = read(&["--static-dir", "other"]);
        assert_eq!(named, Some("/work/other".into()));
    }

    #[test]
    fn links_to_the_web_app_are_followed_once() {
        let folder = tempfile::tempdir().unwrap();
        let top = folder.path().canonicalize().unwrap();
        for name in ["old/web", "new/web"] {
            std::fs::create_dir_all(top.join(name)).unwrap();
            std::fs::write(top.join(name).join("index.html"), "").unwrap();
        }
        let link = top.join("app");
        std::os::unix::fs::symlink(top.join("old"), &link).unwrap();
        let around = Surroundings {
            env: &|_| None,
            home: Some("/home/u".into()),
            cwd: top.clone(),
            program: Some(link.join("talia")),
        };
        let read = |arguments: &[&str]| match parse(arguments.iter().map(OsString::from), &around) {
            Ok(Command::Run(options)) => options.server.static_dir,
            other => panic!("{other:?}"),
        };
        let old = Some(top.join("old/web"));
        assert_eq!(read(&[]), old);
        assert_eq!(read(&["--static-dir", "app/web"]), old);
    }

    #[test]
    fn version_needs_nothing_else() {
        assert_eq!(read("--version", &[]).unwrap_err(), "version");
        assert_eq!(
            read("serve --base-dir ~/.t3 --version", &[]).unwrap_err(),
            "version"
        );
    }

    #[test]
    fn serve_is_headless() {
        let options = read(
            "serve --base-dir t --auto-bootstrap-project-from-cwd --no-browser=false",
            &[],
        )
        .unwrap();
        assert!(options.server.no_browser);
        assert!(!options.server.auto_bootstrap_project_from_cwd);
    }

    #[test]
    fn lan_listens_everywhere_unless_an_address_is_named() {
        let lan = |arguments: &str, env: &[(&str, &str)]| {
            let options = read(&format!("--base-dir t {arguments}"), env).unwrap();
            (options.server.host, options.private_network_only)
        };
        let everywhere = (Some("0.0.0.0".to_owned()), true);
        assert_eq!(lan("--lan", &[]), everywhere);
        assert_eq!(lan("", &[("T3CODE_LAN", "1")]), everywhere);
        assert_eq!(lan("", &[]), (None, false));
        assert_eq!(lan("--lan=false", &[("T3CODE_LAN", "1")]), (None, false));
        let named = (Some("10.0.0.2".to_owned()), false);
        assert_eq!(lan("--lan --host 10.0.0.2", &[]), named);
        assert_eq!(lan("--lan", &[("T3CODE_HOST", "10.0.0.2")]), named);
        let test = [(TEST_SESSION, "secret")];
        assert!(read("--base-dir t --lan", &test).is_err());

        // A switch takes a boolean word after it, and only such a word.
        assert_eq!(lan("--lan false", &[("T3CODE_LAN", "1")]), (None, false));
        assert_eq!(lan("--lan on", &[]), everywhere);
        assert_eq!(lan("--no-lan", &[("T3CODE_LAN", "1")]), (None, false));
        let served = read("--base-dir t --lan serve", &[]).unwrap();
        assert!(served.headless && served.private_network_only);
        assert_eq!(
            read("--base-dir t --no-lan false", &[]).unwrap_err(),
            "--no-lan takes no value: false"
        );
        assert!(read("--base-dir t --no-lan=true", &[]).is_err());

        // An address of one's own, the empty one too, is not filtered.
        let every = (Some("0.0.0.0".to_owned()), false);
        assert_eq!(lan("--lan --host 0.0.0.0", &[]), every);
        assert_eq!(lan("--lan --host=", &[]), (Some(String::new()), false));
        assert_eq!(lan("--host=", &[]), (Some(String::new()), false));
    }

    #[test]
    fn an_empty_variable_is_not_set() {
        let empty = [
            ("T3CODE_HOST", ""),
            ("T3CODE_PORT", ""),
            ("T3CODE_LOG_LEVEL", ""),
            ("T3CODE_MODE", ""),
            ("T3CODE_NO_BROWSER", ""),
            ("T3CODE_AUTO_BOOTSTRAP_PROJECT_FROM_CWD", ""),
            ("T3CODE_LAN", ""),
        ];
        let options = read("--base-dir t", &empty).unwrap();
        assert_eq!(options.server.host, None);
        assert!(!options.private_network_only && !options.server.no_browser);
        assert!(options.server.auto_bootstrap_project_from_cwd);
        assert_eq!(options.port, Port::Automatic);
        // An empty host does not overrule `--lan`, which would open every
        // address without the filter.
        let options = read("--base-dir t --lan", &empty).unwrap();
        assert_eq!(options.server.host.as_deref(), Some("0.0.0.0"));
        assert!(options.private_network_only);
        let maybe = read("--base-dir t", &[("T3CODE_LAN", "maybe")]).unwrap_err();
        assert_eq!(maybe, "T3CODE_LAN: maybe is not true or false");
    }

    #[test]
    fn tailscale_serve_takes_a_port() {
        let served = |arguments: &str, env: &[(&str, &str)]| {
            let options = read(&format!("--base-dir t {arguments}"), env);
            options.map(|options| options.tailscale_serve)
        };
        assert_eq!(served("", &[]), Ok(None));
        assert_eq!(served("--tailscale-serve", &[]), Ok(Some(443)));
        assert_eq!(
            served("--tailscale-serve --tailscale-serve-port 8443", &[]),
            Ok(Some(8443))
        );
        let env = [
            ("T3CODE_TAILSCALE_SERVE", "1"),
            ("T3CODE_TAILSCALE_SERVE_PORT", "10000"),
        ];
        assert_eq!(served("", &env), Ok(Some(10000)));
        assert_eq!(served("--no-tailscale-serve", &env), Ok(None));
        assert_eq!(served("--tailscale-serve-port=8443", &env), Ok(Some(8443)));
        // A session that anybody with its secret gets stays on this machine.
        let test = [(TEST_SESSION, "secret")];
        assert!(served("", &test).is_ok());
        let refused = served("--tailscale-serve", &test).unwrap_err();
        assert!(refused.contains("without --tailscale-serve"), "{refused}");
        // A port alone publishes nothing.
        assert_eq!(served("--tailscale-serve-port 8443", &[]), Ok(None));
        assert_eq!(
            served("--tailscale-serve-port 0", &[]),
            Err("--tailscale-serve-port: 0 is not a port".to_owned())
        );
        assert!(served("", &[("T3CODE_TAILSCALE_SERVE_PORT", "x")]).is_err());
    }

    #[test]
    fn requests_are_logged_when_asked_for_under_either_name() {
        let logged = |arguments: &str, env: &[(&str, &str)]| {
            let options = read(&format!("--base-dir t {arguments}"), env).unwrap();
            options.log_requests
        };
        assert!(!logged("", &[]));
        assert!(logged("--log-websocket-events", &[]));
        assert!(logged("--log-ws-events true", &[]));
        assert!(logged("", &[("T3CODE_LOG_WS_EVENTS", "1")]));
        assert!(!logged(
            "--no-log-ws-events",
            &[("T3CODE_LOG_WS_EVENTS", "1")]
        ));
    }

    #[test]
    fn connect_links_unless_it_is_told_something_else() {
        use talia_connect::command::{Browser, Command as Connect};

        let read = |arguments: &str| {
            let around = Surroundings {
                env: &|_| None,
                home: Some("/home/u".into()),
                cwd: "/work".into(),
                program: None,
            };
            match parse(arguments.split_whitespace().map(OsString::from), &around) {
                Ok(Command::Connect(command, state)) => Ok((command, state)),
                Ok(_) => Err("another command".to_owned()),
                Err(error) => Err(error.to_string()),
            }
        };
        let state = PathBuf::from("/home/u/.talia/userdata");
        for (arguments, command) in [
            ("connect", Connect::Link(None)),
            (
                "connect link --headless",
                Connect::Link(Some(Browser::Elsewhere)),
            ),
            (
                "connect login --browser",
                Connect::Login(Some(Browser::Here)),
            ),
            ("connect status", Connect::Status { json: false }),
            ("connect --json status", Connect::Status { json: true }),
            (
                "connect --for a@b.org",
                Connect::Ask {
                    address: "a@b.org".parse().unwrap(),
                    json: false,
                },
            ),
            (
                "connect --json --for=a@b.org",
                Connect::Ask {
                    address: "a@b.org".parse().unwrap(),
                    json: true,
                },
            ),
            (
                "connect request status",
                Connect::RequestStatus { json: false },
            ),
            (
                "connect request cancel --json",
                Connect::RequestCancel { json: true },
            ),
            ("connect --yes", Connect::Link(None)),
            ("connect unlink", Connect::Unlink),
            ("connect logout", Connect::Logout),
        ] {
            assert_eq!(read(arguments), Ok((command, state.clone())), "{arguments}");
        }
        for arguments in ["connect status --base-dir t", "connect status --base-dir=t"] {
            let there = PathBuf::from("/work/t/userdata");
            assert_eq!(
                read(arguments),
                Ok((Connect::Status { json: false }, there))
            );
        }
        for (arguments, why) in [
            ("connect me", "does not take me"),
            ("connect login link", "does not take link"),
            ("connect --token x", "does not take --token"),
            ("connect --json", "for connect status"),
            ("connect --headless --browser", "--headless or --browser"),
            ("connect logout --headless", "for signing in"),
            ("connect status --yes", "for connect alone"),
            ("connect --base-dir", "needs a value"),
            ("connect --for", "needs a value"),
            ("connect --for me", "Enter a valid email address."),
            ("connect --for a@b.org --headless", "stands alone"),
            ("connect status --for a@b.org", "stands alone"),
            ("connect request", "status or cancel"),
            ("connect request unlink", "does not take unlink"),
            ("connect cancel", "does not take cancel"),
            ("connect --base-dir ~/.t3", "the data of T3 Code"),
        ] {
            let error = read(arguments).unwrap_err();
            assert!(error.contains(why), "{arguments}: {error}");
        }
    }

    #[test]
    fn a_tunnel_is_set_up_with_an_address_and_a_file() {
        use talia_tunnel::command::{ApiToken, Command as Tunnel};

        let read = |arguments: &str| {
            let around = Surroundings {
                env: &|_| None,
                home: Some("/home/u".into()),
                cwd: "/work".into(),
                program: None,
            };
            match parse(arguments.split_whitespace().map(OsString::from), &around) {
                Ok(Command::Tunnel(command, state)) => Ok((command, state)),
                Ok(_) => Err("another command".to_owned()),
                Err(error) => Err(error.to_string()),
            }
        };
        let state = PathBuf::from("/home/u/.talia/userdata");
        let setup = Tunnel::Setup {
            host: "talia.example.org".parse().unwrap(),
            token_file: "/work/key".into(),
        };
        for arguments in [
            "tunnel setup --token-file key --address https://Talia.example.org/",
            "tunnel setup --address=talia.example.org --token-file=key",
        ] {
            assert_eq!(read(arguments), Ok((setup.clone(), state.clone())));
        }
        assert_eq!(
            read("tunnel --base-dir t status"),
            Ok((Tunnel::Status, "/work/t/userdata".into()))
        );
        let made = |name: &str, api_token| {
            let (domain, name) = ("example.org".parse().unwrap(), name.to_owned());
            let make = Tunnel::Make {
                domain,
                name,
                api_token,
            };
            Ok((make, state.clone()))
        };
        assert_eq!(
            read("tunnel setup --domain example.org"),
            made("talia", ApiToken::Stdin)
        );
        assert_eq!(
            read("tunnel setup --domain example.org --name t --api-token-file key"),
            made("t", ApiToken::File("/work/key".into()))
        );
        let with_token = Tunnel::Remove {
            api_token: Some(ApiToken::Stdin),
        };
        assert_eq!(
            read("tunnel remove --api-token-file -"),
            Ok((with_token, state.clone()))
        );
        assert_eq!(
            read("tunnel remove"),
            Ok((Tunnel::Remove { api_token: None }, state))
        );
        for (arguments, why) in [
            ("tunnel", "setup, status or remove?"),
            ("tunnel setup --token-file key", "needs --address"),
            ("tunnel setup --address a.example.org", "needs --token-file"),
            ("tunnel setup --name t", "needs --domain"),
            (
                "tunnel setup --domain a.example.org --address a.example.org",
                "or makes one",
            ),
            (
                "tunnel setup --domain example.org --api-token eyJh",
                "does not take --api-token",
            ),
            (
                "tunnel status --api-token-file key",
                "needs no --api-token-file",
            ),
            ("tunnel setup --token eyJh", "does not take --token"),
            ("tunnel setup --token=eyJh", "does not take --token"),
            (
                "tunnel status --address a.example.org",
                "are for tunnel setup",
            ),
            ("tunnel status remove", "does not take remove"),
            ("tunnel status --base-dir ~/.t3", "the data of T3 Code"),
            (
                "tunnel setup --token-file key --address http://a.example.org",
                "https://",
            ),
            (
                "tunnel setup --token-file key --address https://a.example.org/x",
                "not a host name",
            ),
        ] {
            let error = read(arguments).unwrap_err();
            assert!(error.contains(why), "{arguments}: {error}");
            assert!(!error.contains("eyJh"), "{error}");
        }
    }

    #[test]
    fn hosts() {
        let host = |value| read(&format!("--base-dir t --host {value}"), &[]).unwrap();
        assert_eq!(host("localhost").server.host.as_deref(), Some("127.0.0.1"));
        assert_eq!(host("[::1]").server.host.as_deref(), Some("::1"));
        assert!(is_loopback(Some("::1")) && is_loopback(None) && !is_loopback(Some("")));
        assert!(is_wildcard("") && is_wildcard("::") && !is_wildcard("127.0.0.1"));
    }

    #[test]
    fn variables_of_what_is_not_built_are_refused_by_name() {
        let read = |name: &str, value: &str| read("--base-dir t", &[(name, value)]);
        for name in UNBUILT_VARIABLES {
            assert_eq!(
                read(name, "1").unwrap_err(),
                format!("{name} is not available on this server yet")
            );
            assert!(read(name, " ").is_ok(), "{name}");
        }
        let flags = |value| read("T3CODE_FEATURE_FLAGS", value);
        assert!(flags("home_widgets=true").is_ok());
        assert!(flags("secret_providers,secret_providers=false,github_app_client_id=x").is_ok());
    }

    #[test]
    fn refusals() {
        let error = |arguments: &str| read(arguments, &[]).unwrap_err();
        assert_eq!(error("--port"), "--port needs a value");
        assert_eq!(error("--base-dir t --port x"), "--port: x is not a port");
        assert_eq!(error("--nope"), "unknown option --nope");
        assert_eq!(
            error("--base-dir t --dev-url=file:///x"),
            "--dev-url: file:///x is not a web address"
        );
        assert_eq!(
            error("--base-dir t --mode server"),
            "--mode: server is not web or desktop"
        );
        assert_eq!(
            error("--base-dir t --bootstrap-fd x"),
            "--bootstrap-fd: x is not a file descriptor"
        );
        assert_eq!(error("a b"), "unexpected argument b");
        let test = [(TEST_SESSION, "secret")];
        assert!(read("--base-dir t --host 0.0.0.0", &test).is_err());
        assert!(read("--base-dir t", &test).unwrap().test_session.is_some());
    }

    #[test]
    fn a_development_server_keeps_its_data_apart() {
        let options = read("--dev-url http://localhost:5733", &[]).unwrap();
        let dev = options.dev.unwrap();
        assert_eq!(dev.url.as_deref(), Some("http://localhost:5733/"));
        assert_eq!(dev.origin.as_deref(), Some("http://localhost:5733"));
        assert_eq!(options.server.state_dir, Path::new("/home/u/.talia/dev"));
        assert!(options.log_requests);
        let env = [
            ("VITE_DEV_SERVER_URL", "https://box.example/app?x=1"),
            ("T3CODE_DEV_ALLOWED_ORIGINS", " http://a , ,http://b"),
        ];
        let options = read("--base-dir t --log-websocket-events=false", &env).unwrap();
        assert_eq!(options.server.state_dir, Path::new("/work/t/userdata"));
        assert!(!options.log_requests);
        let dev = options.dev.unwrap();
        assert_eq!(dev.origin.as_deref(), Some("https://box.example"));
        assert_eq!(dev.allowed_origins, ["http://a", "http://b"]);
        // The pages alone, without a development server.
        let env = [("T3CODE_DEV_ALLOWED_ORIGINS", "http://a")];
        let options = read("--base-dir t", &env).unwrap();
        assert_eq!(options.dev.unwrap().url, None);
        assert_eq!(options.server.state_dir, Path::new("/work/t/userdata"));
        assert!(!options.log_requests);
        assert_eq!(read("--base-dir t", &[]).unwrap().dev, None);
    }

    #[test]
    fn an_update_takes_its_token_where_upstream_does_and_shows_it_nowhere() {
        use talia_service::{Channel, Token};
        let read = |line: &str, env: &[(&str, &str)]| {
            let variable = |name: &str| {
                let found = env.iter().find(|(set, _)| *set == name);
                found.map(|(_, value)| (*value).to_owned())
            };
            let around = Surroundings {
                env: &variable,
                home: Some("/home/u".into()),
                cwd: "/work".into(),
                program: None,
            };
            match parse(line.split(' ').map(OsString::from), &around) {
                Ok(Command::Service(talia_service::Command::Fetch(fetch))) => Ok(fetch),
                Ok(other) => panic!("{other:?}"),
                Err(error) => Err(error.to_string()),
            }
        };
        let line = "update --channel nightly --allow-downgrade -y --base-dir ~/other";
        let fetch = read(line, &[]).unwrap();
        assert_eq!(fetch.channel, Some(Channel::Nightly));
        assert!(fetch.allow_downgrade && fetch.yes && fetch.token.is_none());
        assert_eq!(fetch.base_dir, Some("/home/u/other".into()));

        let both = [("GH_TOKEN", " first "), ("GITHUB_TOKEN", "second")];
        for (line, env, token) in [
            ("update --github-token=given", &both[..], "given"),
            ("update --github-token given", &both, "given"),
            ("update --github-token=", &both, "first"),
            ("update", &both, "first"),
            ("update", &both[1..], "second"),
            ("update", &[("GH_TOKEN", " "), both[1]], "second"),
        ] {
            let fetch = read(line, env).unwrap();
            assert_eq!(fetch.token, Token::new(token), "{line}");
            assert!(!format!("{fetch:?}").contains(token), "{line}");
        }
        for wrong in [
            "update --github-tokn=given",
            "update given",
            "update --yes=given",
        ] {
            let error = read(wrong, &both).unwrap_err();
            assert!(!error.contains("given"), "{error}");
        }
    }

    #[test]
    fn desktop_mode_keeps_to_this_machine() {
        let options = read("--base-dir t --mode desktop --lan", &[]).unwrap();
        assert_eq!(options.server.host.as_deref(), Some("127.0.0.1"));
        assert!(!options.private_network_only);
        assert_eq!(options.port, Port::Fixed(DEFAULT_PORT));
        assert!(options.server.no_browser);
        assert!(!options.server.auto_bootstrap_project_from_cwd);
        assert_eq!(options.desktop.as_deref(), Some(&Desktop::default()));
        assert!(!options.watch_parent);
        let env = [("T3CODE_MODE", "desktop")];
        let options = read("--base-dir t --host 0.0.0.0 --no-browser=false", &env).unwrap();
        assert_eq!(options.server.host.as_deref(), Some("0.0.0.0"));
        assert!(!options.server.no_browser);
        assert_eq!(read("--base-dir t --mode web", &env).unwrap().desktop, None);
    }

    #[test]
    fn the_app_that_starts_the_server_says_how() {
        use std::io::Write as _;
        use std::os::fd::{IntoRawFd as _, OwnedFd};

        let line = r#"{"mode":"desktop","noBrowser":false,"port":3999,"host":"localhost","t3Home":"/home/u/app","desktopBootstrapToken":"seed","desktopReadinessSecret":"ready","tailscaleServeEnabled":true,"tailscaleServePort":8443}"#;
        let read_with = |arguments: &str| {
            let (from, mut to) = std::io::pipe().unwrap();
            writeln!(to, "{line}").unwrap();
            drop(to);
            // Given away: reading it closes it.
            let fd = OwnedFd::from(from).into_raw_fd();
            read(&format!("--bootstrap-fd {fd} {arguments}"), &[])
        };
        let options = read_with("").unwrap();
        assert_eq!(options.server.base_dir, Path::new("/home/u/app"));
        assert_eq!(options.server.host.as_deref(), Some("127.0.0.1"));
        assert_eq!(options.port, Port::Fixed(3999));
        assert_eq!(options.tailscale_serve, Some(8443));
        assert!(!options.server.no_browser);
        assert!(options.watch_parent);
        let app = options.desktop.unwrap();
        assert_eq!(app.token.as_deref(), Some("seed"));
        assert_eq!(app.readiness_secret.as_deref(), Some("ready"));
        assert!(!format!("{app:?}").contains("seed"));
        // The command line goes first.
        let said = "--base-dir t --port 5000 --tailscale-serve=false --no-browser";
        let options = read_with(said).unwrap();
        assert_eq!(options.server.base_dir, Path::new("/work/t"));
        assert_eq!(options.port, Port::Fixed(5000));
        assert_eq!(options.tailscale_serve, None);
        assert!(options.server.no_browser);
        // In web mode the app's word lets nobody in.
        let options = read_with("--mode web").unwrap();
        assert_eq!(options.desktop, None);
        assert!(!options.watch_parent);
    }

    #[test]
    fn a_service_is_installed_with_the_options_of_serve() {
        let read = |arguments: &str| {
            let around = Surroundings {
                // A service sees nothing of the shell it is installed from.
                env: &|name| (name == "T3CODE_PORT").then(|| "9".to_owned()),
                home: Some("/home/u".into()),
                cwd: "/work".into(),
                program: None,
            };
            match parse(arguments.split_whitespace().map(OsString::from), &around) {
                Ok(Command::Service(command)) => Ok(command),
                Ok(other) => panic!("{arguments}: {other:?}"),
                Err(error) => Err(error.to_string()),
            }
        };
        let plain = talia_service::Install {
            base_dir: "/home/u/.talia".into(),
            host: "127.0.0.1".to_owned(),
            lan: false,
            port: DEFAULT_PORT,
            tailscale_serve: None,
            static_dir: None,
            log_level: None,
        };
        let install = talia_service::Command::Install;
        assert_eq!(read("service install"), Ok(install(plain.clone())));
        assert_eq!(
            read("service install --port 5 --host localhost --static-dir ~/web --log-level debug"),
            Ok(install(talia_service::Install {
                port: 5,
                static_dir: Some("/home/u/web".into()),
                log_level: Some("debug".to_owned()),
                ..plain.clone()
            }))
        );
        assert_eq!(
            read("service install --lan"),
            Ok(install(talia_service::Install {
                host: "0.0.0.0".to_owned(),
                lan: true,
                ..plain.clone()
            }))
        );
        assert_eq!(
            read("service install --tailscale-serve --tailscale-serve-port 8443"),
            Ok(install(talia_service::Install {
                tailscale_serve: Some(8443),
                ..plain.clone()
            }))
        );
        let published = |port| {
            Ok(talia_service::Command::Tailscale {
                base_dir: "/home/u/.talia".into(),
                port,
            })
        };
        assert_eq!(read("service tailscale on"), published(Some(443)));
        assert_eq!(
            read("service tailscale on --port 8443"),
            published(Some(8443))
        );
        assert_eq!(read("service tailscale off"), published(None));
        for wrong in ["on --port 0", "off --port 1", "up", "on now", "on --lan"] {
            assert!(
                read(&format!("service tailscale {wrong}")).is_err(),
                "{wrong}"
            );
        }
        assert_eq!(read("service status"), Ok(talia_service::Command::Status));
        assert_eq!(
            read("service update target/package"),
            Ok(talia_service::Command::Update(
                "/work/target/package".into()
            ))
        );
        let up = |lan, yes| {
            Ok(talia_service::Command::Up(talia_service::Up {
                fresh: plain.clone(),
                connect: None,
                lan,
                yes,
                headless: false,
            }))
        };
        assert_eq!(
            read("service protect --undo --yes"),
            Ok(talia_service::Command::Protect(talia_service::Protect {
                undo: true,
                yes: true
            }))
        );
        let finish = |id: &str| Ok(talia_service::Command::Finish(id.to_owned()));
        assert_eq!(read("service finish-update 0a-1"), finish("0a-1"));
        for wrong in ["", " a b", " ../a", " --id"] {
            assert!(read(&format!("service finish-update{wrong}")).is_err());
        }
        assert_eq!(
            read("service finish-by-hand 0a-1 /home/u/.talia"),
            Ok(talia_service::Command::FinishByHand {
                id: "0a-1".to_owned(),
                base_dir: "/home/u/.talia".into(),
            })
        );
        let ask = talia_service::TakeOver {
            launcher: "0af".to_owned(),
            goal: "0.2.0".to_owned(),
            id: "0a-1".to_owned(),
            installed: "0afe123".to_owned(),
        };
        assert_eq!(
            read("service take-over 0af 0.2.0 0a-1 0afe123"),
            Ok(talia_service::Command::TakeOver(ask))
        );
        assert_eq!(
            read("service finish-left /home/u/.talia"),
            Ok(talia_service::Command::FinishLeft {
                base_dir: "/home/u/.talia".into(),
            })
        );
        for wrong in [
            "finish-by-hand 0a-1",
            "finish-by-hand --id /x",
            "finish-left",
            "finish-left --base-dir",
            "take-over 0af 0.2.0 0a-1",
            "take-over ../a 0.2.0 0a-1 0afe123",
            "take-over 0af 0.2.0 --id 0afe123",
            "take-over 0af 0.2.0 0a-1 ..",
            "take-over 0af 0.2.0 0a-1 ../x",
        ] {
            assert!(read(&format!("service {wrong}")).is_err(), "{wrong}");
        }
        assert_eq!(read("install"), Ok(talia_service::Command::AddCommand));
        let remove = |yes| Ok(talia_service::Command::RemoveAll { yes });
        assert_eq!(read("uninstall"), remove(false));
        assert_eq!(read("uninstall -y"), remove(true));
        assert_eq!(read("up"), up(None, false));
        assert_eq!(read("up --yes --lan"), up(Some(true), true));
        assert_eq!(read("up --no-lan"), up(Some(false), false));
        let named = |connect, headless| {
            Ok(talia_service::Command::Up(talia_service::Up {
                fresh: plain.clone(),
                connect: Some(connect),
                lan: None,
                yes: false,
                headless,
            }))
        };
        assert_eq!(read("up --connect --headless"), named(true, true));
        assert_eq!(read("up --no-connect"), named(false, false));
        assert_eq!(
            read("status --json --base-dir ~/other"),
            Ok(talia_service::Command::Overview {
                base_dir: "/home/u/other".into(),
                json: true
            })
        );
        for (wrong, why) in [
            ("service begin", "no `talia service begin`"),
            ("service update", "needs the folder of a package"),
            ("service update --port 5", "does not take --port"),
            ("service update a b", "unexpected argument b"),
            ("service protect --port 5", "does not take --port"),
            ("install target/package", "scripts/install <package>"),
            ("uninstall talia", "does not take talia"),
            ("update 0.2.0", "takes no version"),
            ("update --channel beta", "stable, nightly or preview"),
            ("update --channel", "--channel needs a value"),
            (
                "update --github-token --yes",
                "--github-token needs a value",
            ),
            ("update --port 5", "update does not take --port"),
            ("update --base-dir ~/.t3", "is the data of T3 Code"),
            ("up --port 5", "up does not take --port"),
            ("up --connect --no-connect", "--connect or --no-connect"),
            ("up --json", "unknown option --json"),
            ("status --yes", "unknown option --yes"),
            ("status here", "unexpected argument here"),
            ("service install --port 0", "needs one port"),
            ("service install --port x", "is not a port"),
            ("service install --base-dir ~/.t3", "is the data of T3 Code"),
            ("service install --no-browser", "does not take --no-browser"),
            ("service install /work", "unexpected argument /work"),
            ("service restart --port 5", "does not take --port"),
            ("service start", "`talia service restart` also starts it"),
        ] {
            let refused = read(wrong).unwrap_err();
            assert!(refused.contains(why), "{wrong}: {refused}");
        }
    }
}
