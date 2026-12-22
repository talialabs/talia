//! Office Math as one line of text. Each formatter rewrites the children of
//! one element when it closes, and leaves an element it does not recognise as
//! it is.

use crate::js::{self, re};
use crate::stop::Flow;
use crate::walk::{self, Part, has_visible_text};
use crate::xml::tree::{Child, Id, OfficeMath, Tree};

/// The elements of the math namespace that mean something here.
pub(crate) fn element(name: &str) -> bool {
    matches!(
        name,
        "acc"
            | "accPr"
            | "bar"
            | "barPr"
            | "groupChr"
            | "groupChrPr"
            | "pos"
            | "phant"
            | "phantPr"
            | "show"
            | "zeroWid"
            | "nary"
            | "naryPr"
            | "chr"
            | "subHide"
            | "supHide"
            | "d"
            | "dPr"
            | "begChr"
            | "sepChr"
            | "endChr"
            | "eqArr"
            | "m"
            | "mr"
            | "f"
            | "func"
            | "fName"
            | "num"
            | "den"
            | "fPr"
            | "type"
            | "rad"
            | "deg"
            | "e"
            | "radPr"
            | "degHide"
            | "limLow"
            | "limUpp"
            | "lim"
            | "sPre"
            | "sSub"
            | "sSubSup"
            | "sSup"
            | "sub"
            | "sup"
    )
}

fn node_child(id: Id) -> Child {
    Child::Node(id)
}

fn literal(value: impl Into<String>) -> Child {
    Child::Text(value.into())
}

fn is_node(child: &Child, id: Option<Id>) -> bool {
    matches!(child, Child::Node(node) if Some(*node) == id)
}

/// The elements with text.
fn with_text(tree: &Tree, id: Id) -> impl Iterator<Item = Id> + '_ {
    tree.elements(id).filter(|child| tree.node(*child).has_text)
}

fn first_two_with_text(tree: &Tree, id: Option<Id>) -> (Option<Id>, Option<Id>) {
    let Some(id) = id else {
        return (None, None);
    };
    let mut children = with_text(tree, id);
    (children.next(), children.next())
}

/// The parts Office Math knows.
fn math_parts(tree: &Tree, id: Id) -> Vec<Id> {
    tree.elements(id)
        .filter(|child| tree.node(*child).office_math == Some(OfficeMath::Element))
        .collect()
}

fn part(tree: &Tree, parts: &[Id], name: &str) -> Option<Id> {
    parts.iter().copied().find(|id| tree.name(*id) == name)
}

/// Whether anything but `kept` shows text.
fn has_other_text(tree: &Tree, id: Id, kept: &[Option<Id>]) -> bool {
    tree.node(id).children.iter().any(|child| match child {
        Child::Text(_) => true,
        Child::Node(node) => !kept.contains(&Some(*node)) && tree.node(*node).has_text,
    })
}

/// Whether anything but `kept` is there at all.
fn has_other(tree: &Tree, id: Id, kept: &[Option<Id>]) -> bool {
    tree.node(id)
        .children
        .iter()
        .any(|child| !kept.iter().any(|it| it.is_some() && is_node(child, *it)))
}

fn only_text(tree: &Tree, id: Option<Id>) -> (Option<&str>, bool) {
    let Some(id) = id else {
        return (None, false);
    };
    let children = &tree.node(id).children;
    let value = match children.first() {
        Some(Child::Text(value)) => Some(value.as_str()),
        _ => None,
    };
    (value, children.len() == 1)
}

pub(crate) fn group_math_operand(tree: &Tree, operand: Id, token: Option<Id>) -> Flow<Vec<Child>> {
    let (value, single) = only_text(tree, token);
    if single
        && value
            .is_some_and(|value| re!(r"^(?:[\p{L}\p{M}]+|\p{Nd}+(?:\.\p{Nd}+)?)$").is_match(value))
    {
        return Ok(vec![node_child(operand)]);
    }
    if has_outer_fence(tree, operand)? {
        return Ok(vec![node_child(operand)]);
    }
    Ok(vec![literal("("), node_child(operand), literal(")")])
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Plain,
    NaryBase,
    ScriptBase,
}

