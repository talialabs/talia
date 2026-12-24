//! Browsing a project: its tree, going to a file, searching in all files: the requests, and what
//! their answers mean. After the web app's `FileBrowserPanel.tsx`, `ProjectFilePicker.tsx` and
//! `ProjectContentSearchDialog.tsx`.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::Call;

/// How many files a search by name asks for (`PROJECT_FILE_PICKER_RESULT_LIMIT`, and the tree's).
pub const PATH_LIMIT: u32 = 200;
/// How many matching lines a search in the files asks for (`PROJECT_CONTENT_SEARCH_LIMIT`).
pub const CONTENT_LIMIT: u32 = 500;
/// The longest query the server takes, in UTF-16 units.
pub const LONGEST_QUERY: usize = 256;

/// A file or folder of the project, by its path in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub folder: bool,
    /// Git ignores it.
    pub ignored: bool,
}

/// Lists one folder; `""` is the project's.
#[must_use]
pub fn list(cwd: &str, folder: &str) -> Call {
    Call::read(
        "projects.listEntries",
        json!({"cwd": cwd, "directoryPath": folder}),
    )
}

fn entry(value: &Value) -> Option<Entry> {
    let path = value["path"].as_str().filter(|path| !path.is_empty())?;
    Some(Entry {
        path: path.to_owned(),
        folder: value["kind"] == "directory",
        ignored: value["ignored"] == true,
    })
}

fn entries(answer: &Value) -> impl Iterator<Item = Entry> {
    answer["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(entry)
}

/// The folder a path is in; `""` for the project's.
#[must_use]
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

#[must_use]
pub fn name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// What [`list`] answers about `folder`, in the tree's order.
#[must_use]
pub fn listed(answer: &Value, folder: &str) -> Vec<Entry> {
    let mut found: Vec<Entry> = entries(answer)
        .filter(|one| parent(&one.path) == folder)
        .collect();
    found.sort_by(order);
    found
}

/// As much of a query as the server takes.
pub(crate) fn cut(query: &str) -> String {
    let mut units = 0;
    query
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= LONGEST_QUERY
        })
        .collect()
}

/// Searches names and paths; files only for "go to file".
#[must_use]
pub fn search(cwd: &str, query: &str, files_only: bool) -> Call {
    let query = cut(query.trim());
    let mut payload = json!({"cwd": cwd, "query": query, "limit": PATH_LIMIT});
    if files_only {
        payload["kind"] = json!("file");
    }
    Call::read("projects.searchEntries", payload)
}

/// What [`search`] answers, best first, and whether there were more.
#[must_use]
pub fn found(answer: &Value) -> (Vec<Entry>, bool) {
    (entries(answer).collect(), answer["truncated"] == true)
}

// The order of the tree (`@pierre/trees`' `sort.ts`): folders first, then by name in lower case,
// runs of digits as numbers.

#[derive(PartialEq, Eq)]
enum Token<'a> {
    Words(&'a str),
    Number(&'a str),
}

fn tokens(value: &str) -> Vec<Token<'_>> {
    let mut found = Vec::new();
    let mut rest = value;
    while !rest.is_empty() {
        let digit = rest.as_bytes()[0].is_ascii_digit();
        let end = rest
            .bytes()
            .position(|byte| byte.is_ascii_digit() != digit)
            .unwrap_or(rest.len());
        let (run, after) = rest.split_at(end);
        found.push(if digit {
            Token::Number(run.trim_start_matches('0'))
        } else {
            Token::Words(run)
        });
        rest = after;
    }
    found
}

fn text_of<'a>(token: &Token<'a>) -> &'a str {
    match token {
        Token::Words(words) => words,
        Token::Number("") => "0",
        Token::Number(number) => number,
    }
}

/// JavaScript compares texts by their UTF-16 units.
fn units(left: &str, right: &str) -> Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

