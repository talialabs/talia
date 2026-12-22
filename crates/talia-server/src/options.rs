//! The command line and environment, with upstream's names
//! (`cli/serverFlags.ts`, `cli/config.ts`).

use std::ffi::OsString;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf, absolute};

use talia_app::ServerOptions;
use talia_import::Import;
use talia_store::StateDir;
use tracing::Level;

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
       talia import [--from <dir>] [--to <dir>] [--replace]
       talia methods [--missing] [--placeholder]
       talia service install [--port <port>] [--host <host>] [--static-dir <dir>]
                             [--base-dir <dir>] [--log-level <level>]
       talia service status|restart|stop|uninstall

  start  (default) opens a browser; `serve` does not, and creates no project

  --base-dir <dir>   data directory; state is stored under userdata. Default:
                     ~/.talia. T3CODE_HOME is not read and ~/.t3 refused
  --port <port>      port to listen on (T3CODE_PORT). Default: 4773 or, when it
                     is taken, a free one; 0 always takes a free one
  --host <host>      address to listen on (T3CODE_HOST). Default: 127.0.0.1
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

  import copies the projects, threads and settings of an installed app to try
  talia with them. That app may go on running; nothing of it is changed.
    --from <dir>     the app's data directory. Default: ~/.t3
    --to <dir>       the new data directory. Default: ~/.talia
    --replace        keep what is in it as a backup, and import over it

  service runs the installed talia as a service of systemd, for your user: it
  starts with the machine and comes back after a crash. The options are those
  of `serve`; install again to change them. restart takes a newer version
  that `scripts/install` has put there.

  methods lists the calls of the web app as built, placeholder (a fixed, empty
  or refusing answer) or missing.

Boolean options also take =true and =false.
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
    pub log_level: Level,
    /// The secret of [`TEST_SESSION`].
    pub test_session: Option<String>,
    /// A variable that asks for telemetry, which is not sent.
    pub unheeded: Option<&'static str>,
}

