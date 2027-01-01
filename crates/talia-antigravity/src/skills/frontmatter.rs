//! The YAML between the first two `---` of a `SKILL.md`, read as upstream does:
//! every plain scalar is text, except the words for nothing
//! (`schema: "failsafe", customTags: ["null"]`).

use talia_claude::skills::quote_colons;
use talia_prims::js;
use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
use yaml_rust2::scanner::{Marker, TScalarStyle};

/// What a skill says of itself. `name` is empty where it does not say.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Frontmatter {
    pub name: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Nothing,
    Text(String),
    List,
    Map(Vec<(Node, Node)>),
}

/// Builds the one document the events describe.
#[derive(Default)]
struct Builder {
    /// Collections that are still open, with their anchors and the key that
    /// waits for its value.
    open: Vec<(Node, usize, Option<Node>)>,
    anchors: Vec<(usize, Node)>,
    documents: Vec<Node>,
    is_broken: bool,
}

impl Builder {
    fn add(&mut self, node: Node, anchor: usize) {
        if anchor > 0 {
            self.anchors.push((anchor, node.clone()));
        }
        let Some((parent, _, key)) = self.open.last_mut() else {
            self.documents.push(node);
            return;
        };
        let Node::Map(entries) = parent else { return };
        match key.take() {
            None => *key = Some(node),
            Some(key) => {
                // A key twice is an error.
                if entries.iter().any(|(known, _)| *known == key) {
                    self.is_broken = true;
                }
                entries.push((key, node));
            }
        }
    }
}

impl MarkedEventReceiver for Builder {
    fn on_event(&mut self, event: Event, _: Marker) {
        match event {
            Event::Scalar(value, style, anchor, _) => {
                let nothing = matches!(style, TScalarStyle::Plain)
                    && matches!(value.as_str(), "" | "~" | "null" | "Null" | "NULL");
                let node = if nothing {
                    Node::Nothing
                } else {
                    Node::Text(value)
                };
                self.add(node, anchor);
            }
            Event::SequenceStart(anchor, _) => self.open.push((Node::List, anchor, None)),
            Event::MappingStart(anchor, _) => {
                self.open.push((Node::Map(Vec::new()), anchor, None));
            }
            Event::SequenceEnd | Event::MappingEnd => {
                if let Some((node, anchor, _)) = self.open.pop() {
                    self.add(node, anchor);
                }
            }
            Event::Alias(anchor) => {
                let known = self.anchors.iter().rev().find(|(id, _)| *id == anchor);
                match known.map(|(_, node)| node.clone()) {
                    Some(node) => self.add(node, 0),
                    None => self.is_broken = true,
                }
            }
            _ => {}
        }
    }
}

fn parse(yaml: &str) -> Option<Node> {
    if !talia_yaml::is_bounded(yaml) {
        return None;
    }
    let mut builder = Builder::default();
    Parser::new_from_str(yaml).load(&mut builder, true).ok()?;
    if builder.is_broken || builder.documents.len() > 1 {
        return None;
    }
    Some(builder.documents.pop().unwrap_or(Node::Nothing))
}

/// `None`: the file is no skill. `text` must reach the second `---`.
pub(super) fn read(text: &str) -> Option<Frontmatter> {
    let start = text.find("---")? + 3;
    let end = start + text[start..].find("---")?;
    let yaml = js::trim(&text[start..end]);
    let document = parse(yaml).or_else(|| parse(&quote_colons(yaml)))?;
    let entries = match document {
        Node::Nothing => Vec::new(),
        Node::Map(entries) => entries,
        Node::Text(_) | Node::List => return None,
    };
    let mut found = Frontmatter::default();
    for (key, value) in entries {
        let Node::Text(key) = key else { continue };
        if key != "name" && key != "description" {
            continue;
        }
        let value = match value {
            Node::Nothing => continue,
            Node::Text(value) => value,
            Node::List | Node::Map(_) => return None,
        };
        if key == "name" {
            found.name = value;
        } else {
            let value = js::trim(&value);
            found.description = (!value.is_empty()).then(|| value.to_owned());
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_that_cannot_be_read_without_harm_is_refused() {
        let skill = |more: &str| format!("---\nname: lamp\nlist:\n  {more}a\n---\nWords");
        assert!(read(&skill("- - ")).is_some());
        assert!(read(&skill(&"- ".repeat(100_000))).is_none());
        let long = "x".repeat(250_000);
        let copies = |count: usize| {
            let all: String = (0..count).map(|at| format!("k{at}: *a\n")).collect();
            format!("---\nname: &a {long}\n{all}---\nWords")
        };
        assert!(read(&copies(2)).is_some());
        assert!(read(&copies(60_000)).is_none());
    }
}
