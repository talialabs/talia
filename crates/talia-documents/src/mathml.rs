//! MathML as one line of text (`formatMathml*`). Each formatter rewrites the
//! children of one element when it closes, and leaves an element it does not
//! recognise as it is.

use crate::js::{self, re};
use crate::office_math;
use crate::stop::{Flow, Stop};
use crate::walk::{self, Part, has_visible_text};
use crate::xml::tree::{Child, Id, Tree};

/// Stands in a table for a cell without text.
const EMPTY_CELL: &str = "[empty]";

/// Operators with the accent property (MathML 3, appendix C.4).
const ACCENTS: &str = concat!(
    "\"'^_`~¨ª¯²³´¸¹ºˆˇˉˊˋˍ˘˙˚˜˝˷\u{302}\u{311}‚‛„‟″‴‵‶‷‾⁗\u{20db}\u{20dc}",
    "←→↔↚↛↜↝↞↟↠↢↣↤↦↩↪↫↬↭↮↶↷↹↼↽⇀⇁⇄⇆⇇⇉⇋⇌⇍⇎⇏⇐⇒⇔⇚⇛⇜⇝⇠⇢⇤⇥⇦⇨⇰⇴⇶⇷⇸⇹⇺⇻⇼⇽⇾⇿",
    "⎴⎵⏜⏝⏞⏟⏠⏡⟵⟶⟷⟸⟹⟺⟻⟼⟽⟾⟿",
    "⤀⤁⤂⤃⤄⤅⤆⤇⤌⤍⤎⤏⤐⤑⤔⤕⤖⤗⤘⤙⤚⤛⤜⤝⤞⤟⤠⤳⤺⤻⤼⤽⥂⥃⥄⥅⥆⥇⥈⥊⥋⥎⥐⥒⥓⥚⥛⥞⥟⥢⥤⥦⥧⥨⥩⥪⥫⥬⥭⥰⥱⥲⥳⥴⥵⥶⥷⥸⥹⥺⥻⥼⥽",
);

fn literal(value: &str) -> Child {
    Child::Text(value.to_owned())
}

fn elements(tree: &Tree, id: Id) -> Vec<Id> {
    tree.elements(id).collect()
}

/// Whether the element holds text of its own that is not white space.
fn has_own_text(tree: &Tree, id: Id) -> bool {
    tree.node(id)
        .children
        .iter()
        .any(|child| matches!(child, Child::Text(text) if !js::blank(text)))
}

/// The one text the element holds, when it holds only that.
fn only_text(tree: &Tree, id: Id) -> Option<&str> {
    match tree.node(id).children.as_slice() {
        [Child::Text(text)] => Some(text),
        _ => None,
    }
}

fn is_script(name: &str) -> bool {
    matches!(
        name,
        "msub" | "msup" | "msubsup" | "munder" | "mover" | "munderover" | "mmultiscripts"
    )
}

fn is_wrapper(name: &str) -> bool {
    matches!(name, "mrow" | "mstyle" | "mpadded" | "semantics")
}

