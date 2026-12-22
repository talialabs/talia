//! The questions of `@juicesharp/rpiv-ask-user-question`
//! (`piAskUserSingleSelectQuestion`). Over RPC it asks a single-select question
//! as a `select` of "N. label — description" lines with a trailing "Type
//! something." line, so the question is read back from the tool call.

use serde_json::{Value, json};
use talia_prims::js;

/// How an answer of the user's own words reaches the extension. It misreads
/// typed text sent as the select's value, so the last line is picked and the
/// input it then asks for is given the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomAnswer {
    /// The lines that stand for an option.
    pub options: Vec<String>,
    /// The line that asks for the user's own words.
    pub sentinel: String,
    /// How the title of the input that follows begins. It repeats the option
    /// lines; only the instruction after them is translated.
    pub follow_up: String,
}

impl CustomAnswer {
    /// True if `answer` is text of the user's own, not an option.
    #[must_use]
    pub fn is_own_words(&self, answer: &str) -> bool {
        !js::trim(answer).is_empty() && !self.options.iter().any(|line| line == answer)
    }
}

/// A field as the extension reads it, with its line ends made alike.
fn field(of: &Value, key: &str) -> Option<String> {
    let text = of.get(key)?.as_str()?;
    Some(text.replace("\r\n", "\n").replace('\r', ""))
}

/// Some models write nested arguments as JSON in a string.
fn decoded(value: &Value, shape: fn(&Value) -> bool) -> Value {
    value
        .as_str()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .filter(shape)
        .unwrap_or_else(|| value.clone())
}

fn trimmed(text: Option<String>) -> Option<String> {
    let text = js::trim(&text?).to_owned();
    (!text.is_empty()).then_some(text)
}

fn option_line(option: &Value, index: usize) -> String {
    let part = |key| field(option, key).unwrap_or_else(|| "undefined".to_owned());
    format!("{}. {} — {}", index + 1, part("label"), part("description"))
}

/// Option previews are folded into the title, the only place they are shown.
fn previews(options: &[Value]) -> String {
    let blocks: Vec<String> = options
        .iter()
        .enumerate()
        .filter_map(|(index, option)| {
            let preview = field(option, "preview").filter(|it| !it.is_empty())?;
            let label = field(option, "label").unwrap_or_else(|| "undefined".to_owned());
            Some(format!(
                "--- {}. {label} preview ---\n{}",
                index + 1,
                js::slice(&preview, 0, Some(600))
            ))
        })
        .collect();
    if blocks.is_empty() {
        String::new()
    } else {
        format!("\n\n{}", blocks.join("\n\n"))
    }
}

/// The question behind a `select`, if one of the turn's calls, `args` their
/// arguments, asked it: the question as the thread shows it, and how an answer
/// of the user's own goes.
pub fn single_select<'a>(
    id: &str,
    title: &str,
    event: &Value,
    args: impl IntoIterator<Item = &'a Value>,
) -> Option<(Value, CustomAnswer)> {
    let lines = event["options"].as_array().filter(|it| it.len() >= 2)?;
    let (sentinel, lines) = lines.split_last()?;
    let sentinel = sentinel.as_str()?;
    for args in args {
        let questions = decoded(&args["questions"], Value::is_array);
        for entry in questions.as_array().into_iter().flatten() {
            let question = decoded(entry, Value::is_object);
            let header = field(&question, "header");
            let Some(text) = field(&question, "question") else {
                continue;
            };
            if question["multiSelect"] == true || js::trim(&text).is_empty() {
                continue;
            }
            let prefix = header
                .as_deref()
                .filter(|it| !it.is_empty())
                .map_or_else(String::new, |it| format!("[{it}] "));
            if !title.starts_with(&format!("{prefix}{text}")) {
                continue;
            }
            let options = decoded(&question["options"], Value::is_array);
            let Some(options) = options.as_array().filter(|it| it.len() == lines.len()) else {
                continue;
            };
            let options: Vec<Value> = options
                .iter()
                .map(|option| decoded(option, Value::is_object))
                .collect();
            let body = format!("{text}{}", previews(&options));
            if title != format!("{prefix}{body}") {
                continue;
            }
            let expected: Vec<String> = options
                .iter()
                .enumerate()
                .map(|(index, option)| option_line(option, index))
                .collect();
            if !lines
                .iter()
                .zip(&expected)
                .all(|(line, expected)| line.as_str() == Some(expected))
            {
                continue;
            }
            let shown: Vec<Value> = options
                .iter()
                .zip(&expected)
                .enumerate()
                .map(|(index, (option, line))| {
                    let label = trimmed(field(option, "label"))
                        .unwrap_or_else(|| format!("Option {}", index + 1));
                    let description =
                        trimmed(field(option, "description")).unwrap_or_else(|| label.clone());
                    json!({ "label": label, "description": description, "value": line })
                })
                .collect();
            let asked = json!({
                "id": id,
                "header": trimmed(header).unwrap_or_else(|| "Question".to_owned()),
                "question": js::trim(&body),
                "options": shown,
            });
            let custom = CustomAnswer {
                follow_up: format!("{prefix}{text}\n\n{}\n\n", expected.join("\n")),
                options: expected,
                sentinel: sentinel.to_owned(),
            };
            return Some((asked, custom));
        }
    }
    None
}
