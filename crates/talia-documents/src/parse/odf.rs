//! What OpenDocument adds to reading a part: text styles that hide, raise or
//! re-font a run, hidden layers, sections and fields, form controls, a
//! drawing's title and description, and paragraph white space.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use super::{Builder, Context, MAX_NODES, xml};
use crate::js::{self, re};
use crate::package::posix;
use crate::stop::{Flow, Stop};
use crate::walk::{self, schema_true};
use crate::xml::scan::Attributes;
use crate::xml::tree::{Child, Id, Node, OdfScript, ROOT, Script, Tree};
use crate::{Format, MAX_OUTPUT, word};

const DRAW: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
const DRAW_OOO: &str = "http://openoffice.org/2010/draw";
const LOEXT: &str = "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0";
const PRESENTATION: &str = "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0";
const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
const FORM: &str = "urn:oasis:names:tc:opendocument:xmlns:form:1.0";
const SVG: &str = "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0";

/// A property of a style: what it says itself, and what its chain of parents
/// gave once asked.
#[derive(Debug, Default)]
struct Property<T: Copy> {
    own: Option<T>,
    resolved: Cell<Option<Option<T>>>,
}

impl<T: Copy> Property<T> {
    fn new(own: Option<T>) -> Self {
        Self {
            own,
            resolved: Cell::new(None),
        }
    }
}

#[derive(Debug)]
struct Style {
    parent: Option<String>,
    hidden: Property<bool>,
    script: Property<OdfScript>,
    symbol: Property<bool>,
}

/// A `parent-style-name` names a common style, never an automatic one.
#[derive(Debug, Default)]
struct Family {
    common: HashMap<String, Style>,
    automatic: HashMap<String, Style>,
}

impl Family {
    fn property<T: Copy>(
        &self,
        name: Option<&str>,
        property: impl Fn(&Style) -> &Property<T>,
    ) -> Option<T> {
        let name = name?;
        let mut style = self.automatic.get(name).or_else(|| self.common.get(name));
        if let Some(resolved) = style.and_then(|style| property(style).resolved.get()) {
            return resolved;
        }
        let mut visited: Vec<&Style> = Vec::new();
        let mut seen: HashSet<*const Style> = HashSet::new();
        let mut value = None;
        while let Some(found) = style {
            if !seen.insert(std::ptr::from_ref(found)) {
                break;
            }
            if let Some(resolved) = property(found).resolved.get() {
                value = resolved;
                break;
            }
            visited.push(found);
            value = property(found).own;
            if value.is_some() {
                break;
            }
            style = found
                .parent
                .as_ref()
                .and_then(|parent| self.common.get(parent));
        }
        for style in visited {
            property(style).resolved.set(Some(value));
        }
        value
    }
}

/// What a formula's object shows.
#[derive(Debug, Clone, Copy)]
enum Shown {
    /// Its `math` element, in the tree of `content.xml`.
    Math(Id),
    LeftOut,
    Nothing,
}

/// The parts that may be formulas, and what has been made of those drawn.
/// Only `content.xml` draws them.
#[derive(Debug, Default)]
pub(crate) struct Formulas {
    sources: HashMap<String, String>,
    folded: HashMap<String, String>,
    /// A formula is read once however often it is drawn.
    shown: HashMap<String, Shown>,
    nodes: usize,
}

impl Formulas {
    pub fn new(sources: HashMap<String, String>, folded: HashMap<String, String>) -> Self {
        Self {
            sources,
            folded,
            ..Self::default()
        }
    }

    /// The part an object names: what it showed before, or the source to
    /// read, which is none once the formulas are at their limit.
    fn drawn(&mut self, part: &str) -> Option<(String, Option<Shown>, Option<String>)> {
        let held = |name: &str| self.shown.contains_key(name) || self.sources.contains_key(name);
        let name = if held(part) {
            part.to_owned()
        } else {
            self.folded.get(&part.to_ascii_lowercase())?.clone()
        };
        if let Some(&shown) = self.shown.get(&name) {
            return Some((name, Some(shown), None));
        }
        let source = self.sources.remove(&name)?;
        let source = (self.nodes < MAX_NODES).then_some(source);
        Some((name, None, source))
    }
}

