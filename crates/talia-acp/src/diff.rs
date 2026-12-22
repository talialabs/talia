//! A unified diff of two texts, line for line what upstream's `diff` package
//! writes: which of several shortest edits it picks is visible in the patch.

/// Fails for more edits than `max_edits`.
fn edits<'a>(old: &[&'a str], new: &[&'a str], max_edits: usize) -> Option<Vec<(char, &'a str)>> {
    #[derive(Clone)]
    struct Path {
        old: isize,
        /// The step of the last edit, in `steps`.
        last: Option<usize>,
    }
    struct Step {
        kind: char,
        count: usize,
        before: Option<usize>,
    }
    fn step(steps: &mut Vec<Step>, from: &Path, kind: char, count: usize, moved: isize) -> Path {
        if let Some(last) = from.last
            && steps[last].kind == kind
        {
            let (count, before) = (steps[last].count + count, steps[last].before);
            steps.push(Step {
                kind,
                count,
                before,
            });
        } else {
            steps.push(Step {
                kind,
                count,
                before: from.last,
            });
        }
        Path {
            old: from.old + moved,
            last: Some(steps.len() - 1),
        }
    }
    let (old_len, new_len) = (old.len().cast_signed(), new.len().cast_signed());
    let mut steps: Vec<Step> = Vec::new();
    // Follows equal lines and returns the position reached in `new`.
    let common = |steps: &mut Vec<Step>, path: &mut Path, diagonal: isize| -> isize {
        let mut count = 0;
        let mut at = path.old - diagonal;
        while at + 1 < new_len
            && path.old + 1 < old_len
            && new[(at + 1).cast_unsigned()] == old[(path.old + 1).cast_unsigned()]
        {
            at += 1;
            path.old += 1;
            count += 1;
        }
        if count > 0 {
            *path = step(steps, path, ' ', count, 0);
        }
        at
    };
    let finish = |steps: &[Step], last: Option<usize>| {
        let mut order = Vec::new();
        let mut next = last;
        while let Some(at) = next {
            order.push(at);
            next = steps[at].before;
        }
        let (mut old_at, mut new_at) = (0, 0);
        let mut lines = Vec::new();
        for at in order.into_iter().rev() {
            let Step { kind, count, .. } = steps[at];
            for _ in 0..count {
                lines.push((
                    kind,
                    if kind == '-' {
                        old[old_at]
                    } else {
                        new[new_at]
                    },
                ));
                old_at += usize::from(kind != '+');
                new_at += usize::from(kind != '-');
            }
        }
        Some(lines)
    };
    let mut start = Path {
        old: -1,
        last: None,
    };
    let at = common(&mut steps, &mut start, 0);
    if start.old + 1 >= old_len && at + 1 >= new_len {
        return finish(&steps, start.last);
    }
    let limit = max_edits.min(old.len() + new.len()).cast_signed();
    // One slot of space at both ends.
    let zero = limit + 1;
    let slot = |diagonal: isize| (zero + diagonal).cast_unsigned();
    let mut best: Vec<Option<Path>> = vec![None; slot(limit + 1) + 1];
    best[slot(0)] = Some(start);
    let (mut lowest, mut highest) = (isize::MIN, isize::MAX);
    for length in 1..=limit {
        let mut diagonal = lowest.max(-length);
        while diagonal <= highest.min(length) {
            let remove = best[slot(diagonal - 1)].take();
            let add = best[slot(diagonal + 1)].clone();
            let can_add = add.as_ref().filter(|path| {
                let at = path.old - diagonal;
                (0..new_len).contains(&at)
            });
            let can_remove = remove.as_ref().filter(|path| path.old + 1 < old_len);
            let mut path = match (can_add, can_remove) {
                (None, None) => {
                    best[slot(diagonal)] = None;
                    diagonal += 2;
                    continue;
                }
                (Some(add), None) => step(&mut steps, add, '+', 1, 0),
                (Some(add), Some(remove)) if remove.old < add.old => {
                    step(&mut steps, add, '+', 1, 0)
                }
                (_, Some(remove)) => step(&mut steps, remove, '-', 1, 1),
            };
            let at = common(&mut steps, &mut path, diagonal);
            if path.old + 1 >= old_len && at + 1 >= new_len {
                return finish(&steps, path.last);
            }
            if path.old + 1 >= old_len {
                highest = highest.min(diagonal - 1);
            }
            if at + 1 >= new_len {
                lowest = lowest.max(diagonal + 1);
            }
            best[slot(diagonal)] = Some(path);
            diagonal += 2;
        }
    }
    None
}

fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

const CONTEXT: usize = 3;

/// The hunks that lead from `old` to `new`, or nothing when they are equal or
/// too far apart.
#[must_use]
pub fn hunks(old: &str, new: &str, max_edits: usize) -> Option<String> {
    let edits = edits(&lines(old), &lines(new), max_edits)?;
    let changed: Vec<usize> = (0..edits.len()).filter(|at| edits[*at].0 != ' ').collect();
    let mut groups: Vec<(usize, usize)> = Vec::new();
    for at in changed {
        match groups.last_mut() {
            Some((_, end)) if at - *end <= CONTEXT * 2 => *end = at + 1,
            _ => groups.push((at, at + 1)),
        }
    }
    let mut text = String::new();
    let (mut old_line, mut new_line, mut passed) = (1, 1, 0);
    for (first, last) in groups {
        let from = first.saturating_sub(CONTEXT);
        let to = (last + CONTEXT).min(edits.len());
        let count = |range: &[(char, &str)], skipped: char| {
            range.iter().filter(|(kind, _)| *kind != skipped).count()
        };
        old_line += count(&edits[passed..from], '+');
        new_line += count(&edits[passed..from], '-');
        let (old_count, new_count) = (count(&edits[from..to], '+'), count(&edits[from..to], '-'));
        // A side without lines names the line before it.
        let old_shown = if old_count == 0 {
            old_line - 1
        } else {
            old_line
        };
        let new_shown = if new_count == 0 {
            new_line - 1
        } else {
            new_line
        };
        text.push_str(&format!(
            "@@ -{old_shown},{old_count} +{new_shown},{new_count} @@\n"
        ));
        for (kind, line) in &edits[from..to] {
            text.push(*kind);
            text.push_str(line);
            if !line.ends_with('\n') {
                text.push_str("\n\\ No newline at end of file\n");
            }
        }
        old_line += old_count;
        new_line += new_count;
        passed = to;
    }
    (!text.is_empty()).then_some(text)
}
