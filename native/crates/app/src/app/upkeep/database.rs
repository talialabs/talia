//! The state of "Reclaim freed database space" on the page Maintenance. The offer is for the machine
//! of this screen, and its question goes to it and to no other.

use std::time::Duration;

use serde_json::{Value, json};
use talia_native_client::upkeep::database::{self, DELETES_OLD, Storage};
use talia_native_client::{Call, Follow, News, settings};

use super::DOUBLE_CLICK;
use crate::app::Main;
use crate::app::notices::Notice;
use crate::app::settings::Page;

/// The environments whose offer was put away, kept on this device.
const DISMISSED: &str = "database-storage-notice-dismissed";
/// The server answers once it has checked that it can, and rewrites afterwards.
const ANSWERS_WITHIN: Duration = Duration::from_secs(2 * 60);

#[derive(Default)]
pub struct State {
    following: Option<u64>,
    status: Option<Value>,
    requested: bool,
    /// The question is up, since this time of the clock.
    asking: Option<Option<f64>>,
    /// The one before old tool calls are deleted, the same way.
    asking_old: Option<Option<f64>>,
}

impl Main {
    fn environment(&self) -> &str {
        let id = &self.server_config().value()["environment"]["environmentId"];
        id.as_str().unwrap_or_default()
    }

    /// What is offered, when there is something and it was not put away.
    #[must_use]
    pub fn database_offer(&self) -> Option<Storage> {
        let offer = Storage::worth_it(self.upkeep.database.status.as_ref()?)?;
        let put_away = self.device().value(DISMISSED);
        let here = self.environment();
        let put_away = put_away
            .as_array()
            .is_some_and(|all| all.iter().any(|one| one == here));
        (!put_away).then_some(offer)
    }

    /// How big the database of this machine is, once the server has said so.
    #[must_use]
    pub fn database_size(&self) -> Option<String> {
        database::size(self.upkeep.database.status.as_ref()?)
    }

    /// Whether this machine deletes old tool calls; none where its server cannot.
    #[must_use]
    pub fn deletes_old_tool_calls(&self) -> Option<bool> {
        self.can_clean(DELETES_OLD)
            .then(|| self.upkeep_settings()[DELETES_OLD] == true)
    }

    #[must_use]
    pub fn asking_old_tool_calls(&self) -> bool {
        self.upkeep.database.asking_old.is_some()
    }

    /// The switch was pressed. What it deletes does not come back, so on is asked about first.
    pub fn press_old_tool_calls(&mut self) {
        match self.deletes_old_tool_calls() {
            Some(true) => self.send_upkeep(settings::patch(DELETES_OLD, json!(false))),
            Some(false) => self.upkeep.database.asking_old = Some(None),
            None => {}
        }
    }

    /// The question is on the screen.
    pub fn old_tool_calls_question_shown(&mut self, clock: f64) {
        if let Some(shown) = &mut self.upkeep.database.asking_old {
            shown.get_or_insert(clock);
        }
    }

    pub fn keep_old_tool_calls(&mut self) {
        self.upkeep.database.asking_old = None;
    }

    /// Whether the question has stood for the time of a double click: before that nothing agrees to
    /// it, a key neither.
    #[must_use]
    pub fn old_tool_calls_question_read(&self, clock: f64, double_click: f64) -> bool {
        let shown = self.upkeep.database.asking_old.flatten();
        shown.is_some_and(|shown| clock - shown >= double_click.max(DOUBLE_CLICK))
    }

    /// Yes, pressed at `clock`. Of this machine alone, also on a page about all of them.
    pub fn confirm_old_tool_calls(&mut self, clock: f64, double_click: f64) {
        if !self.old_tool_calls_question_read(clock, double_click) {
            return;
        }
        self.upkeep.database.asking_old = None;
        if self.deletes_old_tool_calls() == Some(false) {
            self.send_upkeep(settings::patch(DELETES_OLD, json!(true)));
        }
    }

    /// Whether the server does it for this session; else there is a command to run.
    #[must_use]
    pub fn may_reclaim(&self, offer: &Storage) -> bool {
        offer.can_reclaim && self.upkeep.may_maintain
    }

