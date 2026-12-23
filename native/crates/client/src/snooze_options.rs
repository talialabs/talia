//! The choices of the snooze menu as the settings edit them (`SnoozePresetsSettings.tsx` and its
//! `.logic.ts`): the setting's list, what each row makes of it now, and the order of the rows.

use jiff::tz::TimeZone;
use serde_json::{Value, json};

use crate::threads::snooze;
use crate::time::Millis;

/// The server's setting.
pub const KEY: &str = "snoozePresets";
/// No more choices than this.
pub const MOST: usize = 8;
/// The longest length, in minutes: thirty days.
pub const LONGEST: i64 = 30 * 24 * 60;

/// The day of a set time; a weekday is its next one after today.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Day {
    Today,
    Tomorrow,
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl Day {
    pub const ALL: [Self; 9] = [
        Self::Today,
        Self::Tomorrow,
        Self::Monday,
        Self::Tuesday,
        Self::Wednesday,
        Self::Thursday,
        Self::Friday,
        Self::Saturday,
        Self::Sunday,
    ];

    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Tomorrow => "tomorrow",
            Self::Monday => "monday",
            Self::Tuesday => "tuesday",
            Self::Wednesday => "wednesday",
            Self::Thursday => "thursday",
            Self::Friday => "friday",
            Self::Saturday => "saturday",
            Self::Sunday => "sunday",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Tomorrow => "Tomorrow",
            Self::Monday => "Monday",
            Self::Tuesday => "Tuesday",
            Self::Wednesday => "Wednesday",
            Self::Thursday => "Thursday",
            Self::Friday => "Friday",
            Self::Saturday => "Saturday",
            Self::Sunday => "Sunday",
        }
    }
}

/// One choice of the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// This many minutes from now.
    After(i64),
    /// At this time (`09:00`) of the day.
    At(Day, String),
}

impl Choice {
    fn read(value: &Value) -> Option<Self> {
        match value["kind"].as_str()? {
            "after" => {
                let minutes = value["minutes"].as_i64()?;
                (1..=LONGEST)
                    .contains(&minutes)
                    .then_some(Self::After(minutes))
            }
            "at" => {
                let day = value["day"].as_str()?;
                let day = Day::ALL.into_iter().find(|one| one.word() == day)?;
                let time = clock(value["time"].as_str()?)?;
                Some(Self::At(day, time))
            }
            _ => None,
        }
    }

    #[must_use]
    pub fn value(&self) -> Value {
        match self {
            Self::After(minutes) => json!({ "kind": "after", "minutes": minutes }),
            Self::At(day, time) => json!({ "kind": "at", "day": day.word(), "time": time }),
        }
    }

    fn id(&self) -> String {
        match self {
            Self::After(minutes) => format!("after:{minutes}"),
            Self::At(day, time) => format!("at:{}:{time}", day.word()),
        }
    }
}

/// A time of day as it was typed, as the setting writes it; none for what is no time.
#[must_use]
pub fn clock(typed: &str) -> Option<String> {
    let (hour, minute) = typed.trim().split_once(':')?;
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if !(1..=2).contains(&hour.len()) || minute.len() != 2 || !digits(hour) || !digits(minute) {
        return None;
    }
    let (hour, minute): (u8, u8) = (hour.parse().ok()?, minute.parse().ok()?);
    (hour < 24 && minute < 60).then(|| format!("{hour:02}:{minute:02}"))
}

/// The list the server has (`DEFAULT_SNOOZE_PRESETS` where it says nothing).
#[must_use]
pub fn read(settings: &Value) -> Vec<Choice> {
    match settings[KEY].as_array() {
        Some(list) => list.iter().filter_map(Choice::read).collect(),
        None => defaults(),
    }
}

#[must_use]
pub fn written(list: &[Choice]) -> Value {
    list.iter().map(Choice::value).collect()
}

#[must_use]
pub fn defaults() -> Vec<Choice> {
    let at = |day, time: &str| Choice::At(day, time.to_owned());
    vec![
        Choice::After(60),
        Choice::After(180),
        at(Day::Today, "18:00"),
        at(Day::Tomorrow, "09:00"),
        at(Day::Monday, "09:00"),
    ]
}

/// Whether two lists offer the same: the order of the rows is only how they are shown.
#[must_use]
pub fn same(left: &[Choice], right: &[Choice]) -> bool {
    let ids = |list: &[Choice]| {
        let mut ids: Vec<String> = list.iter().map(Choice::id).collect();
        ids.sort();
        ids
    };
    ids(left) == ids(right)
}

/// What "Add option" adds: the first of the offers the list does not have yet.
#[must_use]
pub fn next(list: &[Choice]) -> Choice {
    let more = [
        Choice::After(30),
        Choice::At(Day::Saturday, "09:00".to_owned()),
        Choice::After(24 * 60),
    ];
    let have: Vec<String> = list.iter().map(Choice::id).collect();
    let mut offers = defaults().into_iter().chain(more);
    offers
        .find(|one| !have.contains(&one.id()))
        .unwrap_or(Choice::After(60))
}

/// The unit of a length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Minutes,
    Hours,
    Days,
}

impl Unit {
    pub const ALL: [Self; 3] = [Self::Minutes, Self::Hours, Self::Days];

    #[must_use]
    pub fn minutes(self) -> i64 {
        match self {
            Self::Minutes => 1,
            Self::Hours => 60,
            Self::Days => 24 * 60,
        }
    }

