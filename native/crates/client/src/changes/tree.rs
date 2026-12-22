//! The changed files as folders, as the web app's list beside a diff shows them: in the order of the
//! diff, a folder where its first file is, and folders that hold only one folder written as one.

use std::collections::{HashMap, HashSet};

/// One line of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// Of a file its path; of a folder its path with a slash at the end.
    pub path: String,
    /// What it says.
    pub name: String,
    /// How many folders it is in, as shown.
    pub depth: usize,
    /// Which of the files it is; none for a folder.
    pub file: Option<usize>,
    /// A folder whose lines follow.
    pub open: bool,
}

#[derive(Default)]
struct Folder {
    /// Folders by their number, files by their number among the files.
    inside: Vec<Entry>,
    path: String,
    name: String,
}

#[derive(Clone, Copy)]
enum Entry {
    Folder(usize),
    File(usize),
}

fn folders_of(paths: &[&str]) -> Vec<Folder> {
    let mut folders = vec![Folder::default()];
    let mut known: HashMap<&str, usize> = HashMap::new();
    for (file, path) in paths.iter().enumerate() {
        let mut parent = 0;
        let mut from = 0;
        for (slash, _) in path.match_indices('/') {
            let folder = &path[..=slash];
            parent = *known.entry(folder).or_insert_with(|| {
                let number = folders.len();
                folders.push(Folder {
                    inside: Vec::new(),
                    path: folder.to_owned(),
                    name: path[from..slash].to_owned(),
                });
                folders[parent].inside.push(Entry::Folder(number));
                number
            });
            from = slash + 1;
        }
        folders[parent].inside.push(Entry::File(file));
    }
    folders
}

/// The folder that is shown for this one, and its name: a folder with nothing but one folder in it
/// is written together with it.
fn joined(folders: &[Folder], mut number: usize) -> (&Folder, String) {
    let mut name = folders[number].name.clone();
    while let [Entry::Folder(only)] = folders[number].inside[..] {
        number = only;
        name = format!("{name}/{}", folders[number].name);
    }
    (&folders[number], name)
}

/// The lines shown when the folders of `closed` are closed.
#[must_use]
pub fn lines(paths: &[&str], closed: &HashSet<String>) -> Vec<Line> {
    let folders = folders_of(paths);
    let mut lines = Vec::new();
    // The entries still to be written, the next one last.
    let mut rest: Vec<(Entry, usize)> = { folders[0].inside.iter().rev() }
        .map(|entry| (*entry, 0))
        .collect();
    while let Some((entry, depth)) = rest.pop() {
        match entry {
            Entry::File(file) => {
                let path = paths[file];
                lines.push(Line {
                    path: path.to_owned(),
                    name: path.rsplit('/').next().unwrap_or(path).to_owned(),
                    depth,
                    file: Some(file),
                    open: false,
                });
            }
            Entry::Folder(number) => {
                let (folder, name) = joined(&folders, number);
                let open = !closed.contains(&folder.path);
                lines.push(Line {
                    path: folder.path.clone(),
                    name,
                    depth,
                    file: None,
                    open,
                });
                if open {
                    let inside = folder.inside.iter().rev();
                    rest.extend(inside.map(|entry| (*entry, depth + 1)));
                }
            }
        }
    }
    lines
}

/// The folders that are shown, by their paths.
#[must_use]
pub fn folders(paths: &[&str]) -> Vec<String> {
    let folders = lines(paths, &HashSet::new()).into_iter();
    folders
        .filter(|line| line.file.is_none())
        .map(|line| line.path)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(paths: &[&str], closed: &[&str]) -> Vec<String> {
        let closed = closed.iter().map(|path| (*path).to_owned()).collect();
        let line = |line: Line| {
            let mark = match (line.file, line.open) {
                (Some(file), _) => format!("#{file}"),
                (None, true) => "v".to_owned(),
                (None, false) => ">".to_owned(),
            };
            format!("{}{} {mark}", "  ".repeat(line.depth), line.name)
        };
        lines(paths, &closed).into_iter().map(line).collect()
    }

    #[test]
    fn folders_stand_where_their_first_file_is_and_lone_ones_are_written_together() {
        let paths = [
            "a/b/c/one.rs",
            "a/b/c/two.rs",
            "read.me",
            "src/x.rs",
            "src/y/z.rs",
        ];
        assert_eq!(
            shown(&paths, &[]),
            [
                "a/b/c v",
                "  one.rs #0",
                "  two.rs #1",
                "read.me #2",
                "src v",
                "  x.rs #3",
                "  y v",
                "    z.rs #4",
            ]
        );
        assert_eq!(folders(&paths), ["a/b/c/", "src/", "src/y/"]);
        assert_eq!(
            shown(&paths, &["a/b/c/", "src/"]),
            ["a/b/c >", "read.me #2", "src >"]
        );
    }

    #[test]
    fn a_file_and_a_folder_of_one_name_are_two_lines() {
        assert_eq!(
            shown(&["lamp", "lamp/wick"], &[]),
            ["lamp #0", "lamp v", "  wick #1"]
        );
    }
}
