//! `talia up` and `talia status`: whether other devices can reach this
//! machine's talia, and how. Upstream: `cli/up.ts`.
//!
//! The ways are Talia Connect, which [`Link`] turns on and off, and `--lan` of
//! the service. `up` changes nothing else that the service was installed with.
//! A server that runs follows Talia Connect by itself, so only the other way
//! needs a restart.

use std::path::Path;
use std::pin::Pin;

use serde::Serialize;

use crate::manager::{self, Unreachable};
use crate::unit::{self, EVERYWHERE};
use crate::{Answer, Around, Install, Refused, Service, server};

const NOTHING: &str = "Nothing changed.\n";

pub type Doing<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// What `up` needs of Talia Connect. Errors are for a person.
pub trait Link: Send + Sync {
    /// Signs in and writes down that this machine is to be linked. `headless`:
    /// with a code on any device.
    fn want<'a>(&'a self, base_dir: &'a Path, headless: bool) -> Doing<'a, Result<(), String>>;
    /// Waits until the machine can be reached, and says where.
    fn arrive<'a>(&'a self, base_dir: &'a Path) -> Doing<'a, Result<String, String>>;
    /// Ends the link and keeps the sign-in.
    fn end<'a>(&'a self, base_dir: &'a Path) -> Doing<'a, Result<String, String>>;
}

/// A way in that can be open or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub title: &'static str,
    pub description: &'static str,
    /// What an empty answer leaves it at.
    pub chosen: bool,
}

/// Which of the ways are to be open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picked {
    /// One for each way.
    These(Vec<bool>),
    /// Somebody was there and gave no answer.
    Left,
    /// There is no terminal.
    Nobody,
}

/// `talia up`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Up {
    /// What a service that is not there yet is installed with. Its data folder
    /// is the one that is meant.
    pub fresh: Install,
    /// None: asked, or left as it is.
    pub connect: Option<bool>,
    /// As above.
    pub lan: Option<bool>,
    /// Asks nothing.
    pub yes: bool,
    /// Signs in with a code on any device.
    pub headless: bool,
}

/// How it is before `up`.
struct Now {
    /// None in a talia without Talia Connect.
    connect: Option<Connect>,
    lan: bool,
}

impl Now {
    fn of(up: &Up, around: &Around, lan: bool) -> Self {
        Self {
            connect: (around.connect)(&up.fresh.base_dir),
            lan,
        }
    }

    fn is_linked(&self) -> bool {
        self.connect.is_some_and(|connect| connect.enabled)
    }

    /// Whether `chosen` ends something of Talia Connect. An account that was asked
    /// to add this machine could still do so after a no.
    fn ends_with(&self, chosen: &Chosen) -> bool {
        let ends = |it: Connect| it.enabled || it.revoked || (it.asks && chosen.refuses_connect);
        !chosen.connect && self.connect.is_some_and(ends)
    }
}

/// The ways that are to be open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Routes {
    connect: bool,
    lan: bool,
}

/// What `up` starts from, and whether it asks (`planRoutes`). With a way named it
/// asks nothing, and leaves the other as it is.
fn plan(
    installed: bool,
    connect: Option<bool>,
    lan: bool,
    named: (Option<bool>, Option<bool>),
) -> (Routes, bool) {
    let asks = named == (None, None);
    let start = connect == Some(true) || (asks && !installed && connect.is_some());
    let routes = Routes {
        connect: named.0.unwrap_or(start),
        lan: named.1.unwrap_or(lan),
    };
    (routes, asks)
}

/// What somebody chose.
struct Chosen {
    connect: bool,
    /// Somebody said no to it, and it is not only off as before.
    refuses_connect: bool,
    lan: bool,
    /// The choice of `lan` as far as somebody made one.
    named: Option<bool>,
}

/// What became of the choice of Talia Connect.
struct Turned {
    /// It was off, and is wanted now.
    on: bool,
    said: String,
    /// It could not be turned off to the end.
    failed: bool,
}

impl Turned {
    /// The end of the command, with `said` after what was said of it.
    fn told(self, said: impl AsRef<str>) -> Result<String, Refused> {
        let said = self.said + said.as_ref();
        match self.failed {
            true => Err(Refused(said.trim_end().to_owned())),
            false => Ok(said),
        }
    }