fn by_name(left: &str, right: &str) -> Ordering {
    let (low_left, low_right) = (left.to_lowercase(), right.to_lowercase());
    let (a, b) = (tokens(&low_left), tokens(&low_right));
    for (one, other) in a.iter().zip(&b) {
        let ordering = match (one, other) {
            (Token::Number(x), Token::Number(y)) => x.len().cmp(&y.len()).then_with(|| x.cmp(y)),
            _ => units(text_of(one), text_of(other)),
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    (a.len().cmp(&b.len()))
        .then_with(|| units(&low_left, &low_right))
        .then_with(|| units(left, right))
}

fn order(left: &Entry, right: &Entry) -> Ordering {
    (right.folder.cmp(&left.folder)).then_with(|| by_name(name(&left.path), name(&right.path)))
}

/// A row of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// Of the folder or file; of the last folder for a chain of folders in one row.
    pub path: String,
    /// What the row says: `src`, or `src/app` for a folder that holds only a folder.
    pub name: String,
    pub depth: usize,
    pub folder: bool,
    pub open: bool,
    pub ignored: bool,
}

/// The rows of the tree: what `folders` lists of the open folders, a folder that holds nothing but
/// one folder in one row with it (`flattenEmptyDirectories`).
#[must_use]
pub fn lines(folders: &HashMap<String, Vec<Entry>>, open: &BTreeSet<String>) -> Vec<Line> {
    let mut rows = Vec::new();
    walk(folders, &|path| open.contains(path), "", 0, &mut rows);
    rows
}

fn walk(
    folders: &HashMap<String, Vec<Entry>>,
    open: &dyn Fn(&str) -> bool,
    folder: &str,
    depth: usize,
    rows: &mut Vec<Line>,
) {
    for entry in folders.get(folder).into_iter().flatten() {
        let mut path = entry.path.clone();
        let mut label = name(&path).to_owned();
        let mut ignored = entry.ignored;
        if entry.folder {
            // A link to its own parent would go on without end.
            for _ in 0..MOST_IN_A_ROW {
                let Some([only]) = folders.get(&path).map(Vec::as_slice) else {
                    break;
                };
                if !only.folder {
                    break;
                }
                label.push('/');
                label.push_str(name(&only.path));
                path.clone_from(&only.path);
                ignored |= only.ignored;
            }
        }
        let is_open = entry.folder && open(&path);
        rows.push(Line {
            path: path.clone(),
            name: label,
            depth,
            folder: entry.folder,
            open: is_open,
            ignored,
        });
        if is_open {
            walk(folders, open, &path, depth + 1, rows);
        }
    }
}

/// How many folders may stand in one row, or be opened with the one that was.
pub const MOST_IN_A_ROW: u8 = 16;

fn matched(entry: &Entry, query: &str) -> bool {
    let mut path = entry.path.to_lowercase();
    if entry.folder {
        path.push('/');
    }
    path.contains(query)
}

/// What the filter field asks for, as the tree compares it.
#[must_use]
pub fn needle(query: &str) -> String {
    query.trim().replace('\\', "/").to_lowercase()
}

/// The rows while the filter field has words: what matches among `entries`, with the folders above
/// it, all open but those in `closed`.
#[must_use]
pub fn filtered<'a>(
    entries: impl Iterator<Item = &'a Entry>,
    query: &str,
    closed: &BTreeSet<String>,
) -> Vec<Line> {
    let query = needle(query);
    let mut known: HashMap<&str, &Entry> = HashMap::new();
    for entry in entries {
        known.entry(&entry.path).or_insert(entry);
    }
    let mut shown: HashSet<String> = HashSet::new();
    let mut folders: HashMap<String, Vec<Entry>> = HashMap::new();
    let mut add = |entry: Entry| {
        if shown.insert(entry.path.clone()) {
            folders
                .entry(parent(&entry.path).to_owned())
                .or_default()
                .push(entry);
        }
    };
    for entry in known.values().filter(|entry| matched(entry, &query)) {
        let mut at = entry.path.as_str();
        add((*entry).clone());
        // A search may name a file whose folders were never listed.
        while !parent(at).is_empty() {
            at = parent(at);
            add(known.get(at).map_or_else(
                || Entry {
                    path: at.to_owned(),
                    folder: true,
                    ignored: false,
                },
                |&entry| entry.clone(),
            ));
        }
    }
    for list in folders.values_mut() {
        list.sort_by(order);
    }
    let mut rows = Vec::new();
    walk(&folders, &|path| !closed.contains(path), "", 0, &mut rows);
    rows
}

/// The byte ranges of `name` that the letters of `query` stand at, in order, one after the other;
/// none when they are not all there.
#[must_use]
pub fn letters(name: &str, query: &str) -> Vec<Range<usize>> {
    // `PATH_QUERY_PREFIX_PATTERN`: a leading `@`, `/`, `./` or `../` is not searched.
    let mut query = query.trim();
    loop {
        let rest = query.strip_prefix(['@', '/']);
        let rest = rest.or_else(|| {
            ["./", "../"]
                .iter()
                .find_map(|dots| query.strip_prefix(dots))
        });
        match rest {
            Some(rest) => query = rest,
            None => break,
        }
    }
    let mut wanted = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .peekable();
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (at, c) in name.char_indices() {
        let Some(&next) = wanted.peek() else { break };
        if c.to_lowercase().next() == Some(next) {
            wanted.next();
            let end = at + c.len_utf8();
            match ranges.last_mut() {
                Some(last) if last.end == at => last.end = end,
                _ => ranges.push(at..end),
            }
        }
    }
    if wanted.peek().is_some() {
        ranges.clear();
    }
    ranges
}

