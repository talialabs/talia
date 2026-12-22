//! What the XHTML, SVG and MathML of an EPUB add to the parser.

use std::collections::HashMap;

use super::Builder;
use crate::js::{self, re};
use crate::mathml;
use crate::stop::{Flow, Stop};
use crate::walk;
use crate::xml::scan::Attributes;
use crate::xml::tree::{Child, Id, Script};
use crate::{Format, word};

const XHTML: &str = "http://www.w3.org/1999/xhtml";
const OPS: &str = "http://www.idpf.org/2007/ops";
const MATHML: &str = "http://www.w3.org/1998/Math/MathML";
const SVG: &str = "http://www.w3.org/2000/svg";

/// The `switch` elements and the branch each shows.
#[derive(Default)]
pub(crate) struct Branches(HashMap<Id, Id>);

/// Attributes whose prefixed forms must not stand in for their own.
pub(super) fn only_written(local: &str) -> bool {
    matches!(
        local,
        "colspan"
            | "rowspan"
            | "xmlns"
            | "accent"
            | "accentunder"
            | "form"
            | "display"
            | "displaystyle"
            | "movablelimits"
            | "largeop"
    )
}

fn attribute<'a>(attributes: &'a Attributes, name: &str) -> Option<&'a str> {
    attributes.get(name).map(String::as_str)
}

