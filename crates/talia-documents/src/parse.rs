//! One XML part into its tree (`xml`): what is read off a tag as it opens,
//! and what is rewritten or left out as it closes. Tags match by their names
//! without prefixes, with the namespace checked where upstream checks it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::entities::ENTITIES;
use crate::js::{self, re};
use crate::stop::{Cancel, Flow, Stop};
use crate::walk::{self, hidden, schema_true};
use crate::word::{self, ComplexScript, Visibility};
use crate::xml::scan::{self, Attributes, Handler};
use crate::xml::tree::{Child, Held, Id, Node, ROOT, Script, Share, Tree, WordFonts};
use crate::{Format, office_math};

pub(crate) mod epub;
pub(crate) mod odf;

const MAX_DEPTH: usize = 128;
const MAX_NODES: usize = 200_000;
/// Attributes (with their local-name copies) and runs of text one part's tree
/// may hold. Elements alone bound neither.
const MAX_STORED: usize = 1_000_000;

const PRESENTATIONML: [&str; 2] = [
    "http://schemas.openxmlformats.org/presentationml/2006/main",
    "http://purl.oclc.org/ooxml/presentationml/main",
];
const DRAWINGML: [&str; 2] = [
    "http://schemas.openxmlformats.org/drawingml/2006/main",
    "http://purl.oclc.org/ooxml/drawingml/main",
];
pub(crate) const SPREADSHEETML: [&str; 2] = [
    "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
    "http://purl.oclc.org/ooxml/spreadsheetml/main",
];
const WORDPROCESSINGML: [&str; 2] = [
    "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    "http://purl.oclc.org/ooxml/wordprocessingml/main",
];
const OFFICE_MATH: [&str; 2] = [
    "http://schemas.openxmlformats.org/officeDocument/2006/math",
    "http://purl.oclc.org/ooxml/officeDocument/math",
];
const WORD_DRAWING: [&str; 2] = [
    "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing",
    "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing",
];
const DRAWING_PICTURE: [&str; 2] = [
    "http://schemas.openxmlformats.org/drawingml/2006/picture",
    "http://purl.oclc.org/ooxml/drawingml/picture",
];
const MARKUP_COMPATIBILITY: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const MICROSOFT_OFFICE: &str = "urn:schemas-microsoft-com:office:office";

fn of(namespaces: [&str; 2], found: Option<&str>) -> bool {
    found.is_some_and(|found| namespaces.contains(&found))
}

/// A lone path or file name is not a description (`IMAGE_PATH`).
fn image_path(value: &str) -> bool {
    re!(
        r"(?i)^(?:file:|[a-z]:[\\/]|[\\/]|\.{1,2}[\\/])|(?i)^(?:[^\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]+|[^\\/]*[\\/][^\n\r\u{2028}\u{2029}]*)\.(?:png|jpe?g|gif|bmp|svg|webp|tiff?|emf|wmf)$"
    )
    .is_match(value)
}

fn word_style_element(name: &str) -> bool {
    matches!(
        name,
        "styles"
            | "docDefaults"
            | "rPrDefault"
            | "style"
            | "basedOn"
            | "p"
            | "pPr"
            | "pStyle"
            | "rPr"
            | "rStyle"
            | "vanish"
    )
}

fn word_numbering_element(name: &str) -> bool {
    matches!(
        name,
        "numbering"
            | "abstractNum"
            | "num"
            | "abstractNumId"
            | "lvl"
            | "lvlOverride"
            | "numFmt"
            | "lvlText"
            | "numPr"
            | "numId"
            | "ilvl"
    )
}

/// The attribute that names a drawing's non-visual properties.
fn drawing_properties(drawing: &str) -> Option<&'static str> {
    Some(match drawing {
        "sp" => "nvSpPr",
        "grpSp" => "nvGrpSpPr",
        "pic" => "nvPicPr",
        "graphicFrame" => "nvGraphicFramePr",
        "cxnSp" => "nvCxnSpPr",
        _ => return None,
    })
}

/// How runs are looked at while a Word part is read (`wordStyles`).
pub(crate) enum WordStyles<'a> {
    None,
    /// The styles part itself: its attributes are recorded.
    Definitions,
    /// Text parts, when a style can hide a run.
    Visibility(&'a mut Visibility),
}

pub(crate) struct Context<'a> {
    pub format: Format,
    pub cancel: &'a Cancel,
    pub word_styles: WordStyles<'a>,
    pub complex_script: Option<&'a mut ComplexScript>,
    /// OpenDocument's text styles, which a part both fills and follows.
    pub odf: Option<&'a mut odf::Styles>,
    /// The layers an OpenDocument presentation does not show on screen.
    pub layers: Option<&'a mut HashSet<String>>,
    /// Keep what was read before the node limit.
    pub partial: bool,
    /// What the other trees of the document hold.
    pub held: Held,
}

