//! Keys as the program inside knows them: by their place on a US keyboard, which is also the
//! keyboard map it is given. A sign that has no place there gets a key of its own.

use std::fmt::Write as _;

/// Modifiers in the order of the map: Shift, Control, Alt and the logo key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub logo: bool,
}

impl Held {
    /// As the map numbers them.
    #[must_use]
    pub(crate) fn mask(self) -> u32 {
        u32::from(self.shift)
            | u32::from(self.ctrl) << 2
            | u32::from(self.alt) << 3
            | u32::from(self.logo) << 6
    }
}

/// The first key of those that are made for a sign no US key types.
const OWN: u32 = 400;
/// So many there are at once; then they are used again, the oldest first.
const MOST: usize = 64;

/// The keyboard: the US one of `xkeyboard-config`, which every program with a window needs, and
/// keys of its own for other signs.
#[derive(Debug, Default)]
pub(crate) struct Board {
    own: Vec<char>,
    next: usize,
}

impl Board {
    /// The key that types this and whether Shift is held for it; the last is whether the map
    /// changed for it.
    pub(crate) fn key(&mut self, sign: char) -> (u32, bool, bool) {
        if let Some((key, shift)) = of_sign(sign) {
            return (key, shift, false);
        }
        let place = |at: usize| OWN + u32::try_from(at).unwrap_or(0);
        if let Some(at) = self.own.iter().position(|one| *one == sign) {
            return (place(at), false, false);
        }
        let at = self.next;
        if at < self.own.len() {
            self.own[at] = sign;
        } else {
            self.own.push(sign);
        }
        self.next = (at + 1) % MOST;
        (place(at), false, true)
    }

    /// As xkbcommon reads it. A key has the number of Linux plus eight there.
    pub(crate) fn map(&self) -> String {
        let (mut codes, mut signs) = (String::new(), String::new());
        for (at, sign) in self.own.iter().enumerate() {
            let code = OWN + 8 + u32::try_from(at).unwrap_or(0);
            // Writing to a string does not fail.
            let _ = write!(codes, " <T{at:03}> = {code};");
            let _ = write!(
                signs,
                " key <T{at:03}> {{ [ U{:04X} ] }};",
                u32::from(*sign)
            );
        }
        format!(
            "xkb_keymap {{\n\
             xkb_keycodes {{ include \"evdev+aliases(qwerty)\"{codes} }};\n\
             xkb_types {{ include \"complete\" }};\n\
             xkb_compat {{ include \"complete\" }};\n\
             xkb_symbols {{ include \"pc+us+inet(evdev)\"{signs} }};\n\
             }};\n"
        )
    }
}

const ROWS: [(u32, &str, &str); 5] = [
    (2, "1234567890-=", "!@#$%^&*()_+"),
    (16, "qwertyuiop[]", "QWERTYUIOP{}"),
    (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
    (43, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
    (57, " ", " "),
];

fn of_sign(sign: char) -> Option<(u32, bool)> {
    ROWS.iter().find_map(|(first, plain, shifted)| {
        let at = |row: &str| row.chars().position(|one| one == sign);
        let place = |at: usize| first + u32::try_from(at).unwrap_or(0);
        match at(plain) {
            Some(at) => Some((place(at), false)),
            None => at(shifted).map(|at| (place(at), true)),
        }
    })
}

/// A key by its name in the web's `KeyboardEvent.key`.
#[must_use]
pub(crate) fn of_name(name: &str) -> Option<u32> {
    Some(match name {
        "Escape" => 1,
        "Backspace" => 14,
        "Tab" => 15,
        "Enter" => 28,
        "Home" => 102,
        "ArrowUp" => 103,
        "PageUp" => 104,
        "ArrowLeft" => 105,
        "ArrowRight" => 106,
        "End" => 107,
        "ArrowDown" => 108,
        "PageDown" => 109,
        "Insert" => 110,
        "Delete" => 111,
        "F11" => 87,
        "F12" => 88,
        _ => {
            let number: u32 = name.strip_prefix('F')?.parse().ok()?;
            (1..=10).contains(&number).then_some(58 + number)?
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_found_by_what_they_type_and_by_their_name() {
        // `linux/input-event-codes.h`: KEY_1, KEY_A, KEY_GRAVE, KEY_BACKSLASH, KEY_Z, KEY_SLASH.
        for (sign, key) in [
            ('1', (2, false)),
            ('a', (30, false)),
            ('~', (41, true)),
            ('|', (43, true)),
            ('Z', (44, true)),
            ('/', (53, false)),
            (' ', (57, false)),
        ] {
            assert_eq!(of_sign(sign), Some(key), "{sign}");
        }
        assert_eq!((of_name("F5"), of_name("F12")), (Some(63), Some(88)));
        assert_eq!((of_name("F13"), of_name("Hyper")), (None, None));
    }

    #[test]
    fn a_sign_of_another_keyboard_gets_a_key() {
        let mut board = Board::default();
        assert_eq!(board.key('q'), (16, false, false));
        assert_eq!(board.key('ж'), (400, false, true));
        assert_eq!(board.key('é'), (401, false, true));
        assert_eq!(board.key('ж'), (400, false, false));
        let map = board.map();
        assert!(map.contains("<T000> = 408; <T001> = 409;"), "{map}");
        assert!(map.contains("key <T000> { [ U0436 ] };"), "{map}");
        for sign in ('一'..).take(MOST) {
            board.key(sign);
        }
        assert_eq!(board.own.len(), MOST);
        assert_eq!(board.key('ж'), (402, false, true));
    }
}
