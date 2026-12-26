//! What the user has to do for background work that waits on them, as an agent
//! says it with `needsUserAction`: talia's own arguments of
//! `t3_background_wait` (`data/tool-additions.json`). All of it is plain text
//! that a person reads, copies, or opens as a page of the web. What does not
//! fit is refused, so that the agent says it better: a step or a link that is
//! left out would be missed by nobody but the user.

use serde_json::{Map, Value, json};
use talia_prims::js;
use url::Url;

/// The arguments that say it.
pub(super) const ARGUMENTS: [&str; 4] = ["action", "why", "link", "steps"];

// `native/crates/client/src/background/action.rs` draws no more than these.
const ACTION: usize = 300;
const WHY: usize = 1_000;
const LABEL: usize = 40;
const URL: usize = 2_000;
const STEPS: usize = 12;
const TEXT: usize = 500;
const COMMAND: usize = 4_000;
const CODE: usize = 200;

const NO_ACTION: &str = "Say what the user has to do in `action` too: `why`, `link` and `steps` only add to it. Nothing was marked.";
const NO_LIST: &str = "`steps` must be a list of objects with `text`. Nothing was marked.";
const NOT_THE_USERS: &str =
    "`action`, `why`, `link` and `steps` go with `needsUserAction: true`. Nothing was marked.";

/// What was said, `None` where nothing was, or why it is refused.
pub(super) fn read(
    arguments: &Map<String, Value>,
    needs_user: bool,
) -> Result<Option<Value>, String> {
    let said = |name: &str| arguments.get(name).filter(|value| !value.is_null());
    if ARGUMENTS.iter().all(|name| said(name).is_none()) {
        return Ok(None);
    }
    if !needs_user {
        return Err(NOT_THE_USERS.to_owned());
    }
    let mut action = Map::new();
    let mut set = |name: &str, value: Option<Value>| {
        if let Some(value) = value {
            action.insert(name.to_owned(), value);
        }
    };
    let words = line(said("action"), "action", ACTION)?.ok_or(NO_ACTION)?;
    set("action", Some(words));
    set("why", line(said("why"), "why", WHY)?);
    set("link", said("link").map(link).transpose()?);
    let steps = said("steps").map(|steps| steps.as_array().ok_or(NO_LIST));
    if let Some(steps) = steps.transpose()?.filter(|steps| !steps.is_empty()) {
        if steps.len() > STEPS {
            return Err(format!(
                "`steps` has more than {STEPS} entries. Nothing was marked."
            ));
        }
        let steps = steps.iter().enumerate().map(|(at, one)| step(at, one));
        set("steps", Some(steps.collect::<Result<_, _>>()?));
    }
    Ok(Some(Value::Object(action)))
}

fn fits(text: &str, name: &str, most: usize) -> Result<(), String> {
    match text.chars().count() <= most {
        true => Ok(()),
        false => Err(format!(
            "`{name}` is longer than {most} characters. Nothing was marked."
        )),
    }
}

/// A text of one paragraph: line breaks in it are blanks.
fn line(said: Option<&Value>, name: &str, most: usize) -> Result<Option<Value>, String> {
    let said = said.and_then(Value::as_str).unwrap_or_default();
    let text = said.split_whitespace().collect::<Vec<_>>().join(" ");
    fits(&text, name, most)?;
    Ok((!text.is_empty()).then(|| text.into()))
}

/// What is copied as it stands.
fn whole(said: &Value, name: &str, most: usize) -> Result<Option<Value>, String> {
    let text = js::trim(said.as_str().unwrap_or_default());
    fits(text, name, most)?;
    Ok((!text.is_empty()).then(|| text.into()))
}

fn step(at: usize, said: &Value) -> Result<Value, String> {
    let named = |key: &str| format!("steps[{at}].{key}");
    let mut step = Map::new();
    let parts = [
        ("text", line(said.get("text"), &named("text"), TEXT)?),
        (
            "command",
            whole(&said["command"], &named("command"), COMMAND)?,
        ),
        ("code", whole(&said["code"], &named("code"), CODE)?),
    ];
    for (key, value) in parts {
        if let Some(value) = value {
            step.insert(key.to_owned(), value);
        }
    }
    match step.contains_key("text") {
        true => Ok(Value::Object(step)),
        false => Err(format!("`{}` is empty. Nothing was marked.", named("text"))),
    }
}

/// A page of the web, by the address it really has. One that names somebody
/// before its host reads as another page than it is.
fn link(said: &Value) -> Result<Value, String> {
    let given = js::trim(said["url"].as_str().unwrap_or_default());
    fits(given, "link.url", URL)?;
    let url = Url::parse(given).ok().filter(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.host_str().is_some_and(|host| !host.is_empty())
    });
    let Some(url) = url else {
        return Err("`link.url` must be a whole http or https address without a user name or password. Nothing was marked.".to_owned());
    };
    let mut link = json!({ "url": String::from(url) });
    if let Some(label) = line(said.get("label"), "link.label", LABEL)? {
        link["label"] = label;
    }
    Ok(link)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(arguments: Value) -> Result<Option<Value>, String> {
        read(arguments.as_object().unwrap(), true)
    }

    #[test]
    fn what_is_said_is_kept_as_plain_text() {
        let kept = said(json!({
            "action": " Approve the\n sign-in ", "why": null,
            "link": {"url": " https://GitHub.com/login/device ", "label": "Open GitHub"},
            "steps": [
                {"text": "Type this code", "code": " WXKD-7788 "},
                {"text": "Run this", "command": "cd logbook\nmake", "code": null},
            ],
        }));
        assert_eq!(
            kept.unwrap().unwrap(),
            json!({
                "action": "Approve the sign-in",
                "link": {"url": "https://github.com/login/device", "label": "Open GitHub"},
                "steps": [
                    {"text": "Type this code", "code": "WXKD-7788"},
                    {"text": "Run this", "command": "cd logbook\nmake"},
                ],
            })
        );
        assert_eq!(said(json!({"taskIds": ["a"], "why": null})), Ok(None));
    }

    #[test]
    fn what_does_not_fit_is_refused() {
        for (arguments, why) in [
            (json!({"why": "Alone"}), "in `action` too"),
            (json!({"action": " \n"}), "in `action` too"),
            (json!({"action": "Go", "steps": "Run it"}), "must be a list"),
            (
                json!({"action": "x".repeat(ACTION + 1)}),
                "`action` is longer",
            ),
            (
                json!({"action": "Go", "steps": [{"text": "a"}, {"text": " ", "code": "1"}]}),
                "`steps[1].text` is empty",
            ),
            (
                json!({"action": "Go", "steps": [{"text": "a", "command": "x".repeat(COMMAND + 1)}]}),
                "`steps[0].command` is longer",
            ),
            (
                json!({"action": "Go", "steps": vec![json!({"text": "a"}); STEPS + 1]}),
                "`steps` has more",
            ),
        ] {
            let refused = said(arguments).unwrap_err();
            assert!(refused.contains(why), "{refused}");
        }
        for url in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "t3-thread://a",
            "github.com",
            "https://github.com@elsewhere.example/",
            "https://a:b@elsewhere.example/",
            "",
        ] {
            let refused = said(json!({"action": "Go", "link": {"url": url}}));
            assert!(refused.unwrap_err().starts_with("`link.url` must"), "{url}");
        }
        let arguments = json!({"action": "Go"});
        let refused = read(arguments.as_object().unwrap(), false);
        assert_eq!(refused, Err(NOT_THE_USERS.to_owned()));
    }
}
