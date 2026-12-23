//! What tells two texts of a file apart, line by line: the one on the disk and the person's own,
//! shown before one of them is chosen. The web app has no such question.

/// The most pairs of lines that are compared one with one. More than that, and all that stands
/// between the common start and the common end counts as changed.
const COMPARED: usize = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Both,
    /// Only the file on the disk has it.
    Theirs,
    /// Only the person's text has it.
    Mine,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Row {
    Line(Side, String),
    /// Lines that both have, left out.
    Gap(usize),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Difference {
    pub rows: Vec<Row>,
    /// Changed lines that `rows` has no room for.
    pub more: usize,
}

impl Difference {
    /// The difference of two texts, with `around` lines of both about each change and at most
    /// `room` rows.
    #[must_use]
    pub fn between(theirs: &str, mine: &str, around: usize, room: usize) -> Self {
        if theirs == mine {
            return Self::default();
        }
        let theirs: Vec<&str> = theirs.split('\n').collect();
        let mine: Vec<&str> = mine.split('\n').collect();
        fold(&compare(&theirs, &mine), around, room)
    }
}

fn compare<'a>(theirs: &[&'a str], mine: &[&'a str]) -> Vec<(Side, &'a str)> {
    let start = { theirs.iter().zip(mine) }
        .take_while(|(one, other)| one == other)
        .count();
    let end = { theirs[start..].iter().rev().zip(mine[start..].iter().rev()) }
        .take_while(|(one, other)| one == other)
        .count();
    let old = &theirs[start..theirs.len() - end];
    let new = &mine[start..mine.len() - end];
    let mut lines: Vec<(Side, &str)> = theirs[..start].iter().map(|l| (Side::Both, *l)).collect();
    if old.len().saturating_mul(new.len()) <= COMPARED {
        common(old, new, &mut lines);
    } else {
        lines.extend(old.iter().map(|line| (Side::Theirs, *line)));
        lines.extend(new.iter().map(|line| (Side::Mine, *line)));
    }
    let tail = &theirs[theirs.len() - end..];
    lines.extend(tail.iter().map(|line| (Side::Both, *line)));
    lines
}

/// The lines of the two, in order, with a longest run of common ones taken once.
fn common<'a>(old: &[&'a str], new: &[&'a str], into: &mut Vec<(Side, &'a str)>) {
    let width = new.len() + 1;
    // How many lines are common to what is left from each pair of places.
    let mut longest = vec![0u32; (old.len() + 1) * width];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            longest[i * width + j] = if old[i] == new[j] {
                longest[(i + 1) * width + j + 1] + 1
            } else {
                longest[(i + 1) * width + j].max(longest[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            into.push((Side::Both, old[i]));
            (i, j) = (i + 1, j + 1);
        } else if longest[(i + 1) * width + j] >= longest[i * width + j + 1] {
            into.push((Side::Theirs, old[i]));
            i += 1;
        } else {
            into.push((Side::Mine, new[j]));
            j += 1;
        }
    }
    into.extend(old[i..].iter().map(|line| (Side::Theirs, *line)));
    into.extend(new[j..].iter().map(|line| (Side::Mine, *line)));
}

/// Leaves out what is far from any change.
fn fold(lines: &[(Side, &str)], around: usize, room: usize) -> Difference {
    let mut near = vec![false; lines.len()];
    for (at, (side, _)) in lines.iter().enumerate() {
        if *side != Side::Both {
            let end = (at + around + 1).min(lines.len());
            near[at.saturating_sub(around)..end].fill(true);
        }
    }
    let mut found = Difference::default();
    let mut left_out = 0;
    for (near, (side, line)) in near.into_iter().zip(lines) {
        if !near {
            left_out += 1;
            continue;
        }
        if found.rows.len() >= room {
            found.more += usize::from(*side != Side::Both);
            continue;
        }
        if left_out > 0 {
            found.rows.push(Row::Gap(std::mem::take(&mut left_out)));
        }
        found.rows.push(Row::Line(*side, (*line).to_owned()));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(theirs: &str, mine: &str, room: usize) -> Vec<String> {
        let difference = Difference::between(theirs, mine, 1, room);
        let mut rows: Vec<String> = { difference.rows.iter() }
            .map(|row| match row {
                Row::Line(Side::Both, line) => format!(" {line}"),
                Row::Line(Side::Theirs, line) => format!("-{line}"),
                Row::Line(Side::Mine, line) => format!("+{line}"),
                Row::Gap(count) => format!("~{count}"),
            })
            .collect();
        if difference.more > 0 {
            rows.push(format!("and {}", difference.more));
        }
        rows
    }

    #[test]
    fn both_texts_are_shown_where_they_differ() {
        let theirs = "a\nb\nc\nd\ne\nf\ng";
        let mine = "a\nb\nC\nd\ne\nf\ng\nh";
        let rows = ["~1", " b", "-c", "+C", " d", "~2", " g", "+h"];
        assert_eq!(shown(theirs, mine, 100), rows);
        assert!(shown("same\n", "same\n", 100).is_empty());
        // A break at the end is a difference.
        assert_eq!(shown("a\n", "a", 100), [" a", "-"]);
    }

    #[test]
    fn what_there_is_no_room_for_is_counted() {
        assert_eq!(shown("a\nb\nc", "x\ny\nz", 2), ["-a", "-b", "and 4"]);
    }

    #[test]
    fn two_large_texts_are_still_told_apart() {
        let old: String = (0..2000).map(|line| format!("{line}\n")).collect();
        let new: String = (0..2000).map(|line| format!("x{line}\n")).collect();
        let difference = Difference::between(&old, &new, 2, 50);
        assert_eq!(difference.rows.len(), 50);
        assert_eq!(difference.more, 4000 - 50);
    }
}