/// The switches of the search in all files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Switches {
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}

/// Searches the contents. The query keeps its spaces.
#[must_use]
pub fn contents(cwd: &str, query: &str, switches: Switches) -> Call {
    Call::read(
        "projects.searchContents",
        json!({"cwd": cwd, "query": query, "limit": CONTENT_LIMIT,
            "caseSensitive": switches.case, "wholeWord": switches.word,
            "useRegex": switches.regex}),
    )
}

/// One line that matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub path: String,
    pub line: u32,
    pub words: String,
    /// The bytes of `words` that matched.
    pub marks: Vec<Range<usize>>,
}

/// What [`contents`] answers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Matches {
    /// Grouped by file, the files in the order of their first match.
    pub lines: Vec<Match>,
    pub truncated: bool,
    /// The regular expression could not be read and was searched as words.
    pub bad_regex: bool,
}

/// The byte at a count of UTF-16 units, which is how the server counts.
fn byte_at(words: &str, unit: u64) -> usize {
    let mut units = 0;
    for (at, c) in words.char_indices() {
        if units >= unit {
            return at;
        }
        units += c.len_utf16() as u64;
    }
    words.len()
}

fn found_line(value: &Value) -> Option<Match> {
    let words = value["lineContent"].as_str()?.to_owned();
    let mut marks: Vec<Range<usize>> = value["matchRanges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|range| {
            let start = byte_at(&words, range["start"].as_u64()?);
            let end = byte_at(&words, range["end"].as_u64()?);
            (start < end).then_some(start..end)
        })
        .collect();
    marks.sort_by_key(|range| range.start);
    marks.dedup_by(|next, last| {
        let joins = next.start <= last.end;
        if joins {
            last.end = last.end.max(next.end);
        }
        joins
    });
    Some(Match {
        path: value["path"].as_str()?.to_owned(),
        line: u32::try_from(value["lineNumber"].as_u64()?).ok()?,
        words,
        marks,
    })
}

#[must_use]
pub fn matches(answer: &Value) -> Matches {
    let all = answer["matches"].as_array().into_iter().flatten();
    let mut files: Vec<String> = Vec::new();
    let mut by_file: HashMap<String, Vec<Match>> = HashMap::new();
    for one in all.filter_map(found_line) {
        let list = by_file.entry(one.path.clone()).or_default();
        if list.is_empty() {
            files.push(one.path.clone());
        }
        list.push(one);
    }
    Matches {
        lines: files
            .iter()
            .filter_map(|path| by_file.remove(path))
            .flatten()
            .collect(),
        truncated: answer["truncated"] == true,
        bad_regex: !answer["regexFallbackError"].is_null(),
    }
}

impl Matches {
    #[must_use]
    pub fn files(&self) -> usize {
        let paths: HashSet<&str> = self.lines.iter().map(|one| one.path.as_str()).collect();
        paths.len()
    }

    /// What the foot of the dialog says.
    #[must_use]
    pub fn count(&self) -> String {
        let (results, files) = (self.lines.len(), self.files());
        let file = if files == 1 { "file" } else { "files" };
        if self.truncated {
            return format!("{results}+ results in {files} {file}");
        }
        let result = if results == 1 { "result" } else { "results" };
        format!("{results} {result} in {files} {file}")
    }
}