/// Whether a style attribute hides the element whatever a stylesheet says.
fn important_display_none(style: &str) -> bool {
    let lower = style.to_ascii_lowercase();
    if style.contains('\\') || !lower.contains("display") || !lower.contains("important") {
        return false;
    }
    // Strings, comments and unquoted URLs hide what would split a declaration.
    // Each is passed over once: a search never reads ahead twice.
    let token = re!(r#"(?i)url\(|/\*|"|'"#);
    let plain = re!(r#"(?i)^url\([\t\n\f\r ]*(?:[^\s\x{feff}"'()]+[\t\n\f\r ]*)?\)$"#);
    let mut declarations = String::new();
    let mut copied = 0;
    let mut from = 0;
    let mut bad = false;
    while let Some(found) = token.find_at(style, from) {
        let at = found.start();
        let rest = &style[found.end()..];
        let past = |close: &str| {
            rest.find(close)
                .map_or(style.len(), |it| found.end() + it + close.len())
        };
        let (end, replacement) = match found.as_str() {
            "/*" => (past("*/"), " "),
            quote @ ("\"" | "'") => {
                let end = past(quote);
                // A string ends at a newline, so what follows can still apply.
                bad |= style[at..end].contains(['\n', '\r', '\u{c}']);
                (end, "\"\"")
            }
            _ => {
                // A name that only ends in `url` is no function, and a quoted
                // address is a string.
                let named = style[..at].chars().next_back().is_some_and(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, '#' | '@' | '_' | '-') || c >= '\u{80}'
                });
                let quoted = rest
                    .trim_start_matches(['\t', '\n', '\u{c}', '\r', ' '])
                    .starts_with(['"', '\'']);
                if named || quoted {
                    from = at + 1;
                    continue;
                }
                let end = past(")");
                bad |= !plain.is_match(&style[at..end]);
                (end, "url()")
            }
        };
        declarations += &style[copied..at];
        declarations += replacement;
        copied = end;
        from = end;
    }
    if bad {
        return false;
    }
    declarations += &style[copied..];
    // A semicolon inside a block is part of a value.
    let mut closers = Vec::new();
    let mut parts = Vec::new();
    let mut start = 0;
    for (at, c) in declarations.char_indices() {
        match c {
            '(' => closers.push(')'),
            '[' => closers.push(']'),
            '{' => closers.push('}'),
            ')' | ']' | '}' => {
                if closers.pop() != Some(c) {
                    return false;
                }
            }
            ';' if closers.is_empty() => {
                parts.push(&declarations[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    if !closers.is_empty() {
        return false;
    }
    parts.push(&declarations[start..]);
    let declaration = re!(
        r"^[\t\n\f\r ]*((?i-u:display|all))[\t\n\f\r ]*:([^!]+)![\t\n\f\r ]*(?i-u:important)[\t\n\f\r ]*$"
    );
    let mut hidden = false;
    for part in parts {
        let Some(found) = declaration.captures(part) else {
            continue;
        };
        let value = js::trim(&found[2]);
        if !value.is_empty() {
            hidden = found[1].eq_ignore_ascii_case("display")
                && found[2]
                    .trim_matches(['\t', '\n', '\u{c}', '\r', ' '])
                    .eq_ignore_ascii_case("none");
        }
    }
    hidden
}

fn inline_hidden(attributes: &Attributes) -> bool {
    // JavaScript's `\s`, which is not Rust's.
    re!(concat!(
        r"(?i)(?:^|;)[\s\x{feff}--\x{85}]*",
        r"(?:display[\s\x{feff}--\x{85}]*:[\s\x{feff}--\x{85}]*none",
        r"|visibility[\s\x{feff}--\x{85}]*:[\s\x{feff}--\x{85}]*(?:hidden|collapse))",
        r"[\s\x{feff}--\x{85}]*(?:!important[\s\x{feff}--\x{85}]*)?(?:;|$)"
    ))
    .is_match(attribute(attributes, "style").unwrap_or_default())
}

impl Builder<'_, '_> {
    /// The name of the part's root element; `name` when it is the root.
    fn root_name<'a>(&'a self, name: &'a str) -> &'a str {
        self.tags.first().map_or(name, |(root, _)| root)
    }

    fn is_xhtml(&self, name: &str, scope: &[Id]) -> bool {
        match self.tree.namespace_of(name, scope) {
            Some(namespace) => namespace == XHTML,
            None => !name.contains(':') && self.root_name(name) == "html",
        }
    }

    /// The name of the document element above or at `id`.
    fn document_name(&self, id: Id) -> &str {
        self.tree.name(self.stack.get(1).copied().unwrap_or(id))
    }

    pub(super) fn epub_opened(&mut self, id: Id, name: &str, attributes: &Attributes) {
        let element = self.tree.name(id).to_owned();
        let element = element.as_str();
        let namespace = self.namespace(name).map(str::to_owned);
        let mathml = namespace.as_deref() == Some(MATHML);
        let parent = self.parent();
        let xhtml = self.is_xhtml(name, &self.stack);
        if element == "table" {
            self.tree.node_mut(id).epub_table = true;
        }
        // Adjacent numbers stay apart without space around operators.
        if element == "mspace" && mathml {
            let width = attribute(attributes, "width");
            self.tree.node_mut(id).math_expression = mathml::has_positive_width(width);
        }
        if mathml
            && matches!(
                element,
                "math" | "mstyle" | "mo" | "mover" | "munder" | "munderover"
            )
        {
            // Defaults of the styles above, taken before the operator is
            // unwrapped.
            let style = self
                .stack
                .iter()
                .rev()
                .copied()
                .find(|it| self.tree.node(*it).mathml_style);
            if let Some(style) = style {
                for key in ["accent", "accentunder", "form", "movablelimits"] {
                    if let Some(value) = self.tree.attr(style, key).map(str::to_owned) {
                        let node = self.tree.node_mut(id);
                        node.attrs.entry(key.to_owned()).or_insert(value);
                    }
                }
            }
            if element == "math" || element == "mstyle" {
                self.tree.node_mut(id).mathml_style = true;
            }
        }
        if mathml {
            let node = self.tree.node_mut(id);
            match element {
                "semantics" => node.mathml_first_child_seen = Some(false),
                "mtable" => node.mathml_table = Some("mtable"),
                "mtr" => node.mathml_table = Some("mtr"),
                "mtd" => node.mathml_table = Some("mtd"),
                _ => {}
            }
        }
        if element == "svg" && namespace.as_deref() == Some(SVG) {
            self.tree.node_mut(id).epub_svg = true;
        }
        if matches!(element, "nav" | "main" | "details" | "summary" | "center") && xhtml {
            self.tree.node_mut(id).epub_block = true;
        }
        let inherited = self.tree.node(parent).epub_script;
        if (element == "sup" || element == "sub" || inherited.is_some()) && xhtml {
            self.tree.node_mut(id).epub_script = match element {
                "sup" => Some(Script::Super),
                "sub" => Some(Script::Sub),
                _ => inherited,
            };
        }
    }

    /// Only one branch of an `epub:switch` is shown.
    pub(super) fn epub_switch(&mut self, id: Id, parent: Id, name: &str, attributes: &Attributes) {
        let element = self.tree.name(id).to_owned();
        let element = element.as_str();
        if !matches!(element, "switch" | "case" | "default") || self.namespace(name) != Some(OPS) {
            return;
        }
        if element == "switch" {
            let branch = self.epub.0.get(&id).copied().filter(|branch| {
                let children = &self.tree.node(id).children;
                children
                    .iter()
                    .any(|child| matches!(child, Child::Node(it) if it == branch))
            });
            let (children, has_text) = branch.map_or_else(
                || (Vec::new(), false),
                |branch| {
                    let branch = self.tree.node_mut(branch);
                    (std::mem::take(&mut branch.children), branch.has_text)
                },
            );
            let node = self.tree.node_mut(id);
            node.children = children;
            node.has_text = has_text;
            return;
        }
        let chosen = self.epub.0.get(&parent).copied();
        if self.tree.name(parent) != "switch"
            || chosen.is_some_and(|it| self.tree.name(it) == "case")
        {
            return;
        }
        let required = attribute(attributes, "required-namespace").map(js::trim);
        let supported = matches!(required, Some(MATHML | SVG));
        let modules = attribute(attributes, "required-modules").map_or("", js::trim);
        if (element == "default" && chosen.is_none())
            || (element == "case" && supported && modules.is_empty())
        {
            self.epub.0.insert(parent, id);
        }
    }

    /// Whether a reader of the book never sees the element.
    pub(super) fn epub_left_out(&self, id: Id, name: &str, attributes: &Attributes) -> bool {
        let element = self.tree.name(id);
        if element == "template" && self.is_xhtml(name, &self.stack) {
            return true;
        }
        if element == "metadata" && self.namespace(name) == Some(SVG) {
            return true;
        }
        let root = self.document_name(id);
        if root == "html"
            && attribute(attributes, "hidden")
                .is_some_and(|it| !it.eq_ignore_ascii_case("until-found"))
        {
            return true;
        }
        (root == "html" || root == "svg")
            && important_display_none(attribute(attributes, "style").unwrap_or_default())
    }

    /// Note references in brackets, ruby readings in parentheses and MathML
    /// on one line.
    pub(super) fn epub_settle(&mut self, id: Id, name: &str, attributes: &Attributes) -> Flow {
        let element = self.tree.name(id).to_owned();
        let element = element.as_str();
        let namespace = self.namespace(name).map(str::to_owned);
        let mathml = namespace.as_deref() == Some(MATHML);
        if element == "text" && namespace.as_deref() == Some(SVG) {
            self.tree.node_mut(id).epub_svg_text = true;
        }
        let above = &self.stack[..self.stack.len() - 1];
        if self.tree.node(id).epub_svg && !above.iter().any(|it| self.tree.node(*it).epub_svg) {
            // Once over the whole drawing, so nested ones share its order.
            let labels = self.tree.all(
                id,
                &["text"],
                &["defs", "head", "del", "moveFrom", "instrText", "rPh", "pPr"],
            )?;
            let labels: Vec<Id> = labels
                .into_iter()
                .filter(|it| {
                    let label = self.tree.node(*it);
                    label.epub_svg_text && label.has_text
                })
                .collect();
            for label in labels.into_iter().skip(1) {
                self.tree.node_mut(label).epub_svg_label_break = true;
            }
        }
        if element == "a" && self.is_xhtml(name, &self.stack) {
            let words = |value: &str| value.split(js::space).any(|it| it == "noteref");
            let typed = self
                .attribute(attributes, "type", &self.stack, OPS)
                .is_some_and(words);
            let role = attribute(attributes, "role")
                .is_some_and(|role| role.split(js::space).any(|it| it == "doc-noteref"));
            if typed || role {
                self.note_reference(id)?;
            }
        }
        if element == "ruby"
            && self
                .stack
                .get(1)
                .is_some_and(|it| self.tree.name(*it) == "html")
        {
            self.ruby_readings(id);
        }
        if mathml {
            let children = &self.tree.node(id).children;
            if element == "mn"
                && children.len() > 1
                && children.iter().all(|it| matches!(it, Child::Text(_)))
            {
                let joined = self.tree.joined(id);
                self.tree.node_mut(id).children = vec![Child::Text(joined)];
            }
            let ancestors = &self.stack[..self.stack.len() - 1];
            match element {
                "mfrac" | "msup" | "msub" | "msubsup" | "munder" | "mover" | "munderover"
                | "msqrt" | "mroot" | "mphantom" => {
                    let thickness = attribute(attributes, "linethickness");
                    mathml::expression(&mut self.tree, id, thickness, ancestors)?;
                }
                "mmultiscripts" => mathml::multiscripts(&mut self.tree, id)?,
                _ => {}
            }
        }
        if self.tree.node(id).mathml_table == Some("mtable") {
            let ancestors = &self.stack[..self.stack.len() - 1];
            mathml::table(&mut self.tree, id, ancestors);
        }
        if element == "mfenced" && mathml {
            mathml::fence(&mut self.tree, id);
        }
        Ok(())
    }

    /// Pictures and task boxes, which are told apart by their attributes.
    pub(super) fn epub_drawn(&mut self, id: Id, attributes: &Attributes) -> Flow {
        let element = self.tree.name(id).to_owned();
        if self
            .stack
            .get(1)
            .is_none_or(|it| self.tree.name(*it) != "html")
        {
            return Ok(());
        }
        if element == "img"
            && let Some(alt) = attribute(attributes, "alt")
            && !js::blank(alt)
            && !inline_hidden(attributes)
        {
            let node = self.tree.node_mut(id);
            node.image_description = Some(alt.into());
            node.has_text = true;
        }
        if element == "input"
            && attribute(attributes, "type").is_some_and(|it| it.eq_ignore_ascii_case("checkbox"))
            && !inline_hidden(attributes)
        {
            let mark = if attributes.contains_key("checked") {
                "☒ "
            } else {
                "☐ "
            };
            self.hold(1)?;
            let node = self.tree.node_mut(id);
            node.children = vec![Child::Text(mark.to_owned())];
            node.has_text = true;
        }
        Ok(())
    }

    fn note_reference(&mut self, id: Id) -> Flow {
        let mut label = String::new();
        let digits = re!(r"^[\s\x{feff}\p{Nd}]*$");
        let read = walk::text(&self.tree, id, &mut |part| match part {
            walk::Part::Text(value) if digits.is_match(&value) => {
                label.push_str(&value);
                Ok(())
            }
            _ => Err(Stop::Enough),
        });
        match read {
            Ok(()) => {}
            Err(Stop::Enough) => label.clear(),
            Err(stop) => return Err(stop),
        }
        let label = js::trim(&label);
        if !label.is_empty() {
            self.tree.node_mut(id).children = vec![
                Child::Text("[".to_owned()),
                Child::Text(label.to_owned()),
                Child::Text("]".to_owned()),
            ];
        }
        Ok(())
    }

    /// A reading without `rp` brackets of its own gets parentheses.
    fn ruby_readings(&mut self, ruby: Id) {
        let parts: Vec<Option<Id>> = self
            .tree
            .node(ruby)
            .children
            .iter()
            .filter_map(|child| match child {
                Child::Text(text) => (!js::blank(text)).then_some(None),
                Child::Node(child) => {
                    let part = self.tree.node(*child);
                    let kept = !walk::hidden(&part.name) && (part.name != "rp" || part.has_text);
                    kept.then_some(Some(*child))
                }
            })
            .collect();
        for (at, part) in parts.iter().enumerate() {
            let Some(part) = *part else { continue };
            let node = self.tree.node(part);
            let rtc = node.name == "rtc";
            if (node.name != "rt" && !rtc) || !node.has_text {
                continue;
            }
            let fallback = |at: Option<usize>| {
                at.and_then(|at| parts.get(at).copied().flatten())
                    .is_some_and(|it| self.tree.name(it) == "rp")
            };
            if rtc
                && self
                    .tree
                    .elements(part)
                    .any(|it| self.tree.name(it) == "rp")
            {
                continue;
            }
            let (before, after) = (fallback(at.checked_sub(1)), fallback(Some(at + 1)));
            // A lone `rp` beside an `rtc` closes or opens the brackets of an
            // `rt` next to it.
            if if rtc {
                before && after
            } else {
                before || after
            } {
                continue;
            }
            let node = self.tree.node_mut(part);
            node.children.insert(0, Child::Text("(".to_owned()));
            node.children.push(Child::Text(")".to_owned()));
        }
    }

    /// A raised or lowered number keeps its place as its digits.
    pub(super) fn epub_text(&self, id: Id, value: String) -> String {
        match self.tree.node(id).epub_script {
            Some(script)
                if self.format() == Format::Epub
                    && js::len(&value) <= crate::MAX_OUTPUT
                    && word::numberish(&value) =>
            {
                word::script_number(&value, script)
            }
            _ => value,
        }
    }
}
