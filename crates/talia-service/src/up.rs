//! `talia up` and `talia status`: whether other devices can reach this
//! machine's talia. Upstream: `cli/up.ts`, without T3 Connect.
//!
//! The choice is `--lan` of the service. `up` changes nothing else that the
//! service was installed with.

use std::path::Path;

use serde::Serialize;

use crate::unit::EVERYWHERE;
use crate::{Answer, Around, Install, Refused, Service, one_line, server};

/// `talia up`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Up {
    /// What a service that is not there yet is installed with. Its data folder
    /// is the one that is meant.
    pub fresh: Install,
    /// None: asked, or left as it is.
    pub lan: Option<bool>,
    /// Asks nothing.
    pub yes: bool,
}

/// `t3 status --json`, key for key.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Setup {
    service: ServiceSetup,
    /// T3 Connect, as a build of upstream without it says.
    connect: Option<()>,
    lan: LanSetup,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ServiceSetup {
    supported: bool,
    installed: bool,
    installed_version: Option<String>,
    other_base_dir: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LanSetup {
    enabled: bool,
    inherited_default: bool,
    host_override: Option<String>,
}

/// `installed`: what the service runs with. None: there is none.
fn setup(
    supported: bool,
    installed: Option<&Install>,
    version: Option<String>,
    base_dir: &Path,
) -> Setup {
    let elsewhere = installed.filter(|installed| installed.base_dir != base_dir);
    let here = installed.filter(|_| elsewhere.is_none());
    Setup {
        service: ServiceSetup {
            supported,
            installed: installed.is_some(),
            installed_version: version.filter(|_| installed.is_some()),
            other_base_dir: elsewhere.map(|other| other.base_dir.display().to_string()),
        },
        connect: None,
        lan: LanSetup {
            enabled: here.is_some_and(|here| here.lan),
            inherited_default: false,
            host_override: here
                .filter(|here| !here.lan && here.host != "127.0.0.1")
                .map(|here| here.host.clone()),
        },
    }
}

fn said(setup: &Setup) -> String {
    let service = &setup.service;
    if let Some(other) = &service.other_base_dir {
        return format!(
            "This machine\n  Service        installed for another data folder · {other}\n\nPass \
             --base-dir with that folder to manage it.\n"
        );
    }
    let is = match (&service.installed_version, service.installed) {
        _ if !service.supported => "unavailable".to_owned(),
        (Some(version), true) => format!("installed · {version}"),
        (None, true) => "installed".to_owned(),
        (_, false) => "not installed".to_owned(),
    };
    let lan = match &setup.lan.host_override {
        Some(host) => format!("overridden · --host {host}"),
        None if setup.lan.enabled => "on · pairing code only".to_owned(),
        None => "off".to_owned(),
    };
    let mut said = format!("This machine\n  Service        {is}\n  Local network  {lan}\n");
    if setup.lan.enabled {
        said.push_str(
            "\nAnyone on your LAN or tailnet can reach the port. A pairing code is the only lock.\n",
        );
    }
    said
}

/// [`Service::overview`] where no service can be.
pub(crate) fn status_without(base_dir: &Path, json: bool) -> String {
    let setup = setup(false, None, None, base_dir);
    if json { written(&setup) } else { said(&setup) }
}

/// [`Service::up`] where no service can be, for the reason `why`.
pub(crate) fn up_without(up: &Up, around: &Around, why: &Refused) -> String {
    let lan = match up.lan {
        Some(true) => " --lan",
        _ => " --no-lan",
    };
    let words = format!("serve{lan}{}", around.folder_words(&up.fresh));
    format!(
        "{why}\nKeep this command running instead:\n\n    {}\n",
        around.command(&words)
    )
}

fn written(setup: &Setup) -> String {
    let text = talia_json::to_string_pretty(setup).unwrap_or_default();
    format!("{text}\n")
}

impl Service<'_> {
    pub(crate) fn overview(&self, base_dir: &Path, json: bool) -> Result<String, Refused> {
        let installed = self.installed()?;
        let setup = setup(true, installed.as_ref(), self.installed_version(), base_dir);
        if json {
            return Ok(written(&setup));
        }
        let mut said = said(&setup);
        if setup.service.other_base_dir.is_none() {
            said.push_str(&format!(
                "\nChange access: {}\nWhether it runs: {}\n",
                self.command("up"),
                self.command("service status")
            ));
        }
        Ok(said)
    }

    pub(crate) async fn up(&self, up: &Up) -> Result<String, Refused> {
        let before = self.installed()?;
        let current = before.as_ref().unwrap_or(&up.fresh);
        if current.base_dir != up.fresh.base_dir {
            return Err(self.other_folder(current, &up.fresh));
        }
        let now = || self.overview(&up.fresh.base_dir, false);
        let ask = |question: &str, usual| match up.yes {
            true => Answer::Nobody,
            false => (self.around.ask)(question, usual),
        };
        let nothing = || "Nothing changed.\n".to_owned();
        let lan = match up.lan {
            Some(lan) => lan,
            None => match ask(
                "Let other devices on your local network and tailnet connect? A pairing code is \
                 the only lock.",
                current.lan,
            ) {
                Answer::Said(lan) => lan,
                Answer::Left => return Ok(nothing()),
                Answer::Nobody if before.is_none() && !up.yes => {
                    return Err(Refused(
                        "No terminal. Choose access with --lan or --no-lan, or use --yes for the \
                         default. See `talia --help`."
                            .to_owned(),
                    ));
                }
                Answer::Nobody => current.lan,
            },
        };
        if before.is_none() && !lan {
            return Ok(format!(
                "Remote access is off. To run talia in the background on this machine only: `{}`.\n",
                self.command("service install")
            ));
        }
        let host = match (lan, current.lan) {
            (true, _) => EVERYWHERE.to_owned(),
            (false, true) => "127.0.0.1".to_owned(),
            (false, false) => current.host.clone(),
        };
        let options = Install {
            lan,
            host,
            ..current.clone()
        };
        let state = self.manager.state().await?;
        let runs = state.pid.and_then(server::program_of).map(|program| {
            let version = (self.around.version_of)(&program);
            one_line(&version)
        });
        let is_newest = runs.is_some() && runs == self.installed_version();
        if before.as_ref() == Some(&options) && is_newest {
            return Ok(format!("{}\n{}", nothing(), now()?));
        }
        if runs.is_some() {
            match ask(
                "Apply this and restart talia? Turns that run go on afterwards.",
                true,
            ) {
                Answer::Said(true) | Answer::Nobody => {}
                Answer::Said(false) | Answer::Left => return Ok(nothing()),
            }
        }
        self.install(&options).await
    }
}
