//! What Word's styles, numbering, merged cells and fields say of the text.

use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use crate::MAX_OUTPUT;
use crate::js::{self, re};
use crate::stop::{Flow, Stop};
use crate::walk::{self, Part, Separator, has_visible_text, hidden, text};
use crate::xml::tree::{Child, Id, ROOT, Script, Tree};

const SYMBOL_ROWS: [&str; 14] = [
    " !∀#∃%&∋()∗+,−./",
    "0123456789:;<=>?",
    "≅ΑΒΧΔΕΦΓΗΙϑΚΛΜΝΟ",
    "ΠΘΡΣΤΥςΩΞΨΖ[∴]⊥_",
    " αβχδεφγηιϕκλμνο",
    "πθρστυϖωξψζ{|}∼",
    "",
    "",
    "€ϒ′≤⁄∞ƒ♣♦♥♠↔←↑→↓",
    "°±″≥×∝∂•÷≠≡≈…  ↵",
    "ℵℑℜ℘⊗⊕∅∩∪⊃⊇⊄⊂⊆∈∉",
    "∠∇®©™∏√⋅¬∧∨⇔⇐⇑⇒⇓",
    "◊〈®©™∑",
    " 〉∫⌠ ⌡",
];

/// The glyph of the Symbol font a byte, or its F000 form, stands for.
pub(crate) fn symbol(byte: u8) -> Option<char> {
    let row = SYMBOL_ROWS.get(usize::from(byte >> 4).checked_sub(2)?)?;
    let glyph = row.chars().nth(usize::from(byte & 15))?;
    (glyph != ' ' || byte == 0x20).then_some(glyph)
}

/// `wordSymbolText`
pub(crate) fn symbol_text(font: Option<&str>, code: Option<&str>) -> Option<char> {
    if !font?.eq_ignore_ascii_case("symbol") {
        return None;
    }
    let code = code?;
    if !re!(r"^(?i-u:00|f0)[0-9A-Fa-f]{2}$").is_match(code) {
        return None;
    }
    symbol(u8::from_str_radix(&code[2..], 16).ok()?)
}

/// Private-use characters of a Symbol run as their glyphs.
pub(crate) fn symbol_runs(value: &str) -> String {
    value
        .chars()
        .map(|c| match u32::from(c) {
            code @ 0xf020..=0xf0ff => symbol((code & 0xff) as u8).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// Digits, signs and space only, with at least one of them.
pub(crate) fn numberish(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '+' | '−' | '-') || js::space(c))
}

/// `scriptNumber`
pub(crate) fn script_number(value: &str, script: Script) -> String {
    let sub = script == Script::Sub;
    let digits: [char; 10] = if sub {
        ['₀', '₁', '₂', '₃', '₄', '₅', '₆', '₇', '₈', '₉']
    } else {
        ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹']
    };
    js::head(value, MAX_OUTPUT)
        .chars()
        .map(|c| match c {
            '0'..='9' => c.to_digit(10).map_or(c, |d| digits[d as usize]),
            '−' | '-' => {
                if sub {
                    '₋'
                } else {
                    '⁻'
                }
            }
            '+' => {
                if sub {
                    '₊'
                } else {
                    '⁺'
                }
            }
            _ => c,
        })
        .collect()
}

/// Raises or lowers the number in a run's text, keeping the space around it.
pub(crate) fn shift(value: &str, script: Script) -> Option<String> {
    let number = js::trim(value);
    numberish(number).then(|| value.replacen(number, &script_number(number, script), 1))
}

/// `wordVanish`: `None` when the value says neither.
pub(crate) fn toggle(value: Option<&str>) -> Option<bool> {
    match value.map_or("true", js::trim) {
        "true" | "1" | "on" => Some(true),
        "false" | "0" | "off" => Some(false),
        _ => None,
    }
}

/// `wordVanish` of an element that may not be there.
fn element_toggle(tree: &Tree, element: Option<Id>) -> Option<bool> {
    toggle(tree.attr(element?, "val"))
}

/// The child of this name that carries style attributes.
pub(crate) fn style_child(tree: &Tree, id: Option<Id>, name: &str) -> Option<Id> {
    tree.elements(id?)
        .find(|child| tree.name(*child) == name && tree.node(*child).word_style_attrs.is_some())
}

fn style_attr<'t>(tree: &'t Tree, id: Option<Id>, key: &str) -> Option<&'t str> {
    tree.node(id?)
        .word_style_attrs
        .as_ref()?
        .get(key)
        .map(String::as_str)
}

