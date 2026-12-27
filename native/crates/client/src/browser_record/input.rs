//! What a person and an agent do on a recorded page, as the movie shows it: the two pointers, a
//! ring at a press and the key that was pressed (`RecordingCursor.ts`, `RecordingInput.ts` and the
//! drawing of `recordingCompositor.ts`). [`Overlay`] says what is seen at a time; the app paints
//! the [`Mark`]s.
//!
//! One thing differs, on purpose. The web app's desktop window reads the page's focused field and
//! shows nothing while it is a password, a frame or an element it cannot look into. This app sees
//! only pictures of a page that runs on the server and never knows what has the keyboard, so a
//! key that writes is never shown ([`shown_key`]): it may be a letter of a password.

/// How long the ring of a released press fades, the key stands after its release, the agent's
/// pointer stays bright, and it takes to glide to where it goes.
const RING: u64 = 600;
const KEY: u64 = 900;
const BRIGHT: u64 = 700;
const GLIDE: u64 = 150;
/// A ring's radius and a key's letters, in the page's points.
const RADIUS: f64 = 20.0;
pub const LETTERS: f64 = 26.0;

/// The two settings, "Show key presses in recordings" and "Show mouse presses in recordings".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub keys: bool,
    pub mouse: bool,
    /// The agent's pointer does not fade while it rests: the movie is the agent's own.
    pub stays: bool,
}

/// Who moves the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Controller {
    Human,
    Agent,
    #[default]
    Nobody,
}

/// What happens on a recorded page, in the page's points.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// The page's size.
    Page(f64, f64),
    Control(Controller),
    /// This person's pointer moved, went down or came up.
    Move(f64, f64),
    Down(f64, f64),
    Up(f64, f64),
    /// The agent's pointer went there, and may have pressed.
    Agent {
        x: f64,
        y: f64,
        click: bool,
    },
    /// A key went down. `label` is what may be shown of it; `held` when its release will be heard.
    KeyDown {
        code: String,
        label: Option<String>,
        held: bool,
    },
    KeyUp {
        code: String,
    },
    /// The pointer left the page, or the page lost the keyboard.
    Left,
}

/// A key with its modifiers, as the web names them.
#[derive(Clone, Copy, Debug)]
pub struct Pressed<'a> {
    pub key: &'a str,
    pub meta: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// `recordingKeyLabel`: how a key and its modifiers read.
#[must_use]
pub fn key_label(pressed: Pressed<'_>, mac: bool) -> Option<String> {
    let key = pressed.key;
    if matches!(key, "Dead" | "Process" | "Unidentified" | "") {
        return None;
    }
    let named = |held: bool, name: &str, on_mac: &'static str, else_: &'static str| {
        (held || key == name).then_some(if mac { on_mac } else { else_ })
    };
    let mut parts: Vec<String> = [
        named(pressed.ctrl, "Control", "⌃", "Ctrl"),
        named(pressed.alt, "Alt", "⌥", "Alt"),
        named(pressed.shift, "Shift", "⇧", "Shift"),
        named(pressed.meta, "Meta", "⌘", "Win"),
    ]
    .into_iter()
    .flatten()
    .map(str::to_owned)
    .collect();
    if !matches!(key, "Control" | "Alt" | "Shift" | "Meta") {
        parts.push(match key {
            "Enter" => "↵".into(),
            "Tab" => "⇥".into(),
            "Backspace" => "⌫".into(),
            "Delete" => "⌦".into(),
            "Escape" => "Esc".into(),
            "ArrowUp" => "↑".into(),
            "ArrowDown" => "↓".into(),
            "ArrowLeft" => "←".into(),
            "ArrowRight" => "→".into(),
            " " | "Space" => "Space".into(),
            // `length === 1` there counts UTF-16 units.
            _ if key.encode_utf16().count() == 1 => key.to_uppercase(),
            _ => key.into(),
        });
    }
    Some(parts.join(if mac { "" } else { " + " }))
}