fn group(tree: &Tree, operand: Id, role: Role) -> Flow<Vec<Child>> {
    let (run, other_run) = first_two_with_text(tree, Some(operand));
    let run_math = run.and_then(|run| tree.node(run).office_math);
    if other_run.is_none() && run_math == Some(OfficeMath::Parenthesized) {
        return Ok(vec![node_child(operand)]);
    }
    let (token, other_token) = first_two_with_text(tree, run);
    let simple = other_run.is_none()
        && other_token.is_none()
        && run.is_some_and(|run| tree.name(run) == "r")
        && token.is_some_and(|token| tree.name(token) == "t");
    let value = if simple {
        match only_text(tree, token) {
            (value, true) => value,
            _ => None,
        }
    } else {
        None
    };
    // Pandoc can attach a script to the closing fence alone.
    if role == Role::ScriptBase && value.is_some_and(|value| re!(r"^[\p{Pe}|‖]$").is_match(value))
    {
        return Ok(vec![node_child(operand)]);
    }
    if role == Role::NaryBase && other_run.is_none() {
        let wrapped = run.is_some_and(|run| tree.node(run).math_expression)
            || run_math == Some(OfficeMath::Wrapped);
        // Pandoc may put just the opening "(" in the base.
        if wrapped || value.is_some_and(|value| re!(r"^.$").is_match(value)) {
            return Ok(vec![node_child(operand)]);
        }
    }
    group_math_operand(tree, operand, if simple { token } else { None })
}

fn group_plain(tree: &Tree, operand: Id) -> Flow<Vec<Child>> {
    group(tree, operand, Role::Plain)
}

fn delimiter(tree: &mut Tree, id: Id) {
    let mut args = Vec::new();
    let mut properties = None;
    for child in &tree.node(id).children {
        let Child::Node(part) = child else {
            return;
        };
        let node = tree.node(*part);
        if node.office_math != Some(OfficeMath::Element) {
            return;
        }
        if node.name == "e" {
            args.push(*part);
        } else if node.name == "dPr" && !node.has_text && properties.is_none() {
            properties = Some(*part);
        } else {
            return;
        }
    }
    if args.is_empty() {
        return;
    }
    let character = |name: &str| {
        properties.and_then(|properties| {
            tree.elements(properties)
                .filter(|part| tree.node(*part).office_math_char.is_some())
                .find(|part| tree.name(*part) == name)
                .and_then(|part| tree.node(part).office_math_char.clone())
        })
    };
    // Missing properties use Office Math's defaults; an explicit empty
    // character omits that side.
    let open = character("begChr").unwrap_or_else(|| "(".to_owned());
    let close = character("endChr").unwrap_or_else(|| ")".to_owned());
    let separator = character("sepChr").unwrap_or_else(|| "│".to_owned());
    if open == "(" && close == ")" {
        tree.node_mut(id).office_math = Some(OfficeMath::Parenthesized);
    }
    // Matrices and binomials already supply their own brackets.
    if args.len() == 1
        && let (Some(only), None) = first_two_with_text(tree, Some(args[0]))
    {
        let node = tree.node(only);
        let is = |child: Option<&Child>, value: &str| matches!(child, Some(Child::Text(text)) if text == value);
        if node.office_math == Some(OfficeMath::Wrapped)
            && is(node.children.first(), &open)
            && is(node.children.last(), &close)
        {
            return;
        }
    }
    let shows = !open.is_empty() || !close.is_empty() || (args.len() > 1 && !separator.is_empty());
    let mut children = vec![literal(open)];
    for (index, argument) in args.into_iter().enumerate() {
        if index > 0 {
            children.push(literal(separator.clone()));
        }
        children.push(node_child(argument));
    }
    children.push(literal(close));
    let node = tree.node_mut(id);
    node.children = children;
    if shows {
        node.has_text = true;
    }
}