fn style_vanish(tree: &Tree, style: Option<Id>) -> Option<bool> {
    let vanish = style_child(tree, style_child(tree, style, "rPr"), "vanish")?;
    toggle(style_attr(tree, Some(vanish), "val"))
}

#[derive(Debug)]
struct Toggle {
    vanish: Option<bool>,
    based_on: Option<String>,
    /// Resolved once: `Some(None)` is unknown.
    toggled: Option<Option<bool>>,
}

/// Each true vanish along a `basedOn` chain toggles the inherited state. A
/// false value or a cycle leaves it unknown.
fn toggled<K: Borrow<str> + Eq + Hash>(styles: &mut HashMap<K, Toggle>, id: &str) -> Option<bool> {
    // A style already resolved costs no copy of its id.
    if let Some(known) = styles.get(id).and_then(|style| style.toggled) {
        return known;
    }
    let mut chain: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut result = Some(false);
    let mut current = Some(id.to_owned());
    while let Some(id) = current {
        let Some(style) = styles.get(&id) else {
            break;
        };
        if let Some(known) = style.toggled {
            result = known;
            break;
        }
        if seen.contains(&id) {
            result = None;
            break;
        }
        if style.vanish == Some(false) {
            result = None;
            chain.push(id);
            break;
        }
        current = style.based_on.clone();
        seen.insert(id.clone());
        chain.push(id);
    }
    for id in chain.iter().rev() {
        if let Some(style) = styles.get_mut(id.as_str()) {
            if style.vanish == Some(true) {
                result = result.map(|it| !it);
            }
            style.toggled = Some(result);
        }
    }
    result
}

/// Which runs the styles hide (`wordStyleVisibility`).
#[derive(Debug)]
pub(crate) struct Visibility {
    character: HashMap<String, Toggle>,
    paragraph: HashMap<Arc<str>, Toggle>,
    default_paragraph: Option<Arc<str>>,
    table_can_toggle: bool,
    paragraph_can_toggle: bool,
    /// The style of each paragraph of the part being read.
    paragraphs: HashMap<Id, Option<Arc<str>>>,
}

impl Visibility {
    pub fn new(styles: &Tree) -> Flow<Option<Self>> {
        let definitions = style_child(styles, Some(ROOT), "styles");
        let defaults = style_child(
            styles,
            style_child(styles, definitions, "docDefaults"),
            "rPrDefault",
        );
        if style_vanish(styles, defaults) == Some(true) {
            return Ok(None);
        }
        let mut found = Self {
            character: HashMap::new(),
            paragraph: HashMap::new(),
            default_paragraph: None,
            table_can_toggle: false,
            paragraph_can_toggle: false,
            paragraphs: HashMap::new(),
        };
        for style in definitions.map_or_else(Vec::new, |it| styles.element_list(it)) {
            if styles.name(style) != "style" {
                continue;
            }
            let Some(id) = style_attr(styles, Some(style), "styleId").filter(|id| !id.is_empty())
            else {
                continue;
            };
            let kind = style_attr(styles, Some(style), "type");
            if kind == Some("table") {
                if !found.table_can_toggle {
                    found.table_can_toggle = styles
                        .all(style, &["vanish"], &["rPrChange"])?
                        .into_iter()
                        .any(|node| {
                            styles.node(node).word_style_attrs.is_some()
                                && toggle(style_attr(styles, Some(node), "val")) == Some(true)
                        });
                }
                continue;
            }
            let based_on = style_child(styles, Some(style), "basedOn")
                .and_then(|it| style_attr(styles, Some(it), "val"));
            let defined = Toggle {
                vanish: style_vanish(styles, Some(style)),
                based_on: based_on.map(str::to_owned),
                toggled: None,
            };
            if kind == Some("character") {
                found.character.insert(id.to_owned(), defined);
            } else if kind.unwrap_or("paragraph") == "paragraph" {
                let id: Arc<str> = id.into();
                let default = style_attr(styles, Some(style), "default").map(js::trim);
                if matches!(default, Some("true" | "1" | "on")) {
                    found.default_paragraph = Some(Arc::clone(&id));
                }
                found.paragraph.insert(id, defined);
            }
        }
        let vanishes = |style: &Toggle| style.vanish == Some(true);
        found.paragraph_can_toggle = found.paragraph.values().any(vanishes);
        if !found.paragraph_can_toggle && !found.character.values().any(vanishes) {
            return Ok(None);
        }
        Ok(Some(found))
    }