#[derive(Debug, Default)]
pub(crate) struct Styles {
    text: Family,
    paragraph: Family,
    /// A `style:font-face` name to its `svg:font-family`.
    fonts: HashMap<String, String>,
    pub formulas: Formulas,
}

/// What one part's form controls show, gathered before they are drawn.
#[derive(Default)]
pub(crate) struct Controls {
    shown: HashMap<String, String>,
    options: HashMap<Id, String>,
    /// Every drawn control repeats its field's text, so the copies share one
    /// budget.
    characters: usize,
}

pub(super) fn is_odf(format: Format) -> bool {
    matches!(format, Format::Odt | Format::Ods | Format::Odp)
}

/// A lone file name or path (`IMAGE_FILE`).
fn image_file(value: &str) -> bool {
    re!(
        r"(?i)^[^\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]+\.(?:png|jpe?g|gif|bmp|svg|webp|tiff?|emf|wmf)$"
    )
    .is_match(value)
}

/// `display="none"`, or `printer` alone.
fn off_screen(value: &str) -> bool {
    matches!(
        value.trim_matches(['\t', '\n', '\r', ' ']),
        "none" | "printer"
    )
}

/// Digits, signs and space, with at least one of the first two.
fn raised_number(value: &str) -> bool {
    word::numberish(js::trim(value))
}

/// `PT9H5M12S`, as Writer saves a time field, as a clock time.
fn form_time(raw: &str) -> String {
    if raw == "P0D" {
        return "00:00".to_owned();
    }
    let found = raw
        .strip_prefix("PT")
        .filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        .and_then(|_| {
            re!(r"^PT(?:([0-9]+)H)?(?:([0-9]+)M)?(?:([0-9]+)(?:\.([0-9]+))?S)?$").captures(raw)
        });
    let Some(found) = found else {
        return raw.to_owned();
    };
    let group = |at| found.get(at).map(|it| it.as_str());
    let hours = group(1).unwrap_or("0");
    let minutes = group(2).unwrap_or("0");
    let seconds = group(3);
    let past = |value: &str, limit| js::number(value) >= limit;
    if past(hours, 24.0) || past(minutes, 60.0) || past(seconds.unwrap_or("0"), 60.0) {
        return raw.to_owned();
    }
    let clock = format!("{hours:0>2}:{minutes:0>2}");
    let Some(seconds) = seconds else {
        return clock;
    };
    let fraction = group(4).unwrap_or_default().trim_end_matches('0');
    let point = if fraction.is_empty() { "" } else { "." };
    format!("{clock}:{seconds:0>2}{point}{fraction}")
}

struct Tail {
    node: Id,
    index: usize,
}

struct Collapse {
    after_space: bool,
    after_hard_space: bool,
    /// The last text with something in it.
    tail: Option<Tail>,
}

impl Collapse {
    fn drop_last(tree: &mut Tree, tail: &Tail) {
        if let Some(Child::Text(value)) = tree.node_mut(tail.node).children.get_mut(tail.index) {
            value.pop();
        }
    }