fn function(tree: &mut Tree, id: Id) -> Flow {
    let parts = math_parts(tree, id);
    let (Some(name), Some(argument)) = (part(tree, &parts, "fName"), part(tree, &parts, "e"))
    else {
        return Ok(());
    };
    if !has_visible_text(tree, name)? || !has_visible_text(tree, argument)? {
        return Ok(());
    }
    if has_other_text(tree, id, &[Some(name), Some(argument)]) {
        return Ok(());
    }
    tree.node_mut(id).math_expression = true;
    let (operator, other_operator) = first_two_with_text(tree, Some(name));
    // Display limits are conventionally written with a space before their
    // argument.
    if other_operator.is_none()
        && operator.is_some_and(|operator| {
            tree.node(operator).math_expression
                && matches!(tree.name(operator), "limLow" | "limUpp")
        })
    {
        let mut children = vec![node_child(name), literal(" ")];
        children.extend(group_plain(tree, argument)?);
        tree.node_mut(id).children = children;
        return Ok(());
    }
    let (operand, other_operand) = first_two_with_text(tree, Some(argument));
    let token = operand
        .filter(|operand| tree.name(*operand) == "r")
        .and_then(|operand| tree.named(operand, "t"));
    let parentheses = only_text(tree, token).1
        && only_text(tree, token)
            .0
            .is_some_and(|value| re!(r"^\([^()]*\)$").is_match(js::trim(value)));
    // Explicit parentheses are kept instead of adding a second pair.
    let parenthesized = other_operand.is_none()
        && (operand.is_some_and(|operand| {
            tree.node(operand).office_math == Some(OfficeMath::Parenthesized)
        }) || parentheses);
    tree.node_mut(id).children = if parenthesized {
        vec![node_child(name), node_child(argument)]
    } else {
        vec![
            node_child(name),
            literal("("),
            node_child(argument),
            literal(")"),
        ]
    };
    Ok(())
}

fn fraction(tree: &mut Tree, id: Id) -> Flow {
    let parts = math_parts(tree, id);
    let (Some(numerator), Some(denominator)) =
        (part(tree, &parts, "num"), part(tree, &parts, "den"))
    else {
        return Ok(());
    };
    if !tree.node(numerator).has_text || !tree.node(denominator).has_text {
        return Ok(());
    }
    if has_other_text(tree, id, &[Some(numerator), Some(denominator)]) {
        return Ok(());
    }
    let no_bar = part(tree, &parts, "fPr").is_some_and(|properties| {
        tree.elements(properties)
            .any(|child| tree.node(child).office_math == Some(OfficeMath::NoBar))
    });
    if no_bar {
        let node = tree.node_mut(id);
        node.office_math = Some(OfficeMath::Wrapped);
        node.children = vec![
            literal("("),
            node_child(numerator),
            literal(", "),
            node_child(denominator),
            literal(")"),
        ];
    } else {
        let mut children = group_plain(tree, numerator)?;
        children.push(literal("/"));
        children.extend(group_plain(tree, denominator)?);
        let node = tree.node_mut(id);
        node.math_expression = true;
        node.children = children;
    }
    Ok(())
}

/// Equation arrays stack aligned equations and cases, like table rows.
fn equation_array(tree: &mut Tree, id: Id) {
    let rows: Vec<Id> = tree
        .elements(id)
        .filter(|child| {
            let node = tree.node(*child);
            node.name == "e" && node.office_math == Some(OfficeMath::Element) && node.has_text
        })
        .collect();
    let node = tree.node(id);
    if rows.is_empty() || node.children.iter().any(|c| matches!(c, Child::Text(_))) {
        return;
    }
    if with_text(tree, id).any(|child| !rows.contains(&child)) {
        return;
    }
    let mut children = Vec::new();
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            children.push(literal("; "));
        }
        children.push(node_child(row));
    }
    let node = tree.node_mut(id);
    node.math_expression = true;
    node.children = children;
}

