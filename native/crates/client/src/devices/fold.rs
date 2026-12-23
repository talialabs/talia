//! A folding Android emulator: what the hub says of its hinge, and how it is folded (the web
//! app's `device/deviceFold.ts`, GET and POST of `serve-emu/api/fold`).

use serde_json::{Value, json};

use super::{Target, component, hub};

/// What the hub says of the hinge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fold {
    /// The device folds.
    pub supported: bool,
    /// `None` where the hub does not say, or says `half_opened`, `flipped` or `tent`, which
    /// neither button makes.
    pub posture: Option<Posture>,
}

/// The two postures that the buttons make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Posture {
    Closed,
    Opened,
}

impl Posture {
    fn wire(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Opened => "opened",
        }
    }
}

impl Fold {
    /// `None` for an answer that is not `parseFold`'s.
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        if value["ok"] != Value::Bool(true) || !value["fold"].is_object() {
            return None;
        }
        let fold = &value["fold"];
        let posture = match &fold["posture"] {
            Value::Null => None,
            Value::String(word) => match word.as_str() {
                "closed" => Some(Posture::Closed),
                "opened" => Some(Posture::Opened),
                "half_opened" | "flipped" | "tent" => None,
                _ => return None,
            },
            _ => return None,
        };
        let angle = &fold["hingeAngle"];
        if !(angle.is_null() || angle.is_number()) {
            return None;
        }
        Some(Self {
            supported: fold["supported"].as_bool()?,
            posture,
        })
    }
}

fn path(target: &Target) -> String {
    let query = format!("device={}&", component(&target.device));
    hub::path(super::Platform::Android, "/api/fold", &query, target)
}

/// Asked until the hub answers, every three seconds.
#[must_use]
pub fn read(target: &Target) -> hub::Follow {
    hub::Follow::Read(path(target))
}

/// Told once: the hub's new word, or `{"error": …}`.
#[must_use]
pub fn set(target: &Target, posture: Posture) -> hub::Follow {
    let body = json!({"posture": posture.wire()}).to_string();
    hub::Follow::Post(path(target), body)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_the_web_apps_answer_is_read() {
        let fold = |posture: Value, angle: Value| {
            Fold::read(&json!({"ok": true,
                "fold": {"supported": true, "posture": posture, "hingeAngle": angle}}))
        };
        let closed = fold(json!("closed"), json!(0)).expect("a fold");
        assert_eq!(closed.posture, Some(Posture::Closed));
        assert_eq!(fold(json!("tent"), json!(null)).expect("one").posture, None);
        assert_eq!(fold(json!("shut"), json!(0)), None);
        assert_eq!(fold(json!("closed"), json!("0")), None);
        assert_eq!(Fold::read(&json!({"ok": false})), None);
    }
}
