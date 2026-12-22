//! What a snapshot keeps from the agent: the values of password fields and of
//! fields shown as dots, and what `data:` URLs carry (`dottedPattern`,
//! `maskTree` and `withoutTreeDataPayloads` of `ServerBrowserPage.ts`).

use std::sync::LazyLock;

use regex::Regex;

use super::text;

const MASKED: &str = "••••••••";

/// A line of the tree: its role, its name, its attributes, and what follows.
/// Only the name and what follows are the page's own words.
static TREE_LINE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"^(\s*- '?[^\s"':]+)( "(?:[^"\\]|\\.)*"| /(?:.*?/)?)?"#,
        r"((?: \[(?:active|checked(?:=mixed)?|disabled|expanded|level=\d+|pressed(?:=mixed)?",
        r"|selected|ref=(?:f\d+)?e\d+|cursor=pointer|box=-?\d+,-?\d+,\d+,\d+)\])*'?)(:.*)?$",
    ))
    .ok()
});

/// One way a hidden value can be written.
struct Form {
    text: String,
    /// Short values are masked only as words of their own.
    word: bool,
}

pub(crate) struct Hidden(Vec<Form>);

/// `value` as `JSON.stringify` writes it, without the quotes.
fn escaped(value: &str) -> String {
    let quoted = talia_json::stringify(&value.into());
    quoted[1..quoted.len() - 1].to_owned()
}

/// `value` as the tree writes it in quotes.
fn quoted(value: &str) -> String {
    value
        .chars()
        .map(|char| match char {
            '\\' | '"' | '\u{8}' | '\u{c}' | '\n' | '\r' | '\t' => escaped(&char.to_string()),
            char if char.is_control() => format!("\\x{:02x}", u32::from(char)),
            char => char.to_string(),
        })
        .collect()
}

fn in_word(char: Option<char>) -> bool {
    char.is_some_and(|char| char.is_alphanumeric() || char == '_')
}

impl Hidden {
    pub(crate) fn new(values: &[String]) -> Self {
        let mut forms: Vec<Form> = Vec::new();
        for value in values {
            let word = value.encode_utf16().count() < 4;
            for form in [value.clone(), escaped(value), quoted(value)] {
                for form in [form.replace('\'', "''"), form] {
                    let known = forms.iter().any(|f| f.text == form && f.word == word);
                    if !form.is_empty() && !known {
                        forms.push(Form { text: form, word });
                    }
                }
            }
        }
        // Longest first, so a form inside another never leaves the rest showing.
        forms.sort_by_key(|form| std::cmp::Reverse(form.text.encode_utf16().count()));
        Self(forms)
    }

    fn found_at(&self, text: &str, at: usize) -> Option<usize> {
        let rest = &text[at..];
        self.0.iter().find_map(|form| {
            let end = at + form.text.len();
            let found = rest.starts_with(&form.text)
                && !(form.word
                    && (in_word(text[..at].chars().next_back())
                        || in_word(text[end..].chars().next())));
            found.then_some(end)
        })
    }

    /// `text` with every value masked, but where `kept` says to leave it.
    fn replace(&self, text: &str, kept: impl Fn(usize, usize) -> bool) -> String {
        if self.0.is_empty() {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while let Some(char) = text[at..].chars().next() {
            if let Some(end) = self.found_at(text, at) {
                out.push_str(if kept(at, end) {
                    &text[at..end]
                } else {
                    MASKED
                });
                at = end;
            } else {
                out.push(char);
                at += char.len_utf8();
            }
        }
        out
    }

    pub(crate) fn mask(&self, text: &str) -> String {
        self.replace(text, |_, _| false)
    }

    /// The tree with every value masked, its roles and attributes left as they
    /// are so that refs still work.
    pub(crate) fn mask_tree(&self, tree: &str) -> String {
        let lines: Vec<String> = tree
            .split('\n')
            .map(|line| {
                let node = TREE_LINE.as_ref().and_then(|regex| regex.captures(line));
                let length = |index| {
                    node.as_ref()
                        .and_then(|node| node.get(index))
                        .map_or(0, |part| part.len())
                };
                let name = length(1);
                let attributes = name + length(2);
                let end = attributes + length(3);
                self.replace(line, |from, to| {
                    to <= name || (from >= attributes && to <= end)
                })
            })
            .collect();
        lines.join("\n")
    }
}

/// The addresses of the tree's links, without what a `data:` one carries.
pub(crate) fn without_tree_data_payloads(tree: &str) -> String {
    let lines: Vec<String> = tree
        .split('\n')
        .map(|line| {
            let address = line.trim_start().strip_prefix("- /url: ");
            match address {
                Some(url) => format!(
                    "{}{}",
                    &line[..line.len() - url.len()],
                    text::without_data_payload(url)
                ),
                None => line.to_owned(),
            }
        })
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// What upstream's own functions made of the same
    /// (`tests/upstream/snapshot.record.ts`).
    fn recorded() -> Value {
        serde_json::from_str(include_str!("../../tests/fixtures/snapshot.json")).unwrap_or_default()
    }

    fn word<'a>(case: &'a Value, name: &str) -> &'a str {
        case[name].as_str().unwrap_or_default()
    }

    #[test]
    fn hidden_values_are_masked_as_upstream_masks_them() {
        let cases = recorded()["hiding"].as_array().cloned().unwrap_or_default();
        assert!(!cases.is_empty());
        for case in cases {
            let values: Vec<String> = case["values"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            let hidden = Hidden::new(&values);
            assert_eq!(hidden.mask_tree(word(&case, "text")), word(&case, "tree"));
            assert_eq!(hidden.mask(word(&case, "text")), word(&case, "plain"));
        }
    }

    #[test]
    fn data_addresses_lose_their_content_as_upstream_has_it() {
        for case in recorded()["trees"].as_array().into_iter().flatten() {
            assert_eq!(
                without_tree_data_payloads(word(case, "tree")),
                word(case, "without")
            );
        }
        for case in recorded()["messages"].as_array().into_iter().flatten() {
            assert_eq!(
                text::without_data_in(word(case, "message")),
                word(case, "text")
            );
        }
    }
}
