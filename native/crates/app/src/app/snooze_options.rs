//! The snooze choices on the Threads page: the rows as they are edited, and what changes them
//! (`SnoozePresetsRow`). A row keeps its place while it is edited; they are sorted like the menu
//! when the focus leaves the list.

use rune::TextEdit;
use talia_native_client::everywhere::Change;
use talia_native_client::settings;
use talia_native_client::snooze_options::{self as options, Choice, Day, LONGEST, MOST, Unit};
use talia_native_client::time::Millis;

use super::Main;

#[derive(Default)]
pub struct State {
    /// In the order they are kept in.
    rows: Vec<Row>,
    /// The keys in the order they are shown in, once a row was touched; none: as the menu sorts.
    shown: Option<Vec<u64>>,
    keys: u64,
    /// The list that was sent last and is not answered yet.
    sent: Option<Vec<Choice>>,
    sends: u64,
}

/// One row of the list.
pub struct Row {
    /// Its name among the rows, which stays with it.
    pub key: u64,
    choice: Choice,
    pub amount: TextEdit,
    pub time: TextEdit,
    unit: Unit,
    /// What it had of the other kind, for when it changes back.
    minutes: i64,
    clock: String,
    /// Typed and not yet taken.
    typed: bool,
}

impl Row {
    fn new(key: u64, choice: Choice) -> Self {
        let mut row = Self {
            key,
            unit: match &choice {
                Choice::After(minutes) => Unit::of(*minutes),
                Choice::At(..) => Unit::Hours,
            },
            minutes: 60,
            clock: "09:00".to_owned(),
            amount: TextEdit::new(""),
            time: TextEdit::new(""),
            choice: choice.clone(),
            typed: false,
        };
        row.set(choice);
        row
    }

    #[must_use]
    pub fn choice(&self) -> &Choice {
        &self.choice
    }

    /// The unit the length is shown in: the chosen one, while the length divides by it.
    #[must_use]
    pub fn unit(&self) -> Unit {
        match self.choice {
            Choice::After(minutes) if minutes % self.unit.minutes() != 0 => Unit::of(minutes),
            _ => self.unit,
        }
    }

    /// The length in its unit; nothing for a set time.
    #[must_use]
    pub fn amount_now(&self) -> i64 {
        match self.choice {
            Choice::After(minutes) => minutes / self.unit().minutes(),
            Choice::At(..) => 0,
        }
    }

    /// Takes a choice, and has the fields say it.
    fn set(&mut self, choice: Choice) {
        match &choice {
            Choice::After(minutes) => self.minutes = *minutes,
            Choice::At(_, time) => self.clock.clone_from(time),
        }
        self.choice = choice;
        self.typed = false;
        self.say();
    }

    fn say(&mut self) {
        let amount = self.amount_now().to_string();
        if self.amount.text != amount {
            self.amount.replace_text(amount);
        }
        if let Choice::At(_, time) = &self.choice
            && self.time.text != *time
        {
            self.time.replace_text(time.clone());
        }
    }
}

impl State {
    /// The rows go when the settings close; what was sent still counts.
    pub(super) fn leave(&mut self) {
        self.rows.clear();
        self.shown = None;
    }

    /// The page is opened anew: its rows are sorted again.
    pub(super) fn settle(&mut self) {
        self.shown = None;
    }

    fn row(&mut self, key: u64) -> Option<&mut Row> {
        self.rows.iter_mut().find(|row| row.key == key)
    }

    fn fresh(&mut self, choice: Choice) -> Row {
        self.keys += 1;
        Row::new(self.keys, choice)
    }
}

impl Main {
    /// The rows in the order they are shown in at `now`.
    #[must_use]
    pub fn snooze_rows(&self, now: Millis) -> Vec<&Row> {
        let state = &self.snooze_options;
        match &state.shown {
            Some(keys) => keys
                .iter()
                .filter_map(|key| state.rows.iter().find(|row| row.key == *key))
                .collect(),
            None => {
                let list: Vec<Choice> = state.rows.iter().map(|row| row.choice.clone()).collect();
                let order = options::order(&list, now);
                order.into_iter().map(|at| &state.rows[at]).collect()
            }
        }
    }

