//! What an MCP app's page and talia say to each other through the engine, the same on every system:
//! the script that runs before the app (`app.js`) stands where the web app's host stands.

use std::collections::VecDeque;

use rune::Waker;
use serde_json::{Value, json};

/// The longest thing an app says that is looked at. Its host takes less (`MAX_MESSAGE`) and says so.
const LONGEST: usize = 1024 * 1024;
/// What waits to be heard at most: more than that is no app, and it is ended.
const MOST: usize = 600;
const MOST_BYTES: usize = 8 * 1024 * 1024;

/// An app to be run.
pub struct Opened {
    /// Of its document, on this machine.
    pub address: String,
    /// The server of its tool declared that it writes the clipboard.
    pub copies: bool,
    /// It runs in the engine's sandbox. Without only where there is none, and the person is told.
    pub is_boxed: bool,
    /// What it stands on.
    pub ground: [u8; 3],
    /// The element that holds it, and has the keys.
    pub key: String,
    pub waker: Option<Waker>,
}

/// What comes from an app's page.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// Its document is new. The second time it is another one.
    Born,
    /// The document says that it is no more.
    Closed,
    /// The person has just pressed something in it.
    Pressed,
    /// And Escape.
    Escape,
    /// Nothing in it took a scroll of this much, down for positive numbers.
    Chain(f64),
    /// Text for the clipboard, to be answered with [`copied`].
    Copy { id: u64, text: String },
    /// To its host.
    App(Value),
}

/// The script that runs before the app, and the word that what comes from it starts with. The app
/// can take neither from it.
pub(crate) fn script(copies: bool) -> (String, String) {
    let secret = talia_native_client::client::random_word();
    let script = include_str!("app.js")
        .replace("__SECRET__", &secret)
        .replace("__COPIES__", if copies { "1" } else { "" });
    (script, secret)
}

/// What the page is to run to hear this from its host.
#[must_use]
pub fn tells(data: &Value) -> String {
    calls(&json!({ "data": data }))
}

/// Whether what it asked to copy was taken.
#[must_use]
pub fn copied(id: u64, ok: bool) -> String {
    calls(&json!({ "copied": id, "ok": ok }))
}

/// Words in quotes, never a script: whatever is in them is only read.
fn calls(message: &Value) -> String {
    format!("taliaSays({})", Value::from(message.to_string()))
}

/// What came and was not looked at yet.
#[derive(Debug, Default)]
pub(crate) struct Heard {
    secret: String,
    waits: VecDeque<Said>,
    /// What came since the last look, heard or not, and how long it was.
    came: usize,
    bytes: usize,
    is_flooded: bool,
}

impl Heard {
    pub(crate) fn new(secret: String) -> Self {
        Self {
            secret,
            ..Self::default()
        }
    }

    pub(crate) fn hear(&mut self, words: &str) {
        self.came += 1;
        self.bytes += words.len();
        if self.came > MOST || self.bytes > MOST_BYTES {
            self.is_flooded = true;
            self.waits.clear();
            return;
        }
        // Else a frame within the app, or the app itself past its host.
        let Some(words) = words.strip_prefix(self.secret.as_str()) else {
            return;
        };
        if words.len() > LONGEST {
            return;
        }
        self.waits.extend(said(words));
    }

    /// The engine says that another document is in the page: it need not have the script.
    pub(crate) fn left(&mut self) {
        self.waits.push_back(Said::Closed);
    }

    pub(crate) fn take(&mut self) -> Vec<Said> {
        (self.came, self.bytes) = (0, 0);
        self.waits.drain(..).collect()
    }

    pub(crate) fn is_flooded(&self) -> bool {
        self.is_flooded
    }
}

fn said(words: &str) -> Option<Said> {
    let (what, more) = words.split_once(' ')?;
    let mut more: Value = serde_json::from_str(more).ok()?;
    Some(match what {
        "born" => Said::Born,
        "closed" => Said::Closed,
        "pressed" => Said::Pressed,
        "escape" => Said::Escape,
        "chain" => Said::Chain(more.as_f64()?.clamp(-10_000.0, 10_000.0)),
        "copy" => Said::Copy {
            id: more["id"].as_u64()?,
            text: more["text"].as_str()?.to_owned(),
        },
        "app" => Said::App(more.take()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_script_is_heard_and_only_so_much() {
        let (script, secret) = script(true);
        assert!(script.contains(&secret) && !script.contains("__"));
        let mut heard = Heard::new(secret.clone());
        heard.hear(r#"pressed null"#);
        heard.hear(r#"wrong pressed null"#);
        heard.hear(&format!("{secret}pressed"));
        assert!(heard.take().is_empty());
        for words in [
            "born null",
            r#"app {"a":1}"#,
            "chain -3",
            r#"copy {"id":2,"text":"b"}"#,
        ] {
            heard.hear(&format!("{secret}{words}"));
        }
        let copy = Said::Copy {
            id: 2,
            text: "b".to_owned(),
        };
        let app = Said::App(json!({ "a": 1 }));
        assert_eq!(heard.take(), [Said::Born, app, Said::Chain(-3.0), copy]);
        assert!(!heard.is_flooded());
        // Also what is not listened to.
        for _ in 0..=MOST {
            heard.hear("from a frame");
        }
        assert!(heard.is_flooded() && heard.take().is_empty());
    }

    #[test]
    fn what_the_app_hears_is_words_and_never_a_script() {
        let hostile = json!({ "a": "\"); alert(1); (\"\n</script>" });
        let script = tells(&hostile);
        let inside = { script.strip_prefix("taliaSays(") }.and_then(|rest| rest.strip_suffix(')'));
        let words: String = serde_json::from_str(inside.expect("a call")).expect("one string");
        let told: Value = serde_json::from_str(&words).expect("JSON");
        assert_eq!(told["data"], hostile);
        assert!(!script.contains('\n'), "a line is a message to the program");
    }
}
