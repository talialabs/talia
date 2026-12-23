//! Opening the unchanged lines of a pull request's diff: the file's two texts are read, and taken
//! only where they are those that the patch was made from (`lib/diffFileContents.ts`).

use crate::review::{Change, Hunk};

pub const CONTENTS: &str = "pullRequests.diffFileContents";

/// As git ignores it.
fn same(patch: &str, file: &str) -> bool {
    let letters = |line: &str| {
        { line.chars() }
            .filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n'))
            .collect::<String>()
    };
    letters(patch) == letters(file)
}

/// Where a hunk's side ends, counted in lines of the file.
fn end(start: u32, count: u32) -> usize {
    (start as usize + count as usize).saturating_sub(usize::from(count > 0))
}

fn matches(hunk: &Hunk, not: Change, lines: &[&str], start: u32, count: u32) -> bool {
    let Some(first) = end(start, count).checked_sub(count as usize) else {
        return false;
    };
    let mut shown = hunk.lines.iter().filter(|line| line.0 != not);
    (0..count as usize).all(|offset| {
        let patch = shown.next();
        let file = lines.get(first + offset);
        patch.zip(file).is_some_and(|(p, f)| same(&p.1, f))
    })
}

/// Whether the hunks stand in these texts where they say, and the files end alike after the last.
#[must_use]
pub fn reproduces(hunks: &[Hunk], old: &str, new: &str) -> bool {
    let Some(last) = hunks.last() else {
        return true;
    };
    let old: Vec<&str> = old.split_inclusive('\n').collect();
    let new: Vec<&str> = new.split_inclusive('\n').collect();
    let after = |lines: &[&str], start, count| {
        i64::try_from(lines.len()).unwrap_or(i64::MAX)
            - i64::try_from(end(start, count)).unwrap_or(i64::MAX)
    };
    hunks.iter().all(|hunk| {
        matches(hunk, Change::Added, &old, hunk.old_start, hunk.old_count)
            && matches(hunk, Change::Removed, &new, hunk.new_start, hunk.new_count)
    }) && after(&old, last.old_start, last.old_count) == after(&new, last.new_start, last.new_count)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn texts_are_taken_where_the_web_app_takes_them() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../tests/upstream/expected/pull_context.json"
        ))
        .expect("the expectations");
        let number = |value: &Value| u32::try_from(value.as_u64().unwrap_or(0)).expect("small");
        for case in &cases {
            let hunks: Vec<Hunk> = { case[0].as_array().expect("hunks").iter() }
                .map(|hunk| Hunk {
                    old_start: number(&hunk[0]),
                    old_count: number(&hunk[1]),
                    new_start: number(&hunk[2]),
                    new_count: number(&hunk[3]),
                    lines: { hunk[4].as_array().expect("lines").iter() }
                        .map(|line| {
                            let change = match line[0].as_str() {
                                Some("+") => Change::Added,
                                Some("-") => Change::Removed,
                                _ => Change::Context,
                            };
                            (change, line[1].as_str().unwrap_or_default().to_owned())
                        })
                        .collect(),
                })
                .collect();
            let old = case[1].as_str().expect("old");
            let new = case[2].as_str().expect("new");
            assert_eq!(
                reproduces(&hunks, old, new),
                case[3].as_bool().expect("taken"),
                "{case}"
            );
        }
        assert!(cases.len() > 500);
    }
}