/// What a movie may show of a key sent to the page, where nobody knows which field takes it:
/// the keys that write nothing, and the chords of Ctrl or ⌘. Never a letter, a digit, a sign or a
/// space that is typed, nor words that are put in at once. Ctrl with Alt is AltGr on Windows,
/// which types.
///
/// `code` is the key's place on the keyboard, which is its own name for a named key.
#[must_use]
pub fn shown_key(pressed: Pressed<'_>, code: &str, mac: bool) -> Option<String> {
    const NAMED: [&str; 13] = [
        "Enter",
        "Backspace",
        "Delete",
        "Tab",
        "Escape",
        "ArrowUp",
        "ArrowDown",
        "ArrowLeft",
        "ArrowRight",
        "Home",
        "End",
        "PageUp",
        "PageDown",
    ];
    let named = NAMED.contains(&pressed.key) && code == pressed.key;
    let chord =
        (pressed.meta || pressed.ctrl && !pressed.alt) && pressed.key.encode_utf16().count() == 1;
    (named || chord).then(|| key_label(pressed, mac)).flatten()
}

/// Something drawn over a picture, in the picture's pixels. They are painted in this order.
#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    /// This person's pointer: a black arrow in a box of 16 by 24 points at `at`, `scale` pixels
    /// to a point.
    Cursor { at: (f64, f64), scale: f64 },
    /// The agent's: 20 points square.
    Agent {
        at: (f64, f64),
        scale: f64,
        opacity: f64,
    },
    /// The circle round a press: filled at 0.15 of `opacity`, its edge `line` wide.
    Ring {
        center: (f64, f64),
        radius: (f64, f64),
        line: f64,
        opacity: f64,
    },
    /// The key, at the bottom; [`badge`] says where.
    Key { label: String, scale: f64 },
}

/// The dark box of a key: its left, top, width, height and corner, for letters that are `words`
/// pixels wide in a picture this large.
#[must_use]
pub fn badge(size: (u32, u32), scale: f64, words: f64) -> [f64; 5] {
    let (width, height) = (f64::from(size.0), f64::from(size.1));
    let wide = (width - 32.0 * scale).min(words + 36.0 * scale);
    let high = 54.0 * scale;
    [
        (width - wide) / 2.0,
        height - 24.0 * scale - high,
        wide,
        high,
        14.0 * scale,
    ]
}

struct Ring {
    at: (f64, f64),
    held: bool,
    released: Option<u64>,
}

struct Badge {
    label: String,
    expires: Option<u64>,
}

/// The agent's pointer: its place and brightness, gliding from what they were.
struct Agent {
    from: [f64; 3],
    to: [f64; 3],
    since: u64,
    /// Until when it is bright.
    bright: Option<u64>,
}

impl Agent {
    fn at(&self, now: u64) -> [f64; 3] {
        let share = now.saturating_sub(self.since) as f64 / GLIDE as f64;
        let share = ease_out(share.clamp(0.0, 1.0));
        std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * share)
    }

    fn go(&mut self, to: [f64; 3], now: u64) {
        self.from = self.at(now);
        self.to = to;
        self.since = now;
    }
}

