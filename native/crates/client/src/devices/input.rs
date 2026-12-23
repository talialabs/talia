//! What a press on a device's screen becomes on its input socket, as `device/stream.ts` sends it.
//! serve-sim reads a tag byte and JSON, serve-emu reads JSON; both are kept as text here, and the
//! socket sends the first kind as bytes.

use serde_json::{Value, json};

use super::Platform;
use super::duo::Hinge;

const TOUCH: char = '\u{3}';
const BUTTON: char = '\u{4}';
const KEY: char = '\u{6}';
const ORIENTATION: char = '\u{7}';
/// The HID usages of the modifiers.
const CONTROL: u8 = 0xe0;
const SHIFT: u8 = 0xe1;
const ALT: u8 = 0xe2;
const META: u8 = 0xe3;
const ALT_GRAPH: u8 = 0xe6;
/// The hub takes at most 300 bytes of text in one message, and 64 in a row.
const TEXT_BYTES: usize = 300;
const TEXT_MESSAGES: usize = 64;

/// Turns a simulator to stand this way.
#[must_use]
pub fn orientation(to: Orientation) -> String {
    tagged(ORIENTATION, &json!({"orientation": to.wire()}))
}

/// Which of the hub's two programs listens. iOS has serve-sim and Android serve-emu; a Simlock
/// pool speaks serve-sim for both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Sim,
    Emu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Touch {
    Begin,
    Move,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Home,
    Back,
    Recents,
}

/// A key of the keyboard that means something to a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Text(String),
    Enter,
    Escape,
    Backspace,
    Delete,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

/// The modifiers held while a key goes down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
    /// ⌘ on a Mac, the Super or Windows key elsewhere.
    pub meta: bool,
    pub alt_graph: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Orientation {
    #[default]
    Portrait,
    LandscapeLeft,
    UpsideDown,
    LandscapeRight,
}

impl Orientation {
    fn wire(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::LandscapeLeft => "landscape_left",
            Self::UpsideDown => "portrait_upside_down",
            Self::LandscapeRight => "landscape_right",
        }
    }

    /// The next one of the rotate button.
    fn next(self) -> Self {
        match self {
            Self::Portrait => Self::LandscapeLeft,
            Self::LandscapeLeft => Self::UpsideDown,
            Self::UpsideDown => Self::LandscapeRight,
            Self::LandscapeRight => Self::Portrait,
        }
    }
}

/// What an iOS simulator says its screen is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub width: f64,
    pub height: f64,
    pub orientation: Orientation,
    /// The simulator takes no input.
    pub deaf: bool,
    /// The screen folds.
    pub hinge: Option<Hinge>,
}

impl Screen {
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        let side = |key: &str| value[key].as_f64().filter(|side| *side > 0.0);
        let orientation = match value["orientation"].as_str()? {
            "portrait" => Orientation::Portrait,
            "landscape_left" => Orientation::LandscapeLeft,
            "portrait_upside_down" => Orientation::UpsideDown,
            "landscape_right" => Orientation::LandscapeRight,
            _ => return None,
        };
        Some(Self {
            width: side("width")?,
            height: side("height")?,
            orientation,
            deaf: value["inputUnavailable"] == true,
            hinge: Hinge::read(value),
        })
    }
}

/// How far the pictures are turned, clockwise, to stand as the device does. serve-sim sends the
/// upright framebuffer also when iOS is on its side.
#[must_use]
pub fn turn(platform: Platform, screen: Option<Screen>) -> u16 {
    match screen {
        Some(screen) if platform == Platform::Ios && screen.width <= screen.height => {
            match screen.orientation {
                Orientation::Portrait => 0,
                Orientation::LandscapeLeft => 90,
                Orientation::UpsideDown => 180,
                Orientation::LandscapeRight => 270,
            }
        }
        _ => 0,
    }
}

fn tagged(tag: char, payload: &Value) -> String {
    format!("{tag}{}", talia_json::stringify(payload))
}

fn plain(payload: &Value) -> String {
    talia_json::stringify(payload)
}

