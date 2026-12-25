//! Keys as the program inside knows them: by their place on a US keyboard, which is also the
//! keyboard map it is given. What has no place there is given to it as text.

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

/// The map itself is in the files of `xkeyboard-config`, which every program with a window needs.
pub(crate) const MAP: &str = r#"xkb_keymap {
  xkb_keycodes { include "evdev+aliases(qwerty)" };
  xkb_types { include "complete" };
  xkb_compat { include "complete" };
  xkb_symbols { include "pc+us+inet(evdev)" };
};
"#;

const ROWS: [(u32, &str, &str); 5] = [
    (2, "1234567890-=", "!@#$%^&*()_+"),
    (16, "qwertyuiop[]", "QWERTYUIOP{}"),
    (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
    (43, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
    (57, " ", " "),
];

/// The key that types this, and whether Shift is held for it.
#[must_use]
pub fn of_text(text: &str) -> Option<(u32, bool)> {
    let mut signs = text.chars();
    let (sign, None) = (signs.next()?, signs.next()) else {
        return None;
    };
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
pub fn of_name(name: &str) -> Option<u32> {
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
        for (text, key) in [
            ("1", (2, false)),
            ("a", (30, false)),
            ("~", (41, true)),
            ("|", (43, true)),
            ("Z", (44, true)),
            ("/", (53, false)),
            (" ", (57, false)),
        ] {
            assert_eq!(of_text(text), Some(key), "{text}");
        }
        assert_eq!(of_text("ж"), None);
        assert_eq!(of_text("ab"), None);
        assert_eq!((of_name("F5"), of_name("F12")), (Some(63), Some(88)));
        assert_eq!((of_name("F13"), of_name("Hyper")), (None, None));
    }
}