/// CSS `ease-out`: the Bézier curve through (0, 0), (0.58, 1) and (1, 1).
fn ease_out(x: f64) -> f64 {
    let curve = |t: f64, a: f64, b: f64| {
        let rest = 1.0 - t;
        3.0 * rest * rest * t * a + 3.0 * rest * t * t * b + t * t * t
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..30 {
        let middle = (low + high) / 2.0;
        if curve(middle, 0.0, 0.58) < x {
            low = middle;
        } else {
            high = middle;
        }
    }
    curve((low + high) / 2.0, 0.0, 1.0)
}

/// What is seen over a recorded page. Times are milliseconds since the recording began, and
/// never go back.
#[derive(Default)]
pub struct Overlay {
    options: Options,
    page: Option<(f64, f64)>,
    controller: Controller,
    /// Where this person's pointer was, and whether it is drawn.
    pointer: Option<(f64, f64)>,
    shown: bool,
    agent: Option<Agent>,
    pressing: bool,
    ring: Option<Ring>,
    badge: Option<Badge>,
    /// The key that is down, and what was said of the last one.
    down: Option<String>,
    last: Option<String>,
}

impl Overlay {
    #[must_use]
    pub fn new(options: Options) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }

    pub fn apply(&mut self, input: &Input, now: u64) {
        self.advance(now);
        match input {
            Input::Page(width, height) => self.page = Some((*width, *height)),
            Input::Control(controller) => {
                self.controller = *controller;
                match controller {
                    Controller::Agent => self.shown = false,
                    Controller::Human if self.pointer.is_some() => self.shown = true,
                    _ => {}
                }
                let rest = self.rest();
                if let Some(agent) = &mut self.agent
                    && agent.bright.is_none()
                {
                    let [x, y, _] = agent.to;
                    agent.go([x, y, rest], now);
                }
            }
            Input::Move(x, y) => {
                self.human((*x, *y));
                if self.options.mouse && self.pressing {
                    self.follow((*x, *y), now, true);
                }
            }
            Input::Down(x, y) => {
                self.human((*x, *y));
                if self.options.mouse {
                    self.pressing = true;
                    self.ring = Some(Ring {
                        at: (*x, *y),
                        held: true,
                        released: None,
                    });
                }
            }
            Input::Up(x, y) => {
                if self.options.mouse {
                    self.pressing = false;
                    self.follow((*x, *y), now, false);
                }
            }
            Input::Agent { x, y, click } => self.agent((*x, *y), *click, now),
            Input::KeyDown { code, label, held } => {
                // A key that is held repeats.
                if !self.options.keys || self.down.as_ref() == Some(code) {
                    return;
                }
                self.last.clone_from(label);
                self.down = held.then(|| code.clone());
                self.say(label.clone(), *held, now);
            }
            Input::KeyUp { code } => {
                if self.options.keys && self.down.as_ref() == Some(code) {
                    self.down = None;
                    self.say(self.last.clone(), false, now);
                }
            }
            Input::Left => {
                self.down = None;
                self.shown = false;
                self.pressing = false;
                if self.options.keys || self.options.mouse {
                    self.ring = None;
                    self.badge = None;
                }
            }
        }
    }

    fn human(&mut self, at: (f64, f64)) {
        if self.controller != Controller::Agent {
            self.pointer = Some(at);
            self.shown = true;
        }
    }

    /// A held ring goes with the pointer.
    fn follow(&mut self, at: (f64, f64), now: u64, held: bool) {
        if let Some(ring) = &mut self.ring
            && ring.held
        {
            *ring = Ring {
                at,
                held,
                released: (!held).then_some(now),
            };
        }
    }

    fn rest(&self) -> f64 {
        if self.options.stays {
            1.0
        } else if self.controller == Controller::Human {
            0.18
        } else {
            0.35
        }
    }

    fn agent(&mut self, at: (f64, f64), click: bool, now: u64) {
        let to = [at.0, at.1, 1.0];
        match &mut self.agent {
            Some(agent) => agent.go(to, now),
            None => {
                self.agent = Some(Agent {
                    from: to,
                    to,
                    since: now,
                    bright: None,
                });
            }
        }
        if let Some(agent) = &mut self.agent {
            agent.bright = Some(now + BRIGHT);
        }
        if !self.options.mouse {
            return;
        }
        if click {
            self.ring = Some(Ring {
                at,
                held: false,
                released: Some(now),
            });
        } else if self.pressing {
            self.follow(at, now, true);
        }
    }

    fn say(&mut self, label: Option<String>, held: bool, now: u64) {
        self.badge = label.map(|label| Badge {
            label,
            expires: (!held).then_some(now + KEY),
        });
    }

    /// Lets the time until `now` pass.
    pub fn advance(&mut self, now: u64) {
        let rest = self.rest();
        if let Some(agent) = &mut self.agent
            && let Some(until) = agent.bright
            && until <= now
        {
            agent.bright = None;
            let [x, y, _] = agent.to;
            agent.go([x, y, rest], until);
        }
    }

    /// The next time after `last` at which what is seen changes by itself, where `step` is the
    /// time between two pictures of something that moves.
    #[must_use]
    pub fn next_change(&self, last: u64, step: u64) -> Option<u64> {
        let moving = |until: u64| (last < until).then(|| (last + step).min(until));
        let at = |time: u64| (last < time).then_some(time);
        let ring = self.ring.as_ref().and_then(|ring| ring.released);
        let agent = self.agent.as_ref();
        [
            ring.and_then(|released| moving(released + RING)),
            self.badge
                .as_ref()
                .and_then(|badge| badge.expires)
                .and_then(at),
            agent.and_then(|agent| moving(agent.since + GLIDE)),
            agent.and_then(|agent| agent.bright).and_then(at),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// What lies over a picture of this size at `now`.
    #[must_use]
    pub fn marks(&self, size: (u32, u32), now: u64) -> Vec<Mark> {
        let Some((wide, high)) = self.page.filter(|(wide, high)| *wide > 0.0 && *high > 0.0) else {
            return Vec::new();
        };
        // The pictures are larger than the page's points by its zoom and the display's.
        let (across, down) = (f64::from(size.0) / wide, f64::from(size.1) / high);
        let place = |(x, y): (f64, f64)| (x * across, y * down);
        let mut marks = Vec::new();
        if let Some(pointer) = self.pointer.filter(|_| self.shown) {
            marks.push(Mark::Cursor {
                at: place(pointer),
                scale: across,
            });
        }
        if let Some(agent) = &self.agent {
            let [x, y, opacity] = agent.at(now);
            marks.push(Mark::Agent {
                at: place((x, y)),
                scale: across,
                opacity,
            });
        }
        if let Some(ring) = &self.ring
            && (ring.held || ring.released.is_some_and(|released| now < released + RING))
        {
            let gone = ring.released.map_or(0.0, |released| {
                (now.saturating_sub(released) as f64 / RING as f64).min(1.0)
            });
            let grown = 1.0 + gone * 0.5;
            marks.push(Mark::Ring {
                center: place(ring.at),
                radius: (RADIUS * across * grown, RADIUS * down * grown),
                line: 2.0 * across,
                opacity: 0.9 * (1.0 - gone),
            });
        }
        if let Some(badge) = &self.badge
            && badge.expires.is_none_or(|expires| now < expires)
        {
            marks.push(Mark::Key {
                label: badge.label.clone(),
                scale: across,
            });
        }
        marks
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// What the web app's code did, by `tests/upstream/recording_input.mjs`.
    fn upstream() -> Value {
        let text = include_str!("../../tests/upstream/expected/recording_input.json");
        serde_json::from_str(text).unwrap()
    }

    fn pressed(one: &Value) -> Pressed<'_> {
        Pressed {
            key: one["key"].as_str().unwrap(),
            meta: one["meta"] == true,
            ctrl: one["ctrl"] == true,
            alt: one["alt"] == true,
            shift: one["shift"] == true,
        }
    }

    #[test]
    fn a_key_reads_as_it_does_in_the_web_app() {
        for one in upstream()["labels"].as_array().unwrap() {
            for (mac, field) in [(true, "mac"), (false, "other")] {
                let ours = key_label(pressed(one), mac);
                assert_eq!(ours.as_deref(), one[field].as_str(), "{one}");
            }
        }
    }

    #[test]
    fn no_letter_digit_sign_or_space_that_is_typed_is_ever_shown() {
        let code = |key: &str| match key {
            " " => "Space".to_owned(),
            _ => String::new(),
        };
        for key in ["a", "Z", "7", "@", " ", "é", "ß", "hunter2", "Enter", "Tab"] {
            for bits in 0..16_u8 {
                let one = Pressed {
                    key,
                    alt: bits & 1 != 0,
                    ctrl: bits & 2 != 0,
                    meta: bits & 4 != 0,
                    shift: bits & 8 != 0,
                };
                // "Enter" and "Tab" here are words put in at once, not the keys.
                let shown = shown_key(one, &code(key), false);
                let chord = one.meta || one.ctrl && !one.alt;
                if !chord || key.chars().count() > 1 {
                    assert_eq!(shown, None, "{key:?} with {bits:04b}");
                }
            }
        }
        let plain = |key, code| {
            let one = Pressed {
                key,
                meta: false,
                ctrl: false,
                alt: false,
                shift: false,
            };
            shown_key(one, code, false)
        };
        assert_eq!(plain("Enter", "Enter").as_deref(), Some("↵"));
        assert_eq!(plain("PageDown", "PageDown").as_deref(), Some("PageDown"));
    }

    fn rounded(numbers: &[f64]) -> Vec<i64> {
        numbers
            .iter()
            .map(|one| (one * 1e6).round() as i64)
            .collect()
    }

    fn expected(value: &Value) -> Option<Vec<i64>> {
        let numbers: Vec<f64> = value.as_array()?.iter().filter_map(Value::as_f64).collect();
        Some(rounded(&numbers))
    }

    /// The marks in the shape the script writes down.
    fn seen(marks: &[Mark], size: (u32, u32), at: &Value, name: &str) {
        let [mut cursor, mut agent, mut ring] = [None, None, None];
        let mut key = None;
        for mark in marks {
            match mark {
                Mark::Cursor { at, scale } => {
                    assert!((scale - 2.0).abs() < 1e-9);
                    cursor = Some(rounded(&[at.0, at.1]));
                }
                Mark::Agent { at, opacity, .. } => {
                    agent = Some(rounded(&[at.0, at.1, *opacity]));
                }
                Mark::Ring {
                    center,
                    radius,
                    line,
                    opacity,
                } => {
                    ring = Some(rounded(&[
                        center.0,
                        center.1,
                        radius.0,
                        radius.1,
                        *line,
                        opacity * 0.15,
                        *opacity,
                    ]));
                }
                Mark::Key { label, scale } => {
                    // The script's letters are ten pixels a unit.
                    let words = 10.0 * label.encode_utf16().count() as f64;
                    let rect = rounded(&badge(size, *scale, words));
                    key = Some((rect, label.as_str()));
                }
            }
        }
        let when = format!("{name} at {}", at["t"]);
        assert_eq!(cursor, expected(&at["cursor"]), "{when}: the pointer");
        assert_eq!(agent, expected(&at["agent"]), "{when}: the agent's");
        assert_eq!(ring, expected(&at["ring"]), "{when}: the ring");
        let label = at["badge"].as_array().and_then(|badge| badge[5].as_str());
        assert_eq!(key.as_ref().map(|key| key.1), label, "{when}: the key");
        assert_eq!(key.map(|key| key.0), expected(&at["badge"]), "{when}");
    }

    fn input(event: &Value) -> Input {
        let number = |name: &str| event[name].as_f64().unwrap();
        let words = |name: &str| event[name].as_str().unwrap().to_owned();
        let code = || match words("code") {
            code if code.is_empty() => words("key"),
            code => code,
        };
        match event["kind"].as_str().unwrap() {
            "move" => Input::Move(number("x"), number("y")),
            "down" => Input::Down(number("x"), number("y")),
            "up" => Input::Up(number("x"), number("y")),
            "agent" => Input::Agent {
                x: number("x"),
                y: number("y"),
                click: event["click"] == true,
            },
            "controller" => Input::Control(match event["controller"].as_str().unwrap() {
                "human" => Controller::Human,
                "agent" => Controller::Agent,
                _ => Controller::Nobody,
            }),
            "key" => Input::KeyDown {
                code: code(),
                label: shown_key(pressed(event), event["code"].as_str().unwrap(), false),
                held: true,
            },
            "keyup" => Input::KeyUp { code: code() },
            "leave" => Input::Left,
            kind => panic!("{kind}"),
        }
    }

    #[test]
    fn what_is_seen_after_a_row_of_events_is_what_the_web_app_draws() {
        let upstream = upstream();
        let page = &upstream["page"];
        let (wide, high) = (page[0].as_f64().unwrap(), page[1].as_f64().unwrap());
        let size = (wide as u32 * 2, high as u32 * 2);
        for scenario in upstream["scenarios"].as_array().unwrap() {
            let mut overlay = Overlay::new(Options {
                keys: scenario["options"]["showKeyPresses"] == true,
                mouse: scenario["options"]["showMousePresses"] == true,
                stays: false,
            });
            overlay.apply(&Input::Page(wide, high), 0);
            let mut events = scenario["events"].as_array().unwrap().iter().peekable();
            for at in scenario["seen"].as_array().unwrap() {
                let time = at["t"].as_u64().unwrap();
                while let Some(event) = events.next_if(|event| event["t"].as_u64() <= Some(time)) {
                    overlay.apply(&input(event), event["t"].as_u64().unwrap());
                }
                overlay.advance(time);
                let name = scenario["name"].as_str().unwrap();
                seen(&overlay.marks(size, time), size, at, name);
            }
        }
    }

    #[test]
    fn what_moves_by_itself_asks_for_pictures_until_it_stands() {
        let mut overlay = Overlay::new(Options {
            keys: true,
            mouse: true,
            stays: false,
        });
        overlay.apply(&Input::Page(100.0, 100.0), 0);
        assert_eq!(overlay.next_change(0, 33), None);
        overlay.apply(&Input::Down(1.0, 1.0), 0);
        assert_eq!(overlay.next_change(0, 33), None);
        overlay.apply(&Input::Up(1.0, 1.0), 100);
        assert_eq!(overlay.next_change(100, 33), Some(133));
        assert_eq!(overlay.next_change(690, 33), Some(700));
        assert_eq!(overlay.next_change(700, 33), None);
        let code = "Enter".to_owned();
        let label = Some("↵".to_owned());
        overlay.apply(
            &Input::KeyDown {
                code: code.clone(),
                label,
                held: true,
            },
            1_000,
        );
        assert_eq!(overlay.next_change(1_000, 33), None);
        overlay.apply(&Input::KeyUp { code }, 1_100);
        assert_eq!(overlay.next_change(1_100, 33), Some(2_000));
        assert_eq!(overlay.next_change(2_000, 33), None);
    }
}