/// A finger at `x`, `y` of the screen as it is shown, both from 0 to 1.
#[must_use]
pub fn touch(
    protocol: Protocol,
    platform: Platform,
    screen: Option<Screen>,
    phase: Touch,
    (x, y): (f64, f64),
) -> String {
    match protocol {
        Protocol::Sim => {
            // Back into the framebuffer, which is upright.
            let (x, y) = match turn(platform, screen) {
                90 => (y, 1.0 - x),
                270 => (1.0 - y, x),
                180 => (1.0 - x, 1.0 - y),
                _ => (x, y),
            };
            let kind = match phase {
                Touch::Begin => "begin",
                Touch::Move => "move",
                Touch::End => "end",
            };
            tagged(TOUCH, &json!({"type": kind, "x": x, "y": y}))
        }
        Protocol::Emu => {
            let action = match phase {
                Touch::Begin => "down",
                Touch::Move => "move",
                Touch::End => "up",
            };
            plain(&json!({"type": "touch", "action": action, "x": x, "y": y}))
        }
    }
}

/// `None` where the platform has no such button.
#[must_use]
pub fn button(protocol: Protocol, platform: Platform, button: Button) -> Option<String> {
    match protocol {
        Protocol::Sim => {
            let name = match button {
                Button::Home => "home",
                Button::Recents => "app_switcher",
                Button::Back if platform == Platform::Android => "back",
                Button::Back => return None,
            };
            Some(tagged(BUTTON, &json!({"button": name})))
        }
        Protocol::Emu => {
            let kind = match button {
                Button::Home => "home",
                Button::Back => "back",
                Button::Recents => "recents",
            };
            Some(plain(&json!({"type": kind})))
        }
    }
}

/// The messages of one key press, as the web app's `sendKey` has them. `code` is where the key sits
/// on the keyboard (`KeyboardEvent.code`), where that is known. Empty for a key the device does not
/// hear: with ⌘ that is every one but R, which reloads an app on a simulator.
#[must_use]
pub fn key(protocol: Protocol, key: &Key, code: Option<&str>, held: Held) -> Vec<String> {
    let reload = matches!(key, Key::Text(text) if text.eq_ignore_ascii_case("r"));
    if held.meta && !reload && code != Some("KeyR") {
        return Vec::new();
    }
    match protocol {
        Protocol::Sim => sim_key(key, code, held),
        Protocol::Emu => emu_key(key, held),
    }
}

fn hid(usage: u8, down: bool) -> String {
    let kind = if down { "down" } else { "up" };
    tagged(KEY, &json!({"type": kind, "usage": usage}))
}

/// A key down and up, with the modifiers around it.
fn pressed(usage: u8, shift: bool, held: Held) -> Vec<String> {
    let around = [
        (held.control, CONTROL),
        (shift, SHIFT),
        (held.alt, ALT),
        (held.meta, META),
        (held.alt_graph, ALT_GRAPH),
    ];
    let around = around.iter().filter(|(down, _)| *down);
    let mut messages: Vec<String> = around.clone().map(|(_, one)| hid(*one, true)).collect();
    messages.extend([hid(usage, true), hid(usage, false)]);
    messages.extend(around.rev().map(|(_, one)| hid(*one, false)));
    messages
}

