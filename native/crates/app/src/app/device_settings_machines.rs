//! Settings, Devices, about several servers: a host reached over SSH is tried from each of them and
//! saved on each, every one in its own list (`DeviceSourcesSettings.tsx`,
//! `deviceHostConnectionChecks.ts`). The page's server asks the others through the app, which also
//! brings their answers back.

use serde_json::Value;
use talia_native_client::client::NOT_REACHED;
use talia_native_client::device_settings::{self as hosts, SshHost, Tested};
use talia_native_client::devices::{self, Configure};
use talia_native_client::{Call, Refusal};

use super::device_settings::{Destination, Tool, title_of, why};
use super::notices::Notice;
use super::settings::Page;
use super::{App, Main};

const DISCONNECTED: &str = "Environment disconnected";

/// How the check of a connection went on one server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    Pending,
    Done(Tested),
    Failed(String),
}

pub struct Outcome {
    /// None for the page's own.
    server: Option<String>,
    pub name: String,
    pub check: Check,
}

/// Who asked for a check.
pub(super) enum By {
    /// The row of a saved host, by its key.
    Row(String),
    /// A dialog, by its number, with what it said.
    Dialog(u64, Destination),
}

/// A host that is tried from every server the page is about.
pub(super) struct Testing {
    pub(super) number: u64,
    host: SshHost,
    asked: By,
    outcomes: Vec<Outcome>,
}

impl Testing {
    fn pending(&self) -> bool {
        { self.outcomes.iter() }.any(|one| one.check == Check::Pending)
    }
}

/// A change of the lists that is not answered everywhere.
struct Writing {
    number: u64,
    label: String,
    remove: bool,
    /// The dialog that closes when all have it.
    editor: Option<u64>,
    /// The page is about several.
    several: bool,
    waits: Vec<Option<String>>,
    failed: Vec<(String, Refusal)>,
}

/// Another server that the page is about.
#[derive(Clone, PartialEq)]
struct Machine {
    id: String,
    name: String,
    there: bool,
    /// The setting `deviceHosts` there.
    listed: Vec<Value>,
}

/// What another server is asked to do.
enum Job {
    Test(SshHost),
    Write {
        host: SshHost,
        remove: bool,
        edited: Option<SshHost>,
    },
}

enum Answer {
    Tested(Check),
    Written(Result<(), Refusal>),
}

#[derive(Default)]
pub struct State {
    others: Vec<Machine>,
    pub(super) tests: Vec<Testing>,
    writing: Option<Writing>,
    /// To which server, of which test or change, and what.
    jobs: Vec<(String, u64, Job)>,
    /// The jobs of other servers that are not answered here.
    doing: Vec<(String, u64)>,
    /// To the server that asked, what came of its jobs here.
    answers: Vec<(String, u64, Answer)>,
}

/// A server of the page; none is the one it is drawn from.
pub(super) type At = Option<String>;

/// A host of the page: one row, on whichever of its servers it is.
pub struct Listed {
    /// Names the row.
    pub key: String,
    pub host: SshHost,
    /// It is in the list of the server the page is drawn from.
    pub here: bool,
    /// The names of the servers that have it, where not all do.
    pub on: Vec<String>,
    /// The one server it is of, where another host has its id or its destination, so that they
    /// cannot be told apart in every list: what is changed of it stays there.
    pub(super) only: Option<At>,
}

fn checked(answer: Result<Value, Refusal>) -> Check {
    match answer {
        Ok(summary) => Check::Done(hosts::tested(&summary)),
        // A check changes nothing, so a lost answer is only that.
        Err(refusal) if refusal.tag == NOT_REACHED && !refusal.never_sent() => {
            Check::Failed("No answer came.".to_owned())
        }
        Err(refusal) => Check::Failed(talia_native_client::commits::refusal_words(&refusal)),
    }
}

/// A refusal that no server said.
fn refusal(words: impl Into<String>) -> Refusal {
    Refusal {
        tag: String::new(),
        text: words.into(),
    }
}

/// The switch of a tool: the call and what it is called.
pub(super) fn switch_of(tool: Tool, on: bool) -> (Call, &'static str) {
    match tool {
        Tool::Hub => (hosts::use_devices(on), "Device hub"),
        Tool::Agent => (
            devices::configure(Configure::AgentAccess(on)),
            "Agent device access",
        ),
    }
}

