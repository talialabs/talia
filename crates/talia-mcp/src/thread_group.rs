//! `group` of `t3_thread_group` is a tagged union to upstream's decoder and one
//! object to the advertised schema, so it is decoded here (`ThreadGroup`,
//! `ProjectIconOverride`).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};
use talia_prims::js;

/// What a text must be once it is trimmed.
struct Text {
    max: usize,
    /// As upstream writes it, and as `regex` reads it.
    pattern: Option<(&'static str, LazyLock<Regex>)>,
}

macro_rules! pattern {
    ($shown:expr, $read:expr) => {
        Some((
            $shown,
            LazyLock::new(|| Regex::new($read).expect("the pattern is written here")),
        ))
    };
}

static ID: Text = Text {
    max: 64,
    pattern: pattern!("^[a-zA-Z0-9_-]+$", "^[a-zA-Z0-9_-]+$"),
};
static NAME: Text = Text {
    max: 80,
    pattern: pattern!(r"^[^\p{Cc}]+$", r"^[^\p{Cc}]+$"),
};
static LUCIDE_NAME: Text = Text {
    max: 64,
    pattern: pattern!("^[a-z0-9]+(?:-[a-z0-9]+)*$", "^[a-z0-9]+(?:-[a-z0-9]+)*$"),
};
static EMOJI: Text = Text {
    max: 32,
    pattern: None,
};
static MONOGRAM: Text = Text {
    max: 32,
    pattern: pattern!(
        r"^[\p{L}\p{N}][\p{L}\p{N}\p{M}\u200c\u200d]*$",
        r"^[\p{L}\p{N}][\p{L}\p{N}\p{M}\x{200c}\x{200d}]*$"
    ),
};

const COLORS: [&str; 18] = [
    "gray", "red", "orange", "amber", "yellow", "lime", "green", "emerald", "teal", "cyan", "sky",
    "blue", "indigo", "violet", "purple", "fuchsia", "pink", "rose",
];

const KINDS: &str = r#"{ readonly "kind": "lucide", ... } | { readonly "kind": "emoji", ... } | { readonly "kind": "monogram", ... }"#;

/// The members of one object, and what is wrong with them.
struct Object<'a> {
    given: Map<String, Value>,
    accepted: Map<String, Value>,
    at: &'static str,
    problems: &'a mut Vec<String>,
}

impl<'a> Object<'a> {
    /// Refuses the members beyond `known` first, as upstream does.
    fn new(
        given: Map<String, Value>,
        known: &[&str],
        at: &'static str,
        problems: &'a mut Vec<String>,
    ) -> Self {
        for name in given.keys().filter(|name| !known.contains(&name.as_str())) {
            let name = talia_json::stringify(&Value::from(name.as_str()));
            problems.push(format!("Expected no excess property\n  at {at}[{name}]"));
        }
        Self {
            given,
            accepted: Map::new(),
            at,
            problems,
        }
    }

    fn refuse(&mut self, what: &str, key: &str) {
        let at = self.at;
        self.problems
            .push(format!("Expected {what}\n  at {at}[\"{key}\"]"));
    }

    fn required(&mut self, key: &str) -> Option<Value> {
        let value = self.given.remove(key);
        if value.is_none() {
            let at = self.at;
            self.problems
                .push(format!("Missing key\n  at {at}[\"{key}\"]"));
        }
        value
    }

    fn text(&mut self, key: &str, rule: &Text) {
        let Some(value) = self.required(key) else {
            return;
        };
        let Some(text) = value.as_str() else {
            return self.refuse("string", key);
        };
        let text = js::trim(text);
        if text.is_empty() {
            self.refuse("a non-blank string", key);
        }
        if js::utf16_len(text) > rule.max {
            let what = format!("a value with a length of at most {}", rule.max);
            self.refuse(&what, key);
        }
        if let Some((shown, pattern)) = &rule.pattern
            && !pattern.is_match(text)
        {
            self.refuse(&format!("a string matching the RegExp {shown}"), key);
        }
        self.accepted.insert(key.to_owned(), text.into());
    }

    fn one_of(&mut self, key: &str, values: &[&str]) {
        let Some(value) = self.required(key) else {
            return;
        };
        if !value.as_str().is_some_and(|value| values.contains(&value)) {
            let values: Vec<String> = values.iter().map(|value| format!("\"{value}\"")).collect();
            return self.refuse(&values.join(" | "), key);
        }
        self.accepted.insert(key.to_owned(), value);
    }
}

fn icon(given: Value, problems: &mut Vec<String>) -> Option<Value> {
    const AT: &str = r#"["group"]["icon"]"#;
    let Value::Object(given) = given else {
        problems.push(format!("Expected {KINDS} | null\n  at {AT}"));
        return None;
    };
    let kind = given.get("kind").and_then(Value::as_str).map(str::to_owned);
    let fields: &[&str] = match kind.as_deref() {
        Some("lucide") => &["kind", "name", "color"],
        Some("emoji") => &["kind", "emoji"],
        Some("monogram") => &["kind", "text", "color"],
        _ => {
            problems.push(format!("Expected {KINDS}\n  at {AT}"));
            return None;
        }
    };
    let mut icon = Object::new(given, fields, AT, problems);
    for field in fields {
        match *field {
            "kind" => icon.one_of("kind", &["lucide", "emoji", "monogram"]),
            "name" => icon.text("name", &LUCIDE_NAME),
            "emoji" => icon.text("emoji", &EMOJI),
            "text" => icon.text("text", &MONOGRAM),
            _ => icon.one_of("color", &COLORS),
        }
    }
    Some(Value::Object(icon.accepted))
}

/// The group as the tool reads it: texts trimmed, an icon of `null` left out.
/// What is wrong with it is added to `problems`.
pub(crate) fn decode(given: Value, problems: &mut Vec<String>) -> Value {
    const AT: &str = r#"["group"]"#;
    let Value::Object(given) = given else {
        problems.push(format!("Expected object | null\n  at {AT}"));
        return given;
    };
    let mut group = Object::new(given, &["id", "name", "icon"], AT, problems);
    group.text("id", &ID);
    group.text("name", &NAME);
    let given = group.given.remove("icon").filter(|icon| !icon.is_null());
    let mut accepted = group.accepted;
    if let Some(icon) = given.and_then(|given| icon(given, problems)) {
        accepted.insert("icon".to_owned(), icon);
    }
    Value::Object(accepted)
}