impl<'a> Context<'a> {
    pub fn new(format: Format, cancel: &'a Cancel) -> Self {
        Self {
            format,
            cancel,
            word_styles: WordStyles::None,
            complex_script: None,
            odf: None,
            layers: None,
            partial: false,
            held: Held::default(),
        }
    }
}

struct Builder<'c, 'a> {
    context: &'c mut Context<'a>,
    tree: Tree,
    /// The open elements, the root first. An element joins its parent's
    /// children when it closes, unless it is left out.
    stack: Vec<Id>,
    /// The written tags of `stack[1..]`.
    tags: Vec<(String, Attributes)>,
    nodes: usize,
    merge_tables: HashSet<Id>,
    /// Where a form field's check mark or choice sits, until the next text
    /// settles it.
    form_mark: Option<(Id, usize)>,
    form_choice: Option<(Id, usize)>,
    controls: odf::Controls,
    epub: epub::Branches,
}

/// Names whose prefixed attributes must not stand in for their own.
fn only_written(format: Format, element: &str, local: &str) -> bool {
    (format == Format::Pptx && local == "firstSlideNum")
        || (local == "xmlns"
            && matches!(
                format,
                Format::Odt
                    | Format::Ods
                    | Format::Odp
                    | Format::Xlsx
                    | Format::Docx
                    | Format::Pptx
            ))
        || (format == Format::Xlsx && element == "col")
        || (format == Format::Epub && epub::only_written(local))
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

impl Builder<'_, '_> {
    fn format(&self) -> Format {
        self.context.format
    }

    fn hold(&mut self, more: usize) -> Flow {
        if self.tree.share.add(more) > MAX_STORED {
            return Err(Stop::NodeLimit);
        }
        Ok(())
    }

    /// The namespace of the written name, among the elements now open.
    fn namespace(&self, name: &str) -> Option<&str> {
        self.tree.namespace_of(name, &self.stack)
    }

    /// The attribute of this local name whose prefix is bound to one of the
    /// namespaces.
    fn attribute<'t>(
        &self,
        attributes: &'t Attributes,
        wanted: &str,
        scope: &[Id],
        namespace: &str,
    ) -> Option<&'t str> {
        attributes
            .iter()
            .take_while(|_| self.context.cancel.check().is_ok())
            .find(|(name, _)| {
                name.strip_suffix(wanted)
                    .is_some_and(|prefix| prefix.ends_with(':'))
                    && self.tree.namespace_of(name, scope) == Some(namespace)
            })
            .map(|(_, value)| value.as_str())
    }

    /// The same for either of the namespaces of a vocabulary.
    fn attribute_of<'t>(
        &self,
        attributes: &'t Attributes,
        wanted: &str,
        scope: &[Id],
        namespaces: [&str; 2],
    ) -> Option<&'t str> {
        attributes
            .iter()
            .take_while(|_| self.context.cancel.check().is_ok())
            .find(|(name, _)| {
                name.strip_suffix(wanted)
                    .is_some_and(|prefix| prefix.ends_with(':'))
                    && of(namespaces, self.tree.namespace_of(name, scope))
            })
            .map(|(_, value)| value.as_str())
    }

    fn parent(&self) -> Id {
        self.stack
            .len()
            .checked_sub(2)
            .map_or(ROOT, |at| self.stack[at])
    }

    /// The `back`th element above the closing one; 1 is its parent.
    fn above(&self, back: usize) -> Option<Id> {
        self.stack
            .len()
            .checked_sub(back + 1)
            .map(|at| self.stack[at])
    }

    /// The namespace of the `back`th element above, as that element sees it.
    fn namespace_above(&self, back: usize) -> Option<&str> {
        let end = self.stack.len().checked_sub(back)?;
        let (name, _) = self.tags.get(end.checked_sub(2)?)?;
        self.tree.namespace_of(name, &self.stack[..end])
    }

    fn name_above(&self, back: usize) -> &str {
        self.above(back).map_or("", |id| self.tree.name(id))
    }

    fn keep(&mut self, parent: Id, child: Id) {
        self.tree.node_mut(parent).children.push(Child::Node(child));
    }

    fn opened(&mut self, id: Id, name: &str, attributes: &Attributes) -> Flow {
        let format = self.format();
        let parent = self.parent();
        let local = self.tree.name(id).to_owned();
        if let Some(fonts) = self.tree.node(parent).word_fonts
            && (fonts.main || fonts.cs_font)
            && local == "t"
            && of(WORDPROCESSINGML, self.namespace(name))
        {
            let style = self.tree.node(parent).word_font_style.clone();
            let inherited = match self.context.complex_script.as_deref_mut() {
                Some(complex) => complex.inherited(&self.tree, style.as_deref(), &self.stack),
                None => word::Flags {
                    cs: Some(false),
                    rtl: Some(false),
                },
            };
            let cs = fonts.cs.or(inherited.cs);
            let rtl = fonts.rtl.or(inherited.rtl);
            // A complex-script run draws with the cs font; when a
            // style's setting is unknown, both must be Symbol.
            let symbol = if cs == Some(true) || rtl == Some(true) {
                fonts.cs_font
            } else if cs == Some(false) && rtl == Some(false) {
                fonts.main
            } else {
                fonts.cs_font && fonts.main
            };
            self.tree.node_mut(id).odf_symbol = Some(symbol);
        }
        if format == Format::Docx
            && local == "sym"
            && let Some(namespace) = self
                .namespace(name)
                .filter(|it| WORDPROCESSINGML.contains(it))
        {
            let namespace = namespace.to_owned();
            let font = self.attribute(attributes, "font", &self.stack, &namespace);
            let code = self.attribute(attributes, "char", &self.stack, &namespace);
            if let Some(glyph) = word::symbol_text(font, code) {
                let node = self.tree.node_mut(id);
                node.children.push(Child::Text(glyph.to_string()));
                node.has_text = true;
            }
        }
        if format == Format::Xlsx
            && matches!(
                local.as_str(),
                "worksheet" | "cols" | "col" | "AlternateContent" | "Choice" | "Fallback"
            )
        {
            let namespace = self.namespace(name).map(str::to_owned);
            let spreadsheet = match &namespace {
                Some(namespace) => Some(SPREADSHEETML.contains(&namespace.as_str())),
                None => (!name.contains(':')).then_some(true),
            };
            let compatibility = namespace.as_deref() == Some(MARKUP_COMPATIBILITY);
            let above = self.tree.node(parent);
            let column_content = local == "AlternateContent"
                && compatibility
                && ((above.xlsx_spreadsheet == Some(true)
                    && ((above.name == "worksheet" && self.stack.len() == 3)
                        || above.name == "cols"))
                    || (above.xlsx_compatibility == Some(true)
                        && matches!(above.name.as_str(), "Choice" | "Fallback")
                        && self
                            .above(2)
                            .is_some_and(|it| self.tree.node(it).xlsx_column_branch.is_some())));
            let node = self.tree.node_mut(id);
            node.xlsx_spreadsheet = spreadsheet;
            node.xlsx_compatibility = Some(compatibility);
            if column_content {
                node.xlsx_column_branch = Some(None);
            }
        }
        let record = (!matches!(self.context.word_styles, WordStyles::None)
            && word_style_element(&local))
            || (format == Format::Docx && word_numbering_element(&local));
        if record && of(WORDPROCESSINGML, self.namespace(name)) {
            let mut recorded = HashMap::new();
            for (key, value) in attributes {
                self.context.cancel.check()?;
                let Some((_, local)) = key.split_once(':') else {
                    continue;
                };
                if matches!(
                    local,
                    "val" | "type" | "styleId" | "default" | "abstractNumId" | "numId" | "ilvl"
                ) && of(WORDPROCESSINGML, self.namespace(key))
                {
                    recorded.insert(local.to_owned(), value.clone());
                }
            }
            self.tree.node_mut(id).word_style_attrs = Some(recorded);
        }
        if matches!(local.as_str(), "AlternateContent" | "Choice")
            && self.namespace(name) == Some(MARKUP_COMPATIBILITY)
        {
            self.tree.node_mut(id).markup_compatibility = true;
        }
        if odf::is_odf(format) {
            self.odf_opened(id, name, attributes)?;
        }
        if format == Format::Epub {
            self.epub_opened(id, name, attributes);
        }
        Ok(())
    }

    /// Run properties: fonts, script position and the character style.
    fn run_property(&mut self, id: Id, name: &str, attributes: &Attributes) {
        let element = self.tree.name(id).to_owned();
        let Some(run) = self.above(2).filter(|run| self.tree.name(*run) == "r") else {
            return;
        };
        let Some(namespace) = self
            .namespace(name)
            .filter(|it| WORDPROCESSINGML.contains(it))
            .map(str::to_owned)
        else {
            return;
        };
        if self.namespace_above(1) != Some(&namespace)
            || self.namespace_above(2) != Some(&namespace)
        {
            return;
        }
        let value = attributes
            .iter()
            .take_while(|_| self.context.cancel.check().is_ok())
            .find(|(name, _)| {
                name.ends_with(":val") && self.namespace(name) == Some(namespace.as_str())
            })
            .map(|(_, value)| value.as_str());
        if element == "vertAlign" {
            match value {
                Some("superscript") => self.tree.node_mut(run).word_script = Some(Script::Super),
                Some("subscript") => self.tree.node_mut(run).word_script = Some(Script::Sub),
                _ => {}
            }
            return;
        }
        let mut fonts = self.tree.node(run).word_fonts.unwrap_or_default();
        let mut style = None;
        match element.as_str() {
            "cs" | "rtl" => {
                let on = value.is_none() || word::toggle(value) == Some(true);
                if element == "cs" {
                    fonts.cs = Some(on);
                } else {
                    fonts.rtl = Some(on);
                }
            }
            "rStyle" => {
                style = Some(
                    value
                        .map(js::trim)
                        .filter(|it| !it.is_empty())
                        .map(Arc::from),
                );
            }
            _ => {
                let a = |key: &str| {
                    self.attribute(attributes, key, &self.stack, &namespace)
                        .map(js::trim)
                };
                let symbol = |key: &str, theme: &str| {
                    a(theme).is_none_or(str::is_empty)
                        && a(key).is_some_and(|it| it.eq_ignore_ascii_case("symbol"))
                };
                fonts = WordFonts {
                    cs_font: symbol("cs", "cstheme"),
                    main: if a("hint") == Some("eastAsia") {
                        symbol("eastAsia", "eastAsiaTheme")
                    } else {
                        symbol("hAnsi", "hAnsiTheme")
                    },
                    ..fonts
                };
            }
        }
        let run = self.tree.node_mut(run);
        run.word_fonts = Some(fonts);
        if let Some(style) = style {
            run.word_font_style = style;
        }
    }

    fn slide_run(&mut self, id: Id, name: &str, attributes: &Attributes) {
        let parent = self.parent();
        let element = self.tree.name(id).to_owned();
        if element == "rPr" {
            let fonts = self.tree.element_list(id);
            let font = fonts
                .iter()
                .find(|it| self.tree.name(**it) == "sym")
                .or_else(|| fonts.iter().find(|it| self.tree.name(**it) == "latin"));
            let symbol = font
                .and_then(|it| self.tree.attr(*it, "typeface"))
                .is_some_and(|face| js::trim(face).eq_ignore_ascii_case("symbol"));
            self.tree.node_mut(parent).pptx_symbol = symbol;
        }
        if element == "rPr"
            && let Some(baseline) = attributes.get("baseline").filter(|it| !it.is_empty())
        {
            // DrawingML stores percentages in thousandths or with a %.
            let baseline = js::trim(baseline);
            let shift = re!(r"^[+-]?[0-9]+(?:(?:\.[0-9]+)?%)?$")
                .is_match(baseline)
                .then(|| baseline.trim_end_matches('%').parse::<f64>().ok())
                .flatten()
                .filter(|shift| *shift != 0.0);
            let shift = shift.filter(|_| {
                of(DRAWINGML, self.namespace(name)) && of(DRAWINGML, self.namespace_above(1))
            });
            self.tree.node_mut(parent).pptx_script = shift.map(|shift| {
                if shift > 0.0 {
                    Script::Super
                } else {
                    Script::Sub
                }
            });
        }
        let run = self.tree.node(parent);
        let (symbol, script) = (run.pptx_symbol, run.pptx_script);
        if element != "t" || !(symbol || script.is_some()) {
            return;
        }
        if !of(DRAWINGML, self.namespace(name)) {
            return;
        }
        if symbol {
            for child in &mut self.tree.node_mut(id).children {
                if let Child::Text(text) = child {
                    *text = word::symbol_runs(text);
                }
            }
        }
        if let Some(script) = script {
            // The printed digits stay, whether a power or a note.
            if let Some(value) = word::shift(&self.tree.joined(id), script) {
                self.tree.node_mut(id).children = vec![Child::Text(value)];
            }
        }
    }

    fn slide_properties(&mut self, id: Id, name: &str, attributes: &Attributes) {
        let parent = self.parent();
        let Some(drawing) = self.above(2) else {
            return;
        };
        if drawing_properties(self.tree.name(drawing)) != Some(self.tree.name(parent))
            || !of(PRESENTATIONML, self.namespace(name))
        {
            return;
        }
        if schema_true(attributes.get("hidden").map_or("", String::as_str)) {
            self.tree.node_mut(drawing).pptx_hidden = true;
        }
        let description = attributes.get("descr").map_or("", |it| js::trim(it));
        // Picture names and source filenames are not slide content.
        if self.tree.name(drawing) == "pic"
            && !self.tree.node(drawing).pptx_hidden
            && !description.is_empty()
            && !image_path(description)
            && !self.decorative(id)
            && of(PRESENTATIONML, self.namespace_above(1))
            && of(PRESENTATIONML, self.namespace_above(2))
        {
            let paragraph = self.tree.push(Node {
                name: "p".to_owned(),
                children: vec![Child::Text(description.to_owned())],
                ..Node::default()
            });
            let drawing = self.tree.node_mut(drawing);
            drawing.children.insert(0, Child::Node(paragraph));
            drawing.has_text = true;
        }
    }

    fn decorative(&self, id: Id) -> bool {
        self.tree
            .all(id, &["decorative"], &[])
            .is_ok_and(|markers| {
                markers
                    .iter()
                    .any(|it| schema_true(self.tree.attr(*it, "val").unwrap_or("1")))
            })
    }

    fn word_drawing(&mut self, id: Id, name: &str, attributes: &Attributes) {
        let parent = self.parent();
        let element = self.tree.name(id);
        if element == "docPr"
            && matches!(self.tree.name(parent), "anchor" | "inline")
            && of(WORD_DRAWING, self.namespace(name))
        {
            let off = attributes.get("hidden").map_or("", |it| js::trim(it));
            if matches!(off, "true" | "1") {
                self.tree.node_mut(parent).docx_hidden = true;
            }
            // Only wp:docPr describes the picture for readers.
            let description = attributes.get("descr").map_or("", |it| js::trim(it));
            if self.tree.name(parent) == "inline"
                && self.name_above(2) == "drawing"
                && !description.is_empty()
                && !image_path(description)
                && of(WORD_DRAWING, self.namespace_above(1))
                && !self.decorative(id)
            {
                self.tree.node_mut(parent).word_picture_description = Some(description.into());
            }
        }
        if self.tree.name(id) == "pic" && self.tree.name(parent) == "graphicData" {
            let Some(drawing) = self.above(3) else {
                return;
            };
            let Some(description) = self.tree.node(drawing).word_picture_description.clone() else {
                return;
            };
            let hidden = self
                .tree
                .named_opt(self.tree.named(id, "nvPicPr"), "cNvPr")
                .and_then(|it| self.tree.attr(it, "hidden"));
            if self.name_above(2) == "graphic"
                && of(DRAWING_PICTURE, self.namespace(name))
                && !schema_true(hidden.unwrap_or_default())
                && !self.decorative(id)
            {
                let node = self.tree.node_mut(id);
                node.image_description = Some(description);
                node.has_text = true;
            }
        }
    }

    /// Legacy form fields keep their shown value only in `ffData`.
    fn form_fields(&mut self, run: Id) {
        let mut at = 0;
        while at < self.tree.node(run).children.len() {
            let Child::Node(part) = self.tree.node(run).children[at] else {
                at += 1;
                continue;
            };
            let kind = self.tree.attr(part, "fldCharType");
            match self.tree.name(part) {
                "t" => {
                    let shown = self.tree.joined(part);
                    if !shown.is_empty() {
                        if let Some((target, mark)) = self.form_choice
                            && !js::blank(&shown)
                        {
                            let children = &mut self.tree.node_mut(target).children;
                            if mark < children.len() {
                                children.remove(mark);
                            }
                            if target == run {
                                at = at.saturating_sub(1);
                            }
                            self.form_choice = None;
                        }
                        if let Some((target, mark)) = self.form_mark
                            && shown.starts_with(js::space)
                        {
                            let children = &mut self.tree.node_mut(target).children;
                            if let Some(Child::Text(value)) = children.get_mut(mark) {
                                value.truncate(js::trim_end(value).len());
                            }
                        }
                        self.form_mark = None;
                    }
                }
                "fldChar" if kind == Some("end") => self.form_choice = None,
                "fldChar" if kind == Some("begin") => {
                    let data = self.tree.named(part, "ffData");
                    let checkbox = self.tree.named_opt(data, "checkBox");
                    let list = self.tree.named_opt(data, "ddList");
                    let value = if checkbox.is_some() {
                        let state = self
                            .tree
                            .named_opt(checkbox, "checked")
                            .or_else(|| self.tree.named_opt(checkbox, "default"));
                        let checked = state.is_some_and(|it| {
                            word::toggle(self.tree.attr(it, "val")) == Some(true)
                        });
                        Some(if checked { "☒ " } else { "☐ " }.to_owned())
                    } else {
                        let choice = self
                            .tree
                            .named_opt(list, "result")
                            .or_else(|| self.tree.named_opt(list, "default"));
                        let index =
                            choice
                                .and_then(|it| self.tree.attr(it, "val"))
                                .map_or(Some(0), |it| {
                                    let it = js::trim(it);
                                    if it.is_empty() {
                                        Some(0)
                                    } else {
                                        it.parse::<usize>().ok()
                                    }
                                });
                        list.zip(index).and_then(|(list, index)| {
                            self.tree
                                .elements(list)
                                .filter(|it| self.tree.name(*it) == "listEntry")
                                .nth(index)
                                .and_then(|it| self.tree.attr(it, "val"))
                                .map(str::to_owned)
                        })
                    };
                    if let Some(value) = value.filter(|it| !it.is_empty()) {
                        let node = self.tree.node_mut(run);
                        node.children.insert(at, Child::Text(value));
                        node.has_text = true;
                        if checkbox.is_some() {
                            self.form_mark = Some((run, at));
                        } else {
                            self.form_choice = Some((run, at));
                        }
                        at += 1;
                    }
                }
                _ => {}
            }
            at += 1;
        }
    }

    fn close_element(&mut self) -> Flow {
        let format = self.format();
        let id = self.stack[self.stack.len() - 1];
        let parent = self.parent();
        let (name, attributes) = self.tags.pop().ok_or(Stop::Invalid("no open tag"))?;
        let result = self.settle(format, id, parent, &name, &attributes);
        self.stack.pop();
        result
    }

    /// The closing element `id`, still the last of the open ones.
    fn settle(
        &mut self,
        format: Format,
        id: Id,
        parent: Id,
        name: &str,
        attributes: &Attributes,
    ) -> Flow {
        let element = self.tree.name(id).to_owned();
        let element = element.as_str();
        let office = matches!(format, Format::Docx | Format::Pptx);
        if format == Format::Epub {
            self.epub_switch(id, parent, name, attributes);
        }
        // Cell values are simple text, even when CDATA splits them.
        if format == Format::Xlsx && element == "v" && self.tree.node(id).children.len() > 1 {
            let joined = self.tree.joined(id);
            self.tree.node_mut(id).children = vec![Child::Text(joined)];
        }
        if self.tree.node(parent).xlsx_column_branch == Some(None)
            && self.tree.node(id).xlsx_compatibility == Some(true)
        {
            // Column definitions have no text, so the usual fallback rule
            // cannot say which branch supplies them.
            let requires = attributes.get("Requires").map_or("", |it| js::trim(it));
            let chosen = element == "Fallback"
                || (element == "Choice"
                    && !requires.is_empty()
                    && requires
                        .split(js::space)
                        .filter(|it| !it.is_empty())
                        .all(|prefix| of(SPREADSHEETML, self.namespace(&format!("{prefix}:_")))));
            if chosen {
                self.tree.node_mut(parent).xlsx_column_branch = Some(Some(id));
            }
        }
        if format == Format::Docx {
            if element == "hMerge"
                && self.tree.name(parent) == "tcPr"
                && of(WORDPROCESSINGML, self.namespace(name))
            {
                let value = self
                    .attribute_of(attributes, "val", &self.stack, WORDPROCESSINGML)
                    .map_or("continue", js::trim)
                    .to_owned();
                self.tree
                    .node_mut(parent)
                    .word_horizontal_merge
                    .get_or_insert(value);
            }
            let merge = self.tree.node(id).word_horizontal_merge.clone();
            if let Some(merge) = merge
                && self.tree.name(parent) == "tc"
                && of(WORDPROCESSINGML, self.namespace(name))
            {
                self.tree
                    .node_mut(parent)
                    .word_horizontal_merge
                    .get_or_insert(merge);
                self.note_merge_table();
            }
            if element == "vMerge" && self.tree.name(parent) == "tcPr" {
                self.note_merge_table();
            }
        }
        if self.merge_tables.contains(&id) {
            word::mark_merges(&mut self.tree, id)?;
        }
        self.odf_record_style(id, parent, name, attributes);
        if format == Format::Docx
            && self.tree.name(parent) == "rPr"
            && matches!(element, "vertAlign" | "rFonts" | "cs" | "rtl" | "rStyle")
        {
            self.run_property(id, name, attributes);
        }
        if let Some(script) = self.tree.node(parent).word_script
            && element == "t"
            && of(WORDPROCESSINGML, self.namespace(name))
            && self.tree.elements(id).next().is_none()
        {
            // A sign can follow the digits, as in Ca²⁺.
            if let Some(value) = word::shift(&self.tree.joined(id), script) {
                self.tree.node_mut(id).children = vec![Child::Text(value)];
            }
        }
        if format == Format::Pptx && self.tree.name(parent) == "r" {
            self.slide_run(id, name, attributes);
        }
        if format == Format::Pptx && element == "cNvPr" {
            self.slide_properties(id, name, attributes);
        }
        if format == Format::Docx {
            self.word_drawing(id, name, attributes);
            if element == "p"
                && let Some(Child::Node(previous)) = self.tree.node(parent).children.last()
            {
                let previous = *previous;
                word::omit_repeated_description(&mut self.tree, previous, id)?;
            }
            if element == "outlineLvl" && self.tree.name(parent) == "pPr" {
                let level = self
                    .tree
                    .attr(id, "val")
                    .filter(|it| re!(r"^[+-]?[0-9]+$").is_match(js::trim(it)))
                    .and_then(|it| js::trim(it).parse::<i64>().ok())
                    .filter(|level| (0..=9).contains(level));
                if let (Some(owner), Some(level)) = (self.above(2), level)
                    && matches!(self.tree.name(owner), "p" | "style")
                {
                    // Word's outline counts from zero, 9 being body text.
                    self.tree.node_mut(owner).word_outline_heading_level =
                        Some(if level == 9 { 0 } else { level as u8 + 1 });
                }
            }
        }
        let mut run_hidden = false;
        if format == Format::Docx && element == "r" {
            let direct = self
                .tree
                .elements(id)
                .filter(|it| self.tree.name(*it) == "rPr")
                .flat_map(|it| self.tree.elements(it))
                .find(|it| self.tree.name(*it) == "vanish");
            let direct = direct.and_then(|it| word::toggle(self.tree.attr(it, "val")));
            run_hidden = match direct {
                Some(hidden) => hidden,
                None => {
                    let word = of(WORDPROCESSINGML, self.namespace(name));
                    let ancestors = &self.stack[..self.stack.len() - 1];
                    match &mut self.context.word_styles {
                        WordStyles::Visibility(visibility) if word => {
                            let style = word::style_child(
                                &self.tree,
                                word::style_child(&self.tree, Some(id), "rPr"),
                                "rStyle",
                            )
                            .and_then(|it| {
                                self.tree
                                    .node(it)
                                    .word_style_attrs
                                    .as_ref()?
                                    .get("val")
                                    .map(String::as_str)
                            });
                            visibility.hidden(&self.tree, style, ancestors)
                        }
                        _ => false,
                    }
                }
            };
        }
        let choice = element == "Choice"
            && self.tree.node(id).markup_compatibility
            && self.tree.name(parent) == "AlternateContent"
            && self.tree.node(parent).markup_compatibility;
        if odf::is_odf(format) {
            self.odf_close(id, name)?;
        }
        let node = self.tree.node(id);
        // Keep compatibility fallbacks suppressed when a hidden drawing is
        // left out of a branch.
        if node.docx_hidden {
            self.tree.node_mut(parent).office_hidden_content = true;
        }
        // MathML shows only the first element of `semantics`.
        let alternative = self.tree.node(parent).mathml_first_child_seen == Some(true);
        if self.tree.node(parent).mathml_first_child_seen == Some(false) {
            self.tree.node_mut(parent).mathml_first_child_seen = Some(true);
        }
        let node = self.tree.node(id);
        let ancestors = &self.stack[..self.stack.len() - 1];
        let left_out = node.pptx_hidden
            || node.docx_hidden
            || alternative
            || (format == Format::Epub && self.epub_left_out(id, name, attributes))
            || (format == Format::Docx
                && (element == "del"
                    || (element == "OLEObject" && self.namespace(name) == Some(MICROSOFT_OFFICE))))
            || run_hidden
            || (odf::is_odf(format) && self.odf_left_out(id, parent, name, attributes))
            || (format == Format::Pptx
                && element == "timing"
                && ancestors.iter().all(|it| {
                    matches!(
                        self.tree.name(*it),
                        "root" | "sld" | "AlternateContent" | "Choice" | "Fallback"
                    )
                }))
            || (choice && self.tree.node(parent).has_selected_choice);
        if left_out {
            if run_hidden {
                let markers: Vec<Id> = self
                    .tree
                    .elements(id)
                    .filter(|it| self.tree.name(*it) == "fldChar")
                    .collect();
                if markers
                    .iter()
                    .any(|it| self.tree.attr(*it, "fldCharType") == Some("end"))
                {
                    self.form_choice = None;
                }
                for marker in markers {
                    self.keep(parent, marker);
                }
            }
            return Ok(());
        }
        // A run can hold a whole field, so its parts are read in order.
        if format == Format::Docx
            && element == "r"
            && !ancestors.iter().any(|it| self.tree.name(*it) == "del")
        {
            self.form_fields(id);
        }
        if format == Format::Docx && element == "ruby" && of(WORDPROCESSINGML, self.namespace(name))
        {
            let base = self.tree.named(id, "rubyBase");
            let reading = self.tree.named(id, "rt");
            // Word stores the guide before the base it sits on.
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
        if odf::is_odf(format) {
            self.odf_settle(id, name, attributes)?;
        }
        if office && office_math::element(element) && of(OFFICE_MATH, self.namespace(name)) {
            let value = self
                .attribute_of(attributes, "val", &self.stack, OFFICE_MATH)
                .map(str::to_owned);
            office_math::close(&mut self.tree, id, value.as_deref())?;
        }
        if element == "Fallback" && !self.retain_fallback(parent, id)? {
            return Ok(());
        }
        if format == Format::Epub {
            self.epub_settle(id, name, attributes)?;
            self.epub_drawn(id, attributes)?;
        }
        self.keep(parent, id);
        let node = self.tree.node(id);
        let has_text = node.has_text || element == "noBreakHyphen";
        let hidden_content = node.office_hidden_content;
        if hidden(element) || (!has_text && !hidden_content) {
            return Ok(());
        }
        let above = self.tree.node_mut(parent);
        if has_text {
            above.has_text = true;
        }
        if hidden_content {
            above.office_hidden_content = true;
        }
        if element == "Choice" {
            above.has_text_choice = true;
        }
        if choice {
            above.has_selected_choice = true;
            let mut children = std::mem::take(&mut above.children);
            children.retain(|child| match child {
                Child::Text(_) => true,
                Child::Node(child) => {
                    let node = self.tree.node(*child);
                    *child == id || !(node.name == "Choice" && node.markup_compatibility)
                }
            });
            self.tree.node_mut(parent).children = children;
        }
        Ok(())
    }

    /// A fallback repeats its choice, so it stays only when no choice has
    /// text (`retainCompatibilityFallback`).
    fn retain_fallback(&mut self, parent: Id, fallback: Id) -> Flow<bool> {
        self.context.cancel.check()?;
        if self.tree.node(parent).has_text_choice {
            return Ok(false);
        }
        if self.tree.node(fallback).has_text || inline_tab(&self.tree, fallback, &["tab", "ptab"]) {
            let mut children = std::mem::take(&mut self.tree.node_mut(parent).children);
            children.retain(|child| match child {
                Child::Text(_) => true,
                Child::Node(child) => {
                    self.tree.name(*child) != "Choice" || !inline_tab(&self.tree, *child, &["ptab"])
                }
            });
            self.tree.node_mut(parent).children = children;
        }
        Ok(true)
    }

    fn note_merge_table(&mut self) {
        let ancestors = &self.stack[..self.stack.len() - 1];
        let table = ancestors
            .iter()
            .rev()
            .find(|it| self.tree.name(**it) == "tbl");
        if let Some(table) = table {
            self.merge_tables.insert(*table);
        }
    }
}