/// Writes a file that was not there, as a browser's download does: `name (1).ext` when `name.ext`
/// is taken. A file that could not be written whole is taken away again. The name may be the word of
/// a server: only its last part counts, so that nothing is written outside the folder.
///
/// # Errors
/// Whatever the folder or the disk says.
pub fn write_new(folder: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let name = name.rsplit(['/', '\\', '\0']).next().unwrap_or_default();
    let name = if matches!(name, "" | "." | "..") {
        "download"
    } else {
        name
    };
    let (stem, ending) = match name.rsplit_once('.') {
        Some((stem, ending)) if !stem.is_empty() => (stem, format!(".{ending}")),
        _ => (name, String::new()),
    };
    for number in 0..100 {
        let name = match number {
            0 => name.to_owned(),
            number => format!("{stem} ({number}){ending}"),
        };
        let path = folder.join(name);
        let made = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&path);
        match made {
            Ok(file) => return fill(file, &path, bytes).map(|()| path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// The file beside one that is replaced, until it is whole.
const BESIDE: &str = ".talia-new";

/// Writes a file in place of the one at `path`, if there is one: only where the person was asked
/// about that very path. The old one stays whole until the new one is. A link stays a link.
pub fn write_over(path: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let folder = target.parent().unwrap_or(Path::new("."));
    let beside = write_new(folder, BESIDE, bytes)?;
    let put = || {
        std::fs::File::open(&beside)?.sync_all()?;
        // Who may read the old one may read the new one, and nobody else.
        if let Ok(old) = std::fs::metadata(&target) {
            std::fs::set_permissions(&beside, old.permissions())?;
        }
        std::fs::rename(&beside, &target)
    };
    put().inspect_err(|_| {
        // The first error is the one to tell.
        let _ = std::fs::remove_file(&beside);
    })?;
    Ok(path.to_owned())
}

/// Writes what belongs into the file just made at `path`, and removes it if that fails.
fn fill(mut file: impl std::io::Write, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    file.write_all(bytes)
        .and_then(|()| file.flush())
        .inspect_err(|_| {
            // The first error is the one to tell.
            let _ = std::fs::remove_file(path);
        })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn folder(path: &str) -> Value {
        json!({"path": path, "kind": "directory"})
    }

    fn file(path: &str) -> Value {
        json!({"path": path, "kind": "file"})
    }

    fn folders(all: &[(&str, Vec<Value>)]) -> HashMap<String, Vec<Entry>> {
        all.iter()
            .map(|(at, list)| ((*at).to_owned(), listed(&json!({"entries": list}), at)))
            .collect()
    }

    fn names(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|line| format!("{}{}", "  ".repeat(line.depth), line.name))
            .collect()
    }

    #[test]
    fn folders_come_first_and_numbers_count_as_numbers() {
        let answer = json!({"entries": [
            file("b.txt"), file("a10.txt"), file("A2.txt"), folder("zoo"), file(".env"),
            file("zoo/deep.txt"),
        ]});
        let found: Vec<String> = listed(&answer, "")
            .into_iter()
            .map(|one| one.path)
            .collect();
        assert_eq!(found, ["zoo", ".env", "A2.txt", "a10.txt", "b.txt"]);
    }

    #[test]
    fn a_folder_with_one_folder_stands_in_one_row_with_it() {
        let folders = folders(&[
            ("", vec![folder("src"), file("README.md")]),
            ("src", vec![folder("src/app")]),
            ("src/app", vec![file("src/app/main.rs")]),
        ]);
        let closed = lines(&folders, &BTreeSet::new());
        assert_eq!(names(&closed), ["src/app", "README.md"]);
        assert!(!closed[0].open);
        let open = lines(&folders, &BTreeSet::from(["src/app".to_owned()]));
        assert_eq!(names(&open), ["src/app", "  main.rs", "README.md"]);
    }

    #[test]
    fn the_filter_shows_what_matches_and_the_folders_above_it() {
        let loaded = [
            Entry {
                path: "docs".into(),
                folder: true,
                ignored: false,
            },
            Entry {
                path: "docs/plan.md".into(),
                folder: false,
                ignored: false,
            },
            Entry {
                path: "Lamp.rs".into(),
                folder: false,
                ignored: false,
            },
        ];
        // The server's search names one deep in a folder that was never listed.
        let found = [Entry {
            path: "src/net/lamp_socket.rs".into(),
            folder: false,
            ignored: false,
        }];
        let rows = filtered(loaded.iter().chain(&found), " LAMP", &BTreeSet::new());
        assert_eq!(names(&rows), ["src/net", "  lamp_socket.rs", "Lamp.rs"]);
        let closed = BTreeSet::from(["src/net".to_owned()]);
        let rows = filtered(found.iter(), "lamp", &closed);
        assert_eq!(names(&rows), ["src/net"]);
        assert!(filtered(loaded.iter(), "nothing", &BTreeSet::new()).is_empty());
    }

    #[test]
    fn the_letters_of_a_query_are_found_in_order() {
        let found = |name: &str, query: &str| -> Vec<String> {
            letters(name, query)
                .into_iter()
                .map(|range| name[range].to_owned())
                .collect()
        };
        assert_eq!(found("FileView.rs", "fv"), ["F", "V"]);
        assert_eq!(found("file_view.rs", "./view"), ["view"]);
        assert_eq!(found("a.rs", "@a rs"), ["a", "rs"]);
        assert!(found("a.rs", "z").is_empty());
    }

    #[test]
    fn matches_are_grouped_by_file_and_marked_by_bytes() {
        let line = |path: &str, number: u32, words: &str, start: u32, end: u32| {
            json!({"path": path, "lineNumber": number, "lineContent": words,
                "matchRanges": [{"start": start, "end": end}]})
        };
        let answer = json!({"truncated": false, "matches": [
            line("b.rs", 3, "é 𝄞 lamp", 5, 9),
            line("a.rs", 1, "lamp", 0, 4),
            line("b.rs", 9, "lamp", 0, 4),
        ]});
        let found = matches(&answer);
        let places: Vec<(&str, u32)> = found
            .lines
            .iter()
            .map(|one| (one.path.as_str(), one.line))
            .collect();
        assert_eq!(places, [("b.rs", 3), ("b.rs", 9), ("a.rs", 1)]);
        let first = &found.lines[0];
        assert_eq!(&first.words[first.marks[0].clone()], "lamp");
        assert_eq!(found.count(), "3 results in 2 files");
        assert!(!found.bad_regex);
    }

    #[test]
    fn a_query_is_cut_to_what_the_server_takes() {
        let long = "𝄞".repeat(200);
        assert_eq!(cut(&long).encode_utf16().count(), LONGEST_QUERY);
        let found = search("/p", " lamp ", true);
        assert_eq!(found.payload["query"], "lamp");
        assert_eq!(found.payload["kind"], "file");
    }

    #[test]
    fn a_file_that_cannot_be_written_whole_is_taken_away() {
        struct Full;
        impl std::io::Write for Full {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::StorageFull.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let folder = tempfile::tempdir().expect("a folder");
        let inner = folder.path().join("inner");
        for (name, written) in [
            ("../../out.txt", "out.txt"),
            ("/tmp/abs.txt", "abs.txt"),
            ("..", "download"),
        ] {
            let made = write_new(&inner, name, b"x").expect("written");
            assert_eq!(made, inner.join(written), "{name}");
        }
        let made = write_new(folder.path(), "a.txt", b"first").expect("written");
        let again = write_new(folder.path(), "a.txt", b"second").expect("written");
        assert_eq!(made, folder.path().join("a.txt"));
        assert_eq!(again, folder.path().join("a (1).txt"));
        assert_eq!(std::fs::read(&made).expect("read"), b"first");
        let half = folder.path().join("half");
        std::fs::write(&half, b"").expect("made");
        assert!(fill(Full, &half, b"words").is_err());
        assert!(!half.exists());
    }

    #[test]
    fn a_file_the_person_gave_up_is_replaced_and_nothing_else_is() {
        let folder = tempfile::tempdir().expect("a folder");
        let at = |name: &str| folder.path().join(name);
        let read = |name: &str| std::fs::read(at(name)).expect("read");
        let count = || std::fs::read_dir(folder.path()).expect("listed").count();
        // What somebody else has under the name of the file beside it stays.
        std::fs::write(at(BESIDE), b"theirs").expect("made");
        assert_eq!(
            write_over(&at("a.png"), b"first").expect("written"),
            at("a.png")
        );
        write_over(&at("a.png"), b"second").expect("written");
        assert_eq!(read("a.png"), b"second");
        assert_eq!(read(BESIDE), b"theirs");
        assert_eq!(count(), 2);

        // It cannot be put there: what was there stays, and nothing is left beside it.
        std::fs::create_dir(at("inner")).expect("made");
        std::fs::write(at("inner").join("kept"), b"kept").expect("made");
        assert!(write_over(&at("inner"), b"third").is_err());
        assert_eq!(read("inner/kept"), b"kept");
        assert_eq!(count(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_file_keeps_its_link_and_who_may_read_it() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let folder = tempfile::tempdir().expect("a folder");
        let (file, link) = (folder.path().join("a.png"), folder.path().join("link.png"));
        std::fs::write(&file, b"first").expect("made");
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o600)).expect("set");
        symlink(&file, &link).expect("made");
        write_over(&link, b"second").expect("written");
        assert!(link.is_symlink());
        assert_eq!(std::fs::read(&file).expect("read"), b"second");
        let mode = std::fs::metadata(&file).expect("told").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
