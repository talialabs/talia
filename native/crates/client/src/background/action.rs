//! What the user has to do for work that waits on them, in the agent's words (`userAction`, talia's
//! own addition to a background task). All of it is plain text that an agent wrote: a character
//! that a screen would not draw stands there by its name, and a link says where it really goes.

use serde_json::Value;
use url::{Position, Url};

use super::Shown;
use crate::approval_text;
use crate::time::Millis;

/// The most that is drawn of each, whatever a server lets through.
const SENTENCE: usize = 300;
const WHY: usize = 1_000;
const LABEL: usize = 40;
const STEPS: usize = 12;
const WORDS: usize = 500;
const COMMAND: usize = 4_000;
const CODE: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Action {
    /// One sentence: what to do.
    pub words: String,
    pub why: Option<String>,
    pub link: Option<Link>,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    pub words: String,
    /// To be copied and run by the user, never from here.
    pub command: Option<String>,
    /// To be compared or typed elsewhere.
    pub code: Option<String>,
}

/// A page of the web, and nothing else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub href: String,
    /// What the agent calls it, if it does.
    pub label: Option<String>,
    /// The bytes of `href` that say whose page it is.
    pub host: std::ops::Range<usize>,
}

impl Link {
    /// None for anything but a page, and for an address that names somebody before its host:
    /// `https://github.com@elsewhere.example` reads as another page than it is.
    fn read(raw: &Value) -> Option<Self> {
        let url = Url::parse(raw["url"].as_str()?.trim()).ok()?;
        let page = matches!(url.scheme(), "http" | "https");
        let named = !url.username().is_empty() || url.password().is_some();
        if !page || named || url.host_str().is_none_or(str::is_empty) {
            return None;
        }
        let start = url[..Position::BeforeHost].len();
        let end = url[..Position::AfterPort].len();
        Some(Self {
            label: line(&raw["label"], LABEL),
            host: start..end,
            href: url.into(),
        })
    }
}

fn line(raw: &Value, most: usize) -> Option<String> {
    let line = approval_text::line(raw.as_str()?, most);
    (!line.is_empty()).then_some(line)
}

/// What is to be copied as it stands. One that is too long is left out: half a command is another.
fn whole(raw: &Value, most: usize) -> Option<String> {
    let words = raw.as_str()?.trim();
    (!words.is_empty() && words.chars().count() <= most).then(|| words.to_owned())
}

impl Action {
    #[must_use]
    pub fn read(raw: &Value) -> Option<Self> {
        let step = |raw: &Value| {
            let step = Step {
                words: line(&raw["text"], WORDS).unwrap_or_default(),
                command: whole(&raw["command"], COMMAND),
                code: whole(&raw["code"], CODE),
            };
            (step != Step::default()).then_some(step)
        };
        let steps = raw["steps"].as_array().into_iter().flatten();
        Some(Self {
            words: line(&raw["action"], SENTENCE)?,
            why: line(&raw["why"], WHY),
            link: Link::read(&raw["link"]),
            steps: steps.filter_map(step).take(STEPS).collect(),
        })
    }
}

/// One thing the user has to do, and the work that waits for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Need {
    /// Stays the same while it waits.
    pub key: String,
    /// The agent's sentence, else what the work is called.
    pub words: String,
    pub action: Option<Action>,
    pub tasks: Vec<String>,
    /// Those tasks, each with since when it is marked, as the server wrote it: marked anew, it is
    /// another wait.
    pub marks: Vec<(String, Option<String>)>,
    pub since: Option<Millis>,
    /// Since when the first of them is.
    pub marked: Option<String>,
}

impl Need {
    /// What the agent reads when the user has done it. `words` are the user's own, if any.
    #[must_use]
    pub fn done(&self, words: &str) -> String {
        self.said("Done", words)
    }

    /// What the agent reads when the user says something about it, which is not done by that.
    #[must_use]
    pub fn about(&self, words: &str) -> String {
        self.said("About", words)
    }

    fn said(&self, what: &str, words: &str) -> String {
        match words.trim() {
            "" => format!("{what}: {}", self.words),
            words => format!("{what}: {}\n\n{words}", self.words),
        }
    }
}

/// What is to be done for `tasks`: what the agent asked for once is one thing, however many of its
/// commands wait for it.
pub(super) fn needs(tasks: &[Shown]) -> Vec<Need> {
    let mut needs: Vec<Need> = Vec::new();
    for shown in tasks.iter().filter(|shown| shown.task.needs_user) {
        let action = shown.task.action.as_ref();
        let mark = (shown.task.id.clone(), shown.task.needs_user_at.clone());
        let same =
            { needs.iter_mut() }.find(|one| action.is_some() && one.action.as_ref() == action);
        if let Some(same) = same {
            same.tasks.push(shown.task.id.clone());
            same.marks.push(mark);
            same.since = same.since.into_iter().chain(shown.started).min();
            continue;
        }
        needs.push(Need {
            key: shown.task.id.clone(),
            words: action.map_or_else(|| shown.label.clone(), |action| action.words.clone()),
            action: action.cloned(),
            tasks: vec![shown.task.id.clone()],
            marks: vec![mark],
            since: shown.started,
            marked: shown.task.needs_user_at.clone(),
        });
    }
    needs
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn link(url: &str) -> Option<Link> {
        Link::read(&json!({"url": url, "label": "Open GitHub"}))
    }

    #[test]
    fn a_link_is_a_page_and_says_whose() {
        let page = link("https://GitHub.com/harbour/logbook?x=1").unwrap();
        assert_eq!(page.href, "https://github.com/harbour/logbook?x=1");
        assert_eq!(&page.href[page.host.clone()], "github.com");
        let local = link("http://localhost:4000/a").unwrap();
        assert_eq!(&local.href[local.host.clone()], "localhost:4000");
        // Letters of another alphabet that look like those of a known page.
        let alike = link("https://g\u{456}thub.com/").unwrap();
        assert_eq!(&alike.href[alike.host.clone()], "xn--gthub-n2e.com");
        for refused in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "talia://pair",
            "data:text/html,hi",
            "https://github.com@elsewhere.example/",
            "https://a:b@elsewhere.example/",
            "github.com/harbour",
            "",
        ] {
            assert_eq!(link(refused), None, "{refused}");
        }
    }

    #[test]
    fn a_message_says_what_it_is_about() {
        let need = Need {
            key: "phone".to_owned(),
            words: "Plug in the phone".to_owned(),
            action: None,
            tasks: Vec::new(),
            marks: Vec::new(),
            since: None,
            marked: None,
        };
        assert_eq!(need.done(" \n"), "Done: Plug in the phone");
        assert_eq!(
            need.done("It took two tries"),
            "Done: Plug in the phone\n\nIt took two tries"
        );
        assert_eq!(
            need.about(" I have no cable\n"),
            "About: Plug in the phone\n\nI have no cable"
        );
    }

    #[test]
    fn hidden_characters_are_named_and_a_long_command_is_left_out() {
        let action = Action::read(&json!({
            "action": " Approve\nthe \u{202e}move ",
            "steps": [
                {"text": "Run this", "command": "x".repeat(COMMAND + 1)},
                {"text": "  "},
                {"code": " WXKD "},
                "no step",
            ],
        }));
        let action = action.unwrap();
        assert_eq!(action.words, "Approve the U+202Emove");
        assert_eq!(action.steps.len(), 2);
        assert_eq!(action.steps[0].command, None);
        assert_eq!(action.steps[1].code.as_deref(), Some("WXKD"));
        assert_eq!(Action::read(&json!({"why": "No sentence"})), None);
    }
}