fn matrix(tree: &mut Tree, id: Id) {
    let node = tree.node(id);
    if !node.has_text {
        return;
    }
    let mut matrix = vec![literal("[")];
    for child in &node.children {
        let Child::Node(row) = child else {
            return;
        };
        let row = tree.node(*row);
        if row.name != "mr" || row.office_math != Some(OfficeMath::Element) {
            if row.has_text {
                return;
            }
            continue;
        }
        if matrix.len() > 1 {
            matrix.push(literal(", "));
        }
        matrix.push(literal("["));
        // Empty entries stay, so later values keep their columns.
        for (index, cell) in row.children.iter().enumerate() {
            let Child::Node(cell) = cell else {
                return;
            };
            let node = tree.node(*cell);
            if node.name != "e" || node.office_math != Some(OfficeMath::Element) {
                return;
            }
            if index > 0 {
                matrix.push(literal(", "));
            }
            matrix.push(node_child(*cell));
        }
        matrix.push(literal("]"));
    }
    matrix.push(literal("]"));
    let node = tree.node_mut(id);
    node.math_expression = true;
    node.office_math = Some(OfficeMath::Wrapped);
    node.children = matrix;
}

fn radical(tree: &mut Tree, id: Id) -> Flow {
    let parts = math_parts(tree, id);
    let base = part(tree, &parts, "e");
    let degree = part(tree, &parts, "deg");
    let Some(base) = base else {
        return Ok(());
    };
    if !has_visible_text(tree, base)? {
        return Ok(());
    }
    if has_other_text(tree, id, &[Some(base), degree]) {
        return Ok(());
    }
    let hidden = part(tree, &parts, "radPr").is_some_and(|properties| {
        tree.elements(properties).any(|child| {
            tree.name(child) == "degHide"
                && tree.node(child).office_math == Some(OfficeMath::HideArgument)
        })
    });
    let degree = match degree {
        Some(degree) if !hidden && has_visible_text(tree, degree)? => Some(degree),
        _ => None,
    };
    let node = tree.node_mut(id);
    node.math_expression = true;
    node.children = match degree {
        Some(degree) => vec![
            literal("root["),
            node_child(degree),
            literal("]("),
            node_child(base),
            literal(")"),
        ],
        None => vec![literal("sqrt("), node_child(base), literal(")")],
    };
    Ok(())
}

fn nary(tree: &mut Tree, id: Id) -> Flow {
    let parts = math_parts(tree, id);
    let properties = part(tree, &parts, "naryPr");
    let sub = part(tree, &parts, "sub");
    let sup = part(tree, &parts, "sup");
    let Some(base) = part(tree, &parts, "e") else {
        return Ok(());
    };
    if properties.is_some_and(|properties| tree.node(properties).has_text) {
        return Ok(());
    }
    if has_other(tree, id, &[properties, sub, sup, Some(base)]) {
        return Ok(());
    }
    let settings = properties.map_or_else(Vec::new, |it| tree.element_list(it));
    // The default is an integral, only when the character property is absent.
    let operator = settings
        .iter()
        .find(|part| tree.name(**part) == "chr" && tree.node(**part).office_math_char.is_some())
        .and_then(|part| tree.node(*part).office_math_char.clone())
        .unwrap_or_else(|| "∫".to_owned());
    let has_operator = !operator.is_empty();
    let mut children = if has_operator {
        vec![literal(operator)]
    } else {
        Vec::new()
    };
    let mut inline = Vec::new();
    for limit in [sub, sup] {
        let Some(limit) = limit else {
            continue;
        };
        if !has_visible_text(tree, limit)? {
            continue;
        }
        // Word can place a hidden limit beside the operand instead.
        let hide = format!("{}Hide", tree.name(limit));
        let hidden = settings.iter().any(|part| {
            tree.name(*part) == hide
                && tree.node(*part).office_math == Some(OfficeMath::HideArgument)
        });
        if hidden {
            inline.push(limit);
        } else {
            children.push(literal(if Some(limit) == sub { "_" } else { "^" }));
            children.extend(group_plain(tree, limit)?);
        }
    }
    if has_visible_text(tree, base)? {
        inline.push(base);
    }
    for argument in inline {
        if !children.is_empty() {
            children.push(literal(" "));
        }
        children.extend(group(tree, argument, Role::NaryBase)?);
    }
    let node = tree.node_mut(id);
    node.math_expression = true;
    node.children = children;
    if has_operator {
        node.has_text = true;
    }
    Ok(())
}

