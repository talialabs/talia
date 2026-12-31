//! "Custom snooze": a length, or a day and a time, of the user's own (`CustomSnoozeDialog`).

use rune::TextEdit;
use rune_kit::{DatePickerState, DateValue, TimeFieldState, TimeValue};
use talia_native_client::threads::snooze::{self, Preset};
use talia_native_client::time::Millis;

use crate::app::{App, Main, Screen};

/// The days, hours and minutes it opens with.
const LENGTH: [&str; 3] = ["0", "2", "0"];

pub struct Form {
    thread: String,
    /// "Date and time", else "Snooze for".
    pub on_date: bool,
    days: TextEdit,
    hours: TextEdit,
    minutes: TextEdit,
    pub date: DateValue,
    /// The calendar of "Date", while it is open.
    pub calendar: Option<DatePickerState>,
    pub time: TimeFieldState,
    pub error: Option<&'static str>,
    /// The day and the time it opened with.
    opened: (DateValue, TimeValue),
    /// It was opened for the selected threads, not for this one.
    several: bool,
}

/// One of the fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Days,
    Hours,
    Minutes,
}

impl Form {
    #[must_use]
    pub fn field(&self, field: Field) -> &TextEdit {
        match field {
            Field::Days => &self.days,
            Field::Hours => &self.hours,
            Field::Minutes => &self.minutes,
        }
    }

    /// Whether it says what it said when it opened: nothing of the user's own is in it.
    #[must_use]
    pub fn is_untouched(&self) -> bool {
        let length = [&self.days, &self.hours, &self.minutes].map(|field| field.text.as_str());
        let (date, time) = self.opened;
        // A half typed time has no value, or not this one in its parts.
        let same = self.time.value() == Some(time)
            && self.time.hour() == Some(time.hour())
            && self.time.minute() == Some(time.minute());
        length == LENGTH && self.date == date && same
    }

    /// The length the fields say, if it is one.
    #[must_use]
    pub fn length(&self) -> Option<Millis> {
        snooze::typed_length(&self.days.text, &self.hours.text, &self.minutes.text)
    }
}

impl Main {
    pub fn open_snooze_form(&mut self, thread: &str, now: Millis) {
        self.close_row_menu();
        let start = snooze::typed_start(now);
        let start = start.and_then(|((year, month, day), (hour, minute))| {
            DateValue::new(year, month, day).zip(TimeValue::hm(hour, minute))
        });
        let Some((date, time)) = start else {
            return;
        };
        self.threads.snooze_form = Some(Form {
            thread: thread.to_owned(),
            on_date: false,
            days: TextEdit::new(LENGTH[0]),
            hours: TextEdit::new(LENGTH[1]),
            minutes: TextEdit::new(LENGTH[2]),
            date,
            calendar: None,
            time: TimeFieldState::new(Some(time)),
            error: None,
            opened: (date, time),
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
        })
    }

    /// One more or one less of a length's field, if there is one.
    pub fn step_snooze_field(&mut self, field: Field, by: i32) {
        let Some(text) = self.snooze_field(field) else {
            return;
        };
        let Some(next) = snooze::stepped(&text.text, by) else {
            return;
        };
        // In place: a new one would not have the keyboard.
        text.replace_text(next);
        self.snooze_form_typed();
    }

    /// "Date" was pressed: the calendar opens on the day it says, or closes.
    pub fn toggle_snooze_calendar(&mut self) {
        if let Some(form) = &mut self.threads.snooze_form {
            form.calendar = match form.calendar {
                Some(_) => None,
                None => Some(DatePickerState::new(Some(form.date))),
            };
        }
    }

    pub fn close_snooze_calendar(&mut self) {
        if let Some(form) = &mut self.threads.snooze_form {
            form.calendar = None;
        }
    }

    pub fn pick_snooze_day(&mut self, day: DateValue) {
        if let Some(form) = &mut self.threads.snooze_form {
            form.date = day;
            form.calendar = None;
            form.error = None;
        }
    }

    pub(crate) fn snooze_calendar(&mut self) -> Option<&mut DatePickerState> {
        self.threads.snooze_form.as_mut()?.calendar.as_mut()
    }

    pub(crate) fn snooze_time(&mut self) -> Option<&mut TimeFieldState> {
        Some(&mut self.threads.snooze_form.as_mut()?.time)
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
            form.time.value().and_then(|time| {
                let (date, hour) = (form.date, time.hour());
                let day = format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day());
                let time = format!("{hour:02}:{:02}", time.minute());
                snooze::typed_moment(&day, &time, now)
            })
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
        let thread = form.thread.clone();
        let several = form.several;
        self.threads.snooze_form = None;
        let preset = Preset::at(until);
        if several {
            // Their servers' screens are reached from the app: `tidy::snooze_asked`.
            self.snooze_several_at(preset);
        } else {
            self.on_leaving(&[thread], |main, id| main.snooze(id, &preset, now));
        }
        true
    }
}

impl App {
    /// The calendar of a server's "Custom snooze", to write in it.
    pub(crate) fn snooze_calendar_on(&mut self, server: &str) -> &mut DatePickerState {
        let front = self.machines.current.as_deref().unwrap_or_default() == server;
        let main = if front {
            match &mut self.screen {
                Screen::Main(main) => Some(&mut **main),
                Screen::Pairing(_) => None,
            }
        } else {
            self.machines.parked_main(server)
        };
        main.and_then(Main::snooze_calendar)
            .unwrap_or(&mut self.spare.0)
    }

    /// And its time field.
    pub(crate) fn snooze_time_on(&mut self, server: &str) -> &mut TimeFieldState {
        let front = self.machines.current.as_deref().unwrap_or_default() == server;
        let main = if front {
            match &mut self.screen {
                Screen::Main(main) => Some(&mut **main),
                Screen::Pairing(_) => None,
            }
        } else {
            self.machines.parked_main(server)
        };
        main.and_then(Main::snooze_time)
            .unwrap_or(&mut self.spare.1)
    }
}