    fn visit(&mut self, tree: &mut Tree, id: Id) -> Flow {
        tree.cancel.check()?;
        let control = tree.node(id).odf_control;
        for index in 0..tree.node(id).children.len() {
            let child = match &tree.node(id).children[index] {
                Child::Node(child) => Some(*child),
                Child::Text(_) => None,
            };
            if let Some(child) = child {
                let node = tree.node(child);
                if walk::hidden(&node.name) {
                    continue;
                }
                if node.space_count.is_none()
                    && node.image_description.is_none()
                    && !matches!(node.name.as_str(), "tab" | "line-break" | "p" | "h")
                {
                    self.visit(tree, child)?;
                } else {
                    self.after_hard_space =
                        node.image_description.is_none() && node.name != "p" && node.name != "h";
                    // A control's padding gives way to the hard space Writer
                    // saves beside it.
                    if self.after_hard_space
                        && self.after_space
                        && let Some(tail) = &self.tail
                        && tree.node(tail.node).odf_control
                    {
                        Self::drop_last(tree, tail);
                    }
                    self.after_space = false;
                    self.tail = None;
                }
                continue;
            }
            let Child::Text(text) = &tree.node(id).children[index] else {
                continue;
            };
            let mut value = re!(r"[ \t\r\n]+").replace_all(text, " ").into_owned();
            if (self.after_space || (self.after_hard_space && control)) && value.starts_with(' ') {
                value.remove(0);
            }
            if !value.is_empty() {
                self.after_hard_space = false;
                self.after_space = value.ends_with(' ');
                self.tail = Some(Tail { node: id, index });
            }
            tree.node_mut(id).children[index] = Child::Text(value);
        }
        Ok(())
    }
}

/// Paragraph character data turns tabs and line ends into spaces, collapses
/// runs of spaces and trims the ends.
fn collapse(tree: &mut Tree, paragraph: Id) -> Flow {
    let mut state = Collapse {
        after_space: true,
        after_hard_space: false,
        tail: None,
    };
    state.visit(tree, paragraph)?;
    if state.after_space
        && let Some(tail) = &state.tail
    {
        Collapse::drop_last(tree, tail);
    }
    Ok(())
}

