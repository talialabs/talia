//! The keys of the server's keyboard (a US one) as the engines' own systems number them.

use serde_json::Value;

const ALT: u8 = 1;
const CONTROL: u8 = 2;
const META: u8 = 4;
const SHIFT: u8 = 8;

/// What a Mac does with a key by its menu, which a page's key does not go through. Copying and
/// pasting are left out, as upstream does: the clipboard is the person's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacEdit {
    SelectAll,
    Undo,
    Redo,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub is_down: bool,
    /// Alt 1, Control 2, Meta 4, Shift 8.
    pub modifiers: u8,
    /// The web's name for what it does, a sign or a word such as `Enter`.
    pub key: String,
    /// What it types.
    pub text: String,
    /// The Mac's number of the key.
    pub mac: u16,
    /// The number of the key under X and Wayland, and GDK's name for it where it types nothing.
    pub linux: u16,
    pub gdk: &'static str,
}

/// The web's name of a key, its number on a Mac, its number for the kernel, and GDK's name.
#[rustfmt::skip]
const KEYS: &[(&str, u16, u16, &str)] = &[
    ("Escape", 53, 1, "Escape"), ("Digit1", 18, 2, ""), ("Digit2", 19, 3, ""), ("Digit3", 20, 4, ""),
    ("Digit4", 21, 5, ""), ("Digit5", 23, 6, ""), ("Digit6", 22, 7, ""), ("Digit7", 26, 8, ""),
    ("Digit8", 28, 9, ""), ("Digit9", 25, 10, ""), ("Digit0", 29, 11, ""), ("Minus", 27, 12, ""),
    ("Equal", 24, 13, ""), ("Backspace", 51, 14, "BackSpace"), ("Tab", 48, 15, "Tab"),
    ("KeyQ", 12, 16, ""), ("KeyW", 13, 17, ""), ("KeyE", 14, 18, ""), ("KeyR", 15, 19, ""),
    ("KeyT", 17, 20, ""), ("KeyY", 16, 21, ""), ("KeyU", 32, 22, ""), ("KeyI", 34, 23, ""),
    ("KeyO", 31, 24, ""), ("KeyP", 35, 25, ""), ("BracketLeft", 33, 26, ""), ("BracketRight", 30, 27, ""),
    ("Enter", 36, 28, "Return"), ("ControlLeft", 59, 29, "Control_L"), ("KeyA", 0, 30, ""),
    ("KeyS", 1, 31, ""), ("KeyD", 2, 32, ""), ("KeyF", 3, 33, ""), ("KeyG", 5, 34, ""),
    ("KeyH", 4, 35, ""), ("KeyJ", 38, 36, ""), ("KeyK", 40, 37, ""), ("KeyL", 37, 38, ""),
    ("Semicolon", 41, 39, ""), ("Quote", 39, 40, ""), ("Backquote", 50, 41, ""),
    ("ShiftLeft", 56, 42, "Shift_L"), ("Backslash", 42, 43, ""), ("KeyZ", 6, 44, ""), ("KeyX", 7, 45, ""),
    ("KeyC", 8, 46, ""), ("KeyV", 9, 47, ""), ("KeyB", 11, 48, ""), ("KeyN", 45, 49, ""),
    ("KeyM", 46, 50, ""), ("Comma", 43, 51, ""), ("Period", 47, 52, ""), ("Slash", 44, 53, ""),
    ("ShiftRight", 60, 54, "Shift_R"), ("NumpadMultiply", 67, 55, "KP_Multiply"), ("AltLeft", 58, 56, "Alt_L"),
    ("Space", 49, 57, "space"), ("CapsLock", 57, 58, "Caps_Lock"), ("F1", 122, 59, "F1"),
    ("F2", 120, 60, "F2"), ("F3", 99, 61, "F3"), ("F4", 118, 62, "F4"), ("F5", 96, 63, "F5"),
    ("F6", 97, 64, "F6"), ("F7", 98, 65, "F7"), ("F8", 100, 66, "F8"), ("F9", 101, 67, "F9"),
    ("F10", 109, 68, "F10"), ("Numpad7", 89, 71, "KP_7"), ("Numpad8", 91, 72, "KP_8"),
    ("Numpad9", 92, 73, "KP_9"), ("NumpadSubtract", 78, 74, "KP_Subtract"), ("Numpad4", 86, 75, "KP_4"),
    ("Numpad5", 87, 76, "KP_5"), ("Numpad6", 88, 77, "KP_6"), ("NumpadAdd", 69, 78, "KP_Add"),
    ("Numpad1", 83, 79, "KP_1"), ("Numpad2", 84, 80, "KP_2"), ("Numpad3", 85, 81, "KP_3"),
    ("Numpad0", 82, 82, "KP_0"), ("NumpadDecimal", 65, 83, "KP_Decimal"), ("F11", 103, 87, "F11"),
    ("F12", 111, 88, "F12"), ("NumpadEnter", 76, 96, "KP_Enter"), ("ControlRight", 62, 97, "Control_R"),
    ("NumpadDivide", 75, 98, "KP_Divide"), ("AltRight", 61, 100, "Alt_R"), ("Home", 115, 102, "Home"),
    ("ArrowUp", 126, 103, "Up"), ("PageUp", 116, 104, "Page_Up"), ("ArrowLeft", 123, 105, "Left"),
    ("ArrowRight", 124, 106, "Right"), ("End", 119, 107, "End"), ("ArrowDown", 125, 108, "Down"),
    ("PageDown", 121, 109, "Page_Down"), ("Insert", 114, 110, "Insert"), ("Delete", 117, 111, "Delete"),
    ("MetaLeft", 55, 125, "Super_L"), ("MetaRight", 54, 126, "Super_R"), ("ContextMenu", 110, 127, "Menu"),
];

impl Key {
    /// Of an `Input.dispatchKeyEvent`; none for a key that no engine here would know.
    pub(super) fn read(given: &Value) -> Option<Self> {
        let text = |name: &str| given[name].as_str().unwrap_or_default();
        let is_down = match text("type") {
            "keyDown" | "rawKeyDown" => true,
            "keyUp" => false,
            _ => return None,
        };
        let (_, mac, linux, gdk) = KEYS.iter().find(|(code, ..)| *code == text("code"))?;
        let modifiers = given["modifiers"].as_u64().unwrap_or_default() & 15;
        Some(Self {
            is_down,
            modifiers: u8::try_from(modifiers).unwrap_or_default(),
            key: text("key").to_owned(),
            text: text("text").to_owned(),
            mac: *mac,
            linux: linux + 8,
            gdk,
        })
    }

    #[must_use]
    pub fn mac_edit(&self) -> Option<MacEdit> {
        let is_shifted = match self.modifiers {
            META => false,
            held if held == META | SHIFT => true,
            _ => return None,
        };
        match (self.mac, is_shifted) {
            _ if !self.is_down => None,
            (0, false) => Some(MacEdit::SelectAll),
            (6, false) => Some(MacEdit::Undo),
            (6, true) => Some(MacEdit::Redo),
            _ => None,
        }
    }

    #[must_use]
    pub fn holds(&self) -> [bool; 4] {
        [ALT, CONTROL, META, SHIFT].map(|one| self.modifiers & one != 0)
    }
}