    /// The list as its rows are shown.
    #[must_use]
    pub fn snooze_listed(&self, now: Millis) -> Vec<Choice> {
        let rows = self.snooze_rows(now).into_iter();
        rows.map(|row| row.choice.clone()).collect()
    }

    /// Keeps the rows where they are shown now, before one of them is changed.
    pub fn hold_snooze_rows(&mut self, now: Millis) {
        if self.snooze_options.shown.is_none() {
            let keys = self.snooze_rows(now).iter().map(|row| row.key).collect();
            self.snooze_options.shown = Some(keys);
        }
    }

    /// The focus left the list: its rows go where the menu has them.
    pub fn settle_snooze_rows(&mut self) {
        self.snooze_options.settle();
    }

    fn snooze_held(&self) -> Vec<Choice> {
        let sent = self.snooze_options.sent.clone();
        sent.unwrap_or_else(|| options::read(self.server_config().settings()))
    }

    /// Gives the rows what holds now. A list that offers the same keeps the rows as they are.
    pub(super) fn sync_snooze_options(&mut self) {
        if !self.server_config().loaded() {
            return;
        }
        let held = self.snooze_held();
        let state = &mut self.snooze_options;
        let rows: Vec<Choice> = state.rows.iter().map(|row| row.choice.clone()).collect();
        if held == rows || (!rows.is_empty() && options::same(&held, &rows)) {
            return;
        }
        // Changed elsewhere, or refused: a row that is still there stays itself.
        let mut old = std::mem::take(&mut state.rows);
        for choice in held {
            let found = old.iter().position(|row| row.choice == choice);
            let row = match found {
                Some(at) => old.remove(at),
                None => state.fresh(choice),
            };
            state.rows.push(row);
        }
        state.shown = None;
    }

    /// Sends the list, when it is not what the server has or was sent.
    fn save_snooze_options(&mut self, now: Millis) {
        let list = self.snooze_listed(now);
        if list == self.snooze_held() {
            return;
        }
        self.snooze_options.sends += 1;
        let number = self.snooze_options.sends;
        let payload = settings::patch(options::KEY, options::written(&list));
        self.snooze_options.sent = Some(list);
        self.share_for_all(Change::Patch(payload.clone()));
        self.change_settings_then(payload, move |main| {
            if main.snooze_options.sends == number {
                main.snooze_options.sent = None;
            }
        });
    }

    fn change_snooze_row(&mut self, key: u64, now: Millis, change: impl FnOnce(&Row) -> Choice) {
        self.hold_snooze_rows(now);
        let Some(row) = self.snooze_options.row(key) else {
            return;
        };
        let next = change(row);
        row.set(next);
        self.save_snooze_options(now);
    }

    /// The row wakes after a length (none) or at a time of a day.
    pub fn set_snooze_when(&mut self, key: u64, day: Option<Day>, now: Millis) {
        self.change_snooze_row(key, now, |row| match day {
            None => Choice::After(row.minutes),
            Some(day) => Choice::At(day, row.clock.clone()),
        });
    }

    /// The same count of another unit.
    pub fn set_snooze_unit(&mut self, key: u64, unit: Unit, now: Millis) {
        let amount = self.snooze_options.row(key).map(|row| row.amount_now());
        if let Some(row) = self.snooze_options.row(key) {
            row.unit = unit;
        }
        self.change_snooze_row(key, now, |row| match (&row.choice, amount) {
            (Choice::After(_), Some(amount)) => {
                Choice::After(amount.saturating_mul(unit.minutes()).min(LONGEST))
            }
            (other, _) => other.clone(),
        });
        // The same length may be a count of the new unit already.
        if let Some(row) = self.snooze_options.row(key) {
            row.say();
        }
    }

