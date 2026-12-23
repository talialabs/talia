//! The patch of an Azure DevOps pull request, which Azure hands no one: both
//! sides of each file are read and compared here (`azureDevOpsDiff.ts`, with
//! the line comparison of jsdiff 8), and the zip that Azure answers a batch of
//! blobs with (`azureDevOpsBlobZip.ts`).

use std::collections::HashMap;
use std::io::Read as _;
use std::rc::Rc;

use flate2::read::DeflateDecoder;

use crate::azure_json::{Change, Item};
use crate::diff::quoted;

/// Azure returns whole files; a larger one is not compared.
const MAX_FILE_BYTES: usize = 512 * 1024;
const CONTEXT: usize = 3;
/// The edit distance bounds quadratic work whatever the machine's speed.
pub(crate) const MAX_FILE_EDITS: usize = 2_000;
pub(crate) const MAX_SLICE_EDITS: usize = 6_000;
pub(crate) const MAX_SLICE_BYTES: usize = 256 * 1024;
/// Header-only entries would pass the byte and edit budgets.
pub(crate) const MAX_SLICE_FILES: usize = 300;
const NO_NEWLINE: &str = "\\ No newline at end of file";

/// Where a later slice of a diff begins: the iteration pinned, so that a push
/// does not renumber the files.
pub(crate) struct DiffCursor {
    pub iteration: i64,
    pub file: usize,
}

pub(crate) fn parse_cursor(raw: &str) -> Option<DiffCursor> {
    let (iteration, file) = raw.split_once(':')?;
    let digits = |text: &str| {
        let fits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        let number = fits.then(|| text.parse::<u64>().ok())??;
        (number < 1 << 53).then_some(number)
    };
    let iteration = i64::try_from(digits(iteration)?).ok()?;
    let file = usize::try_from(digits(file)?).ok()?;
    (iteration > 0).then_some(DiffCursor { iteration, file })
}

/// One file's part of the patch.
pub(crate) struct FilePatch {
    pub section: String,
    pub truncated: bool,
    /// The comparison was given up, so the slice ends here.
    pub abandoned: bool,
    pub edits: usize,
}

fn header(change: &Change) -> String {
    let old = quoted(&format!("a/{}", change.old_path));
    let new = quoted(&format!("b/{}", change.path));
    let mut lines = vec![format!("diff --git {old} {new}")];
    if change.kind == "new" {
        lines.push("new file mode 100644".to_owned());
    }
    if change.kind == "deleted" {
        lines.push("deleted file mode 100644".to_owned());
    }
    if change.kind == "rename-pure" || change.kind == "rename-changed" {
        // The page's renderer needs this header to keep the rename.
        let alike = if change.kind == "rename-pure" { 100 } else { 0 };
        lines.push(format!("similarity index {alike}%"));
        lines.push(format!("rename from {}", quoted(&change.old_path)));
        lines.push(format!("rename to {}", quoted(&change.path)));
    }
    let old = if change.kind == "new" {
        "/dev/null"
    } else {
        &old
    };
    let new = if change.kind == "deleted" {
        "/dev/null"
    } else {
        &new
    };
    lines.push(format!("--- {old}"));
    lines.push(format!("+++ {new}"));
    lines.join("\n")
}

fn content_lines(contents: &str) -> Vec<&str> {
    if contents.is_empty() {
        return Vec::new();
    }
    contents
        .strip_suffix('\n')
        .unwrap_or(contents)
        .split('\n')
        .collect()
}

/// Git anchors an empty range at the line before it, which may be zero.
fn range(start: usize, lines: usize) -> String {
    match lines {
        0 => format!("{},0", start as i64 - 1),
        1 => start.to_string(),
        _ => format!("{start},{lines}"),
    }
}

fn replacement(header: &str, old: &str, new: &str) -> String {
    let (old_lines, new_lines) = (content_lines(old), content_lines(new));
    let mut lines = vec![
        header.to_owned(),
        format!(
            "@@ -{} +{} @@",
            range(1, old_lines.len()),
            range(1, new_lines.len())
        ),
    ];
    let mut side = |sign: char, contents: &str, of: &[&str]| {
        lines.extend(of.iter().map(|line| format!("{sign}{line}")));
        if !of.is_empty() && !contents.ends_with('\n') {
            lines.push(NO_NEWLINE.to_owned());
        }
    };
    side('-', old, &old_lines);
    side('+', new, &new_lines);
    lines.push(String::new());
    lines.join("\n")
}