    /// The word after `amount`.
    #[must_use]
    pub fn label(self, amount: i64) -> &'static str {
        match (self, amount == 1) {
            (Self::Minutes, true) => "minute",
            (Self::Minutes, false) => "minutes",
            (Self::Hours, true) => "hour",
            (Self::Hours, false) => "hours",
            (Self::Days, true) => "day",
            (Self::Days, false) => "days",
        }
    }

    /// The largest unit a length divides by.
    #[must_use]
    pub fn of(minutes: i64) -> Self {
        if minutes % Self::Days.minutes() == 0 {
            Self::Days
        } else if minutes % Self::Hours.minutes() == 0 {
            Self::Hours
        } else {
            Self::Minutes
        }
    }

    /// The most that can be typed in this unit.
    #[must_use]
    pub fn most(self) -> i64 {
        LONGEST / self.minutes()
    }
}

/// What a row of the list makes of the menu now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Preview {
    /// The menu's line: its words and when it wakes.
    Offered { label: String, when: String },
    /// Why the menu has no line for it.
    Left(&'static str),
}

/// What each row makes of the menu at `now`, in the rows' order.
#[must_use]
pub fn previews(list: &[Choice], now: Millis) -> Vec<Preview> {
    previews_in(list, now, &TimeZone::system())
}

fn previews_in(list: &[Choice], now: Millis, zone: &TimeZone) -> Vec<Preview> {
    let mut ids = Vec::new();
    let mut wakes = Vec::new();
    list.iter()
        .map(|one| {
            let Some((wake, label, when)) = snooze::preview(&one.value(), now, zone) else {
                return Preview::Left("Passed for today");
            };
            if ids.contains(&one.id()) {
                return Preview::Left("Duplicate of an option above");
            }
            if wakes.contains(&wake) {
                return Preview::Left("Same time as an option above");
            }
            ids.push(one.id());
            wakes.push(wake);
            Preview::Offered { label, when }
        })
        .collect()
}

/// The lines of the menu at `now`; two with the same words are told apart by their times.
#[must_use]
pub fn menu(list: &[Choice], now: Millis) -> Vec<String> {
    menu_in(list, now, &TimeZone::system())
}

fn menu_in(list: &[Choice], now: Millis, zone: &TimeZone) -> Vec<String> {
    let lines = snooze::lines(&json!({ "settings": { KEY: written(list) } }), now, zone);
    let twice = |label: &str| lines.iter().filter(|one| one.0 == label).count() > 1;
    lines
        .iter()
        .map(|(label, when)| {
            if twice(label) {
                format!("{label} {when}")
            } else {
                label.clone()
            }
        })
        .collect()
}

/// The places of the rows as the menu lists them: soonest first, those without a time now last.
#[must_use]
pub fn order(list: &[Choice], now: Millis) -> Vec<usize> {
    order_in(list, now, &TimeZone::system())
}

fn order_in(list: &[Choice], now: Millis, zone: &TimeZone) -> Vec<usize> {
    let wake = |one: &Choice| snooze::preview(&one.value(), now, zone).map(|found| found.0);
    let mut places: Vec<(bool, Millis, usize)> = list
        .iter()
        .enumerate()
        .map(|(at, one)| match wake(one) {
            Some(wake) => (false, wake, at),
            None => (true, 0, at),
        })
        .collect();
    // Stable: what wakes alike keeps its order.
    places.sort_by_key(|(never, wake, _)| (*never, *wake));
    places.into_iter().map(|(_, _, at)| at).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::time::millis;

    #[test]
    fn rows_say_and_sort_as_the_web_app_has_it() {
        let expected: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/snooze_options.json"
        ))
        .unwrap();
        let zone = TimeZone::UTC;
        for case in expected["menus"].as_array().unwrap() {
            let now = millis(case["now"].as_str().unwrap()).unwrap();
            let list = read(&json!({ KEY: case["list"] }));
            assert_eq!(written(&list), case["list"]);
            let said: Vec<Value> = previews_in(&list, now, &zone)
                .into_iter()
                .map(|preview| match preview {
                    Preview::Offered { label, when } => json!({"label": label, "when": when}),
                    Preview::Left(text) => json!({ "text": text }),
                })
                .collect();
            assert_eq!(json!(said), case["previews"], "{case}");
            assert_eq!(json!(menu_in(&list, now, &zone)), case["menu"], "{case}");
            assert_eq!(json!(order_in(&list, now, &zone)), case["order"], "{case}");
        }
    }

    #[test]
    fn a_list_is_read_compared_and_grown() {
        assert_eq!(read(&json!({})), defaults());
        assert!(read(&json!({ KEY: [] })).is_empty());
        let mut list = defaults();
        list.reverse();
        assert!(same(&list, &defaults()));
        list.pop();
        assert!(!same(&list, &defaults()));
        assert_eq!(next(&list), Choice::After(60));
        assert_eq!(next(&defaults()), Choice::After(30));
        assert_eq!(clock(" 9:05 ").as_deref(), Some("09:05"));
        for typed in ["", "9", "24:00", "12:60", "12:5", "+1:00", "123:00"] {
            assert_eq!(clock(typed), None, "{typed}");
        }
        assert_eq!(Unit::of(90), Unit::Minutes);
        assert_eq!(Unit::of(180), Unit::Hours);
        assert_eq!(Unit::of(2880), Unit::Days);
        assert_eq!(Unit::Days.most(), 30);
    }
}