fn inline_tab(tree: &Tree, id: Id, names: &[&str]) -> bool {
    !walk::hidden(tree.name(id))
        && (names.contains(&tree.name(id))
            || tree
                .elements(id)
                .any(|child| inline_tab(tree, child, names)))
}

impl Handler for Builder<'_, '_> {
    fn open(&mut self, name: &str, attributes: Attributes) -> Flow {
        if self.stack.len() > MAX_DEPTH {
            return Err(Stop::Truncated);
        }
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(Stop::NodeLimit);
        }
        let format = self.format();
        let element = local(name).to_owned();
        let mut node = Node::default();
        for (key, value) in &attributes {
            let local = local(key);
            node.attrs.insert(key.clone(), value.clone());
            if local != key && !only_written(format, &element, local) {
                node.attrs.insert(local.to_owned(), value.clone());
            }
        }
        self.hold(node.attrs.len())?;
        node.name = element;
        let id = self.tree.push(node);
        self.stack.push(id);
        self.opened(id, name, &attributes)?;
        self.tags.push((name.to_owned(), attributes));
        Ok(())
    }

    fn close(&mut self) -> Flow {
        self.close_element()
    }

    fn text(&mut self, value: &str) -> Flow {
        let format = self.format();
        let id = self.stack[self.stack.len() - 1];
        let mut value = if odf::is_odf(format) {
            match self.odf_text(id, value) {
                Some(value) => value,
                None => return Ok(()),
            }
        } else {
            value.to_owned()
        };
        value = self.epub_text(id, value);
        let node = self.tree.node(id);
        if node.odf_symbol == Some(true) {
            value = word::symbol_runs(&value);
        }
        // Keep white space in Word, DrawingML and math text runs.
        if matches!(format, Format::Docx | Format::Pptx)
            && node.name != "t"
            && value.chars().all(|c| matches!(c, '\t' | '\n' | '\r' | ' '))
        {
            return Ok(());
        }
        self.hold(1)?;
        let node = self.tree.node_mut(id);
        if !js::blank(&value) {
            node.has_text = true;
        }
        node.children.push(Child::Text(value));
        Ok(())
    }

    fn entity(&self, name: &str) -> Option<&'static str> {
        if self.format() != Format::Epub {
            return None;
        }
        let at = ENTITIES.binary_search_by_key(&name, |entry| entry.0).ok()?;
        Some(ENTITIES[at].1)
    }
}

