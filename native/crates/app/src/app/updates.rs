//! Updating a server and the agents' programs: the state, and what changes it.
//!
//! An update of the server is followed to its end: the lifecycle stream says when a process is
//! ready again, and only one of the new version (or the launcher's word that it did not work)
//! ends it. Nothing here starts an update by itself: every path begins at a press.

use std::collections::HashSet;
use std::time::Duration;

use rune::{Tx, WakeKey};
use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::limits::driver_name;
use talia_native_client::time::Millis;
use talia_native_client::updates::{
    self as update, Accepted, Method, Offer, Pill, Ran, Ready, Stage, Way,
};
use talia_native_client::usage;
use talia_native_client::{Action, Call, Follow, News, Refusal, attached::Source};

use super::settings::Page;
use super::{App, Main, Notice};

const WAKE: WakeKey = WakeKey::new(71);
/// How long a server may take to come back (the launcher's trial and a roll back).
const RESUME: Millis = 32 * 60 * 1000;
/// While a server restarts, the connection is tried again this often.
const NUDGE: Millis = 1000;
/// How long the pill of a success stays.
const PASSES: Millis = 3000;
/// An installer of an agent's program can take a while.
const INSTALL: Duration = Duration::from_secs(30 * 60);
/// How often a desktop app is asked again to install what it prepared.
const COMMITS: u8 = 3;

/// An update of the server under way, or one that failed.
pub struct Run {
    /// Which press this is: what an earlier one still hears is not this one's.
    number: u64,
    /// "Box server".
    pub label: String,
    pub to: String,
    pub stage: Stage,
    /// Why it did not work.
    pub failed: Option<String>,
    method: Method,
    accepted: Option<Accepted>,
    /// When the process that took the update on said it was ready.
    accepted_at: Option<String>,
    ready: Option<Ready>,
    lifecycle: Option<u64>,
    /// The server has said how far it is, so it took the request.
    progressed: bool,
    deadline: Option<Millis>,
    nudge: Option<Millis>,
    commits: u8,
}

#[derive(Default)]
struct Session {
    maintain: bool,
    providers: bool,
}

#[derive(Default)]
pub struct State {
    /// What this session may do, once read.
    session: Option<Session>,
    reading: bool,
    run: Option<Run>,
    presses: u64,
    /// The question before a desktop app is updated.
    confirming: bool,
    /// The instances whose update was asked for and not answered.
    asking: HashSet<String>,
    /// "Update all": how many are still to answer, and how the others went.
    all: Option<(usize, Vec<Ran>)>,
    /// What finished before this is not told (when this app first looked).
    after: Option<String>,
    dismissed: HashSet<String>,
    /// The success that is shown and when it goes.
    passing: Option<(Vec<String>, Millis)>,
}

impl State {
    #[must_use]
    pub fn run(&self) -> Option<&Run> {
        self.run.as_ref()
    }

    #[must_use]
    pub fn confirming(&self) -> bool {
        self.confirming
    }

    /// The session may update the server.
    #[must_use]
    pub fn may_maintain(&self) -> bool {
        self.session.as_ref().is_some_and(|one| one.maintain)
    }

    /// The session may update the agents' programs.
    #[must_use]
    pub fn may_manage(&self) -> bool {
        self.session.as_ref().is_some_and(|one| one.providers)
    }

    #[must_use]
    pub fn asked(&self, instance: &str) -> bool {
        self.asking.contains(instance)
    }

    #[must_use]
    pub fn updating_all(&self) -> bool {
        self.all.is_some()
    }
}

impl Main {
    /// What the server's version calls for.
    #[must_use]
    pub fn server_offer(&self) -> Option<Offer> {
        update::offer(self.server_config().value(), update::APP_VERSION)
    }

    /// "Box server", as the messages name it.
    #[must_use]
    pub fn server_label(&self) -> String {
        let named = self.server_config().value()["environment"]["label"].as_str();
        let name = match (self.environment.as_str(), named) {
            ("", Some(name)) => name,
            ("", None) => return "Server".to_owned(),
            (name, _) => name,
        };
        format!("{name} server")
    }

    /// How many threads have a run that a restart would stop.
    #[must_use]
    pub fn running_threads(&self) -> usize {
        { self.view.shell.threads.iter() }
            .filter(|row| row.state.is_running())
            .count()
    }

    /// How many threads run on this provider.
    #[must_use]
    pub fn running_on(&self, instance: &str) -> usize {
        { self.view.shell.threads.iter() }
            .filter(|row| row.state.is_running() && row.selection.instance_id == instance)
            .count()
    }