    /// Before a part is read: paragraph ids are the part's own.
    pub fn next_part(&mut self) {
        self.paragraphs.clear();
    }

    #[cfg(test)]
    pub fn named_paragraphs(&self) -> Vec<&Arc<str>> {
        self.paragraphs.values().flatten().collect()
    }

    pub fn hidden(&mut self, tree: &Tree, id: Option<&str>, ancestors: &[Id]) -> bool {
        let character = match id {
            None => Some(false),
            Some(id) => toggled(&mut self.character, id),
        };
        let Some(character) = character else {
            return false;
        };
        if !character && !self.paragraph_can_toggle {
            return false;
        }
        // Table styles also toggle; those combinations are left to the editor.
        if self.table_can_toggle && ancestors.iter().any(|it| tree.name(*it) == "tbl") {
            return false;
        }
        let owner = ancestors
            .iter()
            .rev()
            .copied()
            .find(|it| tree.name(*it) == "p" && tree.node(*it).word_style_attrs.is_some());
        let cached = owner.and_then(|owner| self.paragraphs.get(&owner).cloned());
        let paragraph = match cached {
            Some(known) => known,
            None => {
                let named = style_child(tree, style_child(tree, owner, "pPr"), "pStyle")
                    .and_then(|it| style_attr(tree, Some(it), "val"));
                let paragraph = named
                    .and_then(|name| self.paragraph.get_key_value(name))
                    .map(|(id, _)| Arc::clone(id))
                    .or_else(|| self.default_paragraph.clone());
                if let Some(owner) = owner {
                    self.paragraphs.insert(owner, paragraph.clone());
                }
                paragraph
            }
        };
        let paragraph = match paragraph {
            None => Some(false),
            Some(id) => toggled(&mut self.paragraph, &id),
        };
        paragraph.is_some_and(|paragraph| paragraph != character)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Flags {
    pub cs: Option<bool>,
    pub rtl: Option<bool>,
}

/// The `cs` and `rtl` a run inherits from its styles
/// (`wordStyleComplexScript`).
#[derive(Debug, Default)]
pub(crate) struct ComplexScript {
    /// `None` when the part has no `styles` element: everything is unknown.
    defined: Option<HashMap<String, (Flags, Option<String>)>>,
    default_paragraph: Option<Arc<str>>,
    table_sets: bool,
    defaults: Flags,
    resolved: HashMap<String, Flags>,
    paragraphs: HashMap<Id, Option<Arc<str>>>,
}

fn flags(tree: &Tree, properties: Option<Id>) -> Flags {
    Flags {
        cs: element_toggle(tree, tree.named_opt(properties, "cs")),
        rtl: element_toggle(tree, tree.named_opt(properties, "rtl")),
    }
}

impl ComplexScript {
    pub fn new(styles: &Tree) -> Flow<Self> {
        let Some(definitions) = styles.named(ROOT, "styles") else {
            return Ok(Self::default());
        };
        let mut found = Self {
            defaults: flags(
                styles,
                styles.named_opt(
                    styles.named_opt(styles.named(definitions, "docDefaults"), "rPrDefault"),
                    "rPr",
                ),
            ),
            ..Self::default()
        };
        let mut defined = HashMap::new();
        for style in styles.elements(definitions) {
            let kind = styles.attr(style, "type").unwrap_or("paragraph");
            if styles.name(style) != "style" {
                continue;
            }
            // Table styles also apply cs and rtl.
            if kind == "table" && !found.table_sets {
                found.table_sets = styles
                    .all(style, &["cs", "rtl"], &["rPrChange"])?
                    .into_iter()
                    .any(|node| toggle(styles.attr(node, "val")) == Some(true));
            }
            let Some(id) = styles.attr(style, "styleId").filter(|id| !id.is_empty()) else {
                continue;
            };
            if kind != "paragraph" && kind != "character" {
                continue;
            }
            let based_on = styles
                .named(style, "basedOn")
                .and_then(|it| styles.attr(it, "val"))
                .map(str::to_owned);
            defined.insert(
                format!("{kind}:{id}"),
                (flags(styles, styles.named(style, "rPr")), based_on),
            );
            let default = styles.attr(style, "default").map(js::trim);
            if kind == "paragraph" && matches!(default, Some("true" | "1" | "on")) {
                found.default_paragraph = Some(id.into());
            }
        }
        found.defined = Some(defined);
        Ok(found)
    }

    pub fn next_part(&mut self) {
        self.paragraphs.clear();
    }

    fn resolve(&mut self, kind: &str, id: Option<&str>) -> Flags {
        let Some(defined) = &self.defined else {
            return Flags::default();
        };
        let mut chain: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        let mut result = Flags::default();
        let mut current = id.map(str::to_owned);
        while let Some(id) = current {
            let key = format!("{kind}:{id}");
            if seen.contains(&key) {
                break;
            }
            if let Some(cached) = self.resolved.get(&key) {
                result = *cached;
                break;
            }
            let Some((_, based_on)) = defined.get(&key) else {
                break;
            };
            current = based_on.clone();
            seen.insert(key.clone());
            chain.push(key);
        }
        for key in chain.into_iter().rev() {
            if let Some((style, _)) = defined.get(&key) {
                result = Flags {
                    cs: style.cs.or(result.cs),
                    rtl: style.rtl.or(result.rtl),
                };
                self.resolved.insert(key, result);
            }
        }
        result
    }

    pub fn inherited(&mut self, tree: &Tree, style: Option<&str>, ancestors: &[Id]) -> Flags {
        if self.defined.is_none() {
            return Flags::default();
        }
        let owner = ancestors
            .iter()
            .rev()
            .copied()
            .find(|it| tree.name(*it) == "p");
        let cached = owner.and_then(|owner| self.paragraphs.get(&owner).cloned());
        let paragraph = match cached {
            Some(known) => known,
            None => {
                let named = tree
                    .named_opt(tree.named_opt(owner, "pPr"), "pStyle")
                    .and_then(|it| tree.attr(it, "val"))
                    .filter(|name| {
                        self.defined.as_ref().is_some_and(|defined| {
                            defined.contains_key(&format!("paragraph:{name}"))
                        })
                    });
                let paragraph = named
                    .map(Arc::from)
                    .or_else(|| self.default_paragraph.clone());
                if let Some(owner) = owner {
                    self.paragraphs.insert(owner, paragraph.clone());
                }
                paragraph
            }
        };
        let in_table = self.table_sets && ancestors.iter().any(|it| tree.name(*it) == "tbl");
        let character = self.resolve("character", style);
        let paragraph = self.resolve("paragraph", paragraph.as_deref());
        let fallback = |default: Option<bool>| {
            if in_table {
                None
            } else {
                Some(default.unwrap_or(false))
            }
        };
        Flags {
            cs: character
                .cs
                .or(paragraph.cs)
                .or_else(|| fallback(self.defaults.cs)),
            rtl: character
                .rtl
                .or(paragraph.rtl)
                .or_else(|| fallback(self.defaults.rtl)),
        }
    }
}

/// A character style can raise or lower a run (`applyWordStyleScripts`).
pub(crate) fn apply_style_scripts(tree: &mut Tree, root: Id, styles: &Tree) -> Flow {
    let mut scripts = HashMap::new();
    for style in styles.all(ROOT, &["style"], &[])? {
        let id = styles.attr(style, "styleId");
        let script = styles
            .named_opt(styles.named(style, "rPr"), "vertAlign")
            .and_then(|it| styles.attr(it, "val"));
        let script = match script {
            Some("superscript") => Script::Super,
            Some("subscript") => Script::Sub,
            _ => continue,
        };
        if let Some(id) = id.filter(|id| !id.is_empty())
            && styles.attr(style, "type") == Some("character")
        {
            scripts.insert(id.to_owned(), script);
        }
    }
    if scripts.is_empty() {
        return Ok(());
    }
    apply_run_scripts(tree, root, &scripts)
}

fn apply_run_scripts(tree: &mut Tree, id: Id, scripts: &HashMap<String, Script>) -> Flow {
    tree.cancel.check()?;
    let properties = if tree.name(id) == "r" {
        tree.named(id, "rPr")
    } else {
        None
    };
    let style = tree
        .named_opt(properties, "rStyle")
        .and_then(|it| tree.attr(it, "val"))
        .and_then(|id| scripts.get(id))
        .copied();
    // A run with its own vertAlign was already read, and that value wins.
    let script = style.filter(|_| tree.named_opt(properties, "vertAlign").is_none());
    for child in tree.element_list(id) {
        match script {
            Some(script) if tree.name(child) == "t" => {
                if let Some(value) = shift(&tree.joined(child), script) {
                    tree.node_mut(child).children = vec![Child::Text(value)];
                }
            }
            // Text boxes sit inside a drawing run, so keep descending.
            _ => apply_run_scripts(tree, child, scripts)?,
        }
    }
    Ok(())
}

/// Pandoc keeps a task's state in the list bullet, outside the paragraph.
#[derive(Debug, Default)]
pub(crate) struct Tasks {
    lists: HashMap<String, HashMap<String, String>>,
}

impl Tasks {
    /// From `numbering.xml`, read by `parse`, which gives `None` for a part
    /// too damaged to matter.
    pub fn new(root: &Tree) -> Self {
        let definitions = style_child(root, Some(ROOT), "numbering")
            .map_or_else(Vec::new, |it| root.element_list(it));
        let value = |node: Id, name: &str| {
            style_child(root, Some(node), name).and_then(|it| style_attr(root, Some(it), "val"))
        };
        let read_levels = |definition: Id, inherited: Option<&HashMap<String, String>>| {
            let mut levels = inherited.cloned().unwrap_or_default();
            for entry in root.elements(definition) {
                let Some(index) = style_attr(root, Some(entry), "ilvl")
                    .filter(|index| matches!(index.as_bytes(), [b'0'..=b'8']))
                else {
                    continue;
                };
                let level = if root.name(entry) == "lvlOverride" {
                    style_child(root, Some(entry), "lvl")
                } else {
                    Some(entry)
                };
                let Some(level) = level.filter(|it| root.name(*it) == "lvl") else {
                    continue;
                };
                let bullet = value(level, "lvlText");
                match bullet {
                    Some(bullet @ ("☐" | "☑" | "☒"))
                        if value(level, "numFmt") == Some("bullet") =>
                    {
                        levels.insert(index.to_owned(), bullet.to_owned());
                    }
                    _ => {
                        levels.remove(index);
                    }
                }
            }
            levels
        };
        let mut abstracts = HashMap::new();
        for &definition in &definitions {
            let id = style_attr(root, Some(definition), "abstractNumId");
            let Some(id) = id.filter(|id| !id.is_empty()) else {
                continue;
            };
            if root.name(definition) != "abstractNum" {
                continue;
            }
            let levels = read_levels(definition, None);
            if !levels.is_empty() {
                abstracts.insert(id.to_owned(), levels);
            }
        }
        let mut tasks = Self::default();
        for &list in &definitions {
            let id = style_attr(root, Some(list), "numId");
            let Some(id) = id.filter(|id| !id.is_empty() && *id != "0") else {
                continue;
            };
            if root.name(list) != "num" {
                continue;
            }
            let base = abstracts.get(value(list, "abstractNumId").unwrap_or_default());
            let levels = read_levels(list, base);
            if !levels.is_empty() {
                tasks.lists.insert(id.to_owned(), levels);
            }
        }
        tasks
    }

    pub fn apply(&self, tree: &mut Tree, id: Id) -> Flow {
        if self.lists.is_empty() {
            return Ok(());
        }
        tree.cancel.check()?;
        if tree.name(id) == "p" {
            let numbering = style_child(tree, tree.named(id, "pPr"), "numPr");
            let value = |name: &str| {
                style_child(tree, numbering, name).and_then(|it| style_attr(tree, Some(it), "val"))
            };
            let bullet = value("numId")
                .and_then(|list| self.lists.get(list))
                .and_then(|levels| levels.get(value("ilvl").unwrap_or("0")));
            if let Some(bullet) = bullet
                && has_visible_text(tree, id)?
            {
                let marked = Child::Text(format!("{bullet} "));
                tree.node_mut(id).children.insert(0, marked);
            }
        }
        for child in tree.element_list(id) {
            self.apply(tree, child)?;
        }
        Ok(())
    }
}

/// Word shows only a field's result (`omitWordFieldCodes`).
pub(crate) fn omit_field_codes(tree: &mut Tree, story: Id) -> Flow {
    fn boundary(name: &str) -> bool {
        name == "txbxContent" || hidden(name)
    }
    /// The nearest `name` elements below, not looking past a boundary.
    fn within(tree: &Tree, story: Id, name: &str) -> Flow<Vec<Id>> {
        let mut found = Vec::new();
        let mut stack = tree.element_list(story);
        stack.reverse();
        while let Some(child) = stack.pop() {
            tree.cancel.check()?;
            if tree.name(child) == name {
                found.push(child);
            } else if !boundary(tree.name(child)) {
                let at = stack.len();
                stack.extend(tree.elements(child));
                stack[at..].reverse();
            }
        }
        Ok(found)
    }
    // `txbxContent` is itself a boundary, and is what is looked for.
    for text_box in within(tree, story, "txbxContent")? {
        omit_field_codes(tree, text_box)?;
    }
    let mut starts = Vec::new();
    let mut paired = HashSet::new();
    for marker in within(tree, story, "fldChar")? {
        match tree.attr(marker, "fldCharType") {
            Some("begin") => starts.push(marker),
            Some("end") => {
                if let Some(start) = starts.pop() {
                    paired.insert(start);
                }
            }
            _ => {}
        }
    }
    if paired.is_empty() {
        return Ok(());
    }
    let mut code: Vec<bool> = Vec::new();
    let children = std::mem::take(&mut tree.node_mut(story).children);
    let children = keep_all(tree, children, &paired, &mut code)?;
    tree.node_mut(story).children = children;
    Ok(())
}

fn keep_all(
    tree: &mut Tree,
    children: Vec<Child>,
    paired: &HashSet<Id>,
    code: &mut Vec<bool>,
) -> Flow<Vec<Child>> {
    let mut kept = Vec::with_capacity(children.len());
    for child in children {
        let visible = code.last() != Some(&true);
        let keep = match &child {
            Child::Text(_) => visible,
            Child::Node(id) => {
                let id = *id;
                tree.cancel.check()?;
                let name = tree.name(id);
                if name == "txbxContent" || hidden(name) {
                    visible || name == "pPr"
                } else if name == "fldChar" {
                    let kind = tree.attr(id, "fldCharType");
                    if paired.contains(&id) {
                        code.push(true);
                    } else if kind == Some("separate") {
                        let outer = code.len().checked_sub(2).is_some_and(|at| code[at]);
                        if let Some(last) = code.last_mut() {
                            *last = outer;
                        }
                    } else if kind == Some("end") {
                        code.pop();
                    }
                    false
                } else {
                    let inner = std::mem::take(&mut tree.node_mut(id).children);
                    let inner = keep_all(tree, inner, paired, code)?;
                    let shows = inner.iter().any(|it| match it {
                        Child::Text(_) => true,
                        Child::Node(it) => tree.name(*it) != "pPr",
                    });
                    tree.node_mut(id).children = inner;
                    visible || shows
                }
            }
        };
        if keep {
            kept.push(child);
        }
    }
    Ok(kept)
}

/// The cells a Word merge covers (`markWordMergeContinuations`).
pub(crate) fn mark_merges(tree: &mut Tree, table: Id) -> Flow {
    let mut previous: HashMap<u64, u64> = HashMap::new();
    let mut current: HashMap<u64, u64> = HashMap::new();
    // Empty cells and rows still take part in the grid.
    for row in tree.all(table, &["tr"], &[])? {
        let mut column = walk::skipped_columns(tree, row);
        let mut horizontal = false;
        for cell in tree.all(row, &["tc"], &[])? {
            let properties = tree.named(cell, "tcPr");
            let span = walk::column_span(tree, properties);
            let mut covered = tree.node(cell).word_merge_covered;
            if let Some(merge) = tree.named_opt(properties, "vMerge") {
                let value = tree.attr(merge, "val").map_or("continue", js::trim);
                if value == "continue" && previous.get(&column) == Some(&span) {
                    covered = true;
                }
                if value == "restart" || covered {
                    current.insert(column, span);
                }
            }
            let value = tree.node(cell).word_horizontal_merge.as_deref();
            if value == Some("continue") && horizontal {
                covered = true;
            } else {
                horizontal = value == Some("restart");
            }
            tree.node_mut(cell).word_merge_covered = covered;
            column = column.saturating_add(span);
        }
        previous = std::mem::take(&mut current);
    }
    Ok(())
}

fn note_paragraphs(tree: &Tree, id: Id, found: &mut Vec<Id>) {
    for child in tree.elements(id) {
        if tree.node(child).word_merge_covered {
            continue;
        }
        if tree.name(child) == "p" {
            found.push(child);
        } else {
            note_paragraphs(tree, child, found);
        }
    }
}

/// A note as inline text and pictures (`wordNoteBody`).
#[derive(Debug, Clone)]
pub(crate) enum NotePart {
    Text(String),
    Picture(Arc<str>),
}

/// What the notes of one document may hold, in bytes: repeats in a note's table
/// cost no input, so without it a few kilobytes fill the memory.
pub(crate) const NOTES_BUDGET: usize = 32 * 1024 * 1024;
/// What a picture's entry costs besides its description, as it becomes an
/// element of the document.
const PICTURE_COST: usize = 512;

/// Adds the parts of `note` to `body`, taking what they hold from `budget`.
pub(crate) fn note_body(
    tree: &Tree,
    note: Id,
    budget: &mut usize,
    body: &mut Vec<NotePart>,
) -> Flow {
    let mut run = String::new();
    let mut paragraphs = Vec::new();
    note_paragraphs(tree, note, &mut paragraphs);
    for paragraph in paragraphs {
        let mut separator = Separator::default();
        text(tree, paragraph, &mut |part| {
            separator.feed(part, &mut |part| {
                let cost = match &part {
                    Part::Text(value) => value.len() + 1,
                    Part::Image(description) => PICTURE_COST + description.len(),
                    _ => 1,
                };
                *budget = budget.checked_sub(cost).ok_or(Stop::Truncated)?;
                match part {
                    Part::Text(value) => {
                        // The note ends in the writer's budget; more than
                        // that is never shown.
                        if run.len() <= 4 * MAX_OUTPUT {
                            run.push_str(&value);
                        }
                    }
                    Part::Image(description) => {
                        let before = if body.is_empty() {
                            js::trim_start(&run)
                        } else {
                            &run
                        };
                        if !before.is_empty() {
                            body.push(NotePart::Text(before.to_owned()));
                        }
                        body.push(NotePart::Picture(Arc::clone(description)));
                        run.clear();
                    }
                    _ => {}
                }
                Ok(())
            })
        })?;
        run.push('\n');
    }
    let tail = if body.is_empty() {
        js::trim(&run)
    } else {
        js::trim_end(&run)
    };
    if !tail.is_empty() {
        body.push(NotePart::Text(tail.to_owned()));
    }
    Ok(())
}

/// Pandoc repeats a standalone picture's alt text as a visible caption.
pub(crate) fn omit_repeated_description(tree: &mut Tree, figure: Id, caption: Id) -> Flow {
    if tree.name(figure) != "p" {
        return Ok(());
    }
    let style = tree
        .named_opt(tree.named(caption, "pPr"), "pStyle")
        .and_then(|it| tree.attr(it, "val"));
    if !matches!(style, Some("ImageCaption" | "Caption")) {
        return Ok(());
    }
    let picture = tree
        .all(figure, &["pic"], &["txbxContent"])?
        .into_iter()
        .find(|pic| {
            tree.node(*pic)
                .image_description
                .as_deref()
                .is_some_and(|it| !it.is_empty())
        });
    let Some(picture) = picture else {
        return Ok(());
    };
    let mut count = 0;
    text(tree, figure, &mut |part| {
        if !matches!(&part, Part::Text(value) if js::blank(value)) {
            count += 1;
        }
        Ok(())
    })?;
    if count != 1 {
        return Ok(());
    }
    let mut caption_text = String::new();
    let mut separator = Separator::default();
    text(tree, caption, &mut |part| {
        separator.feed(part, &mut |part| {
            if let Part::Text(value) = part
                && caption_text.len() <= 4 * MAX_OUTPUT
            {
                caption_text.push_str(&value);
            }
            Ok(())
        })
    })?;
    if tree.node(picture).image_description.as_deref() == Some(js::trim(&caption_text)) {
        tree.node_mut(picture).image_description = None;
    }
    Ok(())
}
