//! What the menus of a binding's "when" condition do with it (`WhenExpressionNodeEditor`). The
//! text stays what is kept: a menu reads it, changes one part and writes it anew.

use super::When;

/// The condition a new line of the menus begins with (`DEFAULT_WHEN_VARIABLE`).
const FIRST: &str = "terminalFocus";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    And,
    Or,
}

impl Join {
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::And => "and",
            Self::Or => "or",
        }
    }

    fn other(self) -> Self {
        match self {
            Self::And => Self::Or,
            Self::Or => Self::And,
        }
    }
}

/// One part of a condition as the menus draw it.
#[derive(Debug, PartialEq, Eq)]
pub enum Part<'a> {
    /// A name, or a name with "Not".
    Condition { name: &'a str, negated: bool },
    /// "Not" of anything else.
    Not(&'a When),
    /// What one "and" or "or" holds together, however it was bracketed.
    Group(Join, Vec<&'a When>),
}

#[must_use]
pub fn part(node: &When) -> Part<'_> {
    match node {
        When::Is(name) => Part::Condition {
            name,
            negated: false,
        },
        When::Not(inner) => match &**inner {
            When::Is(name) => Part::Condition {
                name,
                negated: true,
            },
            other => Part::Not(other),
        },
        When::And(..) => Part::Group(Join::And, held(node, Join::And)),
        When::Or(..) => Part::Group(Join::Or, held(node, Join::Or)),
    }
}

fn held(node: &When, join: Join) -> Vec<&When> {
    match (node, join) {
        (When::And(left, right), Join::And) | (When::Or(left, right), Join::Or) => {
            let mut all = held(left, join);
            all.extend(held(right, join));
            all
        }
        _ => vec![node],
    }
}

fn joined(nodes: Vec<When>, join: Join) -> Option<When> {
    nodes.into_iter().reduce(|left, right| match join {
        Join::And => When::And(Box::new(left), Box::new(right)),
        Join::Or => When::Or(Box::new(left), Box::new(right)),
    })
}

fn first() -> When {
    When::Is(FIRST.to_owned())
}

fn not(node: When) -> When {
    When::Not(Box::new(node))
}

/// A new group: two conditions, the second with "Not".
fn group(join: Join) -> When {
    let (left, right) = (Box::new(first()), Box::new(not(first())));
    match join {
        Join::And => When::And(left, right),
        Join::Or => When::Or(left, right),
    }
}

/// A press in the menus, on the part at the end of a path. Each step of a path is the place of a
/// part in its group; what stands under "Not" is at 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// The "Not" of a condition or a group.
    Negate,
    /// The name of a condition.
    Name(String),
    Join(Join),
    AddCondition,
    AddGroup,
    Remove,
}

/// The condition after `change` at `path`. None for one that was cleared.
#[must_use]
pub fn changed(node: When, path: &[usize], change: &Change) -> Option<When> {
    let Some((&at, rest)) = path.split_first() else {
        return here(node, change);
    };
    match node {
        When::And(..) | When::Or(..) => {
            let join = if matches!(node, When::And(..)) {
                Join::And
            } else {
                Join::Or
            };
            let mut all: Vec<When> = held(&node, join).into_iter().cloned().collect();
            if at < all.len() {
                let one = all.remove(at);
                if let Some(one) = changed(one, rest, change) {
                    all.insert(at, one);
                }
            }
            Some(joined(all, join).unwrap_or_else(first))
        }
        When::Not(inner) => Some(not(changed(*inner, rest, change)?)),
        When::Is(_) => Some(node),
    }
}

fn here(node: When, change: &Change) -> Option<When> {
    Some(match (change, node) {
        (Change::Remove, _) => return None,
        (Change::Negate, When::Not(inner)) => *inner,
        (Change::Negate, node) => not(node),
        (Change::Name(name), When::Is(_)) => When::Is(name.clone()),
        (Change::Name(name), When::Not(inner)) if matches!(*inner, When::Is(_)) => {
            not(When::Is(name.clone()))
        }
        (Change::Join(join), node @ (When::And(..) | When::Or(..))) => {
            let old = if matches!(node, When::And(..)) {
                Join::And
            } else {
                Join::Or
            };
            let all = held(&node, old).into_iter().cloned().collect();
            joined(all, *join).unwrap_or(node)
        }
        (Change::AddCondition | Change::AddGroup, node @ (When::And(..) | When::Or(..))) => {
            let join = if matches!(node, When::And(..)) {
                Join::And
            } else {
                Join::Or
            };
            let mut all: Vec<When> = held(&node, join).into_iter().cloned().collect();
            all.push(if *change == Change::AddGroup {
                group(join.other())
            } else {
                first()
            });
            joined(all, join).unwrap_or(node)
        }
        (_, node) => node,
    })
}

/// "Condition" or "Group" above the menus: it holds together with all there is.
#[must_use]
pub fn added(node: Option<When>, a_group: bool) -> When {
    let new = if a_group { group(Join::Or) } else { first() };
    match node {
        Some(node) => When::And(Box::new(node), Box::new(new)),
        None => new,
    }
}

#[cfg(test)]
mod tests {
    use super::super::page::{parse_when, words};
    use super::*;

    fn after(text: &str, path: &[usize], change: &Change) -> String {
        let node = parse_when(text).expect("read").expect("there");
        words(changed(node, path, change).as_ref())
    }

    #[test]
    fn a_condition_is_negated_renamed_and_cleared() {
        assert_eq!(after("a", &[], &Change::Negate), "!a");
        assert_eq!(after("!a", &[], &Change::Negate), "a");
        assert_eq!(after("!a", &[], &Change::Name("b".into())), "!b");
        assert_eq!(after("a", &[], &Change::Remove), "");
    }

    #[test]
    fn a_group_is_changed_in_one_part() {
        let text = "a && !b && (c || d)";
        assert_eq!(after(text, &[1], &Change::Negate), "(a && b) && (c || d)");
        assert_eq!(
            after(text, &[2, 0], &Change::Name("e".into())),
            "(a && !b) && (e || d)"
        );
        assert_eq!(after(text, &[2, 1], &Change::Remove), "(a && !b) && c");
        assert_eq!(after("a && b", &[], &Change::Join(Join::Or)), "a || b");
        assert_eq!(
            after("a || b", &[], &Change::AddCondition),
            "(a || b) || terminalFocus"
        );
        assert_eq!(
            after("a && b", &[], &Change::AddGroup),
            "(a && b) && (terminalFocus || !terminalFocus)"
        );
    }

    #[test]
    fn not_of_a_group_holds_it() {
        assert_eq!(after("!(a || b)", &[0, 1], &Change::Negate), "!(a || !b)");
        assert_eq!(after("!(a || b)", &[], &Change::Negate), "a || b");
    }

    #[test]
    fn the_buttons_above_add_to_what_there_is() {
        assert_eq!(words(Some(&added(None, false))), "terminalFocus");
        let node = parse_when("a || b").expect("read");
        assert_eq!(
            words(Some(&added(node, false))),
            "(a || b) && terminalFocus"
        );
    }
}
