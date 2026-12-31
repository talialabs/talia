//! The keys that do the same (`components/ui/kbd.tsx`), one cap for each, as the tooltip draws them:
//! for a line that says what a key does. Behind the words of a button they are the button's own
//! (`shortcut`), and in a tooltip `help_keys`.
//!
//! The keys that are held are signs on a Mac and words elsewhere; Enter, Esc and the others are words
//! everywhere, as in the web app. The caller has them so already, from the binding
//! (`shortcuts::page::caps`).

use rune::tok::TextStyle;
use rune::{El, row, text};

use crate::Paint;
use crate::values::{BADGE, KBD, KEY_GAP, KEY_GROUND, KEY_HIGH, KEY_PAD, MEDIUM, TIP_TEXT};

/// The keys that are held, as a Mac writes them.
const HELD: [char; 4] = ['⌃', '⌥', '⇧', '⌘'];

#[derive(Clone)]
pub struct Keys {
    caps: Vec<String>,
    alone: bool,
}

impl Keys {
    /// One cap for each of these. A whole binding may stand in one, where a row has little room.
    pub fn new<K: Into<String>>(caps: impl IntoIterator<Item = K>) -> Self {
        Self {
            caps: caps.into_iter().map(Into::into).collect(),
            alone: false,
        }
    }

    /// They stand by themselves on a page, and not in a control or in what floats: the corner is the
    /// badge's.
    #[must_use]
    pub fn alone(self) -> Self {
        Self {
            alone: true,
            ..self
        }
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let corner = if self.alone { BADGE } else { KBD };
        let style = TextStyle::new(TIP_TEXT, MEDIUM).lh(TIP_TEXT);
        // A binding that stands in one cap is said key by key too.
        let all: Vec<String> = self.caps.iter().flat_map(|cap| split(cap)).collect();
        let all: Vec<&str> = all.iter().map(|cap| spoken(cap)).collect();
        row()
            .role("img")
            .label(all.join(" "))
            .gap(KEY_GAP)
            .items_center()
            .children(self.caps.into_iter().map(|cap| {
                row()
                    .h(KEY_HIGH)
                    .min_w(KEY_HIGH)
                    .px(KEY_PAD)
                    .radius(corner)
                    .center()
                    .fill(paint.words.alpha(KEY_GROUND))
                    .child(text(cap).font(style).color(paint.muted))
                    // The name above says them all.
                    .a11y_hidden()
            }))
    }
}

/// The keys of a binding that is written in a line, "Ctrl+Shift+N" or "⇧⌘N": of one stroke, not of
/// several after each other. A plus at the end is the key.
fn split(binding: &str) -> Vec<String> {
    let mut caps = Vec::new();
    let mut cap = String::new();
    let mut letters = binding.chars().peekable();
    while let Some(letter) = letters.next() {
        let ends = letters.peek().is_none();
        if letter != '+' || ends {
            cap.push(letter);
        }
        if !cap.is_empty() && !ends && (letter == '+' || HELD.contains(&letter)) {
            caps.push(std::mem::take(&mut cap));
        }
    }
    caps.extend((!cap.is_empty()).then_some(cap));
    caps
}

/// The name of a key that is a sign, for who hears the screen.
fn spoken(cap: &str) -> &str {
    match cap {
        "⌃" => "Control",
        "⌥" => "Option",
        "⇧" => "Shift",
        "⌘" => "Command",
        "↑" => "Up",
        "↓" => "Down",
        "←" => "Left",
        "→" => "Right",
        "↵" | "⏎" => "Enter",
        // The key a Mac calls so, which is Backspace elsewhere.
        "⌫" => "Delete",
        "+" => "Plus",
        cap => cap,
    }
}