/// Whether a script holds only prime marks, even split across runs.
pub(crate) fn is_prime_script(tree: &Tree, id: Id) -> Flow<bool> {
    let mut primes = true;
    walk::text(tree, id, &mut |part| {
        match part {
            Part::MathBoundary | Part::MathmlSpace => {}
            Part::Text(value) if value.chars().all(|c| js::space(c) || "′″‴⁗'".contains(c)) =>
                {}
            _ => primes = false,
        }
        Ok(())
    })?;
    Ok(primes)
}

/// Whether one pair of fences encloses the whole operand: `(a)+(b)` is not
/// fenced. Round and square brackets nest as one family.
fn has_outer_fence(tree: &Tree, base: Id) -> Flow<bool> {
    let mut close = None;
    let mut opens: Vec<char> = Vec::new();
    let mut closes: Vec<char> = Vec::new();
    let mut depth = 0_u64;
    let mut outside = false;
    walk::text(tree, base, &mut |part| {
        let Part::Text(value) = part else {
            return Ok(());
        };
        if outside {
            return Ok(());
        }
        for c in js::trim(&value).chars() {
            let Some(end) = close else {
                let fences = ['(', '[', '{', '|', '‖'];
                let Some(index) = fences.iter().position(|it| *it == c) else {
                    outside = true;
                    return Ok(());
                };
                let end = [')', ']', '}', '|', '‖'][index];
                close = Some(end);
                (opens, closes) = if index < 2 {
                    (vec!['(', '['], vec![')', ']'])
                } else {
                    (vec![c], vec![end])
                };
                depth = 1;
                continue;
            };
            if depth == 0 {
                outside = true;
                return Ok(());
            }
            if closes.contains(&c) {
                depth -= 1;
                if depth == 0 && c != end {
                    outside = true;
                    return Ok(());
                }
            } else if opens.contains(&c) {
                depth += 1;
            }
        }
        Ok(())
    })?;
    Ok(!outside && close.is_some() && depth == 0)
}

/// Adds the prime after a grouped base, unless the base needed no group.
pub(crate) fn prime(tree: &mut Tree, id: Id, script: Id, mut grouped: Vec<Child>) {
    if grouped.len() == 1 {
        return;
    }
    grouped.push(node_child(script));
    let node = tree.node_mut(id);
    node.math_expression = true;
    node.children = grouped;
}

fn accent(tree: &mut Tree, id: Id) -> Flow {
    let parts = math_parts(tree, id);
    let properties = parts
        .iter()
        .copied()
        .find(|part| matches!(tree.name(*part), "accPr" | "barPr"));
    let Some(base) = part(tree, &parts, "e") else {
        return Ok(());
    };
    if properties.is_some_and(|it| tree.node(it).has_text) || !has_visible_text(tree, base)? {
        return Ok(());
    }
    if has_other(tree, id, &[properties, Some(base)]) {
        return Ok(());
    }
    let settings = properties.map_or_else(Vec::new, |it| tree.element_list(it));
    // An omitted chr is a circumflex, an explicit empty one no accent. A bar
    // is an overline with pos top, else an underline.
    let mark = if tree.name(id) == "bar" {
        let top = settings
            .iter()
            .find(|part| tree.name(**part) == "pos")
            .and_then(|part| tree.attr(*part, "val"))
            == Some("top");
        if top { "\u{305}" } else { "\u{332}" }.to_owned()
    } else {
        settings
            .iter()
            .find(|part| tree.name(**part) == "chr" && tree.node(**part).office_math_char.is_some())
            .and_then(|part| tree.node(*part).office_math_char.clone())
            .unwrap_or_else(|| "\u{302}".to_owned())
    };
    if mark.is_empty() {
        return Ok(());
    }
    // A combining mark after x+y would apply to y alone.
    let mut first = None;
    let mut parts_seen = 0;
    let walked = walk::text(tree, base, &mut |part| {
        parts_seen += 1;
        if parts_seen == 1 {
            if let Part::Text(value) = part {
                first = Some(value.into_owned());
            }
            Ok(())
        } else {
            Err(crate::stop::Stop::Enough)
        }
    });
    match walked {
        Ok(()) | Err(crate::stop::Stop::Enough) => {}
        Err(stop) => return Err(stop),
    }
    let combining = re!(r"^\p{M}$").is_match(&mark);
    let single =
        parts_seen == 1 && first.is_some_and(|value| re!(r"^\P{M}\p{M}*$").is_match(&value));
    let node = tree.node_mut(id);
    node.math_expression = true;
    node.children = if combining && single {
        vec![node_child(base), literal(mark)]
    } else {
        let circle = if combining { "◌" } else { "" };
        vec![
            literal(format!("accent[{circle}{mark}](")),
            node_child(base),
            literal(")"),
        ]
    };
    Ok(())
}

