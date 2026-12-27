//! The commands of `talia` for a terminal and for scripts (upstream's
//! `cli/*.ts`). Each is a client of the running server with the rights of the
//! user who owns its data, and no more; [`server`] says how it gets in.

mod access_text;
mod app;
mod auth;
mod browser;
mod browser_setup;
mod change;
mod commands;
mod completions;
mod doctor;
mod environment;
mod failure;
mod feedback;
mod http;
mod links;
mod mcp;
mod mcp_url;
mod meant;
mod pair;
mod paths;
mod project;
pub mod qr;
mod report;
mod rpc;
mod server;
mod spec;
mod theme;
mod thread;
mod trace;
mod triage;
mod usage;
mod wizard;
mod workflow;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use change::{Local, LocalError, OpenData, OpenLocal, Opening, OpeningData};
pub use meant::meant;
use talia_kernel::Env;
use talia_prims::Random;

use crate::failure::Failure;
use crate::spec::Line;

/// The data folder that a `--base-dir` (or none) stands for, as the server
/// reads it.
pub type DataDir = dyn Fn(Option<&str>) -> Result<PathBuf, String> + Send + Sync;

/// The address another device uses for a server with this `--host`, port and
/// `--lan`.
pub type Address = dyn Fn(Option<&str>, u16, bool) -> String + Send + Sync;

/// A text with the commands of talia in it as they are called on this machine,
/// for the data in this folder.
pub type Names = dyn Fn(&str, &Path) -> String + Send + Sync;

/// What a command is run in.
pub struct Around {
    pub cwd: PathBuf,
    pub home: Option<PathBuf>,
    pub env: Env,
    pub random: Arc<dyn Random>,
    pub data_dir: Box<DataDir>,
    pub address: Box<Address>,
    pub names: Box<Names>,
    /// The thread whose terminal or agent runs this (`T3CODE_THREAD_ID`).
    pub thread: Option<String>,
    /// The API over data that no server runs on.
    pub local: Box<OpenLocal>,
    /// The database of data that no server runs on.
    pub data: Box<OpenData>,
}

impl Around {
    /// `text` with the commands in it as they are called for the data of `line`.
    fn named(&self, line: &Line, text: &str) -> String {
        match (self.data_dir)(line.get("base-dir")) {
            Ok(base_dir) => (self.names)(text, &base_dir),
            Err(_) => text.to_owned(),
        }
    }
}

/// Whether the words after the program's name are one of these commands. A
/// `--log-level` may stand before it.
pub fn claims(arguments: &[String]) -> bool {
    let mut before_end = arguments.iter().take_while(|word| *word != "--");
    if before_end.any(|word| word == "--completions" || word.starts_with("--completions=")) {
        return true;
    }
    let mut words = arguments.iter();
    while let Some(word) = words.next() {
        if word == "--log-level" {
            words.next();
        } else if !word.starts_with("--log-level=") {
            return commands::ROOT
                .commands
                .iter()
                .any(|command| command.name == word);
        }
    }
    false
}

/// Whether the words ask for the wizard, which builds the command to run.
pub fn wants_wizard(arguments: &[String]) -> bool {
    wizard::wanted(arguments)
}

/// Asks for a command on `input` and `out`: the words to run the program with,
/// or none when the person leaves or does not want it run.
pub fn wizard(
    arguments: &[String],
    version: &str,
    input: &mut dyn std::io::BufRead,
    out: &mut dyn std::io::Write,
) -> Option<Vec<String>> {
    wizard::run(arguments, version, input, out)
}

/// Every option the server itself takes, as the completions and the wizard know
/// them.
pub fn server_options() -> impl Iterator<Item = &'static str> {
    let flags = commands::SERVER_ROOT.flags.iter();
    flags.flat_map(|flag| std::iter::once(flag.name).chain(spec::aliases(flag.name)))
}

/// Every command that sets up this machine, as its words, with each option that the completions
/// and the wizard know for it, and whether that takes a value.
pub fn setup_options() -> Vec<(String, Vec<(&'static str, bool)>)> {
    fn walk(spec: &spec::Spec, before: &str, found: &mut Vec<(String, Vec<(&'static str, bool)>)>) {
        let path = format!("{before} {}", spec.name).trim().to_owned();
        let flags = spec.flags.iter();
        let flags = flags.map(|flag| (flag.name, flag.kind != spec::Kind::Switch));
        found.push((path.clone(), flags.collect()));
        spec.commands.iter().for_each(|it| walk(it, &path, found));
    }
    let mut found = Vec::new();
    let own = commands::top().filter(|spec| commands::has_bare_switches(spec.name));
    own.for_each(|spec| walk(spec, "", &mut found));
    found
}

/// Standard output, without a panic when whoever reads it has left.
fn print(text: &str) {
    let _ = writeln!(std::io::stdout(), "{text}");
}

/// [`print`] for what must not be lost unseen.
fn written(text: &str) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{text}")?;
    out.flush()
}

fn complain(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

/// Runs the command the words say and returns the exit code.
pub async fn run(arguments: &[String], around: Around) -> u8 {
    match spec::read("talia", &commands::ROOT, arguments) {
        spec::Read::Completions(shell) => {
            print(&completions::script(shell, &commands::completed()));
            0
        }
        spec::Read::Help(help) => {
            print(help.trim_end());
            0
        }
        spec::Read::Wrong { help, error } => {
            print(help.trim_end());
            complain(&format!("\nERROR\n  {error}"));
            1
        }
        spec::Read::Run(line) => match command(&line, &around).await {
            Ok(()) => 0,
            Err(Failure { message, code }) => {
                if !message.is_empty() {
                    complain(&around.named(&line, &message));
                }
                code
            }
        },
    }
}

async fn command(line: &Line, around: &Around) -> Result<(), Failure> {
    match line.path.first().copied() {
        Some("app") => app::run(line, around).await,
        Some("auth") => auth::run(line, around).await,
        Some("pair") => pair::run(line, around).await,
        Some("thread") => thread::run(line, around).await,
        Some("workflow") => workflow::run(line, around).await,
        Some("project") => project::run(line, around).await,
        Some("browser") if line.path.get(1) == Some(&"setup") => {
            browser_setup::run(line, around).await
        }
        Some("browser") => browser::run(line, around).await,
        Some("trace") => trace::run(line, around),
        Some("triage") => triage::run(line, around).await,
        Some("feedback") => feedback::run(line, around).await,
        Some("report") => report::run(line, around),
        Some("mcp") => mcp_url::run(line, around).await,
        Some("usage") => usage::run(line, around).await,
        Some("doctor") => doctor::run(line, around).await,
        Some("theme") => theme::run(line, around),
        Some("environment") => environment::run(line, around).await,
        _ => Err(Failure::new("This command is not available yet.")),
    }
}
