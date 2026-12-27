//! `talia service`: what `talia-service` has to know of this process.

use std::io::{BufRead as _, IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use talia_prims::SystemClock;
use talia_service::{
    Answer, Around, Choice, Command, Connect, Interrupted, Picked, SelfUpdateFeature, Serves,
    Start, Terminal,
};
use talia_tailscale::parse::Target;
use talia_tailscale::policy::Places;
use talia_tailscale::{Look, Tailscale};
use tokio::signal::unix::{SignalKind, signal};

use crate::{access, connect, version};

/// Asks in the terminal, until the answer is one.
fn ask(question: &str, usual: bool) -> Answer {
    let input = std::io::stdin();
    if !input.is_terminal() || !std::io::stderr().is_terminal() {
        return Answer::Nobody;
    }
    let choice = if usual { "Y/n" } else { "y/N" };
    loop {
        eprint!("{question} [{choice}] ");
        let mut line = String::new();
        // Nothing at all is the end of the input: Ctrl+D.
        if !input.lock().read_line(&mut line).is_ok_and(|read| read > 0) {
            eprintln!();
            return Answer::Left;
        }
        match line.trim().to_lowercase().as_str() {
            "" => return Answer::Said(usual),
            "y" | "yes" => return Answer::Said(true),
            "n" | "no" => return Answer::Said(false),
            _ => {}
        }
    }
}

/// The ways that a line names by their numbers. None: it names something else.
fn picked(line: &str, choices: &[Choice]) -> Option<Vec<bool>> {
    let mut chosen = vec![false; choices.len()];
    let mut numbers = line
        .split(|ch: char| ch.is_whitespace() || ch == ',')
        .filter(|word| !word.is_empty())
        .peekable();
    if numbers.peek().is_none() {
        return Some(choices.iter().map(|choice| choice.chosen).collect());
    }
    for number in numbers {
        match number.parse::<usize>().ok()? {
            0 => {}
            number => *chosen.get_mut(number - 1)? = true,
        }
    }
    // None of them, and one of them?
    let none = line.split([',', ' ', '\t']).any(|word| word.trim() == "0");
    (!none || !chosen.contains(&true)).then_some(chosen)
}

/// Asks by lines, not by keys: that works in every terminal.
fn choose(question: &str, choices: &[Choice]) -> Picked {
    let input = std::io::stdin();
    if !input.is_terminal() || !std::io::stderr().is_terminal() {
        return Picked::Nobody;
    }
    eprintln!("{question}");
    for (number, choice) in choices.iter().enumerate() {
        let mark = if choice.chosen { "x" } else { " " };
        let (title, description) = (choice.title, choice.description);
        eprintln!("  {} [{mark}] {title} – {description}", number + 1);
    }
    loop {
        eprint!("Numbers, as in \"1 2\", or 0 for none. Enter takes what is marked: ");
        let mut line = String::new();
        if !input.lock().read_line(&mut line).is_ok_and(|read| read > 0) {
            eprintln!();
            return Picked::Left;
        }
        if let Some(chosen) = picked(&line, choices) {
            return Picked::These(chosen);
        }
    }
}

/// The terminal of the errors, if somebody can watch it.
fn terminal() -> Option<Terminal> {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let errors = std::io::stderr();
    if !errors.is_terminal() || set("TERM").is_some_and(|term| term == "dumb") {
        return None;
    }
    let size = rustix::termios::tcgetwinsize(&errors);
    Some(Terminal {
        columns: size.map_or(0, |size| size.ws_col.into()),
        color: set("NO_COLOR").is_none(),
    })
}

/// Ends at Ctrl+C, a lost connection or a request to end. From the call on the
/// process no longer ends by itself at these.
fn interrupted() -> Interrupted {
    let signals = [
        SignalKind::interrupt(),
        SignalKind::terminate(),
        SignalKind::hangup(),
    ];
    let mut signals: Vec<_> = signals.into_iter().flat_map(signal).collect();
    Box::pin(std::future::poll_fn(move |context| {
        let mut any = signals.iter_mut().map(|one| one.poll_recv(context));
        match any.any(|one| one.is_ready()) {
            true => std::task::Poll::Ready(()),
            false => std::task::Poll::Pending,
        }
    }))
}

fn standing(base_dir: &Path) -> Connect {
    let files = talia_connect::Files::of(&base_dir.join("userdata"));
    let link = files.standing();
    Connect {
        enabled: link.enabled,
        revoked: link.revoked,
        wished: link.wished,
        asks: link.asks,
    }
}

/// What this process sees of the machine. `program` is its file, links resolved.
pub(crate) fn around(home: PathBuf, program: Option<PathBuf>) -> Around {
    let folder = |name: &str| {
        let folder = std::env::var_os(name).map(PathBuf::from);
        folder.filter(|folder| folder.is_absolute())
    };
    let uid = rustix::process::getuid().as_raw();
    Around {
        launchd: cfg!(target_os = "macos"),
        clock: Arc::new(SystemClock::new()),
        since_boot: || {
            let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
            Duration::try_from(now).unwrap_or_default()
        },
        home,
        config_home: folder("XDG_CONFIG_HOME"),
        runtime_dir: folder("XDG_RUNTIME_DIR"),
        uid,
        root: PathBuf::from("/"),
        sudo: uid == 0 && std::env::var_os("SUDO_USER").is_some(),
        inside: std::fs::read_to_string("/proc/self/cgroup")
            .is_ok_and(|cgroup| talia_service::is_inside(&cgroup)),
        by_hand: None,
        path: None,
        shell: folder("SHELL"),
        zdotdir: std::env::var_os("ZDOTDIR")
            .filter(|folder| !folder.is_empty())
            .map(PathBuf::from),
        variables: std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .collect(),
        proxy_by_option: std::env::var("NODE_OPTIONS")
            .is_ok_and(|options| talia_net::asked_by_option(&options)),
        version_of: |program: &Path| version::of(Some(program)),
        connect: |base_dir| Some(standing(base_dir)),
        link: Arc::new(connect::Account),
        address: |host, port, lan| access::address(Some(host), port, lan),
        exposure: access::exposure,
        progress: |what| eprintln!("{what}"),
        ask,
        choose,
        machine: (std::env::consts::OS, std::env::consts::ARCH),
        own: version::of(program.as_deref()),
        program_file: program,
        write: |text| {
            let mut errors = std::io::stderr().lock();
            let _ = errors
                .write_all(text.as_bytes())
                .and_then(|()| errors.flush());
        },
        terminal: terminal(),
        interrupted,
        patience: talia_service::NEW_VERSION_PATIENCE,
        stand_in: None,
    }
}

/// How this server was started, for whoever starts its next one: with what is
/// text, and without what only its first start had. `has_port`: somebody chose
/// its port.
#[must_use]
pub fn started_by_hand(no_browser: bool, has_port: bool) -> Serves {
    let arguments = std::env::args_os()
        .skip(1)
        .map(|word| word.into_string().ok());
    let arguments: Option<Vec<String>> = arguments.collect();
    let (Some(arguments), Ok(folder)) = (arguments, std::env::current_dir()) else {
        return Serves::Nobody;
    };
    let start = Start::new(arguments, folder, has_port);
    // Nobody asked for a window at the next start.
    Serves::ByHand(if no_browser {
        start
    } else {
        start.with("--no-browser")
    })
}

/// The server's part of updating itself.
pub fn self_update(serves: Serves) -> SelfUpdateFeature {
    let program = std::env::current_exe().and_then(|program| program.canonicalize());
    let home = std::env::home_dir().filter(|home| home.is_absolute());
    let serves = if home.is_some() {
        serves
    } else {
        Serves::Nobody
    };
    let around = Around {
        // Nobody is at a terminal: it goes to the log.
        progress: |what| tracing::info!("{what}"),
        ask: |_, _| Answer::Left,
        choose: |_, _| Picked::Left,
        write: |_| {},
        terminal: None,
        ..around(home.unwrap_or_default(), program.ok())
    };
    SelfUpdateFeature::new(Arc::new(around), talia_web::SERVER_VERSION, serves)
}

/// Says as JSON what stands in the way of publishing the server of `base_dir` on
/// the tailnet, and where it would be. Changes nothing.
pub fn look_at_tailscale(base_dir: &Path, port: Option<u16>, program: Option<PathBuf>) -> ExitCode {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Could not start: {error}");
            return ExitCode::from(1);
        }
    };
    let target = server_at(base_dir);
    let look = runtime.block_on(async {
        let tailscale = Tailscale::new(Arc::new(SystemClock::new()));
        let look = talia_tailscale::look(&tailscale, &Places::default(), port, &target).await;
        let Some(home) = std::env::home_dir().filter(|home| home.is_absolute()) else {
            return look;
        };
        let around = around(home, program);
        match talia_service::before_tailscale(base_dir, port.is_some(), &around).await {
            Ok(rewrites) => Look { rewrites, ..look },
            Err(why) => Look {
                managed: look.managed,
                refused: Some(why.to_string()),
                ..Look::default()
            },
        }
    });
    match talia_json::to_string(&look) {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(1)
        }
    }
}