    /// Whether a rewrite that was asked for is still going on.
    #[must_use]
    pub fn reclaiming(&self, offer: &Storage) -> bool {
        self.upkeep.database.requested && offer.failure.is_none()
    }

    #[must_use]
    pub fn asking_reclaim(&self) -> bool {
        self.upkeep.database.asking.is_some()
    }

    pub fn ask_reclaim(&mut self) {
        let offer = self.database_offer();
        if offer.is_some_and(|one| self.may_reclaim(&one) && !self.reclaiming(&one)) {
            self.upkeep.database.asking = Some(None);
        }
    }

    /// The question is on the screen.
    pub fn reclaim_question_shown(&mut self, clock: f64) {
        if let Some(shown) = &mut self.upkeep.database.asking {
            shown.get_or_insert(clock);
        }
    }

    pub fn keep_database(&mut self) {
        self.upkeep.database.asking = None;
    }

    /// Puts the offer away for this machine.
    pub fn dismiss_database_offer(&mut self) {
        let here = self.environment().to_owned();
        self.change_preference(DISMISSED, |kept| {
            let mut all = kept.as_array().cloned().unwrap_or_default();
            all.push(json!(here));
            Value::Array(all)
        });
    }

    /// Whether the question has stood for the time of a double click: before that nothing agrees to
    /// it, a key neither.
    #[must_use]
    pub fn reclaim_question_read(&self, clock: f64, double_click: f64) -> bool {
        let shown = self.upkeep.database.asking.flatten();
        shown.is_some_and(|shown| clock - shown >= double_click.max(DOUBLE_CLICK))
    }

    /// "Restart and reclaim" of the web app, pressed at `clock`. This server rewrites while it runs.
    pub fn confirm_reclaim(&mut self, clock: f64, double_click: f64) {
        if !self.reclaim_question_read(clock, double_click) {
            return;
        }
        self.upkeep.database.asking = None;
        let Some(offer) = self.database_offer().filter(|one| self.may_reclaim(one)) else {
            return;
        };
        self.upkeep.database.requested = true;
        let call = Call::change(database::RECLAIM, json!({})).within(ANSWERS_WITHIN);
        self.call(call, move |main, answer| {
            let machine = main.machine_name().to_owned();
            let notice = match answer {
                Ok(_) => {
                    let (amount, minutes) = (offer.amount(), offer.minutes());
                    Notice::success(format!("Reclaiming {amount} on {machine}")).text(format!(
                        "It takes about {minutes} min. Writes there wait until it is done."
                    ))
                }
                Err(refusal) => {
                    main.upkeep.database.requested = false;
                    let title = if super::maybe_done(&refusal) {
                        format!("Space may be being reclaimed on {machine}")
                    } else {
                        format!("Could not reclaim space on {machine}")
                    };
                    Notice::error(title).text(database::refused(&refusal.text))
                }
            };
            main.notify(notice);
        });
    }

    /// The server said how big its database is.
    pub fn set_database_status(&mut self, status: Value) {
        self.upkeep.database.status = Some(status);
        // Nothing to ask about any more.
        if self.database_offer().is_none() {
            self.upkeep.database.asking = None;
        }
    }

    pub fn set_may_maintain(&mut self, may: bool) {
        self.upkeep.may_maintain = may;
    }

    /// Follows the database's size while the page Maintenance is open.
    pub(in crate::app) fn sync_database(&mut self) {
        self.upkeep.database.asking = None;
        self.upkeep.database.asking_old = None;
        let shown = self.own_settings_page() == Some(Page::Maintenance);
        if shown == self.upkeep.database.following.is_some() {
            return;
        }
        if let Some(number) = self.upkeep.database.following.take() {
            self.unfollow(number);
        }
        self.upkeep.database.status = None;
        self.upkeep.database.requested = false;
        if !shown {
            return;
        }
        // A server that does not know the stream ends it, and there is no offer.
        let follow = Follow::always(database::STATUS, json!({}));
        let number = self.follow(follow, |main, news| match news {
            News::Again => main.upkeep.database.requested = false,
            News::Values(mut values) => {
                if let Some(value) = values.pop() {
                    main.set_database_status(value);
                }
            }
            News::Ended(_) => {}
        });
        self.upkeep.database.following = Some(number);
    }
}
