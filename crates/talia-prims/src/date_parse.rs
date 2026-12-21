//! V8's `Date.parse` (`src/date/dateparser-inl.h`): the ES date-time string
//! format first, and whatever it leaves over read by the legacy rules.

use crate::js::is_js_whitespace;

const MAX_SIGNIFICANT_DIGITS: usize = 9;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Keyword {
    Month(i64),
    /// The hours to add.
    AmPm(i64),
    /// The offset in hours.
    Zone(i64),
    T,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Token {
    Number { value: i64, length: usize },
    Symbol(char),
    Word { keyword: Keyword, length: usize },
    Space,
    Unknown,
    End,
}

impl Token {
    fn fixed(self, digits: usize) -> Option<i64> {
        match self {
            Self::Number { value, length } if length == digits => Some(value),
            _ => None,
        }
    }

    fn is_z(self) -> bool {
        matches!(
            self,
            Self::Word {
                keyword: Keyword::Zone(0),
                length: 1
            }
        )
    }

    fn sign(self) -> Option<i64> {
        match self {
            Self::Symbol('+') => Some(1),
            Self::Symbol('-') => Some(-1),
            _ => None,
        }
    }
}

fn keyword(prefix: [char; 3], length: usize) -> Keyword {
    let months = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let word: String = prefix.iter().take_while(|&&ch| ch != '\0').collect();
    if let Some((_, month)) = months.iter().zip(1..).find(|(name, _)| **name == word) {
        return Keyword::Month(month);
    }
    // Only month names may be longer than the keyword.
    if length > 3 {
        return Keyword::Unknown;
    }
    match word.as_str() {
        "am" => Keyword::AmPm(0),
        "pm" => Keyword::AmPm(12),
        "ut" | "utc" | "gmt" | "z" => Keyword::Zone(0),
        "cdt" | "est" => Keyword::Zone(-5),
        "cst" | "mdt" => Keyword::Zone(-6),
        "edt" => Keyword::Zone(-4),
        "mst" | "pdt" => Keyword::Zone(-7),
        "pst" => Keyword::Zone(-8),
        "t" => Keyword::T,
        _ => Keyword::Unknown,
    }
}

struct Scanner {
    chars: Vec<char>,
    at: usize,
    next: Token,
}

impl Scanner {
    fn new(text: &str) -> Self {
        let mut scanner = Self {
            chars: text.chars().collect(),
            at: 0,
            next: Token::End,
        };
        scanner.next = scanner.scan();
        scanner
    }

    /// The character here; NUL, which also ends the input, when past it.
    fn ch(&self) -> char {
        self.chars.get(self.at).copied().unwrap_or('\0')
    }

    fn scan(&mut self) -> Token {
        let start = self.at;
        let ch = self.ch();
        if ch == '\0' {
            return Token::End;
        }
        if ch.is_ascii_digit() {
            while self.ch() == '0' {
                self.at += 1;
            }
            let (mut value, mut digits) = (0, 0);
            while let Some(digit) = self.ch().to_digit(10) {
                if digits < MAX_SIGNIFICANT_DIGITS {
                    value = value * 10 + i64::from(digit);
                }
                digits += 1;
                self.at += 1;
            }
            return Token::Number {
                value,
                length: self.at - start,
            };
        }
        if matches!(ch, ':' | '-' | '+' | '.' | ')') {
            self.at += 1;
            return Token::Symbol(ch);
        }
        if ch >= 'A' && !is_js_whitespace(ch) {
            let mut prefix = ['\0'; 3];
            let mut length = 0;
            while self.ch() >= 'A' && !is_js_whitespace(self.ch()) {
                if let Some(slot) = prefix.get_mut(length) {
                    *slot = self.ch().to_ascii_lowercase();
                }
                length += 1;
                self.at += 1;
            }
            return Token::Word {
                keyword: keyword(prefix, length),
                length,
            };
        }
        if is_js_whitespace(ch) {
            self.at += 1;
            return Token::Space;
        }
        if ch == '(' {
            let mut balance = 0;
            loop {
                match self.ch() {
                    ')' => balance -= 1,
                    '(' => balance += 1,
                    _ => {}
                }
                self.at += 1;
                if balance <= 0 || self.ch() == '\0' {
                    return Token::Unknown;
                }
            }
        }
        self.at += 1;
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
}

#[derive(Default)]
struct Day {
    parts: Vec<i64>,
    named_month: Option<i64>,
    iso: bool,
}

#[derive(Default)]
struct Time {
    parts: Vec<i64>,
    hour_offset: Option<i64>,
}

#[derive(Default)]
struct Offset {
    sign: Option<i64>,
    hour: Option<i64>,
    minute: Option<i64>,
}

const fn is_month(n: i64) -> bool {
    n >= 1 && n <= 12
}

const fn is_day(n: i64) -> bool {
    n >= 1 && n <= 31
}

const fn is_minute(n: i64) -> bool {
    n >= 0 && n <= 59
}

impl Day {
    fn add(&mut self, n: i64) -> Option<()> {
        (self.parts.len() < 3).then(|| self.parts.push(n))
    }

    /// Year, month from 1 and day.
    fn finish(mut self) -> Option<(i64, i64, i64)> {
        if self.parts.is_empty() {
            return None;
        }
        self.parts.resize(3, 1);
        let [first, second, third] = [self.parts[0], self.parts[1], self.parts[2]];
        let (mut year, month, day) = match self.named_month {
            None if self.iso || !is_day(first) => (first, second, third),
            None => (third, first, second),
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
        (is_month(month) && is_day(day)).then_some((year, month, day))
    }
}

impl Time {
    fn add(&mut self, n: i64) -> Option<()> {
        (self.parts.len() < 4).then(|| self.parts.push(n))
    }

    fn add_last(&mut self, n: i64) -> Option<()> {
        self.add(n)?;
        self.parts.resize(4, 0);
        Some(())
    }

    fn expects(&self, n: i64) -> bool {
        match self.parts.len() {
            1 | 2 => is_minute(n),
            3 => (0..=999).contains(&n),
            _ => false,
        }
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
        let in_range = (0..=23).contains(&hour)
            && is_minute(minute)
            && is_minute(second)
            && (0..=999).contains(&milli);
        // 24:00:00.000 is the midnight that ends the day.
        if !in_range && (hour != 24 || minute != 0 || second != 0 || milli != 0) {
            return None;
        }
        Some(((hour * 60 + minute) * 60 + second) * 1000 + milli)
    }
}

impl Offset {
    /// A zone's name says the whole offset.
    fn set(&mut self, hours: i64) {
        self.sign = Some(if hours < 0 { -1 } else { 1 });
        self.hour = Some(hours.abs());
        self.minute = Some(0);
    }

    fn expects(&self, n: i64) -> bool {
        self.hour.is_some() && self.minute.is_none() && is_minute(n)
    }

    fn is_utc(&self) -> bool {
        self.hour == Some(0) && self.minute == Some(0)
    }

    /// Seconds east of UTC; `Some(None)` for local time.
    fn finish(self) -> Option<Option<i64>> {
        let Some(sign) = self.sign else {
            return Some(None);
        };
        let seconds = self.hour.unwrap_or(0) * 3600 + self.minute.unwrap_or(0) * 60;
        // A V8 small integer.
        (seconds < 1 << 30).then_some(Some(sign * seconds))
    }
}

fn milliseconds(value: i64, length: usize) -> i64 {
    match length {
        1 => value * 100,
        2 => value * 10,
        3 => value,
        _ => {
            let extra = u32::try_from(length.min(MAX_SIGNIFICANT_DIGITS) - 3).unwrap_or(0);
            value / 10_i64.pow(extra)
        }
    }
}

/// The ES date-time string format. `None` rejects the string; `Some` holds the
/// first token left for the legacy rules, [`Token::End`] when all was read.
fn es_date_time(
    scanner: &mut Scanner,
    day: &mut Day,
    time: &mut Time,
    offset: &mut Offset,
) -> Option<Token> {
    if let Some(sign) = scanner.next.sign() {
        let token = scanner.take();
        let Some(year) = scanner.next.fixed(6) else {
            return Some(token);
        };
        scanner.take();
        // -000000 is not a year. V8 has then already eaten the number.
        if sign < 0 && year == 0 {
            return Some(token);
        }
        day.add(sign * year)?;
    } else if let Some(year) = scanner.next.fixed(4) {
        scanner.take();
        day.add(year)?;
    } else {
        return Some(scanner.take());
    }
    if scanner.skip('-') {
        let Some(month) = scanner.next.fixed(2).filter(|&n| is_month(n)) else {
            return Some(scanner.take());
        };
        scanner.take();
        day.add(month)?;
        if scanner.skip('-') {
            let Some(date) = scanner.next.fixed(2).filter(|&n| is_day(n)) else {
                return Some(scanner.take());
            };
            scanner.take();
            day.add(date)?;
        }
    }
    if !matches!(
        scanner.next,
        Token::Word {
            keyword: Keyword::T,
            ..
        }
    ) {
        if scanner.next != Token::End {
            return Some(scanner.take());
        }
    } else {
        scanner.take();
        let hour = scanner.next.fixed(2).filter(|n| (0..=24).contains(n))?;
        let midnight = hour == 24;
        let fits = |n: i64| is_minute(n) && (!midnight || n == 0);
        scanner.take();
        time.add(hour)?;
        if !scanner.skip(':') {
            return None;
        }
        time.add(scanner.next.fixed(2).filter(|&n| fits(n))?)?;
        scanner.take();
        if scanner.skip(':') {
            time.add(scanner.next.fixed(2).filter(|&n| fits(n))?)?;
            scanner.take();
            if scanner.skip('.') {
                let Token::Number { value, length } = scanner.next else {
                    return None;
                };
                if midnight && value > 0 {
                    return None;
                }
                scanner.take();
                time.add(milliseconds(value, length))?;
            }
        }
        if scanner.next.is_z() {
            scanner.take();
            offset.set(0);
        } else if let Some(sign) = scanner.next.sign() {
            scanner.take();
            offset.sign = Some(sign);
            if let Some(both) = scanner.next.fixed(4) {
                scanner.take();
                offset.hour = Some(both / 100);
                offset.minute = Some(both % 100);
            } else {
                offset.hour = Some(scanner.next.fixed(2).filter(|n| (0..=23).contains(n))?);
                scanner.take();
                if !scanner.skip(':') {
                    return None;
                }
                offset.minute = Some(scanner.next.fixed(2).filter(|&n| is_minute(n))?);
                scanner.take();
            }
        }
        if scanner.next != Token::End {
            return None;
        }
    }
    // A date alone is UTC, a date and time without an offset is local.
    if offset.hour.is_none() && time.parts.is_empty() {
        offset.set(0);
    }
    day.iso = true;
    Some(Token::End)
}

/// What a date string says, not yet placed in a time zone.
pub(crate) struct Parsed {
    pub(crate) year: i64,
    /// From 1.
    pub(crate) month: i64,
    pub(crate) day: i64,
    /// Since midnight.
    pub(crate) millis: i64,
    /// Seconds east of UTC; `None` for local time.
    pub(crate) offset: Option<i64>,
}

pub(crate) fn parse(text: &str) -> Option<Parsed> {
    let mut scanner = Scanner::new(text);
    let (mut day, mut time, mut offset) = (Day::default(), Time::default(), Offset::default());
    let mut token = es_date_time(&mut scanner, &mut day, &mut time, &mut offset)?;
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
                        time.add(n)?;
                        time.add(0)?;
                    } else {
                        time.add(n)?;
                        scanner.skip('.');
                    }
                } else if time.expects(n) && scanner.skip('.') {
                    time.add(n)?;
                    let Token::Number { value, length } = scanner.next else {
                        return None;
                    };
                    scanner.take();
                    time.add_last(milliseconds(value, length))?;
                } else if offset.expects(n) {
                    offset.minute = Some(n);
                } else if time.expects(n) {
                    time.add_last(n)?;
                    let next = scanner.next;
                    if !(next == Token::End
                        || next == Token::Space
                        || next.is_z()
                        || next.sign().is_some())
                    {
                        return None;
                    }
                } else {
                    day.add(n)?;
                    scanner.skip('-');
                }
            }
            Token::Word { keyword, .. } => match keyword {
                Keyword::AmPm(hours) if !time.parts.is_empty() => time.hour_offset = Some(hours),
                Keyword::Month(month) => {
                    day.named_month = Some(month);
                    scanner.skip('-');
                }
                Keyword::Zone(hours) if read_number => offset.set(hours),
                // Other words may only lead, and not touch a number.
                _ if read_number || matches!(scanner.next, Token::Number { .. }) => return None,
                _ => {}
            },
            Token::Symbol(symbol) => {
                let sign = token.sign();
                if let Some(sign) = sign
                    && (offset.is_utc() || !time.parts.is_empty())
                {
                    offset.sign = Some(sign);
                    let (mut n, mut length) = (0, 0);
                    if let Token::Number {
                        value,
                        length: digits,
                    } = scanner.next
                    {
                        scanner.take();
                        (n, length) = (value, digits);
                    }
                    read_number = true;
                    if scanner.next == Token::Symbol(':') {
                        offset.hour = Some(n);
                        offset.minute = None;
                    } else if length == 1 || length == 2 {
                        offset.hour = Some(n);
                        offset.minute = Some(0);
                    } else if length == 3 || length == 4 {
                        offset.hour = Some(n / 100);
                        offset.minute = Some(n % 100);
                    } else {
                        return None;
                    }
                } else if (sign.is_some() || symbol == ')') && read_number {
                    return None;
                }
            }
            Token::Space | Token::Unknown | Token::End => {}
        }
        token = scanner.take();
    }
    let (year, month, date) = day.finish()?;
    Some(Parsed {
        year,
        month,
        day: date,
        millis: time.finish()?,
        offset: offset.finish()?,
    })
}
