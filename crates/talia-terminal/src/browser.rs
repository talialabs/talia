//! The script terminals get as `BROWSER` (`terminal/browserCommand.ts`): it
//! runs `talia browser open` against this server, so that a link from a
//! terminal opens in the thread's browser.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use talia_app::ServerOptions;

fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

/// Writes the script that runs `program`. None on macOS, where tools hand
/// `BROWSER` to `open -a` as an app's name, and for a path that tools which
/// split `BROWSER` like a shell would break apart.
fn script(state_dir: &Path, base_dir: &Path, program: &Path) -> io::Result<Option<PathBuf>> {
    if cfg!(target_os = "macos") {
        return Ok(None);
    }
    let path = state_dir.join("bin").join("talia-browser");
    let split = |c: char| c.is_whitespace() || "'\"\\`$".contains(c);
    if path.to_str().is_none_or(|path| path.contains(split)) {
        return Ok(None);
    }
    let (Some(program), Some(base)) = (program.to_str(), base_dir.to_str()) else {
        return Ok(None);
    };
    let text = format!(
        "#!/bin/sh\nexec {} browser open --base-dir {} \"$@\"\n",
        quoted(program),
        quoted(base)
    );
    fs::create_dir_all(state_dir.join("bin"))?;
    fs::write(&path, text)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
    Ok(Some(path))
}

/// The script for the server this process is.
pub(crate) fn write_command(
    options: &ServerOptions,
    program: &Path,
) -> io::Result<Option<PathBuf>> {
    // `talia browser` looks for a server in `userdata`: not for one that keeps
    // its data in `dev` (`--dev-url` without `--base-dir`).
    if options.state_dir != options.base_dir.join("userdata") {
        return Ok(None);
    }
    script(&options.state_dir, &options.base_dir, program)
}

#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn the_script_runs_this_program_on_this_data() {
        let top = std::env::temp_dir().join(format!("talia-browser-{}", std::process::id()));
        let base = top.join("it's data");
        let state = top.join("state");
        let echo = Path::new("/bin/echo");
        let path = script(&state, &base, echo).unwrap().unwrap();
        let ran = std::process::Command::new(&path)
            .arg("http://a.test/?a=1&b=2")
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(ran.stdout).unwrap(),
            format!(
                "browser open --base-dir {} http://a.test/?a=1&b=2\n",
                base.display()
            )
        );
        assert_eq!(script(&top.join("a b"), &base, echo).unwrap(), None);
        fs::remove_dir_all(&top).unwrap();
    }
}
