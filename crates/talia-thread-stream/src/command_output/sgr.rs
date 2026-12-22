//! CSI parameters and the styles `ESC [ … m` selects.

/// The numbers of a CSI. Colon sub-parameters of colours are read into the
/// form with semicolons.
pub(super) fn params(text: &str) -> Vec<f64> {
    /// What the next part after a semicolon-form `38` is: a code, its mode, or
    /// one of that many colour values.
    enum Next {
        Code,
        Mode,
        Values(u8),
    }
    let number = |text: &str| text.parse::<f64>().unwrap_or(0.0);
    let is_colour = |code: f64| code == 38.0 || code == 48.0 || code == 58.0;
    let mut numbers = Vec::new();
    let mut next = Next::Code;
    for part in text.split(';') {
        let mut sub: Vec<f64> = part.split(':').map(number).collect();
        let head = sub.first().copied().unwrap_or(0.0);
        match next {
            Next::Values(left) => {
                numbers.push(head);
                next = if left > 1 {
                    Next::Values(left - 1)
                } else {
                    Next::Code
                };
            }
            Next::Mode => {
                next = Next::Code;
                if sub.len() == 1 {
                    numbers.push(head);
                    if head == 5.0 {
                        next = Next::Values(1);
                    } else if head == 2.0 {
                        next = Next::Values(3);
                    }
                    continue;
                }
                // xterm also takes the mode's fields after colons (`38;2:255:0:0`).
                if head == 2.0 && sub.len() >= 5 {
                    sub.remove(1);
                }
                let take = if head == 5.0 {
                    2
                } else if head == 2.0 {
                    4
                } else {
                    1
                };
                numbers.extend(sub.into_iter().take(take));
            }
            Next::Code => {
                if sub.len() == 1 {
                    numbers.push(head);
                    if is_colour(head) {
                        next = Next::Mode;
                    }
                } else if !is_colour(head) {
                    // Other sub-parameters pick a style variant; `4:0` turns
                    // underline off.
                    numbers.push(if head == 4.0 && sub[1] == 0.0 {
                        24.0
                    } else {
                        head
                    });
                } else {
                    if sub[1] == 2.0 && sub.len() >= 6 {
                        sub.remove(2);
                    }
                    let take = if sub[1] == 5.0 {
                        3
                    } else if sub[1] == 2.0 {
                        5
                    } else {
                        2
                    };
                    numbers.extend(sub.into_iter().take(take));
                }
            }
        }
    }
    numbers
}

#[derive(Default)]
struct Attributes {
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    inverse: bool,
    foreground: String,
    background: String,
}

impl Attributes {
    fn parse(pen: &str) -> Self {
        let mut attributes = Self::default();
        if !pen.is_empty() {
            let params: Vec<f64> = pen
                .split(';')
                .map(|part| part.parse().unwrap_or(0.0))
                .collect();
            attributes.apply(&params);
        }
        attributes
    }

    fn apply(&mut self, params: &[f64]) {
        let params = if params.is_empty() { &[0.0] } else { params };
        let mut index = 0;
        while index < params.len() {
            let code = params[index];
            // Codes are whole numbers; anything else does nothing.
            match to_code(code) {
                0 => *self = Self::default(),
                1 => self.bold = true,
                2 => self.dim = true,
                3 => self.italic = true,
                4 => self.underline = true,
                7 => self.inverse = true,
                9 => self.strike = true,
                22 => (self.bold, self.dim) = (false, false),
                23 => self.italic = false,
                24 => self.underline = false,
                27 => self.inverse = false,
                29 => self.strike = false,
                code @ (30..=37 | 90..=97) => self.foreground = code.to_string(),
                code @ (40..=47 | 100..=107) => self.background = code.to_string(),
                39 => self.foreground.clear(),
                49 => self.background.clear(),
                code @ (38 | 48 | 58) => {
                    // 58 (underline colour) is consumed but not kept.
                    let (colour, next) = extended(code, params, index);
                    if let Some(colour) = colour {
                        match code {
                            38 => self.foreground = colour,
                            48 => self.background = colour,
                            _ => {}
                        }
                    }
                    index = next;
                    continue;
                }
                _ => {}
            }
            index += 1;
        }
    }

    fn format(&self) -> String {
        let flags = [
            (self.bold, "1"),
            (self.dim, "2"),
            (self.italic, "3"),
            (self.underline, "4"),
            (self.inverse, "7"),
            (self.strike, "9"),
        ];
        let flags = flags
            .into_iter()
            .filter(|(on, _)| *on)
            .map(|(_, code)| code);
        let colours = [&self.foreground, &self.background];
        let colours = colours.into_iter().map(String::as_str);
        let parts: Vec<&str> = flags.chain(colours.filter(|c| !c.is_empty())).collect();
        parts.join(";")
    }
}

/// A code that selects nothing stands for every number too large to be one.
fn to_code(number: f64) -> u32 {
    if number < 1000.0 {
        number as u32
    } else {
        u32::MAX
    }
}

/// Reads a `5;n` or `2;r;g;b` colour; returns it and the next index.
fn extended(code: u32, params: &[f64], index: usize) -> (Option<String>, usize) {
    let at = |offset: usize| params.get(index + offset).copied();
    match at(1) {
        Some(5.0) => {
            let colour = at(2)
                .filter(|&value| value <= 255.0)
                .map(|value| format!("{code};5;{value}"));
            (colour, index + 3)
        }
        Some(2.0) => {
            // JavaScript's `& 255`.
            let byte = |value: f64| (value % 4_294_967_296.0) as u64 & 255;
            let colour = match (at(2), at(3), at(4)) {
                (Some(r), Some(g), Some(b)) => {
                    let (r, g, b) = (byte(r), byte(g), byte(b));
                    Some(format!("{code};2;{r};{g};{b}"))
                }
                _ => None,
            };
            (colour, index + 5)
        }
        _ => (None, index + 2),
    }
}

/// The pen after `ESC [ params m`.
pub(super) fn apply(pen: &str, sequence: &str) -> String {
    let mut attributes = Attributes::parse(pen);
    let numbers = if sequence.is_empty() {
        Vec::new()
    } else {
        params(sequence)
    };
    attributes.apply(&numbers);
    attributes.format()
}