impl Builder<'_, '_> {
    /// An attribute in the text namespace, where most of them are.
    fn text_attribute<'t>(&self, attributes: &'t Attributes, wanted: &str) -> Option<&'t str> {
        self.attribute(attributes, wanted, &self.stack, TEXT)
    }

    fn odf_hidden_field(&self, attributes: &Attributes) -> bool {
        self.text_attribute(attributes, "is-hidden")
            .is_some_and(schema_true)
    }

    fn odf_hidden_section(&self, name: &str, attributes: &Attributes) -> bool {
        self.namespace(name) == Some(TEXT)
            && attributes.iter().any(|(key, value)| {
                key.ends_with(":display")
                    && value.trim_matches(['\t', '\n', '\r', ' ']) == "none"
                    && self.namespace(key) == Some(TEXT)
            })
    }

    pub(super) fn odf_opened(&mut self, id: Id, name: &str, attributes: &Attributes) -> Flow {
        let format = self.format();
        let parent = self.parent();
        let element = self.tree.name(id).to_owned();
        let element = element.as_str();
        if element == "s" {
            let count = walk::repeat_count(self.tree.attr(id, "c"), 0)?;
            self.tree.node_mut(id).space_count = Some(count);
        }
        if format == Format::Odt && element == "table" && self.namespace(name) == Some(TABLE) {
            self.tree.node_mut(id).odt_table = true;
        }
        if format == Format::Odp && element == "page" {
            let title = self
                .attribute(attributes, "name", &self.stack, DRAW)
                .map(js::trim)
                .unwrap_or_default()
                .to_owned();
            self.tree.node_mut(id).odf_slide_name = Some(title);
        }
        self.odf_styling(id, parent, name, attributes);
        if element == "layer"
            && self.namespace(name) == Some(DRAW)
            && off_screen(
                self.attribute(attributes, "display", &self.stack, DRAW)
                    .unwrap_or_default(),
            )
            && let Some(layer) = self
                .attribute(attributes, "name", &self.stack, DRAW)
                .filter(|it| !it.is_empty())
                .map(str::to_owned)
            && let Some(layers) = self.context.layers.as_deref_mut()
        {
            layers.insert(layer);
        }
        let drawing = self.namespace(name) == Some(DRAW);
        if drawing && element == "text-box" {
            self.tree.node_mut(id).odf_inline_paragraphs = true;
        }
        let anchor = drawing
            .then(|| self.text_attribute(attributes, "anchor-type"))
            .flatten()
            .map(js::trim);
        // Only a character-anchored drawing sits in the line.
        match anchor {
            Some("as-char") => self.tree.node_mut(id).odf_inline_paragraphs = true,
            Some(anchor) if !anchor.is_empty() => self.tree.node_mut(id).odf_floating = true,
            _ => {}
        }
        if format == Format::Odt
            && element == "hidden-paragraph"
            && self.namespace(name) == Some(TEXT)
        {
            let paragraph = self
                .stack
                .iter()
                .rev()
                .copied()
                .find(|&it| matches!(self.tree.name(it), "p" | "h"));
            // A visible field keeps the paragraph even if another hides it.
            if let Some(paragraph) = paragraph
                && self.tree.node(paragraph).odf_paragraph_hidden != Some(false)
            {
                let hidden = self.odf_hidden_field(attributes);
                self.tree.node_mut(paragraph).odf_paragraph_hidden = Some(hidden);
            }
        }
        Ok(())
    }

    /// What an element takes from its parent and its style, and what a style
    /// definition says.
    fn odf_styling(&mut self, id: Id, parent: Id, name: &str, attributes: &Attributes) {
        if self.context.odf.is_none() {
            return;
        }
        let element = self.tree.name(id).to_owned();
        let element = element.as_str();
        let paragraph = matches!(element, "p" | "h");
        let above = self.tree.node(parent);
        let (span_hidden, script, symbol) = (
            above.odf_span_hidden == Some(true),
            above.odf_script,
            above.odf_symbol == Some(true),
        );
        let node = self.tree.node_mut(id);
        if span_hidden {
            node.odf_span_hidden = Some(true);
        }
        // A raised span covers its links and nested spans, but not the
        // paragraphs of notes it holds.
        if let Some(script @ (OdfScript::Super | OdfScript::Sub)) = script
            && !paragraph
        {
            node.odf_script = Some(script);
        }
        if symbol && !paragraph {
            node.odf_symbol = Some(true);
        }
        let namespace = self.namespace(name).map(str::to_owned);
        let namespace = namespace.as_deref();
        let text_family = matches!(element, "span" | "ruby-text");
        if (text_family || paragraph) && namespace == Some(TEXT) {
            let style = self.text_attribute(attributes, "style-name");
            let Some(styles) = self.context.odf.as_deref() else {
                return;
            };
            let family = if text_family {
                &styles.text
            } else {
                &styles.paragraph
            };
            if family.common.len() + family.automatic.len() > 0 {
                let hidden = (element != "ruby-text")
                    .then(|| family.property(style, |it| &it.hidden))
                    .flatten();
                let script = (element == "span")
                    .then(|| family.property(style, |it| &it.script))
                    .flatten();
                // A ruby reading names its own style, so it can leave a
                // Symbol span's font.
                let symbol = family.property(style, |it| &it.symbol);
                let node = self.tree.node_mut(id);
                if hidden.is_some() {
                    node.odf_span_hidden = hidden;
                }
                if script.is_some() {
                    node.odf_script = script;
                }
                if symbol.is_some() {
                    node.odf_symbol = symbol;
                }
            }
        }
        if element == "font-face"
            && self.tree.name(parent) == "font-face-decls"
            && namespace == Some(STYLE)
        {
            let face = self
                .attribute(attributes, "name", &self.stack, STYLE)
                .map(js::trim)
                .filter(|it| !it.is_empty());
            let font = self
                .attribute(attributes, "font-family", &self.stack, SVG)
                .map(js::trim)
                .filter(|it| !it.is_empty());
            if let (Some(face), Some(font)) = (face, font) {
                let (face, font) = (face.to_owned(), font.to_owned());
                if let Some(styles) = self.context.odf.as_deref_mut() {
                    styles.fonts.insert(face, font);
                }
            }
        }
        if element == "text-properties"
            && self.tree.name(parent) == "style"
            && namespace == Some(STYLE)
        {
            self.odf_text_properties(parent, attributes);
        }
    }

    fn odf_text_properties(&mut self, style: Id, attributes: &Attributes) {
        let of = |wanted, namespace| {
            self.attribute(attributes, wanted, &self.stack, namespace)
                .map(js::trim)
        };
        let script = of("text-position", STYLE)
            .and_then(|it| it.split(js::space).next())
            .filter(|position| !position.is_empty())
            .map(|position| {
                let offset = re!(r"^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)%$")
                    .is_match(position)
                    .then(|| position.trim_end_matches('%').parse::<f64>().ok())
                    .flatten()
                    .unwrap_or(0.0);
                if position == "super" || offset > 0.0 {
                    OdfScript::Super
                } else if position == "sub" || offset < 0.0 {
                    OdfScript::Sub
                } else {
                    OdfScript::Baseline
                }
            });
        // Writer keeps characters it shows in the Symbol font as U+F020 to
        // U+F0FF, as Word does.
        let font = match of("font-name", STYLE) {
            None => of("font-family", FO),
            Some(face) => Some(
                self.context
                    .odf
                    .as_deref()
                    .and_then(|styles| styles.fonts.get(face))
                    .map_or(face, String::as_str),
            ),
        };
        let symbol = font.filter(|font| !font.is_empty()).map(|font| {
            re!(r#"^(?:(?i-u:symbol)|'(?i-u:symbol)'|"(?i-u:symbol)")$"#).is_match(font)
        });
        let display = match self.text_attribute(attributes, "display").map(js::trim) {
            Some("none") => Some(true),
            Some("true") => Some(false),
            _ => None,
        };
        let node = self.tree.node_mut(style);
        if script.is_some() {
            node.odf_script = script;
        }
        if symbol.is_some() {
            node.odf_symbol = symbol;
        }
        if display.is_some() {
            node.odf_style_hidden = display;
        }
    }

    /// A style definition, kept for the parts that name it.
    pub(super) fn odf_record_style(
        &mut self,
        id: Id,
        parent: Id,
        name: &str,
        attributes: &Attributes,
    ) {
        let owner = self.tree.name(parent);
        let common = owner == "styles";
        if self.context.odf.is_none()
            || self.tree.name(id) != "style"
            || !(common || owner == "automatic-styles")
            || self.namespace(name) != Some(STYLE)
        {
            return;
        }
        let of = |wanted| self.attribute(attributes, wanted, &self.stack, STYLE);
        let text = match of("family") {
            Some("text") => true,
            Some("paragraph") => false,
            _ => return,
        };
        let Some(title) = of("name").map(str::to_owned) else {
            return;
        };
        let node = self.tree.node(id);
        let style = Style {
            parent: of("parent-style-name").map(str::to_owned),
            hidden: Property::new(node.odf_style_hidden),
            script: Property::new(node.odf_script),
            symbol: Property::new(node.odf_symbol),
        };
        if let Some(styles) = self.context.odf.as_deref_mut() {
            let family = if text {
                &mut styles.text
            } else {
                &mut styles.paragraph
            };
            let map = if common {
                &mut family.common
            } else {
                &mut family.automatic
            };
            map.insert(title, style);
        }
    }

    /// Whether the closing element is one the document does not show.
    pub(super) fn odf_left_out(
        &self,
        id: Id,
        parent: Id,
        name: &str,
        attributes: &Attributes,
    ) -> bool {
        let format = self.format();
        let node = self.tree.node(id);
        let element = node.name.as_str();
        let ancestors = &self.stack[..self.stack.len() - 1];
        let under = |wanted| ancestors.iter().any(|&it| self.tree.name(it) == wanted);
        let off = self
            .attribute(attributes, "display", &self.stack, DRAW_OOO)
            .unwrap_or_default();
        let on_hidden_layer = self.context.layers.as_deref().is_some_and(|layers| {
            layers.contains(
                self.attribute(attributes, "layer", &self.stack, DRAW)
                    .unwrap_or_default(),
            )
        });
        (node.odf_span_hidden == Some(true) && node.children.is_empty())
            || (node.odf_paragraph_hidden == Some(true) && self.namespace(name) == Some(TEXT))
            || (element == "annotation" && self.tree.name(parent) != "semantics")
            // LibreOffice saves objects hidden on screen this way.
            || off_screen(off)
            || on_hidden_layer
            || (format == Format::Odt
                && element == "hidden-text"
                && self.namespace(name) == Some(TEXT)
                && self.odf_hidden_field(attributes))
            || (format == Format::Odt
                && element == "section"
                && self.odf_hidden_section(name, attributes))
            || (format == Format::Odp
                && (element == "page-thumbnail"
                    || (element == "frame"
                        && self.namespace(name) == Some(DRAW)
                        && matches!(
                            self.attribute(attributes, "class", &self.stack, PRESENTATION),
                            Some("page" | "page-number" | "date-time" | "header" | "footer")
                        )))
                && under("notes"))
            // Drawings anchored in a cell are not cell data.
            || (format == Format::Ods && under("table-cell") && self.namespace(name) == Some(DRAW))
    }

    /// An object that draws a formula shows its MathML, read like an EPUB's.
    fn formula(&mut self, id: Id) -> Flow {
        let Some(href) = self.tree.attr(id, "href").filter(|it| !it.is_empty()) else {
            return Ok(());
        };
        let part = format!(
            "{}/content.xml",
            posix::normalize(href).trim_end_matches('/')
        );
        let Some(odf) = self.context.odf.as_deref_mut() else {
            return Ok(());
        };
        let Some((name, known, source)) = odf.formulas.drawn(&part) else {
            return Ok(());
        };
        let shown = match (known, source) {
            (Some(known), _) => known,
            (None, source) => {
                let shown = match source {
                    Some(source) => self.read_formula(&source)?,
                    None => Shown::LeftOut,
                };
                if let Some(odf) = self.context.odf.as_deref_mut() {
                    odf.formulas.shown.insert(name, shown);
                }
                shown
            }
        };
        let shown = match shown {
            Shown::Math(math) => Child::Node(math),
            Shown::LeftOut => Child::Text("[Formula left out]".to_owned()),
            Shown::Nothing => return Ok(()),
        };
        let mut children = vec![shown];
        // An Impress formula is a shape of its own, which ends its line.
        if self.format() == Format::Odp {
            children.push(Child::Text("\n".to_owned()));
        }
        let node = self.tree.node_mut(id);
        node.children = children;
        node.has_text = true;
        Ok(())
    }

    /// The `math` element of a formula part, moved into this tree. A damaged
    /// part must not hide the rest of the document.
    fn read_formula(&mut self, source: &str) -> Flow<Shown> {
        let mut context = Context {
            held: self.context.held.clone(),
            ..Context::new(Format::Epub, self.context.cancel)
        };
        let mut formula = match xml(source, &mut context) {
            Ok(formula) => formula,
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
            Err(Stop::NodeLimit) => return Ok(Shown::LeftOut),
            Err(_) => return Ok(Shown::Nothing),
        };
        let math = formula
            .elements(ROOT)
            .find(|&it| formula.name(it) == "math");
        let Some(math) = math else {
            return Ok(Shown::Nothing);
        };
        // All formulas together get one part's worth of elements.
        let Some(odf) = self.context.odf.as_deref_mut() else {
            return Ok(Shown::Nothing);
        };
        odf.formulas.nodes += formula.len();
        if odf.formulas.nodes > MAX_NODES {
            return Ok(Shown::LeftOut);
        }
        // Linear formulas such as x need spaces kept around them too.
        formula.node_mut(math).math_expression = true;
        Ok(Shown::Math(self.tree.graft(formula, math)))
    }

    /// What is rewritten in an element that stays.
    pub(super) fn odf_settle(&mut self, id: Id, name: &str, attributes: &Attributes) -> Flow {
        let format = self.format();
        let element = self.tree.name(id).to_owned();
        let element = element.as_str();
        let namespace = self.namespace(name).map(str::to_owned);
        let namespace = namespace.as_deref();
        if element == "object" && namespace == Some(DRAW) {
            self.formula(id)?;
        }
        if format == Format::Odt && element == "note" && namespace == Some(TEXT) {
            let citation = self.tree.named(id, "note-citation");
            let body = self.tree.named(id, "note-body");
            if let (Some(citation), Some(body)) = (citation, body)
                && self.tree.node(citation).has_text
                && self.tree.node(body).has_text
            {
                self.tree.node_mut(body).odf_inline_paragraphs = true;
                self.tree.node_mut(id).children = vec![
                    Child::Text("[".to_owned()),
                    Child::Node(citation),
                    Child::Text(": ".to_owned()),
                    Child::Node(body),
                    Child::Text("]".to_owned()),
                ];
            }
        }
        if format == Format::Odt
            && element == "hidden-text"
            && namespace == Some(TEXT)
            && self.tree.node(id).odf_span_hidden != Some(true)
        {
            // The visible field value is in `text:string-value` when present.
            if let Some(value) = self.text_attribute(attributes, "string-value") {
                let node = self.tree.node_mut(id);
                node.has_text = !js::blank(value);
                node.children = vec![Child::Text(value.to_owned())];
            }
        }
        if element == "ruby" && namespace == Some(TEXT) {
            let base = self.tree.named(id, "ruby-base");
            let reading = self.tree.named(id, "ruby-text");
            if let (Some(base), Some(reading)) = (base, reading)
                && self.tree.node(base).has_text
                && self.tree.node(reading).has_text
            {
                self.tree.node_mut(id).children = vec![
                    Child::Node(base),
                    Child::Text("(".to_owned()),
                    Child::Node(reading),
                    Child::Text(")".to_owned()),
                ];
            }
        }
        if matches!(format, Format::Odt | Format::Odp) {
            self.form_value(id, element, namespace);
        }
        if element != "page" && namespace == Some(DRAW) {
            self.drawing_description(id);
        }
        Ok(())
    }

    /// Writer and Impress draw a form control apart from its value; a
    /// `draw:control` names it by id.
    fn form_value(&mut self, id: Id, element: &str, namespace: Option<&str>) {
        let attr = |key| self.tree.attr(id, key);
        let selected = || attr("current-selected").is_some_and(schema_true);
        if matches!(element, "checkbox" | "radio")
            && namespace == Some(FORM)
            && let Some(key) = attr("id").filter(|it| !it.is_empty())
        {
            let mark = match element {
                "checkbox" if attr("current-state") == Some("checked") => "☒",
                "checkbox" => "☐",
                _ if selected() => "◉",
                _ => "○",
            };
            let shown = format!("{mark} {}", attr("label").unwrap_or_default());
            let shown = js::trim_end(&shown).to_owned();
            let key = key.to_owned();
            self.controls.shown.insert(key, shown);
        }
        let field = matches!(
            element,
            "option"
                | "listbox"
                | "combobox"
                | "text"
                | "textarea"
                | "formatted-text"
                | "date"
                | "time"
                | "number"
                | "fixed-text"
        );
        if field && namespace == Some(FORM) {
            let attr = |key| self.tree.attr(id, key);
            let parent = self.parent();
            if element == "option" && self.tree.name(parent) == "listbox" {
                let label = attr("current-selected")
                    .is_some_and(schema_true)
                    .then(|| attr("label").map(js::trim))
                    .flatten()
                    .filter(|it| !it.is_empty());
                if let Some(label) = label {
                    let before = self.controls.options.entry(parent).or_default();
                    let joint = if before.is_empty() { 0 } else { 2 };
                    if js::len(before) + js::len(label) + joint <= MAX_OUTPUT {
                        if joint > 0 {
                            before.push_str(", ");
                        }
                        before.push_str(label);
                    }
                }
            } else if element != "option"
                && let Some(key) = attr("id").filter(|it| !it.is_empty())
            {
                let choice = match element {
                    "listbox" => self.controls.options.get(&id).map(String::as_str),
                    "fixed-text" => attr("label").map(js::trim),
                    _ => attr("current-value").map(js::trim),
                };
                // Writer saves a cleared date field as the zero date.
                let choice = choice
                    .filter(|it| !it.is_empty())
                    .filter(|it| !(element == "date" && *it == "0000-00-00"));
                if let Some(choice) = choice {
                    let choice = if element == "time" {
                        form_time(choice)
                    } else {
                        choice.to_owned()
                    };
                    let key = key.to_owned();
                    self.controls.shown.insert(key, choice);
                }
            }
        }
        if element == "control"
            && namespace == Some(DRAW)
            && let Some(shown) = self
                .controls
                .shown
                .get(self.tree.attr(id, "control").unwrap_or_default())
                .filter(|it| !it.is_empty())
            && self.controls.characters + js::len(shown) <= MAX_OUTPUT
        {
            let shown = shown.clone();
            self.controls.characters += js::len(&shown);
            // An Impress control is a shape of its own, so it reads like a
            // text box's paragraph.
            let child = if self.format() == Format::Odp {
                Child::Node(self.tree.push(Node {
                    name: "p".to_owned(),
                    children: vec![Child::Text(shown)],
                    has_text: true,
                    ..Node::default()
                }))
            } else {
                Child::Text(format!(" {shown} "))
            };
            let node = self.tree.node_mut(id);
            node.children.insert(0, child);
            node.odf_control = true;
            node.has_text = true;
        }
    }

    /// A drawing object's SVG title and description are its alternative text,
    /// and stand in only for themselves.
    fn drawing_description(&mut self, id: Id) {
        let labels: Vec<Id> = self
            .tree
            .elements(id)
            .filter(|&it| matches!(self.tree.name(it), "title" | "desc"))
            .collect();
        let Some(&first) = labels.first() else {
            return;
        };
        let description = labels
            .iter()
            .map(|&label| self.tree.joined(label))
            // A picture's file name is not its description.
            .filter(|label| !image_file(js::trim(label)))
            .collect::<Vec<_>>()
            .join(" ");
        let description = js::trim(&js::collapse(&description, " ")).to_owned();
        let shown = !description.is_empty();
        let text = self.tree.push(Node {
            name: "desc".to_owned(),
            image_description: Some(description.into()),
            has_text: true,
            ..Node::default()
        });
        let labels: HashSet<Id> = labels.into_iter().collect();
        let children = std::mem::take(&mut self.tree.node_mut(id).children);
        self.tree.node_mut(id).children = children
            .into_iter()
            .filter_map(|child| match child {
                Child::Node(label) if labels.contains(&label) => {
                    (label == first && shown).then_some(Child::Node(text))
                }
                child => Some(child),
            })
            .collect();
    }

    pub(super) fn odf_close(&mut self, id: Id, name: &str) -> Flow {
        let format = self.format();
        let element = self.tree.name(id);
        if format == Format::Odp && element == "page-name" && self.tree.joined(id) == "<slide-name>"
        {
            let named = matches!(self.namespace(name), Some(TEXT | LOEXT));
            self.tree.node_mut(id).odf_slide_name_field = named;
        }
        if matches!(self.tree.name(id), "p" | "h") {
            collapse(&mut self.tree, id)?;
        }
        Ok(())
    }

    /// Text as an element's style shows it; `None` when the style hides it.
    pub(super) fn odf_text(&self, id: Id, value: &str) -> Option<String> {
        let node = self.tree.node(id);
        if node.odf_span_hidden == Some(true) {
            return None;
        }
        let script = match node.odf_script {
            Some(OdfScript::Super) => Some(Script::Super),
            Some(OdfScript::Sub) => Some(Script::Sub),
            Some(OdfScript::Baseline) | None => None,
        };
        // A sign can come in its own span, so it converts alone too.
        Some(match script {
            Some(script) if js::len(value) <= MAX_OUTPUT && raised_number(value) => {
                word::script_number(value, script)
            }
            _ => value.to_owned(),
        })
    }
}