/// The patch of a file that could not be read.
pub(crate) fn unreadable(change: &Change) -> FilePatch {
    FilePatch {
        section: format!("{}\n", header(change)),
        truncated: true,
        abandoned: false,
        edits: 0,
    }
}

pub(crate) fn file_patch(change: &Change, old: &Item, new: &Item) -> FilePatch {
    let header = header(change);
    let header_only = |edits| FilePatch {
        section: format!("{header}\n"),
        truncated: true,
        abandoned: false,
        edits,
    };
    let (binary, old, new) = (old.binary || new.binary, &old.contents, &new.contents);
    if binary || old.contains('\0') || new.contains('\0') {
        let old = quoted(&format!("a/{}", change.old_path));
        let new = quoted(&format!("b/{}", change.path));
        return FilePatch {
            section: format!("{header}\nBinary files {old} and {new} differ\n"),
            truncated: true,
            abandoned: false,
            edits: 0,
        };
    }
    if old.len() > MAX_FILE_BYTES || new.len() > MAX_FILE_BYTES {
        return header_only(0);
    }
    let whole = |section: String, edits| FilePatch {
        section,
        truncated: false,
        abandoned: false,
        edits,
    };
    let created = old.is_empty() && !new.is_empty();
    if created || (new.is_empty() && !old.is_empty()) {
        let contents = if created { new } else { old };
        let lines = content_lines(contents).len();
        // Each line's marker counts against the budget.
        if contents.len() + lines > MAX_FILE_BYTES {
            return header_only(lines);
        }
        let section = replacement(&header, old, new);
        if section.len() > MAX_FILE_BYTES {
            return header_only(lines);
        }
        return whole(section, lines);
    }

    // A whole replacement could bury the small change that hit the limit.
    let Some(hunks) = hunks(old, new, MAX_FILE_EDITS) else {
        return FilePatch {
            abandoned: true,
            ..header_only(MAX_FILE_EDITS)
        };
    };
    let mut edits = 0;
    let mut section = format!("{header}\n");
    for hunk in &hunks {
        let changed = |line: &&String| line.starts_with('+') || line.starts_with('-');
        edits += hunk.lines.iter().filter(changed).count();
        section.push_str(&format!(
            "@@ -{} +{} @@\n",
            range(hunk.old_start, hunk.old_lines),
            range(hunk.new_start, hunk.new_lines)
        ));
        for line in &hunk.lines {
            section.push_str(line);
            section.push('\n');
        }
    }
    // Long lines can pass the byte budget within the edit budget.
    if section.len() > MAX_FILE_BYTES {
        return header_only(edits);
    }
    whole(section, edits)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Same,
    Added,
    Removed,
}

/// A run of lines of one kind, after the runs before it.
struct Run {
    kind: Kind,
    count: usize,
    previous: Option<Rc<Run>>,
}

#[derive(Clone)]
struct Path {
    old_pos: isize,
    last: Option<Rc<Run>>,
}

impl Path {
    fn then(&self, kind: Kind, old_step: isize) -> Self {
        let run = match &self.last {
            Some(last) if last.kind == kind => Run {
                kind,
                count: last.count + 1,
                previous: last.previous.clone(),
            },
            last => Run {
                kind,
                count: 1,
                previous: last.clone(),
            },
        };
        Self {
            old_pos: self.old_pos + old_step,
            last: Some(Rc::new(run)),
        }
    }

    /// Follows the lines the two sides share, and says where the new side is.
    fn follow(&mut self, old: &[&str], new: &[&str], diagonal: isize) -> isize {
        let mut old_pos = self.old_pos;
        let mut new_pos = old_pos - diagonal;
        let mut common = 0;
        while let (Some(before), Some(after)) = (line(old, old_pos + 1), line(new, new_pos + 1))
            && before == after
        {
            new_pos += 1;
            old_pos += 1;
            common += 1;
        }
        if common > 0 {
            self.last = Some(Rc::new(Run {
                kind: Kind::Same,
                count: common,
                previous: self.last.take(),
            }));
        }
        self.old_pos = old_pos;
        new_pos
    }
}

fn line<'a>(lines: &[&'a str], at: isize) -> Option<&'a str> {
    lines.get(usize::try_from(at).ok()?).copied()
}

