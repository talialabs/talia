//! The tree of one part: the worker's `XmlNode`s, kept in one arena because
//! a later event can still change an earlier run.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use indexmap::IndexMap;

use crate::stop::{Cancel, Flow, Stop};

pub(crate) type Id = usize;

#[derive(Debug, Clone)]
pub(crate) enum Child {
    Text(String),
    Node(Id),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Script {
    Super,
    Sub,
}

/// Where an OpenDocument style puts a run; `Baseline` overrides a raised or
/// lowered parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OdfScript {
    Super,
    Sub,
    Baseline,
}

/// What `officeMath` says of an element of the Office Math namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OfficeMath {
    Element,
    NoBar,
    HideArgument,
    ZeroWidth,
    Parenthesized,
    Wrapped,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WordFonts {
    pub main: bool,
    pub cs_font: bool,
    pub cs: Option<bool>,
    pub rtl: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Node {
    /// The name without its prefix.
    pub name: String,
    pub attrs: IndexMap<String, String>,
    pub children: Vec<Child>,
    /// On the root of a part that passed the node limit.
    pub truncated: bool,
    /// Shared, as every picture and note that shows it names the same one.
    pub image_description: Option<Arc<str>>,
    pub pptx_hidden: bool,
    pub pptx_script: Option<Script>,
    pub pptx_symbol: bool,
    pub docx_hidden: bool,
    pub office_hidden_content: bool,
    pub word_picture_description: Option<Arc<str>>,
    pub word_script: Option<Script>,
    pub word_fonts: Option<WordFonts>,
    pub word_font_style: Option<Arc<str>>,
    pub odf_symbol: Option<bool>,
    /// The spaces a `text:s` stands for.
    pub space_count: Option<u64>,
    pub odt_table: bool,
    pub odf_floating: bool,
    pub odf_inline_paragraphs: bool,
    pub odf_paragraph_hidden: Option<bool>,
    pub odf_style_hidden: Option<bool>,
    pub odf_span_hidden: Option<bool>,
    pub odf_script: Option<OdfScript>,
    pub odf_slide_name: Option<String>,
    pub odf_slide_name_field: bool,
    pub odf_control: bool,
    pub word_outline_heading_level: Option<u8>,
    pub word_merge_covered: bool,
    pub word_horizontal_merge: Option<String>,
    pub word_style_attrs: Option<HashMap<String, String>>,
    pub has_text: bool,
    pub has_text_choice: bool,
    pub markup_compatibility: bool,
    pub office_math: Option<OfficeMath>,
    pub office_math_char: Option<String>,
    pub math_expression: bool,
    pub epub_table: bool,
    pub epub_block: bool,
    pub epub_svg: bool,
    pub epub_svg_text: bool,
    /// A label of a drawing that starts its own line.
    pub epub_svg_label_break: bool,
    pub epub_script: Option<Script>,
    pub mathml_style: bool,
    /// `mtable`, `mtr` or `mtd`.
    pub mathml_table: Option<&'static str>,
    /// On `semantics`: only its first element is shown.
    pub mathml_first_child_seen: Option<bool>,
    /// The base that limits or prescripts moved away from the front.
    pub mathml_script_base: Option<Id>,
    pub mathml_fenced: bool,
    pub quoted_mathml_cell: bool,
    /// Whether a column element's namespace is SpreadsheetML's, if it was
    /// looked at.
    pub xlsx_spreadsheet: Option<bool>,
    pub xlsx_compatibility: Option<bool>,
    /// `Some` on a column `AlternateContent`, holding the branch chosen.
    pub xlsx_column_branch: Option<Option<Id>>,
    pub has_selected_choice: bool,
}

/// The attributes and runs of text that the trees of one document hold.
#[derive(Debug, Clone, Default)]
pub(crate) struct Held(Arc<AtomicUsize>);

/// One tree's share of [`Held`], given back when the tree goes.
#[derive(Debug, Default)]
pub(crate) struct Share {
    held: Held,
    own: usize,
}

impl Share {
    pub fn of(held: Held) -> Self {
        Self { held, own: 0 }
    }

    /// Counts `more` and answers what the document now holds.
    pub fn add(&mut self, more: usize) -> usize {
        self.own = self.own.saturating_add(more);
        let before = self.held.0.fetch_add(more, Ordering::Relaxed);
        before.saturating_add(more)
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.held.0.fetch_sub(self.own, Ordering::Relaxed);
    }
}

#[derive(Debug, Default)]
pub(crate) struct Tree {
    nodes: Vec<Node>,
    pub cancel: Cancel,
    pub share: Share,
}

pub(crate) const ROOT: Id = 0;

/// The most matches one search keeps. A tree has fewer elements, but a formula
/// that is drawn many times is searched as often.
const MAX_FOUND: usize = 250_000;

impl Tree {
    pub fn new(cancel: Cancel) -> Self {
        let root = Node {
            name: "root".to_owned(),
            ..Node::default()
        };
        Self {
            share: Share::default(),
            nodes: vec![root],
            cancel,
        }
    }

    pub fn push(&mut self, node: Node) -> Id {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Moves in the nodes of another tree of the same document and answers
    /// where its `id` now is. What it held stays counted, with this tree.
    pub fn graft(&mut self, mut other: Tree, id: Id) -> Id {
        let offset = self.nodes.len();
        for node in &mut other.nodes {
            for child in &mut node.children {
                if let Child::Node(child) = child {
                    *child += offset;
                }
            }
            if let Some(base) = &mut node.mathml_script_base {
                *base += offset;
            }
        }
        self.nodes.append(&mut other.nodes);
        self.share.own += std::mem::take(&mut other.share.own);
        offset + id
    }

    #[cfg(test)]
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn node(&self, id: Id) -> &Node {
        &self.nodes[id]
    }

    pub fn node_mut(&mut self, id: Id) -> &mut Node {
        &mut self.nodes[id]
    }

    pub fn name(&self, id: Id) -> &str {
        &self.nodes[id].name
    }

    pub fn attr(&self, id: Id, key: &str) -> Option<&str> {
        self.nodes[id].attrs.get(key).map(String::as_str)
    }

    /// The elements among the children.
    pub fn elements(&self, id: Id) -> impl Iterator<Item = Id> + '_ {
        self.nodes[id]
            .children
            .iter()
            .filter_map(|child| match child {
                Child::Node(id) => Some(*id),
                Child::Text(_) => None,
            })
    }

    pub fn element_list(&self, id: Id) -> Vec<Id> {
        self.elements(id).collect()
    }

    pub fn named(&self, id: Id, name: &str) -> Option<Id> {
        self.elements(id).find(|child| self.name(*child) == name)
    }

    pub fn named_opt(&self, id: Option<Id>, name: &str) -> Option<Id> {
        self.named(id?, name)
    }

    /// The nearest elements below with one of these names, not looking inside
    /// them or inside the skipped ones (`all`).
    pub fn all(&self, id: Id, names: &[&str], skip: &[&str]) -> Flow<Vec<Id>> {
        let mut found = Vec::new();
        let mut stack: Vec<Id> = Vec::new();
        stack.extend(self.elements(id));
        stack.reverse();
        while let Some(child) = stack.pop() {
            self.cancel.check()?;
            let name = self.name(child);
            if names.contains(&name) {
                if found.len() == MAX_FOUND {
                    return Err(Stop::Truncated);
                }
                found.push(child);
            } else if !skip.contains(&name) {
                let at = stack.len();
                stack.extend(self.elements(child));
                stack[at..].reverse();
            }
        }
        Ok(found)
    }

    pub fn first(&self, id: Id, name: &str, skip: &[&str]) -> Flow<Option<Id>> {
        let mut stack: Vec<Id> = self.element_list(id);
        stack.reverse();
        while let Some(child) = stack.pop() {
            self.cancel.check()?;
            if self.name(child) == name {
                return Ok(Some(child));
            }
            if !skip.contains(&self.name(child)) {
                let at = stack.len();
                stack.extend(self.elements(child));
                stack[at..].reverse();
            }
        }
        Ok(None)
    }

    /// The text children joined, as `children.join("")` where they are all
    /// text.
    pub fn joined(&self, id: Id) -> String {
        self.nodes[id]
            .children
            .iter()
            .filter_map(|child| match child {
                Child::Text(text) => Some(text.as_str()),
                Child::Node(_) => None,
            })
            .collect()
    }

    /// The URI a prefix is bound to among these elements (`namespaceOf`).
    pub fn namespace_of(&self, tag: &str, scope: &[Id]) -> Option<&str> {
        let binding = match tag.rfind(':') {
            None => "xmlns".to_owned(),
            Some(colon) => format!("xmlns:{}", &tag[..colon]),
        };
        scope.iter().rev().find_map(|id| self.attr(*id, &binding))
    }
}
