//! What the arguments of `preview_act` and `preview_wait_for` must be, said as
//! upstream's decoder says it (`PreviewAutomationActInputs` and
//! `PreviewAutomationWaitForInput`). The catalogue's flat schema checks types
//! only.

use serde_json::{Map, Value};
use talia_prims::js;

use super::broker::Operation;

/// How one member of an input is read.
#[derive(Clone, Copy)]
enum Member {
    /// Trimmed, and then not blank.
    Trimmed,
    /// Not blank, kept as written.
    NonBlank,
    /// Nothing but what the schema says.
    Plain,
    /// `Plain`, and needed.
    Needed,
    /// `Trimmed`, and needed.
    NeededTrimmed,
}

use Member::{Needed, NeededTrimmed, NonBlank, Plain, Trimmed};

/// The members of an action's input, in the order upstream reads them.
type Members = &'static [(&'static str, Member)];

const CLICK: Members = &[
    ("selector", Trimmed),
    ("locator", Trimmed),
    ("x", Plain),
    ("y", Plain),
    ("timeoutMs", Plain),
    ("button", Plain),
    ("clickCount", Plain),
];
const HOVER: Members = &[
    ("selector", Trimmed),
    ("locator", Trimmed),
    ("x", Plain),
    ("y", Plain),
    ("timeoutMs", Plain),
];
const SELECT: Members = &[
    ("selector", Trimmed),
    ("locator", Trimmed),
    ("values", Needed),
    ("timeoutMs", Plain),
];
const DRAG: Members = &[
    ("source", NeededTrimmed),
    ("target", NeededTrimmed),
    ("timeoutMs", Plain),
];
const UPLOAD: Members = &[
    ("paths", Needed),
    ("selector", Trimmed),
    ("locator", Trimmed),
    ("timeoutMs", Plain),
];
const TYPE: Members = &[
    ("text", Needed),
    ("selector", Trimmed),
    ("locator", Trimmed),
    ("clear", Plain),
    ("timeoutMs", Plain),
];
const PRESS: Members = &[("key", Needed), ("modifiers", Plain)];
const SCROLL: Members = &[
    ("deltaX", Plain),
    ("deltaY", Plain),
    ("selector", Trimmed),
    ("locator", Trimmed),
];
const WAIT_FOR: Members = &[
    ("selector", Trimmed),
    ("locator", Trimmed),
    ("text", NonBlank),
    ("urlIncludes", Trimmed),
    ("timeoutMs", Plain),
];

fn at(problem: &str, name: &str) -> String {
    format!("{problem}\n  at [\"{name}\"]")
}

/// The input with only the members the action has, trimmed.
fn read(mut arguments: Map<String, Value>, members: Members) -> Result<Map<String, Value>, String> {
    let mut input = Map::new();
    for &(name, member) in members {
        let Some(mut value) = arguments.shift_remove(name) else {
            if matches!(member, Needed | NeededTrimmed) {
                return Err(at("Missing key", name));
            }
            continue;
        };
        if let Value::String(text) = &mut value {
            let blank = js::trim(text).is_empty();
            match member {
                Trimmed | NeededTrimmed if !blank => *text = js::trim(text).to_owned(),
                Trimmed | NeededTrimmed | NonBlank if blank => {
                    return Err(at("Expected a non-blank string", name));
                }
                _ => {}
            }
        }
        input.insert(name.to_owned(), value);
    }
    Ok(input)
}

/// `singlePointerTarget`.
fn one_target(input: &Map<String, Value>) -> Result<(), String> {
    let has = |name: &str| input.contains_key(name);
    if has("x") != has("y") {
        return Err("Coordinates require both x and y.".to_owned());
    }
    let targets =
        usize::from(has("selector")) + usize::from(has("locator")) + usize::from(has("x"));
    if targets != 1 {
        return Err("Provide exactly one target.".to_owned());
    }
    Ok(())
}

/// The flat schema does not say how many a list may have.
fn no_more_than(most: usize, input: &Map<String, Value>, name: &str) -> Result<(), String> {
    let all = input.get(name).and_then(Value::as_array);
    if all.is_some_and(|all| all.len() > most) {
        let problem = format!("Expected a value with a length of at most {most}");
        return Err(at(&problem, name));
    }
    Ok(())
}

fn at_most_one(input: &Map<String, Value>) -> Result<(), String> {
    if input.contains_key("selector") && input.contains_key("locator") {
        return Err("Provide at most one of selector or locator.".to_owned());
    }
    Ok(())
}

/// The `preview_act` of one `action`: what the browser is asked to do, or why
/// not.
pub(super) fn check_act(
    action: &str,
    arguments: Map<String, Value>,
) -> Result<(Operation, Map<String, Value>), String> {
    let (operation, members) = match action {
        "click" => (Operation::Click, CLICK),
        "type" => (Operation::Type, TYPE),
        "hover" => (Operation::Hover, HOVER),
        "select" => (Operation::Select, SELECT),
        "drag" => (Operation::Drag, DRAG),
        "upload" => (Operation::Upload, UPLOAD),
        "press" => (Operation::Press, PRESS),
        "scroll" => (Operation::Scroll, SCROLL),
        other => return Err(format!("Unknown action: {other}")),
    };
    // The flat schema offers modifiers to every action.
    if arguments.contains_key("modifiers") && operation != Operation::Press {
        return Err(format!(
            "{action} does not take modifiers; only press does."
        ));
    }
    let input = read(arguments, members)?;
    match operation {
        Operation::Click | Operation::Hover => one_target(&input)?,
        Operation::Select => {
            no_more_than(100, &input, "values")?;
            if input.contains_key("selector") == input.contains_key("locator") {
                return Err("Provide exactly one of selector or locator.".to_owned());
            }
        }
        Operation::Upload => {
            let paths = input.get("paths").and_then(Value::as_array);
            let empty = paths
                .into_iter()
                .flatten()
                .position(|path| path.as_str() == Some(""));
            if let Some(index) = empty {
                return Err(format!(
                    "Expected a value with a length of at least 1\n  at [\"paths\"][{index}]"
                ));
            }
            no_more_than(20, &input, "paths")?;
            at_most_one(&input)?;
        }
        Operation::Type => at_most_one(&input)?,
        Operation::Press => {
            let key = input.get("key").and_then(Value::as_str).unwrap_or_default();
            if key != " " && js::trim(key) != key {
                return Err(at(
                    "Expected a string with no leading or trailing whitespace",
                    "key",
                ));
            }
            if key.is_empty() {
                return Err(at("Expected a value with a length of at least 1", "key"));
            }
        }
        Operation::Scroll => {
            at_most_one(&input)?;
            if !input.contains_key("deltaX") && !input.contains_key("deltaY") {
                return Err("Provide deltaX or deltaY.".to_owned());
            }
        }
        _ => {}
    }
    Ok((operation, input))
}

/// The rules of `preview_wait_for`.
pub(super) fn check_wait(arguments: Map<String, Value>) -> Result<Map<String, Value>, String> {
    let input = read(arguments, WAIT_FOR)?;
    at_most_one(&input)?;
    if !["selector", "locator", "text", "urlIncludes"]
        .iter()
        .any(|name| input.contains_key(*name))
    {
        return Err("Provide at least one wait condition.".to_owned());
    }
    Ok(input)
}