    /// The providers of the configuration.
    #[must_use]
    pub fn providers_said(&self) -> &Value {
        &self.server_config().value()["providers"]
    }

    fn provider_said(&self, instance: &str) -> Option<&Value> {
        { self.providers_said().as_array()? }
            .iter()
            .find(|one| one["instanceId"] == instance)
    }

    /// The pill about the updates of the programs.
    #[must_use]
    pub fn update_pill(&self) -> Option<Pill> {
        let after = self.updates.after.as_deref()?;
        update::pill(self.providers_said(), after, &self.updates.dismissed)
    }

    pub fn dismiss_update_pill(&mut self) {
        if let Some(pill) = self.update_pill() {
            self.updates.dismissed.extend(pill.keys);
        }
    }

    /// The configuration changed. What this session may do is read once something could be
    /// updated, and again after a failure.
    pub(crate) fn sync_updates(&mut self) {
        if self.updates.after.is_none() {
            let providers = self.providers_said().as_array();
            self.updates.after = providers.and_then(|all| {
                { all.iter() }
                    .filter_map(|one| one["checkedAt"].as_str())
                    .max()
                    .map(str::to_owned)
            });
        }
        let providers = self.providers_said().as_array();
        let something = self.server_offer().is_some()
            || providers.is_some_and(|all| all.iter().any(|one| update::offered(one).is_some()));
        if !something || self.updates.session.is_some() || self.updates.reading {
            return;
        }
        self.updates.reading = true;
        self.get_file(
            Source::Own(usage::SESSION.to_owned()),
            |_| None,
            |main, file| {
                main.updates.reading = false;
                let session: Option<Value> = file
                    .ok()
                    .and_then(|file| serde_json::from_slice(&file.bytes).ok());
                main.updates.session = session.map(|one| Session {
                    maintain: update::may_maintain(&one),
                    providers: usage::may_answer(&one),
                });
            },
        );
    }

    // ---- The server ----

    /// The press of "Update". A desktop app is asked about first.
    pub fn update_server(&mut self) {
        let Some(offer) = self.server_offer() else {
            return;
        };
        let Way::Run { method, .. } = offer.way else {
            return;
        };
        if offer.denial.is_some() || !self.updates.may_maintain() || self.server_updating() {
            return;
        }
        if method == Method::Desktop {
            self.updates.confirming = true;
        } else {
            self.start_server_update();
        }
    }

    pub fn answer_update_question(&mut self, yes: bool) {
        if std::mem::take(&mut self.updates.confirming) && yes {
            self.start_server_update();
        }
    }

    fn server_updating(&self) -> bool {
        self.updates.run().is_some_and(|run| run.failed.is_none())
    }

    fn start_server_update(&mut self) {
        let Some(offer) = self.server_offer() else {
            return;
        };
        let Way::Run { method, progress } = offer.way else {
            return;
        };
        if offer.denial.is_some() || !self.updates.may_maintain() || self.server_updating() {
            return;
        }
        self.forget_update();
        self.updates.presses += 1;
        let number = self.updates.presses;
        // Before the request, so that the process that takes it on is known.
        let lifecycle = Follow::always(update::LIFECYCLE, json!({}));
        let lifecycle = self.follow(lifecycle, move |main, news| {
            if let News::Values(events) = news {
                for ready in events.iter().filter_map(Ready::read) {
                    main.server_ready(number, ready);
                }
            }
        });
        self.updates.run = Some(Run {
            number,
            label: self.server_label(),
            to: offer.to.clone(),
            stage: Stage::Downloading,
            failed: None,
            method,
            accepted: None,
            accepted_at: None,
            ready: None,
            lifecycle: Some(lifecycle),
            progressed: false,
            deadline: None,
            nudge: None,
            commits: 0,
        });
        let payload = update::server_payload(&offer.to);
        if progress {
            let follow = Follow::once(update::UPDATE_SERVER_PROGRESS, payload);
            self.follow(follow, move |main, news| main.server_progress(number, news));
        } else {
            let call = Call::change(update::UPDATE_SERVER, payload)
                .within(Duration::from_millis(RESUME.unsigned_abs()));
            self.call(call, move |main, answer| match answer {
                Ok(result) => main.server_accepted(number, &result),
                Err(refusal) => main.server_refused(number, &refusal, true),
            });
        }
    }

    fn run_of(&mut self, number: u64) -> Option<&mut Run> {
        { self.updates.run.as_mut() }.filter(|run| run.number == number && run.failed.is_none())
    }