/// Reads one part.
pub(crate) fn xml(source: &str, context: &mut Context<'_>) -> Flow<Tree> {
    let cancel = context.cancel;
    let partial = context.partial;
    let share = Share::of(context.held.clone());
    let mut builder = Builder {
        context,
        tree: {
            let mut tree = Tree::new(cancel.clone());
            tree.share = share;
            tree
        },
        stack: vec![ROOT],
        tags: Vec::new(),
        nodes: 0,
        merge_tables: HashSet::new(),
        form_mark: None,
        form_choice: None,
        controls: odf::Controls::default(),
        epub: epub::Branches::default(),
    };
    if let Err(stop) = scan::parse(source, &mut builder, cancel) {
        if stop != Stop::NodeLimit || !partial {
            return Err(stop);
        }
        // Keep what was read before the limit. An open paragraph, row or
        // shared string is dropped, not closed: it is incomplete.
        let cut = builder.stack.iter().position(|it| {
            matches!(
                builder.tree.name(*it),
                "p" | "h"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
                    | "si"
                    | "row"
                    | "tr"
                    | "table-row"
                    | "footnote"
                    | "endnote"
            )
        });
        if let Some(cut) = cut.filter(|cut| *cut > 0) {
            builder.stack.truncate(cut);
            builder.tags.truncate(cut - 1);
        }
        while !builder.tags.is_empty() {
            builder.close_element()?;
        }
        builder.tree.node_mut(ROOT).truncated = true;
    }
    Ok(builder.tree)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_OUTPUT;

    #[test]
    fn a_path_is_not_a_description() {
        assert!(image_path(r"C:\pictures\a.png"));
        assert!(image_path("chart.PNG"));
        assert!(!image_path("Wiring is in diagrams flow.png"));
        assert!(!image_path("A chart of sales"));
    }

    #[test]
    fn output_budget_bounds_script_numbers() {
        assert_eq!(word::script_number("-12", Script::Super), "⁻¹²");
        let long = "1".repeat(MAX_OUTPUT + 10);
        assert_eq!(
            word::script_number(&long, Script::Sub).chars().count(),
            MAX_OUTPUT
        );
    }
}