#[derive(Debug)]
pub enum Command {
    Run(Box<Options>),
    Import(Import),
    Methods(crate::listing::Show),
    Service(talia_service::Command),
    Help,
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

/// Options of upstream that would change what the server does and are not
/// built. Ignoring one would be worse than refusing it.
const UNBUILT: &[&str] = &[
    "dev-url",
    "bootstrap-fd",
    "tailscale-serve",
    "tailscale-serve-port",
    "lan",
    "log-websocket-events",
    "log-ws-events",
];

/// Their variables, and upstream's others that ask for what is not built. A
/// switch that is off asks for nothing, nor does a variable that is blank.
const UNBUILT_SWITCHES: &[&str] = &[
    "T3CODE_LAN",
    "T3CODE_TAILSCALE_SERVE",
    "T3CODE_LOG_WS_EVENTS",
];
const UNBUILT_VARIABLES: &[&str] = &[
    "T3CODE_TAILSCALE_SERVE_PORT",
    "T3CODE_BOOTSTRAP_FD",
    "VITE_DEV_SERVER_URL",
    "T3CODE_DEV_AUTH_TOKEN",
    "T3CODE_DEV_ALLOWED_ORIGINS",
    "T3CODE_TRACE_FILE",
    "T3CODE_TRACE_MIN_LEVEL",
    "T3CODE_TRACE_TIMING_ENABLED",
    "T3CODE_TRACE_MAX_BYTES",
    "T3CODE_TRACE_MAX_FILES",
    "T3CODE_TRACE_BATCH_WINDOW_MS",
    "T3CODE_OTLP_TRACES_URL",
    "T3CODE_OTLP_METRICS_URL",
    "T3CODE_OTLP_LOGS_URL",
    "T3CODE_OTLP_EXPORT_INTERVAL_MS",
    "T3CODE_OTLP_HEADERS",
    "T3CODE_OTLP_PROTOCOL",
];
/// The flags of `T3CODE_FEATURE_FLAGS` that turn on what is not built.
const UNBUILT_FLAGS: &[&str] = &["secret_providers", "home_widgets"];

/// Where OpenTelemetry's own variables send to. Other programs set them too,
/// so they are only mentioned.
const TELEMETRY_VARIABLES: &[&str] = &[
    "OTEL_EXPORTER_OTLP_ENDPOINT",
    "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
    "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT",
    "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT",
];

fn boolean(name: &str, value: &str) -> Result<bool, UsageError> {
    // The words of Effect's `Config.Boolean`.
    match value {
        "true" | "yes" | "on" | "1" | "y" => Ok(true),
        "false" | "no" | "off" | "0" | "n" => Ok(false),
        _ => Err(UsageError(format!("{name}: {value} is not true or false"))),
    }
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
    let refused = |what: &str| {
        Err(UsageError(format!(
            "{what} is not available on this server yet"
        )))
    };
    for name in UNBUILT_SWITCHES {
        if let Some(value) = set(name)
            && boolean(name, value.trim())?
        {
            return refused(name);
        }
    }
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

struct Flags {
    command: Option<String>,
    cwd: Option<String>,
    help: bool,
    version: bool,
    values: Vec<(&'static str, String)>,
}

impl Flags {
    fn read(arguments: impl IntoIterator<Item = OsString>) -> Result<Self, UsageError> {
        const VALUES: &[&str] = &[
            "base-dir",
            "port",
            "host",
            "static-dir",
            "log-level",
            "mode",
        ];
        const SWITCHES: &[&str] = &["no-browser", "auto-bootstrap-project-from-cwd", "service"];
        let mut flags = Self {
            command: None,
            cwd: None,
            help: false,
            version: false,
            values: Vec::new(),
        };
        let mut arguments = arguments.into_iter().map(|argument| {
            argument
                .into_string()
                .map_err(|raw| UsageError(format!("{} is not UTF-8", raw.display())))
        });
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
            } else if let Some(name) = SWITCHES.iter().find(|known| **known == name) {
                let value = inline.unwrap_or_else(|| "true".to_owned());
                flags.values.push((name, value));
            } else {
                match name {
                    "" => only_cwd = true,
                    "help" => flags.help = true,
                    "version" => flags.version = true,
                    _ if UNBUILT.contains(&name) => {
                        return Err(UsageError(format!(
                            "--{name} is not available on this server yet"
                        )));
                    }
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
            || is_theirs(&base_dir.join("userdata"), &theirs.join("userdata"))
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
            "-h" | "--help" => return Ok(Command::Help),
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
    Ok(Command::Import(Import {
        from: below_home(from, "--from", OTHER_BASE_DIR)?,
        to: below_home(to, "--to", DEFAULT_BASE_DIR)?,
        replace,
    }))
}

/// The arguments after `service`.
fn service(
    mut arguments: impl Iterator<Item = OsString>,
    around: &Surroundings<'_>,
) -> Result<Command, UsageError> {
    const TAKEN: &[&str] = &["base-dir", "port", "host", "static-dir", "log-level"];
    let what = arguments.next().unwrap_or_default();
    let arguments: Vec<OsString> = arguments.collect();
    let command = match what.to_string_lossy().as_ref() {
        "install" => None,
        "status" => Some(talia_service::Command::Status),
        "restart" => Some(talia_service::Command::Restart),
        "stop" => Some(talia_service::Command::Stop),
        "uninstall" => Some(talia_service::Command::Uninstall),
        "" | "-h" | "--help" => return Ok(Command::Help),
        other => return Err(UsageError(format!("there is no `talia service {other}`"))),
    };
    let flags = Flags::read(arguments.iter().cloned())?;
    if flags.help {
        return Ok(Command::Help);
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
    // Read as the server will read them, which sees none of these variables.
    let alone = Surroundings {
        env: &|_| None,
        home: around.home.clone(),
        cwd: around.cwd.clone(),
        program: None,
    };
    let serve = std::iter::once(OsString::from("serve")).chain(arguments);
    let Command::Run(options) = parse(serve, &alone)? else {
        return Ok(Command::Help);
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
    Ok(Command::Service(talia_service::Command::Install(
        talia_service::Install {
            base_dir: options.server.base_dir,
            host: options
                .server
                .host
                .unwrap_or_else(|| Ipv4Addr::LOCALHOST.to_string()),
            port,
            static_dir: static_dir.transpose()?,
            log_level: flags.get("log-level").map(str::to_owned),
        },
    )))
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
    if arguments.next_if(|first| first == "methods").is_some() {
        let show = crate::listing::flags(arguments).map_err(UsageError)?;
        return Ok(show.map_or(Command::Help, Command::Methods));
    }
    let flags = Flags::read(arguments)?;
    if flags.help {
        return Ok(Command::Help);
    }
    if flags.version {
        return Ok(Command::Version);
    }
    refuse_unbuilt(around.env)?;
    // The option, else the variable, and the name to blame for a bad value.
    let given = |option: &str, variable: &str| {
        flags
            .get(option)
            .map(|value| (format!("--{option}"), value.to_owned()))
            .or_else(|| Some((variable.to_owned(), (around.env)(variable)?)))
    };
    let path = |value: &str| around.path(value);

    if let Some((name, mode)) = given("mode", "T3CODE_MODE")
        && mode != "web"
    {
        return Err(UsageError(format!(
            "{name}: {mode} is not available on this server yet"
        )));
    }
    // Upstream falls back to T3CODE_HOME and ~/.t3. A shell of an agent that
    // T3 Code runs has the first set to the home of that live server, and talia
    // is not ready to work on the data of either.
    let named = flags.get("base-dir").map(str::trim);
    let base_dir = match (named.filter(|value| !value.is_empty()), &around.home) {
        (Some(named), _) => path(named)?,
        (None, Some(home)) if home.is_absolute() => home.join(DEFAULT_BASE_DIR),
        (None, _) => {
            return Err(UsageError(
                "--base-dir is needed: there is no home directory to keep data in".to_owned(),
            ));
        }
    };
    around.refuse_the_other_home(&base_dir)?;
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
    let no_browser = switch("no-browser", "T3CODE_NO_BROWSER", false)? || headless;
    let auto_bootstrap_project_from_cwd = switch(
        "auto-bootstrap-project-from-cwd",
        "T3CODE_AUTO_BOOTSTRAP_PROJECT_FROM_CWD",
        true,
    )? && !headless;

    let host = given("host", "T3CODE_HOST").map(|(_, value)| host(&value));
    let test_session = (around.env)(TEST_SESSION).filter(|secret| !secret.is_empty());
    if test_session.is_some() && !is_loopback(host.as_deref()) {
        return Err(UsageError(format!(
            "{TEST_SESSION} is for tests and works only on a loopback host"
        )));
    }

    Ok(Command::Run(Box::new(Options {
        server: ServerOptions {
            host,
            port: 0,
            state_dir: base_dir.join("userdata"),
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
            None => Port::Automatic,
        },
        headless,
        service,
        log_level: match given("log-level", "T3CODE_LOG_LEVEL") {
            Some((name, value)) => level(&name, &value)?,
            None => Level::INFO,
        },
        test_session,
        unheeded: TELEMETRY_VARIABLES
            .iter()
            .copied()
            .find(|name| (around.env)(name).is_some_and(|value| !value.trim().is_empty())),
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
            Ok(Command::Help) => Err("help".to_owned()),
            Ok(Command::Version) => Err("version".to_owned()),
            Ok(Command::Import(_)) => Err("import".to_owned()),
            Ok(Command::Methods(_)) => Err("methods".to_owned()),
            Ok(Command::Service(_)) => Err("service".to_owned()),
            Err(error) => Err(error.to_string()),
        }
    }

    #[test]
    fn options_win_over_variables() {
        let env = [("T3CODE_PORT", "4000"), ("T3CODE_HOST", "0.0.0.0")];
        let options = read("--base-dir ~/t --port=5000 sub", &env).unwrap();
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
        for name in UNBUILT_SWITCHES.iter().chain(UNBUILT_VARIABLES) {
            assert_eq!(
                read(name, "1").unwrap_err(),
                format!("{name} is not available on this server yet")
            );
            assert!(read(name, " ").is_ok(), "{name}");
        }
        for name in UNBUILT_SWITCHES {
            assert!(read(name, "false").is_ok(), "{name}");
            assert!(read(name, "maybe").unwrap_err().contains("true or false"));
        }
        let flags = |value| read("T3CODE_FEATURE_FLAGS", value);
        assert_eq!(
            flags("github_app_client_id=x, secret_providers").unwrap_err(),
            "T3CODE_FEATURE_FLAGS: secret_providers is not available on this server yet"
        );
        assert!(flags("home_widgets=true").is_err());
        assert!(flags("home_widgets,home_widgets=false,github_app_client_id=x").is_ok());
        let telemetry = read("OTEL_EXPORTER_OTLP_ENDPOINT", "http://x").unwrap();
        assert_eq!(telemetry.unheeded, Some("OTEL_EXPORTER_OTLP_ENDPOINT"));
    }

    #[test]
    fn refusals() {
        let error = |arguments: &str| read(arguments, &[]).unwrap_err();
        assert_eq!(error("--port"), "--port needs a value");
        assert_eq!(error("--base-dir t --port x"), "--port: x is not a port");
        assert_eq!(error("--nope"), "unknown option --nope");
        assert_eq!(
            error("--base-dir t --lan"),
            "--lan is not available on this server yet"
        );
        assert_eq!(error("a b"), "unexpected argument b");
        let test = [(TEST_SESSION, "secret")];
        assert!(read("--base-dir t --host 0.0.0.0", &test).is_err());
        assert!(read("--base-dir t", &test).unwrap().test_session.is_some());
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
            port: DEFAULT_PORT,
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
                ..plain
            }))
        );
        assert_eq!(read("service status"), Ok(talia_service::Command::Status));
        for (wrong, why) in [
            ("service begin", "no `talia service begin`"),
            ("service install --port 0", "needs one port"),
            ("service install --port x", "is not a port"),
            ("service install --base-dir ~/.t3", "is the data of T3 Code"),
            ("service install --no-browser", "does not take --no-browser"),
            ("service install /work", "unexpected argument /work"),
            ("service restart --port 5", "does not take --port"),
        ] {
            let refused = read(wrong).unwrap_err();
            assert!(refused.contains(why), "{wrong}: {refused}");
        }
    }
}