/// The HID usage of the key in this place, as `hidUsageForCode` has it.
fn usage_of(code: &str) -> Option<u8> {
    let one = |prefix: &str| {
        let rest = code.strip_prefix(prefix)?.as_bytes();
        (rest.len() == 1).then(|| rest[0])
    };
    if let Some(letter @ b'A'..=b'Z') = one("Key") {
        return Some(0x04 + letter - b'A');
    }
    if let Some(digit @ b'1'..=b'9') = one("Digit") {
        return Some(0x1e + digit - b'1');
    }
    if let Some(digit @ b'1'..=b'9') = one("Numpad") {
        return Some(0x59 + digit - b'1');
    }
    Some(match code {
        "Digit0" => 0x27,
        "Enter" => 0x28,
        "Escape" => 0x29,
        "Backspace" => 0x2a,
        "Tab" => 0x2b,
        "Space" => 0x2c,
        "Minus" => 0x2d,
        "Equal" => 0x2e,
        "BracketLeft" => 0x2f,
        "BracketRight" => 0x30,
        "Backslash" => 0x31,
        "Semicolon" => 0x33,
        "Quote" => 0x34,
        "Backquote" => 0x35,
        "Comma" => 0x36,
        "Period" => 0x37,
        "Slash" => 0x38,
        "Delete" => 0x4c,
        "ArrowRight" => 0x4f,
        "ArrowLeft" => 0x50,
        "ArrowDown" => 0x51,
        "ArrowUp" => 0x52,
        "NumpadDivide" => 0x54,
        "NumpadMultiply" => 0x55,
        "NumpadSubtract" => 0x56,
        "NumpadAdd" => 0x57,
        "NumpadEnter" => 0x58,
        "Numpad0" => 0x62,
        "NumpadDecimal" => 0x63,
        "NumpadEqual" => 0x67,
        "ControlLeft" => CONTROL,
        "ShiftLeft" => SHIFT,
        "AltLeft" => ALT,
        "MetaLeft" => META,
        "ControlRight" => 0xe4,
        "ShiftRight" => 0xe5,
        "AltRight" => ALT_GRAPH,
        "MetaRight" => 0xe7,
        _ => return None,
    })
}

/// serve-sim takes HID codes only. They say where a key is, so the simulator's own layout says
/// what it types; where the place is not known, the key of a US keyboard that types the character
/// is sent, and what such a keyboard cannot type is not.
fn sim_key(key: &Key, code: Option<&str>, held: Held) -> Vec<String> {
    if let Some(usage) = code.and_then(usage_of) {
        return pressed(usage, held.shift, held);
    }
    let usage = match key {
        Key::Text(text) => {
            let keys = text.chars().filter_map(typed);
            return keys
                .flat_map(|(usage, shift)| pressed(usage, shift, held))
                .collect();
        }
        Key::Enter => 0x28,
        Key::Escape => 0x29,
        Key::Backspace => 0x2a,
        Key::Tab => 0x2b,
        Key::Delete => 0x4c,
        Key::Right => 0x4f,
        Key::Left => 0x50,
        Key::Down => 0x51,
        Key::Up => 0x52,
        Key::Home | Key::End | Key::PageUp | Key::PageDown => return Vec::new(),
    };
    pressed(usage, held.shift, held)
}

/// The key of a US keyboard that types this, and whether with Shift.
fn typed(c: char) -> Option<(u8, bool)> {
    const PLAIN: &str = "-=[]\\;'`,./";
    const SHIFTED: &str = "_+{}|:\"~<>?";
    /// The codes of those, in order. 0x32 is a key that US keyboards do not have.
    const CODES: [u8; 11] = [
        0x2d, 0x2e, 0x2f, 0x30, 0x31, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38,
    ];
    const DIGITS: &str = "1234567890";
    const ABOVE: &str = "!@#$%^&*()";
    let digit = |index: usize| u8::try_from(index).ok().map(|index| 0x1e + index);
    let of = |row: &str| row.chars().position(|one| one == c);
    if c.is_ascii_alphabetic() {
        let letter = u8::try_from(c.to_ascii_lowercase()).ok()?;
        return Some((0x04 + letter - b'a', c.is_ascii_uppercase()));
    }
    match c {
        ' ' => Some((0x2c, false)),
        '\n' => Some((0x28, false)),
        _ => (of(DIGITS).and_then(digit).map(|usage| (usage, false)))
            .or_else(|| of(ABOVE).and_then(digit).map(|usage| (usage, true)))
            .or_else(|| of(PLAIN).map(|index| (CODES[index], false)))
            .or_else(|| of(SHIFTED).map(|index| (CODES[index], true))),
    }
}

