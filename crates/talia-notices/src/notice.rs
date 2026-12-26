//! What a notice says. The page's service worker reads it
//! (`docs/design/as-built/talia-connect.md`, "Notices on the phone").

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Serialize;
use sha2::{Digest as _, Sha256};

use crate::awareness::Phase;

const LONGEST: usize = 120;
/// A `Topic` has at most 32 characters.
const TOPIC: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    Approval,
    Input,
    Finished,
    Failed,
    Test,
}

impl Kind {
    pub(crate) fn of(phase: Phase) -> Option<Self> {
        Some(match phase {
            Phase::Working => return None,
            Phase::Approval => Self::Approval,
            Phase::Input => Self::Input,
            Phase::Finished => Self::Finished,
            Phase::Failed => Self::Failed,
        })
    }

    /// `statusForPhase` (`agentActivityAggregate.ts`).
    fn status(self) -> &'static str {
        match self {
            Self::Approval => "Approval",
            Self::Input => "Input",
            Self::Finished => "Done",
            Self::Failed => "Failed",
            Self::Test => "Test",
        }
    }
}

/// No `Debug`: it holds what the person called their thread.
#[derive(Clone)]
pub(crate) struct Notice {
    pub thread: Option<String>,
    pub kind: Kind,
    /// An end is not told any more after this time.
    pub until: Option<i64>,
    title: String,
    line: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Message<'a> {
    v: u8,
    environment_id: &'a str,
    thread_id: Option<&'a str>,
    kind: Kind,
    title: &'a str,
    line: &'a str,
}

/// Characters that turn the text around them, or that nobody sees.
fn is_hidden(char: char) -> bool {
    char.is_control()
        || matches!(
            char,
            '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}

/// One line of plain text that is not too long.
fn plain(text: &str) -> String {
    let text = text.replace(is_hidden, " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let text = words.join(" ");
    if text.chars().count() <= LONGEST {
        return text;
    }
    let mut cut: String = text.chars().take(LONGEST - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

impl Notice {
    pub(crate) fn of(
        thread: &str,
        kind: Kind,
        until: Option<i64>,
        title: &str,
        project: &str,
    ) -> Self {
        Self {
            thread: Some(thread.to_owned()),
            kind,
            until,
            title: plain(title),
            line: plain(&format!("{}: {project}", kind.status())),
        }
    }

    pub(crate) fn test() -> Self {
        Self {
            thread: None,
            kind: Kind::Test,
            until: None,
            title: "Talia".to_owned(),
            line: "Notices work on this device.".to_owned(),
        }
    }

    pub(crate) fn message(&self, environment_id: &str) -> Option<Vec<u8>> {
        let message = Message {
            v: 1,
            environment_id,
            thread_id: self.thread.as_deref(),
            kind: self.kind,
            title: &self.title,
            line: &self.line,
        };
        talia_json::to_vec(&message).ok()
    }

    /// The same for each notice of a thread, and says nothing of it.
    pub(crate) fn topic(&self, environment_id: &str) -> Option<String> {
        let named = format!("{environment_id}\0{}", self.thread.as_ref()?);
        let mut topic = URL_SAFE_NO_PAD.encode(Sha256::digest(named));
        topic.truncate(TOPIC);
        Some(topic)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn a_notice_says_which_thread_and_what_and_no_more() {
        let notice = Notice::of("t1", Kind::Approval, None, "A \"title\"", "Project");
        let said: Value = serde_json::from_slice(&notice.message("e1").unwrap()).unwrap();
        let expected = json!({
            "v": 1, "environmentId": "e1", "threadId": "t1", "kind": "approval",
            "title": "A \"title\"", "line": "Approval: Project",
        });
        assert_eq!(said, expected);
        let test: Value = serde_json::from_slice(&Notice::test().message("e1").unwrap()).unwrap();
        assert_eq!(
            (&test["kind"], &test["threadId"]),
            (&json!("test"), &Value::Null)
        );
        assert_eq!(Notice::test().topic("e1"), None);
    }

    #[test]
    fn a_topic_is_the_threads_and_the_machines() {
        let topic = |environment: &str, thread: &str, kind| {
            let topic = Notice::of(thread, kind, None, "x", "y").topic(environment);
            topic.unwrap()
        };
        let one = topic("e1", "t1", Kind::Input);
        assert_eq!(one.len(), 32);
        assert_eq!(one, topic("e1", "t1", Kind::Failed));
        assert_ne!(one, topic("e1", "t2", Kind::Input));
        assert_ne!(one, topic("e2", "t1", Kind::Input));
    }

    #[test]
    fn a_long_or_odd_title_is_one_short_line() {
        assert_eq!(plain("a\nb\u{202e}c\t\u{7} d "), "a b c d");
        let long = plain(&"é".repeat(500));
        assert_eq!(long.chars().count(), LONGEST);
        assert!(long.ends_with('…'));
        // The longest that there can be, with what JSON makes longer.
        let wide = "\"".repeat(500);
        let notice = Notice::of(&"t".repeat(300), Kind::Input, None, &wide, &wide);
        let message = notice.message(&"e".repeat(300)).unwrap();
        assert!(message.len() < crate::seal::LARGEST);
    }
}
