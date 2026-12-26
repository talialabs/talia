//! `talia up` and `talia status`: whether other devices can reach this
//! machine's talia. Upstream: `cli/up.ts`. `up` does not link the machine:
//! `talia connect` or an app does.
//!
//! The choice is `--lan` of the service. `up` changes nothing else that the
//! service was installed with.

use std::path::Path;

use serde::Serialize;

use crate::manager::{self, Unreachable};
use crate::unit::{self, EVERYWHERE};
use crate::{Answer, Around, Install, Refused, Service, server};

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
    /// None in a talia without Talia Connect.
    connect: Option<Connect>,
    lan: LanSetup,
}

/// Whether an account reaches this machine through Talia Connect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connect {
    /// It is linked, or is to be, and with a tunnel.
    pub enabled: bool,
    /// The machine was taken out of the account.
    pub revoked: bool,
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

/// The service that is installed, and what runs.
struct Found<'a> {
    supported: bool,
    installed: Option<&'a Install>,
    version: Option<String>,
    /// The server that has the folder, and whether it is the service's.
    running: Option<(server::Running, bool)>,
}

fn setup(found: &Found<'_>, base_dir: &Path, around: &Around) -> Setup {
    let installed = found.installed;
    let elsewhere = installed.filter(|installed| installed.base_dir != base_dir);
    let here = installed.filter(|_| elsewhere.is_none());
    // What runs is what others can reach, whatever the unit says by now.
    let (lan, host) = match (&found.running, here) {
        (Some((running, _)), _) => (running.private_network_only, running.host()),
        (None, Some(here)) => (here.lan, here.host.as_str()),
        (None, None) => (false, "127.0.0.1"),
    };
    Setup {
        service: ServiceSetup {
            supported: found.supported,
            installed: installed.is_some(),
            installed_version: found.version.clone().filter(|_| installed.is_some()),
            other_base_dir: elsewhere.map(|other| other.base_dir.display().to_string()),
        },
        connect: (around.connect)(base_dir),
        lan: LanSetup {
            enabled: lan,
            inherited_default: false,
            host_override: (!lan && host != "127.0.0.1").then(|| host.to_owned()),
        },
    }
}

fn said(setup: &Setup, found: &Found<'_>, base_dir: &Path, around: &Around) -> String {
    let service = &setup.service;
    if let Some(other) = found.installed.filter(|_| service.other_base_dir.is_some()) {
        let mut said = format!(
            "This machine\n  Service        installed for another data folder · {}\n\nWho can reach \
             it: {}\n",
            other.base_dir.display(),
            around.command(&format!("status{}", around.folder_words(other)))
        );
        if let Some((running, false)) = &found.running {
            said.push_str(&running.by_hand());
        }
        return said;
    }
    let is = match (&service.installed_version, service.installed) {
        (Some(version), true) => format!("installed · {version}"),
        (None, true) => "installed".to_owned(),
        (_, false) if !service.supported => "unavailable".to_owned(),
        (_, false) => "not installed".to_owned(),
    };
    let lan = match &setup.lan.host_override {
        Some(host) => format!("overridden · --host {host}"),
        None if setup.lan.enabled => "on · pairing code only".to_owned(),
        None => "off".to_owned(),
    };
    let connect = setup.connect.map(|connect| {
        if connect.enabled {
            "on · your account".to_owned()
        } else if connect.revoked {
            let folder = crate::folder_option(&around.home, base_dir);
            let command = format!("connect{folder}");
            format!("off · link revoked. Run `{}`.", around.command(&command))
        } else {
            "off".to_owned()
        }
    });
    let connect = connect.map_or_else(String::new, |is| format!("  Talia Connect  {is}\n"));
    let mut said =
        format!("This machine\n  Service        {is}\n{connect}  Local network  {lan}\n");
    if setup.lan.enabled {
        said.push_str(
            "\nAnyone on your LAN or tailnet can reach the port. A pairing code is the only lock.\n",
        );
    }
    match (&found.running, found.installed) {
        (Some((running, false)), _) => said.push_str(&format!("\n{}", running.by_hand())),
        (Some((running, true)), Some(installed)) if !running.serves(installed) => {
            said.push_str(&format!(
                "\nThe service is set to something else, and takes that with its next restart: \
                 `{}`.\n",
                around.command("service restart")
            ));
        }
        _ => {}
    }
    said
}

