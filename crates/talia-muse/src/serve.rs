//! How `muse` is started and greeted (`sdk.ts`, `capabilities.ts`).

use std::ffi::OsString;

use crate::host::Env;
use serde_json::{Value, json};

/// The environment one session's `muse serve` runs with.
pub(crate) type EnvOfSession = Env;

/// `makeMuseEnvironment`: an inherited `META_API_KEY` is dropped, so that Muse
/// uses its login (an instance's own variable still wins), and Muse does not
/// update itself.
pub fn environment(host: &Env) -> Env {
    let mut env: Env = host
        .iter()
        .filter(|(name, _)| !name.to_string_lossy().eq_ignore_ascii_case("META_API_KEY"))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    env.insert(OsString::from("MUSE_NO_AUTO_UPDATE"), OsString::from("1"));
    env
}

/// `museApprovalMode`.
pub fn approval_mode(runtime_mode: &str) -> &'static str {
    if runtime_mode == "full-access" {
        "allowAll"
    } else {
        "promptUnmatched"
    }
}

/// `musePermissionProfile`: chosen outright, because Muse's default profile
/// need not match the runtime mode.
pub fn permission_profile(runtime_mode: &str) -> &'static str {
    match runtime_mode {
        "full-access" => ":unrestricted",
        "auto" => ":auto-review",
        _ => ":ask-me",
    }
}

/// What `muse serve` is started to do.
#[derive(Clone, Copy, Debug, Default)]
pub struct Serve<'a> {
    pub read_only: bool,
    /// A read-only run that needs `turn` and `item` notifications.
    pub session_logging: bool,
    pub runtime_mode: Option<&'a str>,
}

impl Serve<'_> {
    /// `museServeArgs`.
    pub fn args(&self) -> Vec<String> {
        let mut args = vec!["serve"];
        if self.read_only {
            args.extend(["--disable-shell", "--disable-write"]);
            if !self.session_logging {
                args.push("--no-session-log");
            }
        } else {
            args.push("--trust-workspace");
            if self.runtime_mode == Some("full-access") {
                args.push("--disable-sandbox");
            }
        }
        args.into_iter().map(str::to_owned).collect()
    }

    /// `museInitializeParams`.
    pub fn initialize_params(&self) -> Value {
        let capabilities: &[&str] = if self.read_only { &[] } else { &["sessionMcp"] };
        json!({
            "clientInfo": { "name": "t3_code", "title": "T3 Code", "version": "1" },
            "capabilities": { "requestedCapabilities": capabilities },
        })
    }
}
