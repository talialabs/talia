//! `new Date(string)` as V8 reads it (`src/date/dateparser-inl.h`: the ES5 date
//! time format, then the lenient legacy format), `toISOString`, and what
//! Effect's `DateTime.make` does with a string.
//!
//! A time without an offset is read as local time by V8. Effect appends `Z` to
//! strings that name no zone, so only strings whose zone V8 cannot read reach
//! that case; they are read as UTC here.

use std::sync::OnceLock;

/// The epoch milliseconds of `DateTime.make(text)`.
pub(crate) fn date_time_from_string(text: &str) -> Option<f64> {
    if !has_zone(text) && !matches(&DATE_ONLY, DATE_ONLY_PATTERN, "", text) {
        parse(&format!("{text}Z"))
    } else {
        parse(text)
    }
}

static DATE_ONLY: OnceLock<Option<regress::Regex>> = OnceLock::new();
static OFFSET_SIGN: OnceLock<Option<regress::Regex>> = OnceLock::new();
static ZONE_NAME: OnceLock<Option<regress::Regex>> = OnceLock::new();

const DATE_ONLY_PATTERN: &str = r"^(?:[+-]\d{6}|\d{4})(?:-\d{2}(?:-\d{2})?)?$";
/// Tells date hyphens (`2024-1-15`) from offset signs (`12:00-0500`).
const OFFSET_SIGN_PATTERN: &str = r"\+|(?<![a-z\d])-|[ap]m-|\d:\D*\d+(?:\.\d+)?-";
const ZONE_NAME_PATTERN: &str = r"(?:^|[^a-z])(?:z|gmt|utc?|[ecmp][sd]t)(?![a-z])";

fn matches(
    cell: &OnceLock<Option<regress::Regex>>,
    pattern: &str,
    flags: &str,
    text: &str,
) -> bool {
    cell.get_or_init(|| regress::Regex::with_flags(pattern, flags).ok())
        .as_ref()
        .is_some_and(|regex| regex.find(text).is_some())
}

fn without_comments(text: &str) -> String {
    let Some(first) = text.find('(') else {
        return text.to_owned();
    };
    let mut result = format!("{} ", &text[..first]);
    let mut depth = 1_i64;
    for c in text[first + 1..].chars() {
        if c == '(' {
            if depth == 0 {
                result.push(' ');
            }
            depth += 1;
        } else if depth == 0 {
            result.push(c);
        } else if c == ')' {
            depth -= 1;
        }
    }
    result
}

fn has_zone(text: &str) -> bool {
    let text = without_comments(text);
    let text = crate::js::trim_end(&text);
    if text.ends_with(']') {
        return true;
    }
    let Some(first_number) = text.find(|c: char| c.is_ascii_digit()) else {
        return false;
    };
    let date = &text[first_number..];
    matches(&OFFSET_SIGN, OFFSET_SIGN_PATTERN, "i", date)
        || matches(&ZONE_NAME, ZONE_NAME_PATTERN, "i", date)
}