/// serve-emu takes keycodes for the keys with a name, and text; a chord types nothing.
fn emu_key(key: &Key, held: Held) -> Vec<String> {
    let code = match key {
        Key::Text(_) if held.control || held.meta => return Vec::new(),
        Key::Text(text) => return self::text(Protocol::Emu, text),
        Key::Escape => return vec![plain(&json!({"type": "back"}))],
        Key::Up => 19,
        Key::Down => 20,
        Key::Left => 21,
        Key::Right => 22,
        Key::Tab => 61,
        Key::Enter => 66,
        Key::Backspace => 67,
        Key::Delete => 112,
        Key::Home => 122,
        Key::End => 123,
        Key::PageUp => 92,
        Key::PageDown => 93,
    };
    vec![plain(&json!({"type": "key", "keycode": code}))]
}

/// A dead key on a simulator: it types nothing here, but the simulator's own layout composes it
/// with the key after it, as the web app's `sendKey` lets it. Empty for a key that types no
/// character (an arrow, a modifier) and for an emulator, which takes the composed character.
#[must_use]
pub fn dead_key(protocol: Protocol, code: &str, held: Held) -> Vec<String> {
    match usage_of(code) {
        Some(usage @ (0x04..=0x27 | 0x2d..=0x38)) if protocol == Protocol::Sim => {
            pressed(usage, held.shift, held)
        }
        _ => Vec::new(),
    }
}