fn group_character(tree: &mut Tree, id: Id) -> Flow {
    let parts = math_parts(tree, id);
    let properties = part(tree, &parts, "groupChrPr");
    let Some(base) = part(tree, &parts, "e") else {
        return Ok(());
    };
    if properties.is_some_and(|it| tree.node(it).has_text) || !has_visible_text(tree, base)? {
        return Ok(());
    }
    if has_other(tree, id, &[properties, Some(base)]) {
        return Ok(());
    }
    let settings = properties.map_or_else(Vec::new, |it| tree.element_list(it));
    // Omitted properties are a bottom curly bracket.
    let mark = settings
        .iter()
        .find(|part| tree.name(**part) == "chr" && tree.node(**part).office_math_char.is_some())
        .and_then(|part| tree.node(*part).office_math_char.clone())
        .unwrap_or_else(|| "⏟".to_owned());
    if mark.is_empty() {
        return Ok(());
    }
    let above = settings.iter().any(|part| {
        tree.name(*part) == "pos"
            && tree.node(*part).office_math == Some(OfficeMath::Element)
            && tree.attr(*part, "val") == Some("top")
    });
    let label = match (above, mark.as_str()) {
        (true, "⏞") => "overbrace".to_owned(),
        (true, _) => format!("above[{mark}]"),
        (false, "⏟") => "underbrace".to_owned(),
        (false, _) => format!("below[{mark}]"),
    };
    let node = tree.node_mut(id);
    node.math_expression = true;
    node.children = vec![literal(format!("{label}(")), node_child(base), literal(")")];
    Ok(())
}

fn phantom(tree: &mut Tree, id: Id) {
    let parts = math_parts(tree, id);
    let base = part(tree, &parts, "e");
    let settings = part(tree, &parts, "phantPr").map_or_else(Vec::new, |it| tree.element_list(it));
    // An Office phantom is visible unless show is explicitly off.
    let hidden = settings.iter().any(|part| {
        tree.name(*part) == "show" && tree.node(*part).office_math == Some(OfficeMath::HideArgument)
    });
    let Some(base) = base.filter(|_| hidden) else {
        return;
    };
    // Numbers beside it stay apart only when it takes room.
    let takes_room = !tree.node(base).children.is_empty()
        && !settings
            .iter()
            .any(|part| tree.node(*part).office_math == Some(OfficeMath::ZeroWidth));
    let node = tree.node_mut(id);
    node.math_expression = takes_room;
    node.children = Vec::new();
    node.has_text = false;
    // A compatibility fallback can repeat the hidden base.
    node.office_hidden_content = true;
}