    /// One more or one less of the unit.
    pub fn step_snooze(&mut self, key: u64, by: i64, now: Millis) {
        self.change_snooze_row(key, now, |row| match row.choice {
            Choice::After(_) => {
                let unit = row.unit();
                let amount = (row.amount_now() + by).clamp(1, unit.most());
                Choice::After(amount * unit.minutes())
            }
            Choice::At(..) => row.choice.clone(),
        });
    }

    pub(crate) fn snooze_amount_field(&mut self, key: u64) -> Option<&mut TextEdit> {
        self.snooze_options.row(key).map(|row| &mut row.amount)
    }

    pub(crate) fn snooze_time_field(&mut self, key: u64) -> Option<&mut TextEdit> {
        self.snooze_options.row(key).map(|row| &mut row.time)
    }

    pub fn snooze_typed(&mut self, key: u64) {
        if let Some(row) = self.snooze_options.row(key) {
            row.typed = true;
        }
    }

    /// Takes what was typed in a row; what cannot be a value goes back.
    pub fn commit_snooze_row(&mut self, key: u64, now: Millis) {
        let Some(row) = self.snooze_options.row(key).filter(|row| row.typed) else {
            return;
        };
        let next = match &row.choice {
            Choice::After(_) => {
                let typed = row.amount.text.trim().replace(',', ".");
                let unit = row.unit();
                typed
                    .parse::<f64>()
                    .ok()
                    .filter(|typed| typed.is_finite())
                    .map(|typed| {
                        #[expect(clippy::cast_possible_truncation, reason = "cut to the range")]
                        #[expect(clippy::cast_precision_loss, reason = "a count of days at most")]
                        let amount = typed.round().clamp(1.0, unit.most() as f64) as i64;
                        Choice::After(amount * unit.minutes())
                    })
            }
            Choice::At(day, _) => options::clock(&row.time.text).map(|time| Choice::At(*day, time)),
        };
        let next = next.unwrap_or_else(|| row.choice.clone());
        self.change_snooze_row(key, now, |_| next);
    }

    /// Takes what is typed in any row: the page goes.
    pub(super) fn commit_snooze_rows(&mut self) {
        let typed = |row: &&Row| row.typed;
        let keys: Vec<u64> = self
            .snooze_options
            .rows
            .iter()
            .filter(typed)
            .map(|row| row.key)
            .collect();
        for key in keys {
            // Held already, by the press into the field; the time only places new rows.
            self.commit_snooze_row(key, 0);
        }
    }

    /// Drops what was typed. False when nothing was.
    pub fn revert_snooze_row(&mut self, key: u64) -> bool {
        let Some(row) = self.snooze_options.row(key) else {
            return false;
        };
        let typed = std::mem::take(&mut row.typed);
        row.say();
        typed
    }

    pub fn remove_snooze_option(&mut self, key: u64, now: Millis) {
        self.hold_snooze_rows(now);
        self.snooze_options.rows.retain(|row| row.key != key);
        if let Some(shown) = &mut self.snooze_options.shown {
            shown.retain(|one| *one != key);
        }
        self.save_snooze_options(now);
    }

    /// Another row, at the end.
    pub fn add_snooze_option(&mut self, now: Millis) {
        if self.snooze_options.rows.len() >= MOST {
            return;
        }
        self.hold_snooze_rows(now);
        let next = options::next(&self.snooze_listed(now));
        let row = self.snooze_options.fresh(next);
        if let Some(shown) = &mut self.snooze_options.shown {
            shown.push(row.key);
        }
        self.snooze_options.rows.push(row);
        self.save_snooze_options(now);
    }

    pub fn reset_snooze_options(&mut self, now: Millis) {
        let state = &mut self.snooze_options;
        state.rows.clear();
        for choice in options::defaults() {
            let row = state.fresh(choice);
            state.rows.push(row);
        }
        state.shown = None;
        self.save_snooze_options(now);
    }
}
