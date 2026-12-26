//! The commands that texts name, as they work in a terminal of this machine.

use std::path::Path;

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