fn script(tree: &mut Tree, id: Id) -> Flow {
    let name = tree.name(id).to_owned();
    let parts = math_parts(tree, id);
    let base = part(tree, &parts, "e");
    // A display limit sits under or over its base but reads like a script.
    let limit = part(tree, &parts, "lim");
    let sub = if name == "limLow" {
        limit
    } else {
        part(tree, &parts, "sub")
    };
    let sup = if name == "limUpp" {
        limit
    } else {
        part(tree, &parts, "sup")
    };
    let Some(base) = base else {
        return Ok(());
    };
    if !has_visible_text(tree, base)? {
        return Ok(());
    }
    let wrong_sub = if name == "sSup" || name == "limUpp" {
        sub.is_some()
    } else {
        sub.is_none()
    };
    let wrong_sup = if name == "sSub" || name == "limLow" {
        sup.is_some()
    } else {
        sup.is_none()
    };
    if wrong_sub || wrong_sup || has_other_text(tree, id, &[Some(base), sub, sup]) {
        return Ok(());
    }
    // Either script can consist entirely of padding.
    let shown = |tree: &Tree, script: Option<Id>| -> Flow<Option<Id>> {
        Ok(match script {
            Some(script) if has_visible_text(tree, script)? => Some(script),
            _ => None,
        })
    };
    let show_sub = shown(tree, sub)?;
    let show_sup = shown(tree, sup)?;
    if show_sub.is_none() && show_sup.is_none() {
        return Ok(());
    }
    let leading = name == "sPre";
    let primed = match show_sup {
        Some(sup) if !leading && is_prime_script(tree, sup)? => Some(sup),
        _ => None,
    };
    if let Some(sup) = primed
        && show_sub.is_none()
    {
        let grouped = group(tree, base, Role::ScriptBase)?;
        prime(tree, id, sup, grouped);
        return Ok(());
    }
    // An empty base before the scripts marks them as the next operand's.
    let mut children = if leading {
        vec![literal("{}")]
    } else {
        group(tree, base, Role::ScriptBase)?
    };
    if let Some(sub) = show_sub {
        children.push(literal("_"));
        children.extend(group_plain(tree, sub)?);
    }
    if let Some(sup) = primed {
        children.push(node_child(sup));
    } else if let Some(sup) = show_sup {
        children.push(literal("^"));
        children.extend(group_plain(tree, sup)?);
    }
    if leading {
        children.push(literal(" "));
        children.extend(group_plain(tree, base)?);
    }
    let node = tree.node_mut(id);
    node.math_expression = true;
    node.children = children;
    Ok(())
}

/// What a closing element of the math namespace does. `value` is its `val`
/// attribute of that namespace.
pub(crate) fn close(tree: &mut Tree, id: Id, value: Option<&str>) -> Flow {
    let name = tree.name(id).to_owned();
    let character = name == "chr" || name.ends_with("Chr");
    match name.as_str() {
        "nary" => nary(tree, id)?,
        "acc" | "bar" => accent(tree, id)?,
        "groupChr" => group_character(tree, id)?,
        "phant" => phantom(tree, id),
        "d" => delimiter(tree, id),
        "f" => fraction(tree, id)?,
        "func" => function(tree, id)?,
        "m" => matrix(tree, id),
        "eqArr" => equation_array(tree, id),
        "rad" => radical(tree, id)?,
        "sSup" | "sSub" | "sSubSup" | "sPre" | "limLow" | "limUpp" => script(tree, id)?,
        "type" | "show" | "zeroWid" => property(tree, id, &name, value),
        _ if name.ends_with("Hide") => property(tree, id, &name, value),
        _ if character => {
            // ST_Char holds at most one character.
            tree.node_mut(id).office_math_char = Some(
                value
                    .and_then(|v| v.chars().next())
                    .map_or_else(String::new, String::from),
            );
        }
        _ => tree.node_mut(id).office_math = Some(OfficeMath::Element),
    }
    Ok(())
}

fn property(tree: &mut Tree, id: Id, name: &str, value: Option<&str>) {
    let trimmed = value.map(js::trim);
    let math = match name {
        "type" => (value == Some("noBar")).then_some(OfficeMath::NoBar),
        "show" => matches!(trimmed.unwrap_or(""), "0" | "false" | "off")
            .then_some(OfficeMath::HideArgument),
        _ => {
            matches!(trimmed.unwrap_or("1"), "1" | "true" | "on").then_some(if name == "zeroWid" {
                OfficeMath::ZeroWidth
            } else {
                OfficeMath::HideArgument
            })
        }
    };
    if math.is_some() {
        tree.node_mut(id).office_math = math;
    }
}