/// jsdiff's Myers, which decides ties its own way: the runs in order, or
/// `None` past `limit` edits.
fn compare(old: &[&str], new: &[&str], limit: usize) -> Option<Vec<(Kind, usize)>> {
    let (olds, news) = (old.len() as isize, new.len() as isize);
    let limit = (limit as isize).min(olds + news);
    let mut best: HashMap<isize, Path> = HashMap::new();
    let mut first = Path {
        old_pos: -1,
        last: None,
    };
    let done = |path: &Path, new_pos: isize| path.old_pos + 1 >= olds && new_pos + 1 >= news;
    let new_pos = first.follow(old, new, 0);
    if done(&first, new_pos) {
        return Some(runs(first));
    }
    best.insert(0, first);
    let (mut min, mut max) = (isize::MIN, isize::MAX);
    for edit in 1..=limit {
        let mut diagonal = min.max(-edit);
        while diagonal <= max.min(edit) {
            let remove = best.remove(&(diagonal - 1));
            let add = best.get(&(diagonal + 1));
            let can_add = add.is_some_and(|add| {
                let at = add.old_pos - diagonal;
                0 <= at && at < news
            });
            let can_remove = remove.as_ref().is_some_and(|r| r.old_pos + 1 < olds);
            if !can_add && !can_remove {
                best.remove(&diagonal);
                diagonal += 2;
                continue;
            }
            let added = |add: &&Path| {
                !can_remove || can_add && remove.as_ref().is_some_and(|r| r.old_pos < add.old_pos)
            };
            let mut base = match add.filter(added) {
                Some(add) => add.then(Kind::Added, 0),
                None => match &remove {
                    Some(remove) => remove.then(Kind::Removed, 1),
                    None => {
                        diagonal += 2;
                        continue;
                    }
                },
            };
            let new_pos = base.follow(old, new, diagonal);
            if done(&base, new_pos) {
                return Some(runs(base));
            }
            if base.old_pos + 1 >= olds {
                max = max.min(diagonal - 1);
            }
            if new_pos + 1 >= news {
                min = min.max(diagonal + 1);
            }
            best.insert(diagonal, base);
            diagonal += 2;
        }
    }
    None
}

fn runs(path: Path) -> Vec<(Kind, usize)> {
    let mut found = Vec::new();
    let mut next = path.last.as_deref();
    while let Some(run) = next {
        found.push((run.kind, run.count));
        next = run.previous.as_deref();
    }
    found.reverse();
    found
}

struct Hunk {
    old_start: usize,
    old_lines: usize,
    new_start: usize,
    new_lines: usize,
    lines: Vec<String>,
}

/// jsdiff's `structuredPatch` of the lines of two files.
fn hunks(old: &str, new: &str, limit: usize) -> Option<Vec<Hunk>> {
    // Each line keeps its ending, so that one with none differs.
    let old_lines: Vec<&str> = old.split_inclusive('\n').collect();
    let new_lines: Vec<&str> = new.split_inclusive('\n').collect();
    let runs = compare(&old_lines, &new_lines, limit)?;
    let mut blocks: Vec<(Kind, &[&str])> = Vec::with_capacity(runs.len() + 1);
    let (mut at_old, mut at_new) = (0, 0);
    for (kind, count) in runs {
        let lines = match kind {
            Kind::Removed => &old_lines[at_old..at_old + count],
            _ => &new_lines[at_new..at_new + count],
        };
        if kind != Kind::Added {
            at_old += count;
        }
        if kind != Kind::Removed {
            at_new += count;
        }
        blocks.push((kind, lines));
    }
    blocks.push((Kind::Same, &[]));

    let mut hunks = Vec::new();
    let context =
        |lines: &[&str]| -> Vec<String> { lines.iter().map(|line| format!(" {line}")).collect() };
    let (mut old_start, mut new_start) = (0, 0);
    let (mut old_line, mut new_line) = (1, 1);
    let mut open: Vec<String> = Vec::new();
    for (i, &(kind, lines)) in blocks.iter().enumerate() {
        if kind != Kind::Same {
            if old_start == 0 {
                (old_start, new_start) = (old_line, new_line);
                if let Some(&(_, before)) = i.checked_sub(1).and_then(|i| blocks.get(i)) {
                    open = context(&before[before.len().saturating_sub(CONTEXT)..]);
                    old_start -= open.len();
                    new_start -= open.len();
                }
            }
            let sign = if kind == Kind::Added { '+' } else { '-' };
            open.extend(lines.iter().map(|line| format!("{sign}{line}")));
        } else if old_start != 0 {
            if lines.len() <= CONTEXT * 2 && i + 2 < blocks.len() {
                open.extend(context(lines));
            } else {
                let kept = lines.len().min(CONTEXT);
                open.extend(context(&lines[..kept]));
                hunks.push(Hunk {
                    old_start,
                    old_lines: old_line - old_start + kept,
                    new_start,
                    new_lines: new_line - new_start + kept,
                    lines: std::mem::take(&mut open),
                });
                (old_start, new_start) = (0, 0);
            }
        }
        if kind != Kind::Added {
            old_line += lines.len();
        }
        if kind != Kind::Removed {
            new_line += lines.len();
        }
    }
    for hunk in &mut hunks {
        let mut lines = Vec::with_capacity(hunk.lines.len());
        for mut line in std::mem::take(&mut hunk.lines) {
            if line.ends_with('\n') {
                line.pop();
                lines.push(line);
            } else {
                lines.push(line);
                lines.push(NO_NEWLINE.to_owned());
            }
        }
        hunk.lines = lines;
    }
    Some(hunks)
}