/// The service of a manager that cannot be asked, by its unit file.
fn unasked(around: &Around) -> (bool, Option<Install>) {
    let text = std::fs::read_to_string(manager::usual_unit(around));
    let is_there = !text
        .as_ref()
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
    (is_there, text.ok().and_then(|text| unit::read(&text)))
}

/// [`Service::overview`] where the service cannot be asked for.
pub(crate) fn status_without(
    base_dir: &Path,
    json: bool,
    around: &Around,
    why: &Unreachable,
) -> Result<String, Refused> {
    let (_, installed) = unasked(around);
    let found = Found {
        supported: why.has_manager,
        installed: installed.as_ref(),
        version: None,
        running: server::running(base_dir)?.map(|running| (running, false)),
    };
    let setup = setup(&found, base_dir, around);
    if json {
        (around.progress)(&why.why.to_string());
        return Ok(written(&setup));
    }
    // Whose server that is only the manager knows.
    let access = found.running.as_ref().map_or_else(String::new, |(it, _)| {
        format!("\nProcess {} serves this data. {}\n", it.pid, it.access())
    });
    let found = Found {
        running: None,
        ..found
    };
    Ok(format!(
        "{}{access}\n{}\n",
        said(&setup, &found, base_dir, around),
        why.why
    ))
}

/// [`Service::up`] where no service can be, for the reason `why`.
pub(crate) fn up_without(up: &Up, around: &Around, why: &Refused) -> Result<String, Refused> {
    let (is_there, _) = unasked(around);
    if is_there {
        return Err(Refused(format!(
            "{why}\nThe service is installed ({}), and nothing was changed.",
            manager::usual_unit(around).display()
        )));
    }
    if let Some(running) = server::running(&up.fresh.base_dir)? {
        return stays(up.lan, &running);
    }
    let lan = match up.lan {
        Some(true) => " --lan",
        _ => " --no-lan",
    };
    let words = format!("serve{lan}{}", around.folder_words(&up.fresh));
    Ok(format!(
        "{why}\nKeep this command running instead:\n\n    {}\n",
        around.command(&words)
    ))
}

/// What `up` can say of a server that it cannot change, for the access that
/// was asked for.
fn stays(lan: Option<bool>, running: &server::Running) -> Result<String, Refused> {
    let by_hand = running.by_hand();
    let how = "Nothing was changed. To change that, press Ctrl+C in its terminal and start it";
    match lan {
        Some(true) if !running.private_network_only => {
            Err(Refused(format!("{by_hand}{how} with --lan.")))
        }
        Some(false) if running.is_open() => {
            Err(Refused(format!("{by_hand}{how} without --lan and --host.")))
        }
        _ => Ok(by_hand),
    }
}

fn written(setup: &Setup) -> String {
    let text = talia_json::to_string_pretty(setup).unwrap_or_default();
    format!("{text}\n")
}

