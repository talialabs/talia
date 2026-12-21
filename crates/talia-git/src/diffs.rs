//! What upstream reads out of `git diff` output (`checkpointing/Diffs.ts` and
//! `vcs/binaryFormatDiff.ts`).

use std::collections::HashSet;

use icu_collator::CollatorBorrowed;
use icu_collator::options::CollatorOptions;

/// Ends a patch cut off at its output limit.
const TRUNCATED_MARKER: &str = crate::vcs::OUTPUT_TRUNCATED_MARKER;

/// Git counts a file as binary only when its first 8 KB hold a NUL byte, so a
/// PDF with a text-looking header would get a line count. `.svg` is XML and
/// `.db` is shared with plain-text formats.
const BINARY_EXTENSIONS: &[&str] = &[
    // office documents and archives
    "docx",
    "xlsx",
    "pptx",
    "odt",
    "ods",
    "odp",
    "epub",
    "zip",
    "jar",
    "tar",
    "gz",
    "tgz",
    "dmg",
    "sqlite",
    "sqlite3",
    "pdf", // fonts
    "ttf",
    "otf",
    "woff",
    "woff2", // images
    "apng",
    "avif",
    "bmp",
    "gif",
    "ico",
    "heic",
    "heif",
    "jfif",
    "jpeg",
    "jpg",
    "png",
    "tif",
    "tiff",
    "webp", // video
    "avi",
    "m2t",
    "m2ts",
    "m4v",
    "mkv",
    "mov",
    "mp4",
    "ogv",
    "webm", // audio
    "mp3",
    "wav",
    "ogg",
    "oga",
    "flac",
    "aac",
    "m4a",
    "opus",
    "aiff",
    "webm-audio",
    "weba",
];

pub fn is_binary_format(path: &str) -> bool {
    let name = path.to_lowercase();
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| BINARY_EXTENSIONS.contains(&extension))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffFile {
    pub path: String,
    pub previous_path: Option<String>,
    pub additions: u64,
    pub deletions: u64,
}

fn count(field: &str) -> Option<&str> {
    (field == "-" || (!field.is_empty() && field.bytes().all(|b| b.is_ascii_digit())))
        .then_some(field)
}

/// Reads `diff --numstat -z`, sorted by path as `localeCompare` sorts.
pub fn parse_numstat(numstat: &str) -> Vec<DiffFile> {
    let records: Vec<&str> = numstat.split('\0').collect();
    let mut files = Vec::new();
    let mut index = 0;
    while index < records.len() {
        let mut fields = records[index].splitn(3, '\t');
        let parsed = (
            fields.next().and_then(count),
            fields.next().and_then(count),
            fields.next(),
        );
        index += 1;
        let (Some(added), Some(deleted), Some(rest)) = parsed else {
            continue;
        };
        let mut path = rest.to_owned();
        let mut previous_path = None;
        if path.is_empty() {
            previous_path = records.get(index).map(|p| (*p).to_owned());
            path = records.get(index + 1).map_or("", |p| p).to_owned();
            index += 2;
        }
        if path.is_empty() {
            continue;
        }
        let binary = added == "-" || is_binary_format(&path);
        let number = |text: &str| if binary { 0 } else { text.parse().unwrap_or(0) };
        files.push(DiffFile {
            additions: number(added),
            deletions: number(deleted),
            path,
            previous_path,
        });
    }
    match CollatorBorrowed::try_new(Default::default(), CollatorOptions::default()) {
        Ok(collator) => files.sort_by(|a, b| collator.compare(&a.path, &b.path)),
        Err(_) => files.sort_by(|a, b| a.path.cmp(&b.path)),
    }
    files
}

/// Whether git brought the file in (a pull, a switch) rather than the turn
/// writing it. `None` rules nothing out.
pub fn is_git_import(file: &DiffFile, authored: Option<&HashSet<String>>) -> bool {
    authored.is_some_and(|authored| {
        !authored.contains(&file.path)
            && file
                .previous_path
                .as_ref()
                .is_none_or(|path| !authored.contains(path))
    })
}

/// `^(?:index .*|(?:new|deleted) file mode) (?:120000|160000)$`
fn is_link_header(line: &str) -> bool {
    let Some((head, mode)) = line.rsplit_once(' ') else {
        return false;
    };
    matches!(mode, "120000" | "160000")
        && (head.starts_with("index ") || head == "new file mode" || head == "deleted file mode")
}

/// Replaces the text hunks of binary formats by the line git prints for a file
/// it detects as binary, so a client's line count ignores them.
pub fn collapse_binary_format_patches(output: &str) -> String {
    // A marker from the output limit stays last.
    let truncated = output.ends_with(TRUNCATED_MARKER);
    let patch = if truncated {
        &output[..output.len() - TRUNCATED_MARKER.len()]
    } else {
        output
    };
    let lines: Vec<&str> = patch.split('\n').collect();
    let mut kept: Option<Vec<String>> = None;
    let mut in_header = false;
    let mut skipping = false;
    for (index, line) in lines.iter().enumerate() {
        if line.starts_with("diff --git ") {
            in_header = true;
            skipping = false;
        } else if skipping {
            continue;
        } else if (in_header && is_link_header(line)) || line.starts_with("@@") {
            in_header = false;
        } else if in_header
            && line.starts_with("--- ")
            && lines.get(index + 1).is_some_and(|n| n.starts_with("+++ "))
        {
            let token = |line: &str| line.get(4..).unwrap_or_default().to_owned();
            let trim = |t: String| t.strip_suffix('\t').map(str::to_owned).unwrap_or(t);
            let old = trim(token(line));
            let new = trim(token(lines[index + 1]));
            let path = if new == "/dev/null" { &old } else { &new };
            let path = path.strip_prefix('"').unwrap_or(path);
            if is_binary_format(path.strip_suffix('"').unwrap_or(path)) {
                kept.get_or_insert_with(|| {
                    lines[..index].iter().map(|l| (*l).to_owned()).collect()
                })
                .push(format!("Binary files {old} and {new} differ"));
                skipping = true;
                continue;
            }
        }
        if let Some(kept) = kept.as_mut() {
            kept.push((*line).to_owned());
        }
    }
    let Some(kept) = kept else {
        return output.to_owned();
    };
    let mut result = kept.join("\n");
    // A skipped last section also skipped the final newline.
    if skipping && patch.ends_with('\n') {
        result.push('\n');
    }
    if truncated {
        result.push_str(TRUNCATED_MARKER);
    }
    result
}