const END_OF_CENTRAL_DIRECTORY: u32 = 0x0605_4b50;
const CENTRAL_ENTRY: u32 = 0x0201_4b50;
const LOCAL_HEADER: u32 = 0x0403_4b50;
const ZIP64: u32 = 0xffff_ffff;

fn short(zip: &[u8], at: usize) -> Option<usize> {
    let bytes = zip.get(at..at + 2)?.try_into().ok()?;
    Some(usize::from(u16::from_le_bytes(bytes)))
}

fn long(zip: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(zip.get(at..at + 4)?.try_into().ok()?))
}

fn size(zip: &[u8], at: usize) -> Option<usize> {
    usize::try_from(long(zip, at)?).ok()
}

/// The entries of the zip, by lowercase name. Azure streams them, so the sizes
/// come from the central directory. `None` for an archive this cannot read; an
/// entry over `max_entry` bytes, past `max_total` in all, or in another method
/// is left out.
pub(crate) fn blob_zip(
    zip: &[u8],
    max_entry: usize,
    max_total: usize,
) -> Option<HashMap<String, Vec<u8>>> {
    // The end record is 22 bytes and a comment of at most 65,535.
    let last = zip.len().checked_sub(22)?;
    let first = last.saturating_sub(0xffff);
    let end = (first..=last)
        .rev()
        .find(|&at| long(zip, at) == Some(END_OF_CENTRAL_DIRECTORY))?;
    let count = short(zip, end + 10)?;
    let mut at = size(zip, end + 16)?;
    if count == 0xffff || long(zip, end + 16)? == ZIP64 {
        return None;
    }
    let mut entries = HashMap::new();
    let mut total = 0;
    for _ in 0..count {
        if at + 46 > zip.len() || long(zip, at)? != CENTRAL_ENTRY {
            return None;
        }
        let method = short(zip, at + 10)?;
        let (packed, length) = (size(zip, at + 20)?, size(zip, at + 24)?);
        let name_length = short(zip, at + 28)?;
        let local = size(zip, at + 42)?;
        let zip64 = [at + 20, at + 24, at + 42]
            .iter()
            .any(|&at| long(zip, at) == Some(ZIP64));
        let named = zip.get(at + 46..zip.len().min(at + 46 + name_length))?;
        let name = String::from_utf8_lossy(named).to_lowercase();
        at += 46 + name_length + short(zip, at + 30)? + short(zip, at + 32)?;
        if zip64 || local + 30 > zip.len() || long(zip, local)? != LOCAL_HEADER {
            return None;
        }
        let start = local + 30 + short(zip, local + 26)? + short(zip, local + 28)?;
        let data = zip.get(start..start + packed)?;
        if length > max_entry || total + length > max_total {
            continue;
        }
        let bytes = match method {
            0 => data.to_vec(),
            8 => {
                let mut inflated = Vec::new();
                let limit = max_entry as u64 + 1;
                let mut inflate = DeflateDecoder::new(data).take(limit);
                inflate.read_to_end(&mut inflated).ok()?;
                inflated
            }
            _ => continue,
        };
        if bytes.len() != length {
            return None;
        }
        total += length;
        entries.insert(name, bytes);
    }
    Some(entries)
}

/// A blob's text as Azure's item read would give it; `None` where Azure
/// decodes the bytes itself (UTF-16, or another charset than UTF-8).
pub(crate) fn blob_item(bytes: &[u8]) -> Option<Item> {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        return None;
    }
    // Azure flags a binary on the same evidence.
    if bytes.contains(&0) {
        return Some(Item {
            contents: String::new(),
            binary: true,
        });
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    Some(Item {
        contents: text.to_owned(),
        binary: false,
    })
}