fn boolean(value: Option<&str>) -> Option<bool> {
    let value = value?;
    if value.eq_ignore_ascii_case("true") {
        Some(true)
    } else if value.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

/// Whether an `mspace` of this width keeps what is around it apart.
pub(crate) fn has_positive_width(width: Option<&str>) -> bool {
    let value = width.map_or("", js::trim);
    if re!(r"^(?:medium|(?:very){0,2}(?:thin|thick))mathspace$").is_match(value) {
        return true;
    }
    // Percentages and bare multipliers are of a default width of zero.
    let length = re!(r"(?i)^\+?((?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:e[+-]?[0-9]+)?)([a-z]+)$");
    let Some(length) = length.captures(value) else {
        return false;
    };
    let positive = length[1].parse::<f64>().is_ok_and(|it| it != 0.0);
    positive
        && re!(
            r"(?i-u)^(?:px|in|cm|mm|pt|pc|q|r?(?:em|ex|ch|cap|ic|lh)|(?:[sld]?v|cq)(?:[whib]|min|max))$"
        )
        .is_match(&length[2])
}

/// The token a row of one holds.
fn token(tree: &Tree, operand: Id) -> Option<Id> {
    let mut token = operand;
    while tree.name(token) == "mrow" {
        let mut inner = tree.elements(token);
        let only = inner.next()?;
        if inner.next().is_some() || has_own_text(tree, token) {
            return None;
        }
        token = only;
    }
    Some(token)
}

fn is_space_like(tree: &Tree, id: Id) -> bool {
    let node = tree.node(id);
    if node.has_text {
        return false;
    }
    if node.name == "mphantom" {
        return !node.math_expression;
    }
    if is_wrapper(&node.name) {
        return tree.elements(id).all(|child| is_space_like(tree, child));
    }
    matches!(
        node.name.as_str(),
        "mspace" | "mtext" | "maligngroup" | "malignmark"
    )
}

/// The operator a mark is, under what groups it.
fn accent_operator(tree: &Tree, script: Id) -> Option<Id> {
    let mut node = script;
    while tree.name(node) != "mo" {
        let name = tree.name(node);
        if is_script(name) || name == "mfrac" {
            // Formatting can replace the base with text or move it.
            node = tree
                .node(node)
                .mathml_script_base
                .or_else(|| tree.elements(node).next())?;
        } else {
            if !is_wrapper(name) {
                return None;
            }
            let mut marks = tree
                .elements(node)
                .filter(|child| !is_space_like(tree, *child));
            let only = marks.next()?;
            if marks.next().is_some() || has_own_text(tree, node) {
                return None;
            }
            node = only;
        }
    }
    Some(node)
}

fn is_accent(tree: &Tree, script: Id, given: Option<&str>) -> Flow<bool> {
    let operator = accent_operator(tree, script);
    let explicit =
        boolean(given).or_else(|| boolean(operator.and_then(|it| tree.attr(it, "accent"))));
    if let Some(explicit) = explicit {
        return Ok(explicit);
    }
    let Some((operator, value)) = operator.and_then(|it| Some((it, only_text(tree, it)?))) else {
        return Ok(false);
    };
    // Primes keep their own notation, after a lower limit too.
    if office_math::is_prime_script(tree, script)? {
        return Ok(false);
    }
    let symbol = js::trim(value);
    // Only these two are both a postfix accent and an infix operator.
    if symbol == "^" || symbol == "_" {
        if let Some(form) = tree.attr(operator, "form") {
            return Ok(form == "postfix");
        }
        let name = tree.name(script);
        return Ok(name == "mrow"
            || ((name == "mstyle" || name == "mpadded") && tree.elements(script).count() > 1));
    }
    let mut chars = symbol.chars();
    Ok(chars.next().is_some_and(|c| ACCENTS.contains(c)) && chars.next().is_none())
}

fn is_overline(tree: &Tree, script: Id, given: Option<&str>) -> Flow<bool> {
    if !is_accent(tree, script, given)? {
        return Ok(false);
    }
    // The whole mark, so a bar with a subscript of its own keeps it.
    let mut parts: Vec<Option<bool>> = Vec::new();
    let read = walk::text(tree, script, &mut |part| {
        match part {
            Part::MathBoundary | Part::MathmlSpace => {}
            Part::Text(value) if js::blank(&value) => {}
            Part::Text(value) => {
                parts.push(Some(matches!(
                    js::trim(&value),
                    "¯" | "‾" | "ˉ" | "\u{304}" | "\u{305}"
                )));
            }
            _ => parts.push(None),
        }
        if parts.len() < 2 {
            Ok(())
        } else {
            Err(Stop::Enough)
        }
    });
    match read {
        Ok(()) | Err(Stop::Enough) => Ok(parts == [Some(true)]),
        Err(stop) => Err(stop),
    }
}

/// The symbol of a base that takes limits.
fn limit_operator(tree: &Tree, base: Id) -> Option<String> {
    let token = token(tree, base)?;
    let symbol = js::trim(only_text(tree, token)?);
    let name = tree.name(token);
    let large = name == "mo"
        && (boolean(tree.attr(token, "largeop")) == Some(true)
            || re!("^[∏-∑∫-∳⋀-⋃⨀-⨞⫼⫿]$").is_match(symbol));
    let named = (name == "mi" || name == "mo")
        && matches!(
            symbol,
            "lim" | "limsup" | "liminf" | "min" | "max" | "inf" | "sup"
        );
    (large || named).then(|| symbol.to_owned())
}

fn display_style(tree: &Tree, ancestors: &[Id]) -> bool {
    for &parent in ancestors.iter().rev() {
        let node = tree.node(parent);
        let name = node.name.as_str();
        if node.mathml_style || node.mathml_table == Some("mtable") {
            if let Some(style) = boolean(tree.attr(parent, "displaystyle")) {
                return style;
            }
            if name == "math" {
                return tree.attr(parent, "display") == Some("block");
            }
            if name == "mtable" {
                return false;
            }
        }
        if name == "mfrac" || name == "mscarries" {
            return false;
        }
        // Only a base is in display style. The child that is open is not yet
        // among its parent's, so any element there stands before it.
        if (is_script(name) || name == "mroot") && tree.elements(parent).next().is_some() {
            return false;
        }
    }
    false
}

/// An operand in parentheses, when it needs them.
fn grouped(tree: &Tree, operand: Id, fraction: bool) -> Flow<Vec<Child>> {
    let mut found = Some(operand);
    while let Some(row) = found
        && tree.name(row) == "mrow"
        && tree.node(row).children.len() == 1
    {
        found = tree.elements(row).next();
    }
    // In (x+1)^2 the base can be just the closing parenthesis.
    if found.is_some_and(|it| (!fraction && tree.name(it) == "mo") || tree.node(it).mathml_fenced) {
        return Ok(vec![Child::Node(operand)]);
    }
    // Pandoc follows a function name with an invisible U+2061.
    if tree.name(operand) == "mrow"
        && let [name, apply] = elements(tree, operand).as_slice()
        && tree.name(*name) == "mi"
        && tree.name(*apply) == "mo"
    {
        let applied: String = tree
            .node(*apply)
            .children
            .iter()
            .map(|child| match child {
                Child::Text(text) => text.as_str(),
                Child::Node(_) => "?",
            })
            .collect();
        if js::trim(&applied) == "\u{2061}" {
            found = Some(*name);
        }
    }
    let token = found.filter(|it| matches!(tree.name(*it), "mi" | "mn" | "mtext"));
    office_math::group_math_operand(tree, operand, token)
}

fn set(tree: &mut Tree, id: Id, children: Vec<Child>) {
    let node = tree.node_mut(id);
    node.math_expression = true;
    node.children = children;
}

/// Fractions, scripts, limits, roots and phantoms.
pub(crate) fn expression(
    tree: &mut Tree,
    id: Id,
    thickness: Option<&str>,
    ancestors: &[Id],
) -> Flow {
    let name = tree.name(id).to_owned();
    let name = name.as_str();
    if name == "mphantom" {
        // It takes space: the digits on either side must not merge.
        let node = tree.node_mut(id);
        node.math_expression = !node.children.is_empty();
        node.children = Vec::new();
        node.has_text = false;
        return Ok(());
    }
    if has_own_text(tree, id) {
        return Ok(());
    }
    let operands = elements(tree, id);
    // All the children of a square root are one row.
    if name == "msqrt" {
        let mut visible = false;
        for &operand in &operands {
            visible = visible || has_visible_text(tree, operand)?;
        }
        if visible {
            let mut children = vec![literal("sqrt(")];
            children.extend(operands.into_iter().map(Child::Node));
            children.push(literal(")"));
            set(tree, id, children);
        }
        return Ok(());
    }

    let paired = name == "msubsup" || name == "munderover";
    if operands.len() != if paired { 3 } else { 2 } || !has_visible_text(tree, operands[0])? {
        return Ok(());
    }
    let (left, right) = (operands[0], operands[1]);
    let upper = operands.get(2).copied();
    let mut limit = None;
    let (mut right_accent, mut upper_accent) = (false, false);
    if matches!(name, "munder" | "mover" | "munderover") {
        let accent = tree.attr(id, "accent").map(str::to_owned);
        limit = limit_operator(tree, left);
        let Some(limit) = &limit else {
            // A bare bar makes 0.1 over 23 and 0.12 over 3 read the same.
            if name == "mover" && is_overline(tree, right, accent.as_deref())? {
                let children = vec![literal("overline("), Child::Node(left), literal(")")];
                set(tree, id, children);
            }
            return Ok(());
        };
        // Movable limits are scripts inline, though their marks are accents.
        let movable = token(tree, left).is_some_and(|base| {
            tree.name(base) == "mo"
                && boolean(tree.attr(base, "movablelimits"))
                    .unwrap_or_else(|| re!("^[∏-∑⋀-⋃⨀-⨊⨐-⨔⫼⫿]$").is_match(limit))
        });
        if !movable || display_style(tree, ancestors) {
            let under = if name == "mover" {
                accent.clone()
            } else {
                tree.attr(id, "accentunder").map(str::to_owned)
            };
            right_accent = is_accent(tree, right, under.as_deref())?;
            if let Some(upper) = upper {
                upper_accent = is_accent(tree, upper, accent.as_deref())?;
            }
        }
    }
    // A phantom or accent on one side must not hide the other limit.
    let show_right = !right_accent && has_visible_text(tree, right)?;
    let show_upper = match upper {
        Some(upper) => !upper_accent && has_visible_text(tree, upper)?,
        None => false,
    };
    if !show_right && !show_upper {
        return Ok(());
    }
    if name == "mroot" {
        let children = vec![
            literal("root["),
            Child::Node(right),
            literal("]("),
            Child::Node(left),
            literal(")"),
        ];
        set(tree, id, children);
        return Ok(());
    }

    let fraction = name == "mfrac";
    let superscript = name == "msup" || name == "mover";
    let none = re!(r"(?i-u)^[+-]?(?:0+(?:\.0+)?|\.0+)(?:[a-z]+|%)?$");
    if fraction && none.is_match(thickness.map_or("", js::trim)) {
        let children = vec![Child::Node(left), literal(", "), Child::Node(right)];
        set(tree, id, children);
        return Ok(());
    }
    if superscript && office_math::is_prime_script(tree, right)? {
        if limit.is_none() {
            let base = grouped(tree, left, fraction)?;
            office_math::prime(tree, id, right, base);
        }
        return Ok(());
    }
    let operator = if fraction {
        "/"
    } else if superscript {
        "^"
    } else {
        "_"
    };
    let mut children = match &limit {
        Some(limit) => vec![literal(limit)],
        None => grouped(tree, left, fraction)?,
    };
    // The accent stays on the operator, before either limit.
    if right_accent {
        children.push(Child::Node(right));
    }
    if upper_accent {
        children.extend(upper.map(Child::Node));
    }
    if show_right {
        children.push(literal(operator));
        children.extend(grouped(tree, right, fraction)?);
    }
    if show_upper && let Some(upper) = upper {
        if office_math::is_prime_script(tree, upper)? {
            children.push(Child::Node(upper));
        } else {
            children.push(literal("^"));
            children.extend(grouped(tree, upper, fraction)?);
        }
    }
    if limit.is_some() {
        tree.node_mut(id).mathml_script_base = Some(left);
    }
    set(tree, id, children);
    Ok(())
}

/// Scripts after `mprescripts` stand before the base: `{}_6^14 C`.
pub(crate) fn multiscripts(tree: &mut Tree, id: Id) -> Flow {
    if has_own_text(tree, id) {
        return Ok(());
    }
    let operands = elements(tree, id);
    let Some((&base, rest)) = operands.split_first() else {
        return Ok(());
    };
    let split = rest.iter().position(|it| tree.name(*it) == "mprescripts");
    let (post, pre) = match split {
        Some(split) => (&rest[..split], &rest[split + 1..]),
        None => (rest, &rest[..0]),
    };
    if !has_visible_text(tree, base)? || post.len() % 2 != 0 || pre.len() % 2 != 0 {
        return Ok(());
    }
    let scripts = |pairs: &[Id]| -> Flow<Vec<Child>> {
        let mut found = Vec::new();
        for (index, &script) in pairs.iter().enumerate() {
            if !has_visible_text(tree, script)? {
                continue;
            }
            if index % 2 == 1 && office_math::is_prime_script(tree, script)? {
                found.push(Child::Node(script));
            } else {
                found.push(literal(if index % 2 == 1 { "^" } else { "_" }));
                let token = token(tree, script);
                found.extend(office_math::group_math_operand(tree, script, token)?);
            }
        }
        Ok(found)
    };
    let (before, after) = (scripts(pre)?, scripts(post)?);
    if before.is_empty() && after.is_empty() {
        return Ok(());
    }
    let shown = token(tree, base);
    let prescripts = !before.is_empty();
    let mut children = Vec::new();
    if prescripts {
        children.push(literal("{}"));
        children.extend(before);
        children.push(literal(" "));
    }
    if shown.is_some_and(|it| tree.name(it) == "mo") {
        children.push(Child::Node(base));
    } else {
        children.extend(office_math::group_math_operand(tree, base, shown)?);
    }
    children.extend(after);
    if prescripts {
        tree.node_mut(id).mathml_script_base = Some(base);
    }
    set(tree, id, children);
    Ok(())
}

/// Fences default to parentheses and commas; the last separator repeats.
pub(crate) fn fence(tree: &mut Tree, id: Id) {
    if has_own_text(tree, id) {
        return;
    }
    let mark = |key: &str, default: &str| {
        let value = tree.attr(id, key).unwrap_or(default);
        js::trim(&re!(r"[\t\n\r ]+").replace_all(value, " ")).to_owned()
    };
    let (open, close) = (mark("open", "("), mark("close", ")"));
    let separators: Vec<char> = tree
        .attr(id, "separators")
        .unwrap_or(",")
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r' | ' '))
        .collect();
    let mut children = Vec::new();
    if !open.is_empty() {
        children.push(literal(&open));
    }
    for (index, argument) in elements(tree, id).into_iter().enumerate() {
        if index > 0
            && let Some(last) = separators.len().checked_sub(1)
        {
            children.push(Child::Text(separators[(index - 1).min(last)].to_string()));
        }
        children.push(Child::Node(argument));
    }
    if !close.is_empty() {
        children.push(literal(&close));
    }
    let node = tree.node_mut(id);
    node.children = children;
    if !open.is_empty() || !close.is_empty() {
        node.has_text = true;
    }
    node.mathml_fenced = !open.is_empty() && !close.is_empty();
}

/// Whether a cell's text would read as the table's own separators.
fn needs_quotes(tree: &Tree, cell: Id, inline: bool) -> bool {
    fn said(text: &str, marker: &mut Option<&str>, inline: bool) -> bool {
        // The literal "[empty]" can span several tokens.
        if let Some(rest) = *marker {
            let token = js::trim(text);
            *marker = rest.strip_prefix(token);
        }
        let separator = if inline { ',' } else { '\t' };
        text.contains([separator, ';', '"'])
    }
    fn visit(tree: &Tree, id: Id, marker: &mut Option<&str>, inline: bool) -> bool {
        let node = tree.node(id);
        if walk::hidden(&node.name) {
            return false;
        }
        if node.mathml_table == Some("mtable") {
            *marker = None;
            return false;
        }
        if let Some(description) = &node.image_description {
            return said(description, marker, inline);
        }
        node.children.iter().any(|child| match child {
            Child::Text(text) => said(text, marker, inline),
            Child::Node(child) => visit(tree, *child, marker, inline),
        })
    }
    let mut marker = Some(EMPTY_CELL);
    visit(tree, cell, &mut marker, inline) || marker == Some("")
}

/// A table of equations or cases stays on one line between its fences.
pub(crate) fn table(tree: &mut Tree, id: Id, ancestors: &[Id]) {
    if !tree.node(id).has_text || has_own_text(tree, id) {
        return;
    }
    // Cells of XHTML keep tabs for their own columns.
    let inline = ancestors
        .iter()
        .any(|it| matches!(tree.name(*it), "td" | "th"));
    let separator = if inline { ", " } else { "\t" };
    let mut parts = Vec::new();
    let mut cells = Vec::new();
    for (at, row) in elements(tree, id).into_iter().enumerate() {
        if tree.node(row).mathml_table != Some("mtr") || has_own_text(tree, row) {
            return;
        }
        if at > 0 {
            parts.push(literal("; "));
        }
        for (column, cell) in elements(tree, row).into_iter().enumerate() {
            if tree.node(cell).mathml_table != Some("mtd") {
                return;
            }
            if column > 0 {
                parts.push(literal(separator));
            }
            // A trailing tab alone would be trimmed at the end.
            if tree.node(cell).has_text {
                parts.push(Child::Node(cell));
                cells.push(cell);
            } else {
                parts.push(literal(EMPTY_CELL));
            }
        }
    }
    for cell in cells {
        if needs_quotes(tree, cell, inline) {
            tree.node_mut(cell).quoted_mathml_cell = true;
        }
    }
    let nested = ancestors
        .iter()
        .any(|it| tree.node(*it).mathml_table == Some("mtd"));
    if nested {
        parts.insert(0, literal("("));
        parts.push(literal(")"));
    }
    set(tree, id, parts);
}