    /// The end when a later step failed for the reason `why`. Talia Connect goes
    /// off again if it is on because of this command: nobody would expect a
    /// machine that can be reached after an error.
    async fn undone(self, up: &Up, around: &Around, now: &Now, why: Refused) -> Refused {
        let said = self.said;
        if !self.on {
            return Refused(format!("{said}{why}"));
        }
        let base_dir = &up.fresh.base_dir;
        // Without a tunnel an app had linked it, and that link would go as well.
        let ended = match now.connect.is_some_and(|connect| connect.wished) {
            true => Err("An app had linked this machine before.".to_owned()),
            false => around.link.end(base_dir).await,
        };
        Refused(match ended {
            Ok(ended) => format!(
                "{said}{why}\n\nTalia Connect was turned on for this, and is off again. The sign-in \
                 stays.\n{}",
                ended.trim_end()
            ),
            // Nothing links it any more: the wish is gone, or the account took the
            // machine out. What is left is in `still`.
            Err(still) if !(around.connect)(base_dir).is_some_and(|connect| connect.wished) => {
                format!("{said}{why}\n\n{}", still.trim_end())
            }
            Err(still) => {
                let folder = around.folder_words(&up.fresh);
                format!(
                    "{said}{why}\n\nTalia Connect is on, so this machine can be reached with your \
                     account whenever talia runs. {}\nTo turn it off: `{}`.",
                    still.trim_end(),
                    around.command(&format!("connect unlink{folder}"))
                )
            }
        })
    }
}

impl Up {
    fn words(&self) -> String {
        let mut words = "up".to_owned();
        for (name, named) in [("connect", self.connect), ("lan", self.lan)] {
            match named {
                Some(true) => words.push_str(&format!(" --{name}")),
                Some(false) => words.push_str(&format!(" --no-{name}")),
                None => {}
            }
        }
        words
    }

    /// Asks what is not said. None: somebody would rather not.
    fn choose(
        &self,
        around: &Around,
        installed: bool,
        now: &Now,
    ) -> Result<Option<Chosen>, Refused> {
        let connect = now.connect.map(|connect| connect.enabled);
        if connect.is_none() && self.connect == Some(true) {
            return Err(Refused(
                "Talia Connect is unavailable in this build.".to_owned(),
            ));
        }
        let (mut routes, asks) = plan(installed, connect, now.lan, (self.connect, self.lan));
        let mut named = self.lan;
        let mut refuses_connect = self.connect == Some(false);
        if asks && !self.yes {
            let mut choices = vec![Choice {
                title: "Local network",
                description: "LAN and tailnet. Pairing code required.",
                chosen: routes.lan,
            }];
            if connect.is_some() {
                let account = Choice {
                    title: "Talia Connect",
                    description: match now.connect.is_some_and(|connect| connect.asks) {
                        true => {
                            "Creates a tunnel to control your PC. Left out, it also ends the \
                             request to an account that is still open."
                        }
                        false => "Creates a tunnel to control your PC.",
                    },
                    chosen: routes.connect,
                };
                choices.insert(0, account);
            }
            match (around.choose)("Allow connections through:", &choices) {
                Picked::These(mut picked) => {
                    let lan = picked.pop().unwrap_or(routes.lan);
                    routes = Routes {
                        connect: picked.pop().unwrap_or(false),
                        lan,
                    };
                    named = Some(lan);
                    refuses_connect = !routes.connect;
                }
                Picked::Left => return Ok(None),
                Picked::Nobody if !installed => {
                    return Err(Refused(format!(
                        "No terminal. Choose access with {}, or use --yes for the default. See \
                         `{}`.",
                        match connect {
                            Some(_) => "--connect or --lan",
                            None => "--lan",
                        },
                        around.command("up --help")
                    )));
                }
                Picked::Nobody => {}
            }
        }
        Ok(Some(Chosen {
            connect: routes.connect,
            refuses_connect,
            lan: routes.lan,
            named,
        }))
    }
}