    fn server_progress(&mut self, number: u64, news: News) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        match news {
            News::Values(events) => {
                for event in events {
                    if event["type"] == "complete" {
                        self.server_accepted(number, &event["result"]);
                    } else if let Some(run) = self.run_of(number) {
                        run.progressed = true;
                        if event["stage"] == "installing" {
                            run.stage = Stage::Installing;
                        } else {
                            run.stage = Stage::Downloading;
                        }
                    }
                }
            }
            // After the last event nothing that the stream says matters.
            News::Ended(_) if run.accepted.is_some() => {}
            News::Ended(Some(refusal)) => {
                let progressed = run.progressed;
                self.server_refused(number, &refusal, progressed);
            }
            News::Ended(None) => {
                let why = format!(
                    "The t3@{} update ended before the server accepted the restart.",
                    run.to
                );
                self.server_failed(number, why);
            }
            News::Again => {}
        }
    }

    /// `handed`: a broken connection may mean that the server restarts already.
    fn server_refused(&mut self, number: u64, refusal: &Refusal, handed: bool) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        if handed && update::lost(refusal) && run.method != Method::Desktop {
            let method = match run.method {
                Method::BootService => "boot-service",
                Method::Respawn | Method::Desktop => "respawn",
            };
            let result = json!({"targetVersion": run.to, "method": method});
            self.server_accepted(number, &result);
        } else {
            self.server_failed(number, update::words(refusal));
        }
    }

    fn server_accepted(&mut self, number: u64, result: &Value) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        let Some(accepted) = Accepted::read(result) else {
            let why = "The server's answer to the update could not be read.".to_owned();
            self.server_failed(number, why);
            return;
        };
        run.stage = Stage::Resuming;
        run.to.clone_from(&accepted.target);
        run.accepted = Some(accepted.clone());
        if let Some(token) = accepted.token {
            // What the process that prepared it said before is not its answer to the commit.
            run.ready = None;
            self.commit_desktop(number, &token);
        }
        self.check_resumed(number);
    }

    fn commit_desktop(&mut self, number: u64, token: &str) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        run.commits += 1;
        let call = Call::change(update::COMMIT_DESKTOP, update::commit_payload(token));
        self.call(call, move |main, answer| {
            if let Err(refusal) = answer
                && !update::lost(&refusal)
            {
                main.server_failed(number, update::words(&refusal));
            }
        });
    }

    fn server_ready(&mut self, number: u64, ready: Ready) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        if run.accepted.is_none() && run.accepted_at.is_none() {
            run.accepted_at = Some(ready.at.clone());
        }
        run.ready = Some(ready);
        self.check_resumed(number);
    }

    fn check_resumed(&mut self, number: u64) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        let (Some(accepted), Some(ready)) = (&run.accepted, &run.ready) else {
            return;
        };
        if !ready.ends(accepted, run.accepted_at.as_deref()) {
            return;
        }
        if accepted.token.is_some() && ready.version != accepted.target {
            let token = accepted.token.clone().unwrap_or_default();
            let commits = run.commits;
            run.ready = None;
            if commits < COMMITS {
                self.commit_desktop(number, &token);
            } else {
                let why = "The desktop app resumed without installing the prepared update.";
                self.server_failed(number, why.to_owned());
            }
            return;
        }
        match ready.check(accepted) {
            Err(why) => self.server_failed(number, why),
            Ok(()) => {
                let words = if accepted.desktop {
                    format!("Desktop app relaunched on {}.", accepted.target)
                } else {
                    format!("Reconnected on t3@{}.", accepted.target)
                };
                let title = format!("{} updated", run.label);
                self.forget_update();
                self.notify(Notice::success(title).text(words));
            }
        }
    }

    fn server_failed(&mut self, number: u64, why: String) {
        let Some(run) = self.run_of(number) else {
            return;
        };
        run.failed = Some(why.clone());
        run.deadline = None;
        run.nudge = None;
        let title = format!("{} update failed", run.label);
        if let Some(lifecycle) = run.lifecycle.take() {
            self.unfollow(lifecycle);
        }
        self.notify(Notice::error(title).text(why));
    }

    /// Puts a finished or failed update away.
    pub fn forget_update(&mut self) {
        if let Some(lifecycle) = self.updates.run.take().and_then(|run| run.lifecycle) {
            self.unfollow(lifecycle);
        }
    }

    // ---- The agents' programs ----

    /// The press of a card's button: "Update now", "Install v1", "Reinstall".
    pub fn update_provider(&mut self, instance: &str) {
        if !self.updates.may_manage() || self.updates.asked(instance) {
            return;
        }
        let Some(provider) = self.provider_said(instance) else {
            return;
        };
        if update::active(provider) {
            return;
        }
        let target = match update::offered(provider) {
            Some(update::Offered::Install(version)) => Some(version),
            Some(update::Offered::Update { .. }) => None,
            None => return,
        };
        let driver = provider["driver"].as_str().unwrap_or_default().to_owned();
        self.ask_update(
            instance,
            &driver.clone(),
            target.as_deref(),
            move |main, answer| {
                if let Err(refusal) = answer {
                    let title = format!("Could not update {}", driver_name(&driver));
                    main.notify(Notice::error(title).text(update::words(&refusal)));
                }
            },
        );
    }

    fn ask_update(
        &mut self,
        instance: &str,
        driver: &str,
        target: Option<&str>,
        then: impl FnOnce(&mut Self, Result<Value, Refusal>) + 'static,
    ) {
        self.updates.asking.insert(instance.to_owned());
        let payload = update::provider_payload(driver, instance, target);
        let call = Call::change(update::UPDATE_PROVIDER, payload).within(INSTALL);
        let instance = instance.to_owned();
        self.call(call, move |main, answer| {
            main.updates.asking.remove(&instance);
            then(main, answer);
        });
    }

    /// The press of "Update all": every program that one press can update.
    pub fn update_all_providers(&mut self) {
        if !self.updates.may_manage() || self.updates.updating_all() {
            return;
        }
        let candidates: Vec<(String, String)> = { update::one_click(self.providers_said()) }
            .into_iter()
            .filter_map(|one| {
                let instance = one["instanceId"].as_str()?.to_owned();
                Some((instance, one["driver"].as_str()?.to_owned()))
            })
            .filter(|(instance, _)| !self.updates.asked(instance))
            .collect();
        if candidates.is_empty() {
            return;
        }
        self.updates.all = Some((candidates.len(), Vec::new()));
        for (instance, driver) in candidates {
            let (of, asked) = (driver.clone(), instance.clone());
            self.ask_update(&instance, &driver, None, move |main, answer| {
                let run = update::ran(&of, &asked, &main.environment, &answer);
                let Some((left, runs)) = &mut main.updates.all else {
                    return;
                };
                runs.push(run);
                *left -= 1;
                if *left > 0 {
                    return;
                }
                let runs = main.updates.all.take().map(|(_, runs)| runs);
                if let Some((good, title, words)) = runs.and_then(|runs| update::run_summary(&runs))
                {
                    let notice = if good {
                        Notice::success(title)
                    } else {
                        Notice::error(title)
                    };
                    main.notify(notice.text(words));
                }
            });
        }
    }

    /// The sidebar's line about programs that are behind leads to their card.
    pub fn show_outdated(&mut self, instance: &str) {
        self.open_settings(Page::Providers);
        self.show_provider(instance);
    }

    // ---- Time ----

    /// True when something that is drawn changed, and when to look again.
    fn tick_updates(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let mut changed = false;
        let mut due: Option<Millis> = None;
        let mut at = |when: Millis| due = Some(due.map_or(when, |one| one.min(when)));
        let lost = matches!(
            self.view.connection,
            Connection::Waiting { .. } | Connection::Blocked { .. }
        );
        let mut retry = false;
        let mut late = None;
        if let Some(run) = &mut self.updates.run
            && run.failed.is_none()
            && run.stage == Stage::Resuming
        {
            let deadline = *run.deadline.get_or_insert(now + RESUME);
            if now >= deadline {
                late = Some((run.number, run.to.clone()));
            } else {
                at(deadline);
                if !lost {
                    run.nudge = None;
                } else if run.nudge.is_some_and(|due| due <= now) {
                    run.nudge = None;
                    retry = true;
                } else {
                    at(*run.nudge.get_or_insert(now + NUDGE));
                }
            }
        }
        if retry {
            self.act(Action::RetryNow);
        }
        if let Some((number, to)) = late {
            let why = format!(
                "Could not confirm that the server resumed on t3@{to}. Reconnect to check the \
                 update outcome."
            );
            self.server_failed(number, why);
            changed = true;
        }
        match self.update_pill().filter(|pill| pill.passes) {
            Some(pill) => match &self.updates.passing {
                Some((keys, until)) if *keys == pill.keys => {
                    if *until <= now {
                        self.updates.passing = None;
                        self.updates.dismissed.extend(pill.keys);
                        changed = true;
                    } else {
                        at(*until);
                    }
                }
                _ => {
                    self.updates.passing = Some((pill.keys, now + PASSES));
                    at(now + PASSES);
                }
            },
            None => self.updates.passing = None,
        }
        (changed, due)
    }
}

pub(super) fn tick(app: &mut App, now: Millis, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    let (changed, due) = main.tick_updates(now);
    if let Some(due) = due {
        tx.wake_at_unix_key(WAKE, due);
    }
    changed
}