impl App {
    /// Hands the servers what the page about them asks, and brings the answers back. For every
    /// `poll`, after the servers were heard.
    pub(super) fn tend_device_hosts(&mut self) -> bool {
        let mut changed = self.name_device_machines();
        let servers = self.all_servers();
        for from in &servers {
            let jobs = self.server_mut(from);
            let jobs = jobs.map(|main| std::mem::take(&mut main.device_settings.machines.jobs));
            for (to, number, job) in jobs.unwrap_or_default() {
                changed = true;
                let there = self.server_mut(&to).filter(|main| main.takes_settings());
                if let Some(main) = there {
                    main.take_device_job(from.clone(), number, job);
                } else if let Some(main) = self.server_mut(from) {
                    main.lost_device_machine(number, &to);
                }
            }
        }
        for at in &servers {
            let answers = self.server_mut(at);
            let answers =
                answers.map(|main| std::mem::take(&mut main.device_settings.machines.answers));
            for (to, number, answer) in answers.unwrap_or_default() {
                if let Some(main) = self.server_mut(&to) {
                    main.device_job_done(number, Some(at), answer);
                    changed = true;
                }
            }
        }
        // One that was removed, or that another connection took the place of, says nothing more.
        for id in &servers {
            let jobs = self.server_screen(id).map(Main::device_jobs);
            for (number, at) in jobs.unwrap_or_default() {
                let there = self.server_screen(&at).is_some_and(|main| {
                    let mut doing = main.device_settings.machines.doing.iter();
                    doing.any(|(from, job)| from == id && *job == number)
                });
                if !there && let Some(main) = self.server_mut(id) {
                    main.lost_device_machine(number, &at);
                    changed = true;
                }
            }
        }
        changed
    }

