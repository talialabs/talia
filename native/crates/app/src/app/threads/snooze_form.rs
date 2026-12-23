//! "Custom snooze": a length, or a day and a time, of the user's own (`CustomSnoozeDialog`).

use rune::TextEdit;
use talia_native_client::threads::snooze::{self, Preset};
use talia_native_client::time::Millis;

use crate::app::Main;

pub struct Form {
    thread: String,
    /// Others that are snoozed with it.
    also: Vec<String>,
    /// "Date and time", else "Snooze for".
    pub on_date: bool,
    days: TextEdit,
    hours: TextEdit,
    minutes: TextEdit,
    date: TextEdit,
    time: TextEdit,
    pub error: Option<&'static str>,
    /// It was opened for the selected threads, not for this one.
    several: bool,
}

/// One of the fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Days,
    Hours,
    Minutes,
    Date,
    Time,
}

impl Form {
    #[must_use]
    pub fn field(&self, field: Field) -> &TextEdit {
        match field {
            Field::Days => &self.days,
            Field::Hours => &self.hours,
            Field::Minutes => &self.minutes,
            Field::Date => &self.date,
            Field::Time => &self.time,
        }
    }

    /// The length the fields say, if it is one.
    #[must_use]
    pub fn length(&self) -> Option<Millis> {
        snooze::typed_length(&self.days.text, &self.hours.text, &self.minutes.text)
    }
}

impl Main {
    /// The same form for several threads of this server.
    pub(in crate::app) fn open_snooze_form_for(&mut self, mut ids: Vec<String>, now: Millis) {
        if ids.is_empty() {
            return;
        }
        let first = ids.remove(0);
        self.open_snooze_form(&first, now);
        if let Some(form) = &mut self.threads.snooze_form {
            form.also = ids;
        }
    }

    pub fn open_snooze_form(&mut self, thread: &str, now: Millis) {
        self.close_row_menu();
        let (date, time) = snooze::typed_start(now);
        self.threads.snooze_form = Some(Form {
            thread: thread.to_owned(),
            also: Vec::new(),
            on_date: false,
            days: TextEdit::new("0"),
            hours: TextEdit::new("2"),
            minutes: TextEdit::new("0"),
            date: TextEdit::new(date),
            time: TextEdit::new(time),
            error: None,
            several: false,
        });
    }

    pub(in crate::app) fn snooze_form_for_several(&mut self) {
        if let Some(form) = &mut self.threads.snooze_form {
            form.several = true;
        }
    }

    #[must_use]
    pub fn snooze_form(&self) -> Option<&Form> {
        self.threads.snooze_form.as_ref()
    }

    /// A field as it is being written in; what was wrong with the last try is forgotten.
    pub fn snooze_field(&mut self, field: Field) -> Option<&mut TextEdit> {
        let form = self.threads.snooze_form.as_mut()?;
        Some(match field {
            Field::Days => &mut form.days,
            Field::Hours => &mut form.hours,
            Field::Minutes => &mut form.minutes,
            Field::Date => &mut form.date,
            Field::Time => &mut form.time,
        })
    }

    pub fn snooze_form_typed(&mut self) {
        if let Some(form) = &mut self.threads.snooze_form {
            form.error = None;
        }
    }

    pub fn show_snooze_by_date(&mut self, on_date: bool) {
        if let Some(form) = &mut self.threads.snooze_form {
            form.on_date = on_date;
            form.error = None;
        }
    }

    pub fn close_snooze_form(&mut self) {
        self.threads.snooze_form = None;
    }

    /// "Snooze": true once the dialog has closed.
    pub fn submit_snooze_form(&mut self, now: Millis) -> bool {
        let Some(form) = &mut self.threads.snooze_form else {
            return false;
        };
        let until = if form.on_date {
            snooze::typed_moment(&form.date.text, &form.time.text, now)
        } else {
            form.length().map(|length| now.saturating_add(length))
        };
        let Some(until) = until else {
            form.error = Some(if form.on_date {
                "Choose a valid date and time in the future."
            } else {
                "Enter a positive duration."
            });
            return false;
        };
        let mut threads = vec![form.thread.clone()];
        threads.append(&mut form.also);
        let several = form.several;
        self.threads.snooze_form = None;
        let preset = Preset::at(until);
        if several {
            // Their servers' screens are reached from the app: `tidy::snooze_asked`.
            self.snooze_several_at(preset);
        } else {
            self.on_leaving(&threads, |main, id| main.snooze(id, &preset, now));
        }
        true
    }
}