/// Pasted text, which only serve-emu takes.
#[must_use]
pub fn text(protocol: Protocol, text: &str) -> Vec<String> {
    if protocol == Protocol::Sim {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut chunk = String::new();
    for character in text.chars() {
        if chunk.len() + character.len_utf8() > TEXT_BYTES {
            chunks.push(std::mem::take(&mut chunk));
            if chunks.len() >= TEXT_MESSAGES {
                break;
            }
        }
        chunk.push(character);
    }
    if !chunk.is_empty() && chunks.len() < TEXT_MESSAGES {
        chunks.push(chunk);
    }
    let message = |text: String| plain(&json!({"type": "text", "text": text}));
    chunks.into_iter().map(message).collect()
}

/// Turns an iOS simulator a quarter further.
#[must_use]
pub fn rotate(screen: Option<Screen>) -> String {
    let now = screen.map_or_else(Orientation::default, |screen| screen.orientation);
    tagged(ORIENTATION, &json!({"orientation": now.next().wire()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sideways() -> Screen {
        Screen::read(&json!({"width": 390, "height": 844, "orientation": "landscape_left"}))
            .expect("a screen")
    }

    #[test]
    fn a_touch_on_a_turned_ios_screen_lands_in_the_upright_framebuffer() {
        let at = |screen| {
            touch(
                Protocol::Sim,
                Platform::Ios,
                screen,
                Touch::Begin,
                (0.25, 0.5),
            )
        };
        assert_eq!(at(None), "\u{3}{\"type\":\"begin\",\"x\":0.25,\"y\":0.5}");
        assert_eq!(
            at(Some(sideways())),
            "\u{3}{\"type\":\"begin\",\"x\":0.5,\"y\":0.75}"
        );
        // Android turns its own picture.
        assert_eq!(
            touch(
                Protocol::Emu,
                Platform::Android,
                Some(sideways()),
                Touch::End,
                (0.25, 0.5)
            ),
            "{\"type\":\"touch\",\"action\":\"up\",\"x\":0.25,\"y\":0.5}"
        );
    }

    fn plainly(protocol: Protocol, one: &Key) -> Vec<String> {
        key(protocol, one, None, Held::default())
    }

    #[test]
    fn keys_become_what_each_platform_reads() {
        let capital = plainly(Protocol::Sim, &Key::Text("A".into()));
        assert_eq!(
            capital,
            [
                "\u{6}{\"type\":\"down\",\"usage\":225}",
                "\u{6}{\"type\":\"down\",\"usage\":4}",
                "\u{6}{\"type\":\"up\",\"usage\":4}",
                "\u{6}{\"type\":\"up\",\"usage\":225}",
            ]
        );
        assert_eq!(typed('0'), Some((0x27, false)));
        assert_eq!(typed('!'), Some((0x1e, true)));
        assert_eq!(typed('?'), Some((0x38, true)));
        assert_eq!(typed('é'), None);
        assert_eq!(
            plainly(Protocol::Emu, &Key::Escape),
            ["{\"type\":\"back\"}"]
        );
        assert_eq!(
            plainly(Protocol::Emu, &Key::Enter),
            ["{\"type\":\"key\",\"keycode\":66}"]
        );
    }

    #[test]
    fn modifiers_go_with_their_key_and_command_keeps_all_but_reload() {
        let control = Held {
            control: true,
            ..Held::default()
        };
        let command = Held {
            meta: true,
            ..Held::default()
        };
        let a = Key::Text("a".into());
        assert_eq!(
            key(Protocol::Sim, &a, Some("KeyQ"), control),
            [
                hid(CONTROL, true),
                hid(0x14, true),
                hid(0x14, false),
                hid(CONTROL, false)
            ]
        );
        assert!(key(Protocol::Emu, &a, None, control).is_empty());
        assert_eq!(
            key(Protocol::Emu, &Key::Left, None, control),
            ["{\"type\":\"key\",\"keycode\":21}"]
        );
        assert!(key(Protocol::Sim, &a, Some("KeyA"), command).is_empty());
        let r = Key::Text("r".into());
        assert_eq!(key(Protocol::Sim, &r, Some("KeyR"), command).len(), 4);
        assert!(key(Protocol::Emu, &r, Some("KeyR"), command).is_empty());
    }

    #[test]
    fn the_places_and_names_of_keys_are_the_web_apps() {
        /// Made by `tests/upstream/device_keys.mjs`.
        const EXPECTED: &str = include_str!("../../tests/upstream/expected/device_keys.json");
        let expected: Value = serde_json::from_str(EXPECTED).expect("JSON");
        for pair in expected["hid"].as_array().expect("codes") {
            let code = pair[0].as_str().expect("a code");
            assert_eq!(usage_of(code).map(u64::from), pair[1].as_u64(), "{code}");
        }
        let names = [
            ("ArrowUp", Key::Up),
            ("ArrowDown", Key::Down),
            ("ArrowLeft", Key::Left),
            ("ArrowRight", Key::Right),
            ("Tab", Key::Tab),
            ("Enter", Key::Enter),
            ("Backspace", Key::Backspace),
            ("Delete", Key::Delete),
            ("Home", Key::Home),
            ("End", Key::End),
            ("PageUp", Key::PageUp),
            ("PageDown", Key::PageDown),
        ];
        let android = expected["android"].as_object().expect("names");
        assert_eq!(android.len(), names.len());
        for (name, one) in names {
            let message = json!({"type": "key", "keycode": android[name]});
            assert_eq!(plainly(Protocol::Emu, &one), [plain(&message)], "{name}");
        }
    }

    #[test]
    fn only_a_key_that_types_a_character_is_a_dead_key() {
        let held = Held::default();
        assert_eq!(dead_key(Protocol::Sim, "Quote", held).len(), 2);
        assert_eq!(
            dead_key(Protocol::Sim, "ArrowUp", held),
            Vec::<String>::new()
        );
        assert_eq!(
            dead_key(Protocol::Sim, "ShiftLeft", held),
            Vec::<String>::new()
        );
        assert_eq!(dead_key(Protocol::Emu, "Quote", held), Vec::<String>::new());
    }

    #[test]
    fn a_long_paste_goes_in_pieces() {
        let pasted = "é".repeat(200);
        let messages = text(Protocol::Emu, &pasted);
        assert_eq!(messages.len(), 2);
        assert!(text(Protocol::Sim, &pasted).is_empty());
    }

    #[test]
    fn the_buttons_and_the_rotation() {
        assert_eq!(button(Protocol::Sim, Platform::Ios, Button::Back), None);
        assert_eq!(
            button(Protocol::Emu, Platform::Android, Button::Back).as_deref(),
            Some("{\"type\":\"back\"}")
        );
        assert_eq!(
            rotate(Some(sideways())),
            "\u{7}{\"orientation\":\"portrait_upside_down\"}"
        );
    }
}