// ---------------------------------------------------------------------------
// The parser
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Keyword {
    Month(i64),
    AmPm(i64),
    Zone(i64),
    TimeSeparator,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token {
    Number { value: i64, length: usize },
    Symbol(char),
    Word { keyword: Keyword, length: usize },
    Space,
    Unknown,
    End,
}

fn keyword(prefix: &[char; 3], length: usize) -> Keyword {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let word: String = prefix.iter().filter(|&&c| c != '\0').collect();
    if let Some(month) = MONTHS.iter().position(|&m| m == word) {
        return Keyword::Month(month as i64 + 1);
    }
    // Only month names may be longer than their keyword.
    if length > 3 {
        return Keyword::Other;
    }
    match word.as_str() {
        "am" => Keyword::AmPm(0),
        "pm" => Keyword::AmPm(12),
        "ut" | "utc" | "z" | "gmt" => Keyword::Zone(0),
        "cdt" => Keyword::Zone(-5),
        "cst" => Keyword::Zone(-6),
        "edt" => Keyword::Zone(-4),
        "est" => Keyword::Zone(-5),
        "mdt" => Keyword::Zone(-6),
        "mst" => Keyword::Zone(-7),
        "pdt" => Keyword::Zone(-7),
        "pst" => Keyword::Zone(-8),
        "t" => Keyword::TimeSeparator,
        _ => Keyword::Other,
    }
}

struct Scanner {
    text: Vec<char>,
    position: usize,
    next: Token,
}

impl Scanner {
    fn new(text: &str) -> Self {
        let mut scanner = Self {
            text: text.chars().collect(),
            position: 0,
            next: Token::End,
        };
        scanner.next = scanner.scan();
        scanner
    }

    fn current(&self) -> char {
        self.text.get(self.position).copied().unwrap_or('\0')
    }

    fn scan(&mut self) -> Token {
        let start = self.position;
        if self.position >= self.text.len() {
            return Token::End;
        }
        let c = self.current();
        if c.is_ascii_digit() {
            let mut value = 0;
            let mut digits = 0;
            while self.current() == '0' {
                self.position += 1;
            }
            while self.current().is_ascii_digit() {
                if digits < 9 {
                    value = value * 10 + i64::from(self.current() as u32 - '0' as u32);
                }
                digits += 1;
                self.position += 1;
            }
            return Token::Number {
                value,
                length: self.position - start,
            };
        }
        if matches!(c, ':' | '-' | '+' | '.' | ')') {
            self.position += 1;
            return Token::Symbol(c);
        }
        let space = crate::js::is_whitespace(c);
        if c >= 'A' && !space {
            let mut prefix = ['\0'; 3];
            let mut length = 0;
            while self.current() >= 'A' && !crate::js::is_whitespace(self.current()) {
                if length < 3 {
                    prefix[length] = char::from_u32(self.current() as u32 | 0x20).unwrap_or('?');
                }
                length += 1;
                self.position += 1;
            }
            return Token::Word {
                keyword: keyword(&prefix, length),
                length,
            };
        }
        if space {
            while self.position < self.text.len() && crate::js::is_whitespace(self.current()) {
                self.position += 1;
            }
            return Token::Space;
        }
        if c == '(' {
            let mut balance = 0_i64;
            loop {
                match self.current() {
                    ')' => balance -= 1,
                    '(' => balance += 1,
                    _ => {}
                }
                self.position += 1;
                if balance == 0 || self.position >= self.text.len() {
                    break;
                }
            }
            return Token::Unknown;
        }
        self.position += 1;
        Token::Unknown
    }

    fn take(&mut self) -> Token {
        let token = self.next;
        self.next = self.scan();
        token
    }

    fn skip(&mut self, symbol: char) -> bool {
        let found = self.next == Token::Symbol(symbol);
        if found {
            self.take();
        }
        found
    }

    /// The next token, if it is a number written with `digits` digits.
    fn fixed(&self, digits: usize) -> Option<i64> {
        match self.next {
            Token::Number { value, length } if length == digits => Some(value),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Day {
    parts: Vec<i64>,
    month_name: Option<i64>,
    iso: bool,
}

impl Day {
    fn add(&mut self, n: i64) -> bool {
        let room = self.parts.len() < 3;
        if room {
            self.parts.push(n);
        }
        room
    }

    /// Year, month (from 1) and day.
    fn finish(mut self) -> Option<(i64, i64, i64)> {
        if self.parts.is_empty() {
            return None;
        }
        let given = self.parts.len();
        self.parts.resize(3, 1);
        let [first, second, third] = [self.parts[0], self.parts[1], self.parts[2]];
        let is_day = |x: i64| (1..=30).contains(&x);
        let (mut year, month, day) = match self.month_name {
            None if self.iso || (given == 3 && !is_day(first)) => (first, second, third),
            // Month, day, year.
            None => (if given == 3 { third } else { 0 }, first, second),
            Some(month) if given == 1 => (0, month, first),
            Some(month) if !is_day(first) => (first, month, second),
            Some(month) => (second, month, first),
        };
        if !self.iso {
            if (0..=49).contains(&year) {
                year += 2000;
            } else if (50..=99).contains(&year) {
                year += 1900;
            }
        }
        ((1..=12).contains(&month) && (1..=31).contains(&day)).then_some((year, month, day))
    }
}

#[derive(Default)]
struct Time {
    parts: Vec<i64>,
    hour_offset: Option<i64>,
}

impl Time {
    fn expects(&self, n: i64) -> bool {
        match self.parts.len() {
            1 | 2 => (0..=59).contains(&n),
            3 => (0..=999).contains(&n),
            _ => false,
        }
    }

    fn add(&mut self, n: i64) -> bool {
        let room = self.parts.len() < 4;
        if room {
            self.parts.push(n);
        }
        room
    }

    fn add_final(&mut self, n: i64) -> bool {
        let added = self.add(n);
        if added {
            self.parts.resize(4, 0);
        }
        added
    }

    /// Milliseconds since midnight.
    fn finish(mut self) -> Option<i64> {
        self.parts.resize(4, 0);
        let [mut hour, minute, second, milli] =
            [self.parts[0], self.parts[1], self.parts[2], self.parts[3]];
        if let Some(offset) = self.hour_offset {
            if !(0..=12).contains(&hour) {
                return None;
            }
            hour = hour % 12 + offset;
        }
        let valid = (0..=23).contains(&hour)
            && (0..=59).contains(&minute)
            && (0..=59).contains(&second)
            && (0..=999).contains(&milli);
        // A 24th hour is allowed when nothing follows it.
        if !valid && !(hour == 24 && minute == 0 && second == 0 && milli == 0) {
            return None;
        }
        Some(((hour * 60 + minute) * 60 + second) * 1000 + milli)
    }
}

#[derive(Default)]
struct Zone {
    sign: Option<i64>,
    hour: Option<i64>,
    minute: Option<i64>,
}

impl Zone {
    fn set(&mut self, hours: i64) {
        let sign = if hours < 0 { -1 } else { 1 };
        self.sign = Some(sign);
        self.hour = Some(hours * sign);
    }

    fn expects(&self, n: i64) -> bool {
        self.hour.is_some() && self.minute.is_none() && (0..=59).contains(&n)
    }

    fn is_utc(&self) -> bool {
        self.hour == Some(0) && self.minute == Some(0)
    }

    /// The offset in seconds; `Some(None)` for none given.
    fn finish(self) -> Option<Option<i64>> {
        let Some(sign) = self.sign else {
            return Some(None);
        };
        let seconds = self.hour.unwrap_or(0) * 3600 + self.minute.unwrap_or(0) * 60;
        // V8 keeps it in a small integer.
        (seconds <= i64::from(i32::MAX / 2)).then_some(Some(sign * seconds))
    }
}

/// The first three digits of a fraction of a second.
fn milliseconds(mut value: i64, length: usize) -> i64 {
    match length {
        1 => value * 100,
        2 => value * 10,
        3 => value,
        _ => {
            for _ in 3..length.min(9) {
                value /= 10;
            }
            value
        }
    }
}

/// What the ES5 parser leaves to the legacy one.
enum Es5 {
    Done,
    Invalid,
    Left(Token),
}

fn es5(scanner: &mut Scanner, day: &mut Day, time: &mut Time, zone: &mut Zone) -> Es5 {
    if matches!(scanner.next, Token::Symbol('+' | '-')) {
        let sign_token = scanner.take();
        let Some(year) = scanner.fixed(6) else {
            return Es5::Left(sign_token);
        };
        scanner.take();
        let negative = sign_token == Token::Symbol('-');
        if negative && year == 0 {
            return Es5::Left(sign_token);
        }
        day.add(if negative { -year } else { year });
    } else if let Some(year) = scanner.fixed(4) {
        scanner.take();
        day.add(year);
    } else {
        return Es5::Left(scanner.take());
    }
    if scanner.skip('-') {
        match scanner.fixed(2) {
            Some(month) if (1..=12).contains(&month) => day.add(month),
            _ => return Es5::Left(scanner.take()),
        };
        scanner.take();
        if scanner.skip('-') {
            match scanner.fixed(2) {
                Some(date) if (1..=30).contains(&date) => day.add(date),
                _ => return Es5::Left(scanner.take()),
            };
            scanner.take();
        }
    }
    let separator = matches!(
        scanner.next,
        Token::Word {
            keyword: Keyword::TimeSeparator,
            ..
        }
    );
    if !separator {
        if scanner.next != Token::End {
            return Es5::Left(scanner.take());
        }
    } else {
        scanner.take();
        let Some(hour) = scanner.fixed(2).filter(|h| (0..=24).contains(h)) else {
            return Es5::Invalid;
        };
        scanner.take();
        let late = hour == 24;
        time.add(hour);
        if !scanner.skip(':') {
            return Es5::Invalid;
        }
        let in_range = |n: &i64| (0..=59).contains(n) && !(late && *n > 0);
        let Some(minute) = scanner.fixed(2).filter(in_range) else {
            return Es5::Invalid;
        };
        scanner.take();
        time.add(minute);
        if scanner.skip(':') {
            let Some(second) = scanner.fixed(2).filter(in_range) else {
                return Es5::Invalid;
            };
            scanner.take();
            time.add(second);
            if scanner.skip('.') {
                let Token::Number { value, length } = scanner.next else {
                    return Es5::Invalid;
                };
                if late && value > 0 {
                    return Es5::Invalid;
                }
                scanner.take();
                time.add(milliseconds(value, length));
            }
        }
        if is_z(scanner.next) {
            scanner.take();
            zone.set(0);
        } else if matches!(scanner.next, Token::Symbol('+' | '-')) {
            zone.sign = Some(if scanner.take() == Token::Symbol('-') {
                -1
            } else {
                1
            });
            if let Some(both) = scanner.fixed(4) {
                scanner.take();
                zone.hour = Some(both / 100);
                zone.minute = Some(both % 100);
            } else {
                let Some(hour) = scanner.fixed(2).filter(|h| (0..=23).contains(h)) else {
                    return Es5::Invalid;
                };
                scanner.take();
                zone.hour = Some(hour);
                if !scanner.skip(':') {
                    return Es5::Invalid;
                }
                let Some(minute) = scanner.fixed(2).filter(|m| (0..=59).contains(m)) else {
                    return Es5::Invalid;
                };
                scanner.take();
                zone.minute = Some(minute);
            }
        }
        if scanner.next != Token::End {
            return Es5::Invalid;
        }
    }
    // A date without a time is UTC.
    if zone.sign.is_none() && time.parts.is_empty() {
        zone.set(0);
    }
    day.iso = true;
    Es5::Done
}

fn is_z(token: Token) -> bool {
    matches!(
        token,
        Token::Word {
            keyword: Keyword::Zone(0),
            length: 1
        }
    )
}

/// `Date.parse(text)`, `None` for `NaN`.
pub(crate) fn parse(text: &str) -> Option<f64> {
    let mut scanner = Scanner::new(text);
    let (mut day, mut time, mut zone) = (Day::default(), Time::default(), Zone::default());
    let mut token = match es5(&mut scanner, &mut day, &mut time, &mut zone) {
        Es5::Done => Token::End,
        Es5::Invalid => return None,
        Es5::Left(token) => token,
    };
    let mut read_number = !day.parts.is_empty();
    while token != Token::End {
        match token {
            Token::Number { value: n, .. } => {
                read_number = true;
                if scanner.skip(':') {
                    if scanner.skip(':') {
                        if !time.parts.is_empty() {
                            return None;
                        }
                        time.add(n);
                        time.add(0);
                    } else {
                        if !time.add(n) {
                            return None;
                        }
                        if scanner.next == Token::Symbol('.') {
                            scanner.take();
                        }
                    }
                } else if scanner.skip('.') && time.expects(n) {
                    time.add(n);
                    let Token::Number { value, length } = scanner.next else {
                        return None;
                    };
                    scanner.take();
                    time.add_final(milliseconds(value, length));
                } else if zone.expects(n) {
                    zone.minute = Some(n);
                } else if time.expects(n) {
                    time.add_final(n);
                    let peek = scanner.next;
                    let ends = matches!(peek, Token::End | Token::Space | Token::Symbol('+' | '-'))
                        || is_z(peek);
                    if !ends {
                        return None;
                    }
                } else {
                    if !day.add(n) {
                        return None;
                    }
                    scanner.skip('-');
                }
            }
            Token::Word { keyword, .. } => match keyword {
                Keyword::AmPm(offset) if !time.parts.is_empty() => time.hour_offset = Some(offset),
                Keyword::Month(month) => {
                    day.month_name = Some(month);
                    scanner.skip('-');
                }
                Keyword::Zone(hours) if read_number => zone.set(hours),
                // Unknown words are fine only before the first number.
                _ if read_number => return None,
                _ => {}
            },
            Token::Symbol(sign @ ('+' | '-')) if zone.is_utc() || !time.parts.is_empty() => {
                zone.sign = Some(if sign == '-' { -1 } else { 1 });
                let (mut n, mut length) = (0, 0);
                if let Token::Number {
                    value,
                    length: digits,
                } = scanner.next
                {
                    (n, length) = (value, digits);
                    scanner.take();
                }
                read_number = true;
                if scanner.next == Token::Symbol(':') {
                    zone.hour = Some(n);
                    zone.minute = None;
                } else if length == 1 || length == 2 {
                    zone.hour = Some(n);
                    zone.minute = Some(0);
                } else if length == 3 || length == 4 {
                    zone.hour = Some(n / 100);
                    zone.minute = Some(n % 100);
                } else {
                    return None;
                }
            }
            Token::Symbol('+' | '-' | ')') if read_number => return None,
            _ => {}
        }
        token = scanner.take();
    }

    let (year, month, date) = day.finish()?;
    let time_of_day = time.finish()?;
    let offset = zone.finish()?.unwrap_or(0);
    if !(-1_000_000..=1_000_000).contains(&year) {
        return None;
    }
    let millis = days_from_civil(year, month, date) * 86_400_000 + time_of_day - offset * 1000;
    (millis.unsigned_abs() <= 8_640_000_000_000_000).then_some(millis as f64)
}

/// Days from 1970-01-01 to a date of the proleptic Gregorian calendar. A day
/// past the end of its month counts on into the next.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = (month_from_march + 2) % 12 + 1;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `new Date(millis).toISOString()`.
pub(crate) fn to_iso_string(millis: f64) -> String {
    let millis = millis as i64;
    let (year, month, day) = civil_from_days(millis.div_euclid(86_400_000));
    let time = millis.rem_euclid(86_400_000);
    let year = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else {
        format!("{}{:06}", if year < 0 { '-' } else { '+' }, year.abs())
    };
    format!(
        "{year}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        time / 3_600_000,
        time / 60_000 % 60,
        time / 1000 % 60,
        time % 1000,
    )
}
