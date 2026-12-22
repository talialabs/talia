//! Keys as Playwright's keyboard presses them (`Keyboard` of its `input.ts`),
//! from its own table of a US layout.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Value, json};

use super::tab::Tab;
use crate::cdp::CdpError;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Key {
    key: String,
    key_code_without_location: u32,
    code: String,
    text: String,
    location: u32,
    shifted: Option<Box<Key>>,
}

static LAYOUT: LazyLock<HashMap<String, Key>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../data/keyboard_layout.json")).unwrap_or_default()
});

/// The modifiers a key can be pressed with, and their bits.
const MODIFIERS: [(&str, u32); 4] = [("Alt", 1), ("Control", 2), ("Meta", 4), ("Shift", 8)];
const SHIFT: u32 = 8;

fn bit(key: &str) -> u32 {
    MODIFIERS
        .iter()
        .find(|(name, _)| *name == key)
        .map_or(0, |&(_, bit)| bit)
}

/// `ControlOrMeta+A` as its keys; a `+` with nothing before it is the key.
fn split(combination: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut building = String::new();
    for char in combination.chars() {
        if char == '+' && !building.is_empty() {
            keys.push(std::mem::take(&mut building));
        } else {
            building.push(char);
        }
    }
    keys.push(building);
    keys
}

/// The key of a name, as it is with `held` modifiers down.
fn described(name: &str, held: u32) -> Option<Key> {
    let name = match name {
        "ControlOrMeta" if cfg!(target_os = "macos") => "Meta",
        "ControlOrMeta" => "Control",
        name => name,
    };
    let key = LAYOUT.get(name)?;
    let mut key = match &key.shifted {
        Some(shifted) if held & SHIFT != 0 => (**shifted).clone(),
        _ => key.clone(),
    };
    // With another modifier down a key types nothing.
    if held & !SHIFT != 0 {
        key.text.clear();
    }
    Some(key)
}

/// Whether the layout has a key that types `char`.
pub(crate) fn has(char: &str) -> bool {
    LAYOUT.contains_key(char)
}

impl Tab {
    async fn key(&self, down: bool, key: &Key, held: u32) -> Result<(), CdpError> {
        let mut event = json!({
            "type": if down { if key.text.is_empty() { "rawKeyDown" } else { "keyDown" } } else { "keyUp" },
            "modifiers": held,
            "windowsVirtualKeyCode": key.key_code_without_location,
            "code": key.code,
            "key": key.key,
            "location": key.location,
            "isKeypad": key.location == 3,
        });
        if down {
            event["text"] = Value::from(key.text.as_str());
            event["unmodifiedText"] = Value::from(key.text.as_str());
        }
        self.call("Input.dispatchKeyEvent", event).await?;
        Ok(())
    }

    /// Presses a key, with the ones before its `+`es held. `None` for a key the
    /// layout does not have, with its name.
    pub(crate) async fn press(&self, combination: &str) -> Result<Result<(), String>, CdpError> {
        let names = split(combination);
        let mut held = 0;
        let mut pressed = Vec::new();
        for name in &names {
            let Some(key) = described(name, held) else {
                return Ok(Err(name.clone()));
            };
            held |= bit(&key.key);
            self.key(true, &key, held).await?;
            pressed.push(name);
        }
        for name in pressed.into_iter().rev() {
            if let Some(key) = described(name, held) {
                held &= !bit(&key.key);
                self.key(false, &key, held).await?;
            }
        }
        Ok(Ok(()))
    }

    pub(crate) async fn insert_text(&self, text: &str) -> Result<(), CdpError> {
        self.call("Input.insertText", json!({ "text": text }))
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_combination_is_split_at_its_pluses() {
        assert_eq!(split("Control+Shift+a"), ["Control", "Shift", "a"]);
        assert_eq!(split("Control++"), ["Control", "+"]);
        assert_eq!(split("+"), ["+"]);
    }

    #[test]
    fn a_held_modifier_changes_what_a_key_types() {
        let text = |name, held| described(name, held).map(|key| (key.key, key.text));
        let typed = |key: &str, text: &str| Some((key.to_owned(), text.to_owned()));
        assert_eq!(text("a", 0), typed("a", "a"));
        assert_eq!(text("KeyA", SHIFT), typed("A", "A"));
        assert_eq!(text("a", 2), typed("a", ""));
        assert_eq!(text("Enter", 0), typed("Enter", "\r"));
        assert_eq!(text("Enterr", 0), None);
    }
}