    /// Tells the page which other servers it is about, and what hosts they have.
    fn name_device_machines(&mut self) -> bool {
        let Some(main) = self.main() else {
            return false;
        };
        let about = main.settings_about().unwrap_or(self.fronted()).to_owned();
        let Some(subject) = self.server_screen(&about) else {
            return false;
        };
        let shares = subject.settings_page() == Some(Page::Devices) && subject.shares_settings();
        let others: Vec<Machine> = if shares {
            (self.all_servers().into_iter())
                .filter(|id| *id != about)
                .filter_map(|id| {
                    let main = self.server_screen(&id)?;
                    Some(Machine {
                        name: main.environment.clone(),
                        there: main.takes_settings(),
                        listed: hosts::listed(main.server_config().settings()),
                        id,
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        if subject.device_settings.machines.others == others {
            return false;
        }
        if let Some(subject) = self.server_mut(&about) {
            subject.device_settings.machines.others = others;
        }
        true
    }
}

impl Main {
    /// The page is gone: what is asked goes on, and is said when it is answered.
    pub(super) fn leave_device_machines(&mut self) {
        self.device_settings.machines.others.clear();
    }

    /// How many servers a host is tried from.
    #[must_use]
    pub fn device_machines(&self) -> usize {
        self.device_settings.machines.others.len() + 1
    }

    /// The other servers that are there now.
    fn device_machines_there(&self) -> impl Iterator<Item = &Machine> {
        let others = self.device_settings.machines.others.iter();
        others.filter(|one| one.there)
    }

    /// The hosts reached over SSH of every server the page is about. One that several have is one
    /// row where its name and destination are the same, and its id is no other's
    /// (`groupDeviceHosts`).
    #[must_use]
    pub fn listed_device_hosts(&self) -> Vec<Listed> {
        let own = { self.device_hosts().into_iter() }.map(|host| (None, &*self.environment, host));
        let mut all: Vec<(At, &str, SshHost)> = own.collect();
        for machine in self.device_machines_there() {
            let hosts = machine.listed.iter().filter_map(SshHost::read);
            all.extend(hosts.map(|host| (Some(machine.id.clone()), &*machine.name, host)));
        }
        let servers = self.device_machines_there().count() + 1;
        let mut rows: Vec<Listed> = Vec::new();
        let mut done = vec![false; all.len()];
        for (place, (at, name, host)) in all.iter().enumerate() {
            if done[place] {
                continue;
            }
            let same: Vec<usize> = { all.iter().enumerate() }
                .filter(|(_, (.., other))| other.is_same(host))
                .map(|(other, _)| other)
                .collect();
            let apart = { same.iter() }.any(|one| {
                let (at, _, host) = &all[*one];
                { all.iter().enumerate() }.any(|(place, (other_at, _, other))| {
                    let near = other.id == host.id || other.same_destination(host);
                    let twice = place != *one && other_at == at;
                    near && (twice || !other.is_same(host))
                })
            });
            let on = if apart {
                vec![(*name).to_owned()]
            } else {
                for one in &same {
                    done[*one] = true;
                }
                { same.iter() }.map(|one| all[*one].1.to_owned()).collect()
            };
            let apart = apart && servers > 1;
            // The key of one is never that of the other once that is gone.
            let key = if apart {
                format!("{}@{}", host.id, at.as_deref().unwrap_or("here"))
            } else {
                host.id.clone()
            };
            rows.push(Listed {
                key,
                host: host.clone(),
                here: at.is_none(),
                on: if on.len() == servers { Vec::new() } else { on },
                only: apart.then(|| at.clone()),
            });
        }
        rows
    }

    /// The row with this key.
    pub(super) fn listed_device_host(&self, key: &str) -> Option<Listed> {
        let mut all = self.listed_device_hosts().into_iter();
        all.find(|one| one.key == key)
    }

    /// The lists of the servers that are there, or of that one alone.
    fn device_lists(&self, only: Option<&At>) -> Vec<(At, Vec<Value>)> {
        let own = hosts::listed(self.server_config().settings());
        let others = self.device_machines_there();
        let others = others.map(|one| (Some(one.id.clone()), one.listed.clone()));
        std::iter::once((None, own))
            .chain(others)
            .filter(|(at, _)| only.is_none_or(|only| only == at))
            .collect()
    }

    /// Whether none of the servers has this host any more.
    pub(super) fn device_host_gone(&self, host: &SshHost, only: Option<&At>) -> bool {
        let lists = self.device_lists(only);
        !lists.is_empty() && { lists.iter() }.all(|(_, listed)| hosts::removed(listed, host))
    }

    /// Has every server try the connection. The number of the test.
    pub(super) fn test_device_host(&mut self, host: SshHost, asked: By) -> u64 {
        self.device_settings.opened += 1;
        let number = self.device_settings.opened;
        let own = Outcome {
            server: None,
            name: self.environment.clone(),
            check: Check::Pending,
        };
        let machines = &mut self.device_settings.machines;
        let others = machines.others.iter().map(|one| Outcome {
            server: Some(one.id.clone()),
            name: one.name.clone(),
            check: if one.there {
                Check::Pending
            } else {
                Check::Failed(DISCONNECTED.to_owned())
            },
        });
        let outcomes = std::iter::once(own).chain(others).collect();
        let there = machines.others.iter().filter(|one| one.there);
        let jobs = there.map(|one| (one.id.clone(), number, Job::Test(host.clone())));
        machines.jobs.extend(jobs);
        // Of an earlier dialog, or of what was said there before.
        machines.tests.retain(Testing::pending);
        let call = hosts::test(&host);
        machines.tests.push(Testing {
            number,
            host,
            asked,
            outcomes,
        });
        self.call(call, move |main, answer| {
            main.device_job_done(number, None, Answer::Tested(checked(answer)));
        });
        number
    }

    /// Whether the connection of a saved host is being checked.
    #[must_use]
    pub fn testing_device_host(&self, key: &str) -> bool {
        let mut tests = self.device_settings.machines.tests.iter();
        tests.any(|one| matches!(&one.asked, By::Row(row) if row == key))
    }

    /// What the check of what the form says now found on each server; none before one was asked
    /// for.
    #[must_use]
    pub fn device_form_checks(&self) -> Option<&[Outcome]> {
        let editor = self.device_editor()?;
        let mut tests = self.device_settings.machines.tests.iter();
        let test = tests.find(|one| Some(one.number) == editor.test)?;
        match &test.asked {
            By::Dialog(_, of) if *of == editor.destination() => Some(&test.outcomes),
            _ => None,
        }
    }

    /// Whether a check of what the form says now is not answered everywhere.
    #[must_use]
    pub fn device_form_pending(&self) -> bool {
        let mut checks = self.device_form_checks().into_iter().flatten();
        checks.any(|one| one.check == Check::Pending)
    }

    /// Does here what the page of another server asks.
    fn take_device_job(&mut self, from: String, number: u64, job: Job) {
        let doing = &mut self.device_settings.machines.doing;
        doing.push((from.clone(), number));
        match job {
            Job::Test(host) => self.call(hosts::test(&host), move |main, answer| {
                main.answer_device_job(from, number, Answer::Tested(checked(answer)));
            }),
            Job::Write {
                host,
                remove,
                edited,
            } => {
                let listed = hosts::listed(self.server_config().settings());
                let next = match self.device_lock(hosts::HOSTS) {
                    Some(lock) => Err(lock),
                    None => hosts::changed(&listed, &host, remove, edited.as_ref())
                        .map_err(str::to_owned),
                };
                match next {
                    Ok(next) => self.call(hosts::save(next), move |main, answer| {
                        let answer = answer.map(|settings| main.settings_saved(settings));
                        main.answer_device_job(from, number, Answer::Written(answer));
                    }),
                    Err(words) => {
                        let answer = Answer::Written(Err(refusal(words)));
                        self.answer_device_job(from, number, answer);
                    }
                }
            }
        }
    }

    fn answer_device_job(&mut self, from: String, number: u64, answer: Answer) {
        let machines = &mut self.device_settings.machines;
        { &mut machines.doing }.retain(|(to, job)| (to, *job) != (&from, number));
        machines.answers.push((from, number, answer));
    }

    /// What other servers were asked and have not answered, each with the server.
    fn device_jobs(&self) -> Vec<(u64, String)> {
        let machines = &self.device_settings.machines;
        let tests = machines.tests.iter().flat_map(|test| {
            let pending = { test.outcomes.iter() }.filter(|one| one.check == Check::Pending);
            pending.map(|one| (test.number, &one.server))
        });
        let writing = machines.writing.iter();
        let writing = writing.flat_map(|one| one.waits.iter().map(|at| (one.number, at)));
        tests
            .chain(writing)
            .filter_map(|(number, at)| Some((number, at.clone()?)))
            .collect()
    }

    /// A server that was asked is not there.
    fn lost_device_machine(&mut self, number: u64, at: &str) {
        let machines = &self.device_settings.machines;
        let test = machines.tests.iter().any(|one| one.number == number);
        let answer = if test {
            Answer::Tested(Check::Failed(DISCONNECTED.to_owned()))
        } else {
            Answer::Written(Err(refusal(DISCONNECTED)))
        };
        self.device_job_done(number, Some(at), answer);
    }

    fn device_job_done(&mut self, number: u64, at: Option<&str>, answer: Answer) {
        match answer {
            Answer::Tested(check) => self.device_tested(number, at, check),
            Answer::Written(result) => self.device_written(number, at, result),
        }
    }

    fn device_tested(&mut self, number: u64, at: Option<&str>, check: Check) {
        let open = self.device_editor().map(|open| (open.number, open.test));
        let tests = &mut self.device_settings.machines.tests;
        let Some(place) = tests.iter().position(|one| one.number == number) else {
            return;
        };
        let test = &mut tests[place];
        let mut outcomes = test.outcomes.iter_mut();
        if let Some(one) = outcomes.find(|one| one.server.as_deref() == at) {
            one.check = check;
        }
        if test.pending() {
            return;
        }
        let dialog = match test.asked {
            By::Dialog(dialog, _) => Some(dialog),
            By::Row(_) => None,
        };
        match open.filter(|(open, _)| Some(*open) == dialog) {
            // The dialog shows it.
            Some((_, last)) if last == Some(number) => {}
            // It has asked again since.
            Some(_) => {
                tests.remove(place);
            }
            // A row asked, or the dialog that did is gone: say how it went.
            None => {
                let test = tests.remove(place);
                self.say_tested(&test);
            }
        }
    }

    fn say_tested(&mut self, test: &Testing) {
        let label = &test.host.label;
        let failed: Vec<(&str, &str)> = (test.outcomes.iter())
            .filter_map(|one| match &one.check {
                Check::Failed(why) => Some((one.name.as_str(), why.as_str())),
                Check::Pending | Check::Done(_) => None,
            })
            .collect();
        let several = test.outcomes.len() > 1;
        if let [(_, why)] = failed[..]
            && !several
        {
            self.say_refused(format!("{label}: connection check failed"), why);
            return;
        }
        if !failed.is_empty() {
            let (count, total) = (failed.len(), test.outcomes.len());
            let title = format!("{label}: {count} of {total} environments failed");
            let lines: Vec<String> = { failed.iter() }
                .map(|(name, why)| format!("{name}: {why}"))
                .collect();
            self.say_refused(title, lines.join("\n"));
            return;
        }
        let words = match test.outcomes.first().map(|one| &one.check) {
            _ if several => "Connected or already available locally on each selected environment.",
            Some(Check::Done(Tested::Local)) => "Already available locally.",
            _ => "Connected.",
        };
        let title = format!("{label}: connection checks passed");
        self.notify(Notice::success(title).text(words));
    }

    /// Has each server make this change of its list, or that one alone. A host is
    /// removed where it is. Nothing is sent where one of the lists cannot take it, which is said.
    pub(super) fn write_device_host(
        &mut self,
        host: &SshHost,
        remove: bool,
        edited: Option<&SshHost>,
        only: Option<&At>,
        editor: Option<u64>,
    ) {
        let label = host.label.clone();
        let done = if remove { "removed" } else { "saved" };
        let lists = self.device_lists(only);
        let none = if lists.is_empty() {
            DISCONNECTED
        } else {
            hosts::GONE
        };
        let planned: Result<Vec<(At, Vec<Value>)>, &str> = { lists.into_iter() }
            .filter(|(_, listed)| !remove || !hosts::removed(listed, host))
            .map(|(at, listed)| Ok((at, hosts::changed(&listed, host, remove, edited)?)))
            .collect();
        let planned = planned.and_then(|all| if all.is_empty() { Err(none) } else { Ok(all) });
        let mut planned = match planned {
            Ok(planned) => planned,
            Err(words) => {
                self.say_refused(format!("{label} was not {done}"), words);
                return;
            }
        };
        let own = planned.iter().position(|(at, _)| at.is_none());
        let own = own.map(|place| planned.remove(place).1);
        let others: Vec<String> = planned.into_iter().filter_map(|(at, _)| at).collect();
        self.device_settings.opened += 1;
        let number = self.device_settings.opened;
        self.device_settings.writing = true;
        if let Some(open) = self.device_editor_mut()
            && Some(open.number) == editor
        {
            open.saving = true;
        }
        let several = self.device_machines() > 1;
        let machines = &mut self.device_settings.machines;
        let waits = own.is_some().then_some(None).into_iter();
        machines.writing = Some(Writing {
            number,
            label,
            remove,
            editor,
            several,
            waits: waits.chain(others.iter().cloned().map(Some)).collect(),
            failed: Vec::new(),
        });
        let edited = edited.cloned();
        machines.jobs.extend(others.into_iter().map(|id| {
            let job = Job::Write {
                host: host.clone(),
                remove,
                edited: edited.clone(),
            };
            (id, number, job)
        }));
        if let Some(next) = own {
            self.call(hosts::save(next), move |main, answer| {
                let answer = answer.map(|settings| main.settings_saved(settings));
                main.device_job_done(number, None, Answer::Written(answer));
            });
        }
    }

    fn device_written(&mut self, number: u64, at: Option<&str>, result: Result<(), Refusal>) {
        let machines = &mut self.device_settings.machines;
        let Some(writing) = machines.writing.as_mut().filter(|one| one.number == number) else {
            return;
        };
        writing.waits.retain(|one| one.as_deref() != at);
        if let Err(refusal) = result {
            let known = machines.others.iter().find(|one| Some(&*one.id) == at);
            let name = match (at, known) {
                (_, Some(one)) => one.name.clone(),
                (None, None) => self.environment.clone(),
                (Some(at), None) => at.to_owned(),
            };
            writing.failed.push((name, refusal));
        }
        if !writing.waits.is_empty() {
            return;
        }
        let Some(writing) = machines.writing.take() else {
            return;
        };
        self.device_settings.writing = false;
        let open = self.device_editor_mut();
        let open = open.filter(|open| Some(open.number) == writing.editor);
        if writing.failed.is_empty() {
            if open.is_some() {
                self.device_settings.editor = None;
            }
            return;
        }
        if let Some(open) = open {
            open.saving = false;
        }
        let done = if writing.remove { "removed" } else { "saved" };
        if let [(_, refusal)] = &writing.failed[..]
            && !writing.several
        {
            let label = &writing.label;
            let title = title_of(refusal, format!("{label} was not {done}"), label);
            self.say_refused(title, why(refusal));
            return;
        }
        let lines: Vec<String> = { writing.failed.iter() }
            .map(|(name, refusal)| format!("{name}: {}", why(refusal)))
            .collect();
        self.say_refused(
            format!("Device host not {done} everywhere"),
            lines.join("\n"),
        );
    }

    /// Turns a switch as it was turned on the page of another server.
    pub(super) fn take_device_switch(&mut self, tool: Tool, on: bool) {
        let (call, subject) = switch_of(tool, on);
        if let Some(lock) = self.device_lock(tool.setting()) {
            self.refuse_shared(format!("{subject} not changed"), lock);
            return;
        }
        self.everywhere.saving += 1;
        self.call(call, move |main, answer| {
            main.everywhere.saving -= 1;
            if let Err(refusal) = answer {
                let failed = if main.device_switch(tool) == on {
                    format!(
                        "{subject} is {}, but an error followed",
                        if on { "on" } else { "off" }
                    )
                } else {
                    format!("{subject} not changed")
                };
                main.refuse_shared(title_of(&refusal, failed, subject), why(&refusal));
            }
        });
    }
}
