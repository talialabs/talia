//! The browser the server runs: which one, where it is, what it says of itself
//! and why it did not start (`preview/PreviewBrowser.ts`,
//! `PreviewBrowserHost.ts`).

pub mod install;
pub mod launch;
mod unzip;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tokio::process::Command;

/// The `chrome-headless-shell` upstream pins.
pub const VERSION: &str = "159.0.8154.112";

/// Chrome for Testing's name for this machine.
#[must_use]
pub fn platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("linux64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("macos", "aarch64") => Some("mac-arm64"),
        ("macos", "x86_64") => Some("mac-x64"),
        _ => None,
    }
}

/// Where upstream installs it, under the server's home.
#[must_use]
pub fn install_path(base_dir: &Path, platform: &str) -> PathBuf {
    base_dir
        .join("tools/chrome-headless-shell")
        .join(platform)
        .join(VERSION)
        .join("chrome-headless-shell")
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path)
        .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
}

/// Why there is no browser.
#[derive(Clone, Debug, thiserror::Error)]
pub enum BrowserError {
    #[error(
        "T3's headless browser is not available on {os}-{arch}: Chrome for Testing has no headless shell for it."
    )]
    Unsupported {
        os: &'static str,
        arch: &'static str,
    },
    #[error("T3 could not install its headless browser: {0} Try again.")]
    Install(String),
    #[error("T3 is installing its headless browser ({0}). Try again in a minute.")]
    Installing(String),
    #[error(
        "This host blocks the sandbox T3's browser runs in (AppArmor on Ubuntu 23.10+). Run `{command}` on the host once to allow it, then try again."
    )]
    Sandbox { command: String },
    #[error("This host is missing libraries T3's browser needs ({}). Run `{command}` on the host to install them, then try again.", .libraries.join(", "))]
    Libraries {
        libraries: Vec<String>,
        command: String,
    },
    #[error(
        "T3 server is running as root; Chrome's sandbox cannot start. Run T3 as a nonroot user. Otherwise set `T3CODE_SERVER_BROWSER_SANDBOX=0` in the T3 server's environment and restart the server; this disables Chrome's sandbox. Manual: `T3CODE_SERVER_BROWSER_SANDBOX=0 talia serve`. Systemd: add `Environment=T3CODE_SERVER_BROWSER_SANDBOX=0` under `[Service]`, reload systemd, then restart the service. `talia browser setup` cannot fix root sandboxing."
    )]
    Root,
    #[error("The preview browser did not start: {0}")]
    Failed(String),
}

/// The command that sets this machine up for the server's browser
/// (`setupCommand`). `sudo` resets the environment, so a home that is not the
/// default one of the server's user is on the command line.
#[must_use]
pub fn setup_command(
    executable: &Path,
    environment: &[(OsString, OsString)],
    base_dir: &Path,
) -> String {
    let var = |name: &str| {
        let found = environment.iter().find(|(known, _)| known == name);
        found.and_then(|(_, value)| value.to_str())
    };
    let default = var("HOME").map(|home| Path::new(home).join(".talia"));
    let folder = base_dir.to_string_lossy();
    let args: &[&str] = if default.as_deref() == Some(base_dir) {
        &[]
    } else {
        &["--base-dir", &folder]
    };
    talia_app::browser_setup_command(executable, var("PATH").unwrap_or_default(), args)
}

/// Whether the machine whose files are under `top` is known to refuse the
/// browser's sandbox (`sandboxBlocked`): Ubuntu 23.10+ without a profile for
/// it. A profile that is there may still not be loaded, which only a failed
/// start shows.
#[must_use]
pub fn sandbox_blocked(top: &Path) -> bool {
    let restricted =
        std::fs::read_to_string(top.join("proc/sys/kernel/apparmor_restrict_unprivileged_userns"))
            .is_ok_and(|value| value.trim() == "1");
    // `talia browser setup` leaves T3 Code's profile to cover talia's browser.
    restricted
        && !["talia", "t3"].iter().any(|whose| {
            top.join(format!("etc/apparmor.d/{whose}-chrome-headless-shell"))
                .exists()
        })
}

