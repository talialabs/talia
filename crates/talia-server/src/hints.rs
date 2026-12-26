//! The commands that texts name, as they work in a terminal of this machine.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use talia_service::Called;

fn called(base_dir: &Path) -> Option<Called> {
    let home = std::env::home_dir().filter(|home| home.is_absolute())?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let program = std::env::current_exe().and_then(|program| program.canonicalize());
    Some(Called::new(&home, &path, program.ok().as_deref(), base_dir))
}

/// `text` with every command of talia in it as it is called here, for the data in
/// `base_dir`.
#[must_use]
pub fn put(text: &str, base_dir: &Path) -> String {
    called(base_dir).map_or_else(|| text.to_owned(), |called| called.put(text))
}

/// The same for an answer that is for people, or JSON for scripts.
#[must_use]
pub fn put_answer(text: &str, base_dir: &Path) -> String {
    match called(base_dir) {
        Some(called) if text.starts_with('{') => called.put_json(text),
        Some(called) => called.put(text),
        None => text.to_owned(),
    }
}

/// Prints what came of a command that is for the data in `base_dir`.
pub fn told<E: std::fmt::Display>(result: Result<String, E>, base_dir: &Path) -> ExitCode {
    match result {
        Ok(said) => {
            print!("{}", put_answer(&said, base_dir));
            ExitCode::SUCCESS
        }
        Err(refused) => {
            eprintln!("{}", put(&refused.to_string(), base_dir));
            ExitCode::from(1)
        }
    }
}

/// The folder that `--base-dir` names, whose `userdata` this is.
#[must_use]
pub fn base_dir(state_dir: &Path) -> PathBuf {
    state_dir.parent().unwrap_or(state_dir).to_owned()
}