impl Service<'_> {
    pub(crate) async fn overview(&self, base_dir: &Path, json: bool) -> Result<String, Refused> {
        // One of another home says nothing about this data.
        let installed = match self.of_another_home() {
            Some(_) => None,
            None => self.installed()?,
        };
        let state = self.manager.state().await?;
        let ours = server::record(base_dir).filter(|record| Self::of_service(&state, record));
        let running = match ours {
            Some(ours) => Some((ours, true)),
            None => server::running(base_dir)?.map(|running| (running, false)),
        };
        let found = Found {
            supported: true,
            installed: installed.as_ref(),
            version: self.installed_version(),
            running,
        };
        let setup = setup(&found, base_dir, self.around);
        if json {
            return Ok(written(&setup));
        }
        let mut said = said(&setup, &found, base_dir, self.around);
        if let Some(program) = self.of_another_home() {
            said.push_str(&format!(
                "\nThe talia service of this user belongs to another home: it runs {}.\n",
                program.display()
            ));
        } else if setup.service.other_base_dir.is_none() {
            let folder = crate::folder_option(&self.around.home, base_dir);
            said.push_str(&format!(
                "\nChange access: {}\nWhether it runs: {}\n",
                self.command(&format!("up{folder}")),
                self.command("service status")
            ));
        }
        Ok(said)
    }

    pub(crate) async fn up(&self, up: &Up) -> Result<String, Refused> {
        let before = self.installed()?;
        let current = before.as_ref().unwrap_or(&up.fresh);
        if current.base_dir != up.fresh.base_dir {
            let words = match up.lan {
                None => "up",
                Some(true) => "up --lan",
                Some(false) => "up --no-lan",
            };
            return Err(self.other_folder(current, &up.fresh, words));
        }
        let ask = |question: &str, usual| match up.yes {
            true => Answer::Nobody,
            false => (self.around.ask)(question, usual),
        };
        let nothing = || "Nothing changed.\n".to_owned();
        let mut wanted = up.lan;
        if wanted.is_none() {
            wanted = match ask(
                "Let other devices on your local network and tailnet connect? A pairing code is \
                 the only lock.",
                current.lan,
            ) {
                Answer::Said(lan) => Some(lan),
                Answer::Left => return Ok(nothing()),
                Answer::Nobody if before.is_none() && !up.yes => {
                    return Err(Refused(format!(
                        "No terminal. Choose access with --lan or --no-lan, or use --yes for the \
                         default. See `{}`.",
                        self.command("--help")
                    )));
                }
                Answer::Nobody => None,
            };
        }
        let lan = wanted.unwrap_or(current.lan);
        let Some(before) = &before else {
            if !lan && let Some(running) = server::running(&up.fresh.base_dir)? {
                return stays(wanted, &running);
            }
            if !lan {
                return Ok(format!(
                    "Remote access is off. To run talia in the background on this machine only: \
                     `{}`.\n",
                    self.command(&format!(
                        "service install{}",
                        self.around.folder_words(&up.fresh)
                    ))
                ));
            }
            let options = Install {
                lan,
                host: EVERYWHERE.to_owned(),
                ..up.fresh.clone()
            };
            return self.install(&options, true).await;
        };
        let host = match (lan, before.lan) {
            (true, _) => EVERYWHERE.to_owned(),
            (false, true) => "127.0.0.1".to_owned(),
            (false, false) => before.host.clone(),
        };
        let options = Install {
            lan,
            host,
            ..before.clone()
        };
        // Turned off, a `--host` still lets others in.
        let still = match !lan && server::is_open(&options.host) {
            false => String::new(),
            true => format!(
                "Other devices can still connect: the service listens on {} (--host). To close \
                 it: `{}`.\n",
                options.host,
                self.command(&format!(
                    "service install{}",
                    self.words(&Install {
                        host: "127.0.0.1".to_owned(),
                        ..options.clone()
                    })
                ))
            ),
        };

        let state = self.manager.state().await?;
        let runs = state.is_up() && state.pid.is_some();
        let versions = self
            .version_that_runs(&state)
            .zip(self.installed_version())
            .filter(|(runs, installed)| runs != installed);
        let is_served = server::record(&options.base_dir)
            .filter(|record| Self::of_service(&state, record))
            .is_none_or(|record| record.serves(&options));
        let same = runs && *before == options && is_served;
        if same && versions.is_none() {
            let now = self.overview(&options.base_dir, false).await?;
            return Ok(format!("{}{still}\n{now}", nothing()));
        }
        if !runs {
            let said = self.install(&options, true).await?;
            return Ok(said + &still);
        }

        let old = std::fs::read_to_string(self.manager.unit()).unwrap_or_default();
        let lines = self.rewritten(before, &old);
        let version = versions.map_or_else(String::new, |(runs, installed)| {
            format!("The restart also changes the version, from {runs} to {installed}. ")
        });
        let question = match same {
            true => "Restart talia?",
            false => "Apply this and restart talia?",
        };
        let note = lines.map_or_else(String::new, |lines| format!("{lines}\n"));
        let question = format!("{note}{version}{question} Turns that run go on afterwards.");
        match ask(&question, true) {
            Answer::Said(true) => {}
            Answer::Said(false) | Answer::Left => return Ok(nothing() + &still),
            // A new version may not start: nobody asked for it, and nobody is there.
            Answer::Nobody if same => {
                return Ok(format!(
                    "{}{still}Another version is installed than the one that runs. To use it: \
                     `{}`.\n",
                    nothing(),
                    self.command("service restart")
                ));
            }
            Answer::Nobody => {
                let first = format!("{note}{version}");
                if !first.is_empty() {
                    (self.around.progress)(first.trim_end());
                }
            }
        }
        let said = self.install(&options, false).await?;
        Ok(said + &still)
    }
}