/// The first library the loader could not find.
fn loader_error(output: &str) -> Option<&str> {
    let after = output
        .split_once("error while loading shared libraries: ")?
        .1;
    after
        .split([':', ' ', '\n'])
        .next()
        .filter(|s| !s.is_empty())
}

async fn output_of(program: &Path, argument: &Path) -> String {
    let run = Command::new(program)
        .arg(argument)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(std::time::Duration::from_secs(5), run).await {
        Ok(Ok(out)) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            text
        }
        _ => String::new(),
    }
}

/// What the browser printed, as a reason a person can act on. `setup` is the
/// command that reason names.
pub async fn diagnose(executable: &Path, output: &str, setup: &str) -> BrowserError {
    if output.contains("Running as root without --no-sandbox") {
        return BrowserError::Root;
    }
    if output.contains("No usable sandbox") {
        return if rustix::process::geteuid().is_root() {
            BrowserError::Root
        } else {
            BrowserError::Sandbox {
                command: setup.to_owned(),
            }
        };
    }
    if cfg!(target_os = "linux")
        && let Some(first) = loader_error(output)
    {
        let listed = output_of(Path::new("ldd"), executable).await;
        let missing: Vec<String> = listed
            .lines()
            .filter_map(|line| line.trim().strip_suffix(" => not found"))
            .map(str::to_owned)
            .collect();
        return BrowserError::Libraries {
            libraries: if missing.is_empty() {
                vec![first.to_owned()]
            } else {
                missing
            },
            command: setup.to_owned(),
        };
    }
    let last = output.lines().rev().find(|line| !line.trim().is_empty());
    BrowserError::Failed(last.unwrap_or("it ended without a word").trim().to_owned())
}

/// The environment the browser starts with: the server's own.
#[must_use]
pub fn environment() -> Vec<(OsString, OsString)> {
    std::env::vars_os().collect()
}

fn chrome_token(major: &str) -> String {
    format!("Chrome/{major}.0.0.0")
}

/// The user agent the browser is started with, so that even a service worker
/// names Chrome.
#[must_use]
pub fn user_agent() -> Option<String> {
    let system = match std::env::consts::OS {
        "macos" => "Macintosh; Intel Mac OS X 10_15_7",
        "linux" => "X11; Linux x86_64",
        _ => return None,
    };
    let major = VERSION.split('.').next()?;
    Some(format!(
        "Mozilla/5.0 ({system}) AppleWebKit/537.36 (KHTML, like Gecko) {} Safari/537.36",
        chrome_token(major)
    ))
}

/// `Emulation.setUserAgentOverride` for a page, so that the header and the
/// client hints name the same browser: sites block a mismatch.
#[must_use]
pub fn identity(product: &str, user_agent: &str) -> Option<Value> {
    let full = product
        .strip_prefix("HeadlessChrome/")
        .or_else(|| product.strip_prefix("Chrome/"))?;
    let major = full.split('.').next().filter(|m| !m.is_empty())?;
    let agent = match user_agent.split_once("HeadlessChrome/") {
        Some((before, rest)) => {
            let after = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
            format!("{before}{}{after}", chrome_token(major))
        }
        None => user_agent.to_owned(),
    };
    let brands = |version: &dyn Fn(&str) -> String| {
        json!([
            { "brand": "Chromium", "version": version(major) },
            { "brand": "Google Chrome", "version": version(major) },
            { "brand": "Not A(Brand", "version": version("99") },
        ])
    };
    let arm = std::env::consts::ARCH == "aarch64";
    let release = if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|text| text.trim().to_owned())
            .unwrap_or_default()
    } else {
        String::new()
    };
    Some(json!({
        "userAgent": agent,
        "userAgentMetadata": {
            "brands": brands(&|v| v.to_owned()),
            "fullVersionList": brands(&|v| if v == major { full.to_owned() } else { format!("{v}.0.0.0") }),
            "platform": match std::env::consts::OS { "macos" => "macOS", "linux" => "Linux", _ => "Unknown" },
            "platformVersion": release,
            "architecture": if arm { "arm" } else { "x86" },
            "bitness": "64",
            "model": "",
            "mobile": false,
            "wow64": false,
        },
    }))
}