/// Follows the choice of Talia Connect.
async fn turn(up: &Up, around: &Around, now: &Now, chosen: &Chosen) -> Result<Turned, Refused> {
    let base_dir = &up.fresh.base_dir;
    let mut turned = Turned {
        on: chosen.connect && !now.is_linked(),
        said: String::new(),
        failed: false,
    };
    if turned.on {
        let wanted = around.link.want(base_dir, up.headless).await;
        wanted.map_err(Refused)?;
    } else if now.ends_with(chosen) {
        let ended = around.link.end(base_dir).await;
        turned.failed = ended.is_err();
        let (Ok(said) | Err(said)) = ended;
        turned.said = format!("{}\n", said.trim_end());
    }
    Ok(turned)
}

/// The last step of a machine that is on Talia Connect now, after `said`.
async fn arrive(
    up: &Up,
    around: &Around,
    turned: &Turned,
    said: String,
) -> Result<String, Refused> {
    if !turned.on {
        return Ok(said);
    }
    let gap = if said.is_empty() { "" } else { "\n" };
    match around.link.arrive(&up.fresh.base_dir).await {
        Ok(there) => Ok(said + gap + &there),
        Err(why) => Err(Refused(said + gap + &why)),
    }
}

/// `up` beside a server that somebody started by hand.
async fn beside(
    up: &Up,
    around: &Around,
    now: &Now,
    chosen: &Chosen,
    running: &server::Running,
) -> Result<String, Refused> {
    let by_hand = stays(chosen.named, running)?;
    let turned = turn(up, around, now, chosen).await?;
    let said = arrive(up, around, &turned, by_hand).await?;
    turned.told(said)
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
    /// It is linked, or is to be, with a tunnel or without.
    #[serde(skip)]
    pub wished: bool,
    /// It asked an account to add it, which can still say yes.
    #[serde(skip)]
    pub asks: bool,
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
    // talia's own line: upstream's service has no such way.
    let served = match &found.running {
        Some((running, _)) => running.tailscale_serve_port,
        None => found.installed.and_then(|it| it.tailscale_serve),
    };
    if let Some(port) = served {
        said.push_str(&format!(
            "  Tailscale      on · https port {port}, for everyone on your tailnet\n"
        ));
    }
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
pub(crate) async fn up_without(up: &Up, around: &Around, why: &Refused) -> Result<String, Refused> {
    let (is_there, _) = unasked(around);
    if is_there {
        return Err(Refused(format!(
            "{why}\nThe service is installed ({}), and nothing was changed.",
            manager::usual_unit(around).display()
        )));
    }
    let now = Now::of(up, around, up.fresh.lan);
    let Some(chosen) = up.choose(around, false, &now)? else {
        return Ok(NOTHING.to_owned());
    };
    if let Some(running) = server::running(&up.fresh.base_dir)? {
        return beside(up, around, &now, &chosen, &running).await;
    }
    let turned = turn(up, around, &now, &chosen).await?;
    let folder = around.folder_words(&up.fresh);
    if !chosen.connect && !chosen.lan {
        let start = around.command(&format!("start{folder}"));
        return turned.told(format!(
            "Remote access is off. Run `{start}` to use talia here.\n"
        ));
    }
    let lan = if chosen.lan { "--lan" } else { "--no-lan" };
    let links = match turned.on {
        true => "This machine is linked when talia starts. ",
        false => "",
    };
    turned.told(format!(
        "{why}\n{links}Keep this command running instead:\n\n    {}\n",
        around.command(&format!("serve {lan}{folder}"))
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
            return Err(self.other_folder(current, &up.fresh, &up.words()));
        }
        let now = Now::of(up, self.around, current.lan);
        let Some(chosen) = up.choose(self.around, before.is_some(), &now)? else {
            return Ok(NOTHING.to_owned());
        };
        match &before {
            Some(before) => self.up_again(up, before, &now, &chosen).await,
            None => self.up_first(up, &now, &chosen).await,
        }
    }

    /// Where no service is yet.
    async fn up_first(&self, up: &Up, now: &Now, chosen: &Chosen) -> Result<String, Refused> {
        let around = self.around;
        if !chosen.lan
            && let Some(running) = server::running(&up.fresh.base_dir)?
        {
            return beside(up, around, now, chosen, &running).await;
        }
        if !chosen.connect && !chosen.lan {
            let turned = turn(up, around, now, chosen).await?;
            let folder = around.folder_words(&up.fresh);
            return turned.told(format!(
                "Remote access is off. Run `{}` to use talia here. To run it in the background on \
                 this machine only: `{}`.\n",
                self.command(&format!("start{folder}")),
                self.command(&format!("service install{folder}"))
            ));
        }
        let options = Install {
            lan: chosen.lan,
            host: match chosen.lan {
                true => EVERYWHERE.to_owned(),
                false => up.fresh.host.clone(),
            },
            ..up.fresh.clone()
        }
        .on_a_free_port();
        self.check_first(chosen, &options, None).await?;
        let turned = turn(up, around, now, chosen).await?;
        let said = match self.install(&options, true).await {
            Ok(said) => said,
            Err(why) => return Err(turned.undone(up, around, now, why).await),
        };
        let said = arrive(up, around, &turned, said).await?;
        turned.told(said)
    }

    /// Nobody signs in for what is refused anyway. Turning Talia Connect off waits
    /// for no such check.
    async fn check_first(
        &self,
        chosen: &Chosen,
        options: &Install,
        before: Option<&Install>,
    ) -> Result<(), Refused> {
        match chosen.connect {
            true => self.check(options, before).await,
            false => Ok(()),
        }
    }

    async fn up_again(
        &self,
        up: &Up,
        before: &Install,
        now: &Now,
        chosen: &Chosen,
    ) -> Result<String, Refused> {
        let around = self.around;
        let lan = chosen.lan;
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
        let same = *before == options && is_served;
        let turns = (chosen.connect && !now.is_linked()) || now.ends_with(chosen);
        // It follows Talia Connect as it is, also when another version waits.
        if runs && same && (turns || versions.is_none()) {
            let turned = turn(up, around, now, chosen).await?;
            let nothing = if turns { "" } else { NOTHING };
            let mut said = arrive(up, around, &turned, format!("{nothing}{still}")).await?;
            if !turned.on {
                match self.overview(&options.base_dir, false).await {
                    Ok(now) => said = format!("{said}\n{now}"),
                    Err(why) => return Err(Refused(format!("{}{said}{why}", turned.said))),
                }
            }
            return turned.told(said);
        }
        if !runs {
            self.check_first(chosen, &options, Some(before)).await?;
            let turned = turn(up, around, now, chosen).await?;
            // What nobody changes is started as it is.
            let started = match *before == options {
                true => self.restart().await,
                false => self.install(&options, true).await,
            };
            let said = match started {
                Ok(said) => said,
                Err(why) => return Err(turned.undone(up, around, now, why).await),
            };
            let said = arrive(up, around, &turned, said + &still).await?;
            return turned.told(said);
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
        let answer = match up.yes {
            true => Answer::Nobody,
            false => (around.ask)(&question, true),
        };
        match answer {
            Answer::Said(true) => {}
            Answer::Said(false) | Answer::Left => return Ok(NOTHING.to_owned() + &still),
            // A new version may not start: nobody asked for it, and nobody is there.
            Answer::Nobody if same => {
                return Ok(format!(
                    "{NOTHING}{still}Another version is installed than the one that runs. To use \
                     it: `{}`.\n",
                    self.command("service restart")
                ));
            }
            Answer::Nobody => {
                let first = format!("{note}{version}");
                if !first.is_empty() {
                    (around.progress)(first.trim_end());
                }
            }
        }
        self.check_first(chosen, &options, Some(before)).await?;
        let turned = turn(up, around, now, chosen).await?;
        let said = match self.install(&options, false).await {
            Ok(said) => said,
            Err(why) => return Err(turned.undone(up, around, now, why).await),
        };
        let said = arrive(up, around, &turned, said + &still).await?;
        turned.told(said)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// `planRoutes`, asked by `tests/upstream/up.mjs`.
    #[test]
    fn it_starts_from_the_ways_that_upstream_starts_from() {
        let cases: Vec<Value> = serde_json::from_str(include_str!("../tests/upstream/up.json"))
            .expect("the recorded answers");
        assert_eq!(cases.len(), 108);
        for case in cases {
            let named = (case["flags"][0].as_bool(), case["flags"][1].as_bool());
            let installed = case["installed"] == true;
            let (routes, asks) = plan(installed, case["on"].as_bool(), case["lan"] == true, named);
            assert_eq!(
                (Some(routes.connect), Some(routes.lan), Some(asks)),
                (
                    case["connect"].as_bool(),
                    case["opens"].as_bool(),
                    case["asks"].as_bool()
                ),
                "{case}"
            );
        }
    }
}