/// Where Tailscale would lead: to the server that runs with this data.
fn server_at(base_dir: &Path) -> Target {
    let running = talia_service::server_of(base_dir);
    let host = running
        .as_ref()
        .map_or("127.0.0.1", |running| running.host());
    let everywhere = host
        .parse::<std::net::IpAddr>()
        .is_ok_and(|host| host.is_unspecified());
    Target {
        host: match everywhere {
            true => "127.0.0.1".to_owned(),
            false => host.trim_matches(['[', ']']).to_owned(),
        },
        port: running.map_or(0, |running| running.port),
    }
}

/// `program` is this one's file, links resolved.
pub fn run(command: Command, program: Option<PathBuf>) -> ExitCode {
    if matches!(
        command,
        Command::FinishByHand { .. } | Command::TakeOver(_) | Command::FinishLeft { .. }
    ) {
        // The server that started this, or the connection over SSH, ends on the
        // way. An error: it leads a session already.
        let _ = rustix::process::setsid();
    }
    let runtime = talia_prims::stack::runtime(tokio::runtime::Builder::new_current_thread());
    let (runtime, home) = match (runtime, std::env::home_dir()) {
        (Ok(runtime), Some(home)) if home.is_absolute() => (runtime, home),
        (Err(error), _) => {
            eprintln!("Could not start: {error}");
            return ExitCode::from(1);
        }
        _ => {
            eprintln!("There is no home directory to install a service in.");
            return ExitCode::from(1);
        }
    };
    let around = around(home, program);
    match runtime.block_on(talia_service::run(command, &around)) {
        Ok(said) => {
            print!("{said}");
            ExitCode::SUCCESS
        }
        Err(refused) => {
            eprintln!("{refused}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_names_the_ways_by_their_numbers() {
        let choice = |chosen| Choice {
            title: "",
            description: "",
            chosen,
        };
        let choices = [choice(true), choice(false)];
        for (line, both) in [
            ("\n", Some([true, false])),
            ("0\n", Some([false, false])),
            (" 2\n", Some([false, true])),
            ("1 2", Some([true, true])),
            ("2,1", Some([true, true])),
            ("3", None),
            ("0 1", None),
            ("yes", None),
        ] {
            assert_eq!(picked(line, &choices), both.map(Vec::from), "{line}");
        }
    }
}
