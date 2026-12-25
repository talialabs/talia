//! The file a link of an answer means, where nothing is at the path it is written with: agents
//! write a file's name alone, or its path from a folder inside the project
//! (`workspaceBasenameLookup.ts`, and `findWorkspaceFileMatch` in `ChatMarkdown.tsx`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use regress::Regex;
use serde_json::{Value, json};

use crate::client::Call;
use crate::code_path::{is_absolute, is_network, is_windows_absolute, separator};
use crate::shell::ThreadRow;
use crate::thread::{Item, Kind, ToolKind};

/// How many files a search answers with.
const MOST_FOUND: usize = 25;
/// How many folders the server says of at once.
const MOST_FOLDERS: usize = 64;
/// How many of the agent's folders are searched for a name.
const MOST_SEARCHED: usize = 4;

/// The files a search found in `root`, from there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Search {
    root: String,
    files: Vec<String>,
}

fn name_of(path: &str) -> &str {
    path.rsplit(separator).next().unwrap_or(path)
}

/// Whether it is a name alone (`needsWorkspaceBasenameLookup`).
fn bare(path: &str) -> bool {
    let path = path.trim();
    !matches!(path, "" | "." | "..") && !path.contains(separator)
}

/// Where a path from `root` is (`resolveWorkspaceFilePath`).
fn resolved(path: &str, root: &str) -> String {
    if is_absolute(path) || path.starts_with("~/") || path.starts_with("~\\") {
        return path.to_owned();
    }
    if is_windows_absolute(root) {
        let root = root.trim_end_matches(separator);
        return format!("{root}\\{}", path.replace('/', "\\"));
    }
    format!("{}/{path}", root.trim_end_matches('/'))
}

/// The one file of this name: the first that is written so, else the only one whose name differs
/// in its case alone (`pickWorkspaceBasenameMatch`).
fn by_name<'a>(name: &str, files: &'a [String]) -> Option<&'a String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(exact) = files.iter().find(|file| name_of(file) == name) {
        return Some(exact);
    }
    let name = name.to_lowercase();
    let mut same = (files.iter()).filter(|file| name_of(file).to_lowercase() == name);
    same.next().filter(|_| same.next().is_none())
}

/// The path without the end of the project's own folder, which paths from the repository repeat
/// (`stripRepeatedWorkspacePrefix`).
fn without_folder(path: &str, cwd: &str) -> Option<String> {
    if is_absolute(path) {
        return None;
    }
    let pieces = |path: &str| -> Vec<String> {
        let mut pieces: Vec<String> = Vec::new();
        for piece in path.split(separator) {
            // Separators in a row are one.
            if piece.is_empty() && !pieces.is_empty() {
                continue;
            }
            pieces.push(piece.to_owned());
        }
        if path.ends_with(separator) {
            pieces.push(String::new());
        }
        pieces
    };
    let path = pieces(path);
    let folds = is_windows_absolute(cwd);
    let cwd: Vec<&str> = (cwd.split(separator))
        .filter(|one| !one.is_empty())
        .collect();
    let same = |one: &str, other: &str| {
        one == other || (folds && one.to_lowercase() == other.to_lowercase())
    };
    let most = cwd.len().min(path.len().saturating_sub(1));
    let count = (1..=most).rev().find(|count| {
        let end = &cwd[cwd.len() - count..];
        end.iter().zip(&path).all(|(one, other)| same(one, other))
    })?;
    Some(path[count..].join("/")).filter(|rest| !rest.is_empty())
}

/// What the files of `cwd` are searched for, or nothing where the path names its file exactly
/// (`workspaceLinkLookupQuery`).
fn query(path: &str, cwd: &str) -> Option<String> {
    let path = path.trim();
    let exact = ["./", ".\\", "../", "..\\", "~/", "~\\"];
    if is_absolute(path)
        || exact.iter().any(|start| path.starts_with(start))
        || path.ends_with(separator)
    {
        return None;
    }
    if bare(path) {
        return Some(path.to_owned());
    }
    Some(without_folder(path, cwd).unwrap_or_else(|| path.to_owned()))
}

/// The files whose path ends with `path`, as `key` writes both.
fn ending<'a>(path: &str, files: &'a [String], key: fn(&str) -> String) -> Vec<&'a String> {
    let path = key(path);
    let end = format!("/{path}");
    let files = files.iter().filter(|file| {
        let file = key(file);
        file == path || file.ends_with(&end)
    });
    files.collect()
}

fn slashed(path: &str) -> String {
    path.replace('\\', "/")
}

fn folded(path: &str) -> String {
    slashed(path).to_lowercase()
}

/// `workspaceQualifiedPathMatches`.
fn by_path<'a>(path: &str, cwd: &str, files: &'a [String]) -> Vec<&'a String> {
    let key = if is_windows_absolute(cwd) {
        folded
    } else {
        slashed
    };
    let whole = without_folder(path, cwd)
        .and_then(|rest| files.iter().find(|file| key(file) == key(&rest)));
    match whole {
        Some(file) => vec![file],
        None => ending(path, files, slashed),
    }
}

/// The one file of `cwd` that a link names (`pickWorkspaceLinkMatch`).
fn own_match<'a>(path: &str, cwd: &str, files: &'a [String]) -> Option<&'a String> {
    let path = path.trim();
    if bare(path) {
        return by_name(path, files);
    }
    let found = by_path(path, cwd, files);
    found.first().copied().filter(|_| found.len() == 1)
}

/// The one file that a link names in several folders, from the root (`pickProjectLinkMatch`).
fn project_match(path: &str, searches: &[&Search]) -> Option<String> {
    let path = path.trim();
    let lower = path.to_lowercase();
    let alike = |file: &str| name_of(file).to_lowercase() == lower;
    let mut found: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |file: String| {
        let key = if is_windows_absolute(&file) {
            file.replace('/', "\\")
        } else {
            file.clone()
        };
        if seen.insert(key) {
            found.push(file);
        }
    };
    let mut hits = 0;
    for search in searches {
        if !bare(path) {
            for file in by_path(path, &search.root, &search.files) {
                add(resolved(file, &search.root));
            }
        } else if search.files.iter().any(|file| alike(file)) {
            hits += 1;
            if let Some(file) = by_name(path, &search.files) {
                add(resolved(file, &search.root));
            }
        }
    }
    if hits > 1 {
        // What one folder answers may hide another file elsewhere.
        for search in searches {
            for file in search.files.iter().filter(|file| alike(file)) {
                add(resolved(file, &search.root));
            }
        }
    }
    found.pop().filter(|_| found.is_empty())
}

/// The one file a path with a folder names on Windows, where case tells nothing apart
/// (`pickCaseInsensitiveLinkMatch`).
fn folded_match(path: &str, own: &Search, others: &[Search]) -> Option<String> {
    let path = path.trim();
    if bare(path) {
        return None;
    }
    let matches = |search: &Search| -> Vec<String> {
        if !is_windows_absolute(&search.root) {
            return Vec::new();
        }
        let files = ending(path, &search.files, folded);
        files.into_iter().cloned().collect()
    };
    let mut here = matches(own);
    if here.len() == 1 {
        return here.pop();
    }
    let all = std::iter::once(own).chain(others);
    let found: HashMap<String, String> = all
        .flat_map(|search| {
            let files = matches(search).into_iter();
            files.map(move |file| resolved(&file, &search.root))
        })
        .map(|file| (file.replace('/', "\\"), file))
        .collect();
    let mut found = found.into_values();
    found.next().filter(|_| found.next().is_none())
}

macro_rules! patterns {
    ($($name:ident = $source:expr;)*) => {
        $(static $name: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new($source).ok());)*
    };
}

patterns! {
    // A quoted string and a comment are one piece each, so that no `cd` is read in them.
    SHELL_TOKEN = r#"(?<![^\s;&|()])#[^\n]*|"[^"]*"|'[^']*'|[;&|()\n]|[ \t]+|[^\s;&|()"']+"#;
    SHELL_NAME = r"(?:^|\/)(?:ba|z|da|k|mk|a)?sh$";
    CD_OPTION = r"^-[LPe@]+$";
    SCRIPT_FLAG = r"^-[a-np-zA-NP-Z]*c[a-np-zA-NP-Z]*$";
    HERE_DOCUMENT = r"(?<!<)<<(?!<)";
    EXPANDED = r#"[$`*?[\]{}"']"#;
    WINDOWS_HOME = r"^[A-Za-z]:[\\/][Uu][Ss][Ee][Rr][Ss][\\/][^\\/]+";
}

fn fits(pattern: &LazyLock<Option<Regex>>, text: &str) -> bool {
    (pattern.as_ref()).is_some_and(|pattern| pattern.find(text).is_some())
}

/// Where the `cd`s of one command, or of the script a shell is given in it, go.
fn command_folders(words: &[String], folders: &mut Vec<String>) {
    let Some((name, rest)) = words.split_first() else {
        return;
    };
    if name == "cd" {
        let mut rest = rest.iter().skip_while(|word| fits(&CD_OPTION, word));
        let mut folder = rest.next();
        if folder.is_some_and(|word| word == "--") {
            folder = rest.next();
        }
        match folder {
            Some(back) if back == "-" => {}
            Some(folder) => folders.push(folder.clone()),
            None => folders.push("~".to_owned()),
        }
    } else if fits(&SHELL_NAME, name) {
        let end = rest.iter().position(|word| word == "--");
        let options = &rest[..end.unwrap_or(rest.len())];
        let Some(flag) = options.iter().position(|word| fits(&SCRIPT_FLAG, word)) else {
            return;
        };
        let script = match rest.get(flag + 1) {
            Some(word) if word == "--" => rest.get(flag + 2),
            word => word,
        };
        let script = script.and_then(|script| {
            let quoted = |sign: char| script.strip_prefix(sign)?.strip_suffix(sign);
            quoted('"').or_else(|| quoted('\''))
        });
        if let Some(script) = script {
            folders.extend(cd_folders(script));
        }
    }
}

/// Where the `cd`s of a script go, in its order (`cdOperands`).
fn cd_folders(script: &str) -> Vec<String> {
    let mut folders = Vec::new();
    let Some(tokens) = SHELL_TOKEN.as_ref() else {
        return folders;
    };
    let mut words: Vec<String> = Vec::new();
    let mut open = false;
    for token in tokens.find_iter(script) {
        let token = &script[token.range()];
        // What a here-document says is no command, and only the shell knows its end.
        if !token.starts_with(['"', '\'', '#']) && fits(&HERE_DOCUMENT, token) {
            break;
        }
        if token.starts_with([';', '&', '|', '(', ')', '\n']) {
            command_folders(&words, &mut folders);
            words.clear();
            open = false;
        } else if token.starts_with([' ', '\t']) || (!open && token.starts_with('#')) {
            open = false;
        } else if let Some(word) = words.last_mut().filter(|_| open) {
            word.push_str(token);
        } else {
            words.push(token.to_owned());
            open = true;
        }
    }
    command_folders(&words, &mut folders);
    folders
}

/// The home folder that `cwd` is in (`inferHomeFromCwd`).
fn home_of(cwd: &str) -> Option<String> {
    for start in ["/Users/", "/home/"] {
        if let Some(rest) = cwd.strip_prefix(start) {
            let user = rest.split('/').next().filter(|user| !user.is_empty())?;
            return Some(format!("{start}{user}"));
        }
    }
    if cwd == "/root" || cwd.starts_with("/root/") {
        return Some("/root".to_owned());
    }
    let found = WINDOWS_HOME.as_ref()?.find(cwd)?;
    Some(cwd[found.range()].to_owned())
}

/// `~/rest` (`expandHomePath`).
fn from_home(rest: &str, cwd: &str) -> Option<String> {
    let home = home_of(cwd)?;
    Some(if is_windows_absolute(&home) {
        let home = home.trim_end_matches(separator);
        format!("{home}\\{}", rest.replace('/', "\\"))
    } else {
        let home = home.trim_end_matches('/');
        format!("{home}/{}", rest.trim_start_matches('/'))
    })
}

/// The folder a `cd` names, where that can be told without its shell (`literalDirectory`).
fn literal_folder(operand: &str, cwd: &str) -> Option<String> {
    let of_home = operand.strip_prefix("~/").or_else(|| {
        let rest = operand.strip_prefix("~\\")?;
        is_windows_absolute(cwd).then_some(rest)
    });
    let path = if operand.starts_with(['"', '\'']) {
        let mut inner = operand.chars();
        inner.next();
        inner.next_back();
        inner.as_str().to_owned()
    } else if operand == "~" {
        let mut home = from_home("", cwd)?;
        home.pop();
        home
    } else if let Some(rest) = of_home {
        from_home(rest, cwd)?
    } else {
        operand.to_owned()
    };
    let told = is_absolute(&path)
        && !fits(&EXPANDED, &path)
        && !is_network(&path)
        && (!path.contains('\\') || is_windows_absolute(&path));
    told.then_some(path)
}

/// The folders that the commands before the answer went to, the latest first
/// (`agentWorkingDirectories`).
fn visited(items: &[Arc<Item>], answer: &str, cwd: &str) -> Vec<String> {
    let mut folders: Vec<String> = Vec::new();
    let end = items.iter().position(|item| item.id == answer).unwrap_or(0);
    for item in items[..end].iter().rev() {
        let Kind::Tool(tool) = &item.kind else {
            continue;
        };
        if tool.kind != ToolKind::Command {
            continue;
        }
        for operand in cd_folders(&tool.subject).iter().rev() {
            if let Some(folder) = literal_folder(operand, cwd)
                && !folders.contains(&folder)
            {
                folders.push(folder);
                if folders.len() == MOST_FOLDERS {
                    return folders;
                }
            }
        }
    }
    folders
}

/// The same for a folder and for it with separators at its end.
fn folder_key(path: &str) -> String {
    if is_windows_absolute(path) {
        let path = path.replace('/', "\\");
        let whole = path.trim_end_matches('\\');
        return if whole.len() == 2 && path.len() > 2 {
            format!("{whole}\\")
        } else {
            whole.to_owned()
        };
    }
    match path.trim_end_matches('/') {
        "" if !path.is_empty() => "/".to_owned(),
        path => path.to_owned(),
    }
}

/// The worktrees of the subagents that the thread `source` had started when the answer was done,
/// the latest first (`agentDelegateWorktrees`).
fn delegated(
    items: &[Arc<Item>],
    answer: &str,
    source: &str,
    except: &[String],
    threads: &[Arc<ThreadRow>],
) -> Vec<String> {
    let Some(answer) = items.iter().find(|item| item.id == answer) else {
        return Vec::new();
    };
    let mut trees: Vec<_> = (threads.iter())
        .filter(|row| row.kin.agent && row.kin.parent.as_deref() == Some(source) && row.worktree)
        .filter_map(|row| Some((row.created?, &row.cwd)))
        .filter(|(at, _)| answer.completed.is_none_or(|done| *at <= done))
        .collect();
    trees.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let mut seen: HashSet<String> = except.iter().map(|path| folder_key(path)).collect();
    let trees = trees.into_iter().map(|(_, path)| path);
    let trees = trees.filter(|path| seen.insert(folder_key(path)));
    trees.take(MOST_FOLDERS).cloned().collect()
}

/// Where the agent of an answer worked besides the thread's folder: where its commands went, and
/// the worktrees of its subagents.
#[must_use]
pub fn agent_folders(
    items: &[Arc<Item>],
    answer: &str,
    source: &str,
    cwd: &str,
    threads: &[Arc<ThreadRow>],
) -> Vec<Vec<String>> {
    let visited = visited(items, answer, cwd);
    let mut except = vec![cwd.to_owned()];
    except.extend_from_slice(&visited);
    let delegated = delegated(items, answer, source, &except, threads);
    let elsewhere = |folders: Vec<String>| {
        let folders = folders.into_iter().filter(|folder| folder != cwd);
        folders.collect::<Vec<_>>()
    };
    let groups = [elsewhere(visited), elsewhere(delegated)];
    groups
        .into_iter()
        .filter(|group| !group.is_empty())
        .collect()
}

/// What is to be done next.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Asks these, and hands each answer to [`Seek::heard`] with its place.
    Ask(Vec<Call>),
    /// The file, from the thread's folder or from the root; or that the path stays as written.
    Done(Option<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Whether a path with a folder is there as it is written.
    Written,
    Own,
    /// Whether a name is there, before another project's file takes its place.
    Named,
    Projects,
    /// Whether one of the agent's folders has it as it is written.
    Agent,
    /// In one of the agent's folders, by name.
    AgentName(usize),
}

/// The search for the file a link means (`findWorkspaceFileMatch`).
#[derive(Debug)]
pub struct Seek {
    path: String,
    /// The same without `./`.
    exact: String,
    cwd: String,
    others: Vec<String>,
    groups: std::collections::VecDeque<Vec<String>>,
    /// The group that is asked about.
    group: Vec<String>,
    stage: Stage,
    own: Search,
    projects: Vec<Search>,
    /// What came of what was asked, and how much is still to come.
    came: Vec<Option<Value>>,
    left: usize,
    /// The folders that are searched.
    roots: Vec<String>,
}

impl Seek {
    /// `path` is as the link has it ([`crate::file_link::written`]), `others` the folders of the
    /// server's other projects and `groups` what [`agent_folders`] tells, for an answer.
    #[must_use]
    pub fn new(
        path: &str,
        cwd: &str,
        others: Vec<String>,
        groups: Vec<Vec<String>>,
    ) -> (Self, Step) {
        let mut exact = path;
        while let Some(rest) = exact.strip_prefix("./").or(exact.strip_prefix(".\\")) {
            exact = rest.trim_start_matches(separator);
        }
        let mut seek = Self {
            path: path.to_owned(),
            exact: exact.to_owned(),
            cwd: cwd.to_owned(),
            others,
            groups: groups.into(),
            group: Vec::new(),
            stage: Stage::Written,
            own: Search::default(),
            projects: Vec::new(),
            came: Vec::new(),
            left: 0,
            roots: Vec::new(),
        };
        let step = if cwd.is_empty() || path.is_empty() || query(exact, cwd).is_none() {
            Step::Done(None)
        } else if bare(path) {
            seek.search(Stage::Own, vec![cwd.to_owned()])
        } else {
            let whole = resolved(exact, cwd);
            seek.stat(Stage::Written, &[whole])
        };
        (seek, step)
    }

    fn ask(&mut self, stage: Stage, calls: Vec<Call>) -> Step {
        self.stage = stage;
        self.came = vec![None; calls.len()];
        self.left = calls.len();
        Step::Ask(calls)
    }

    fn stat(&mut self, stage: Stage, paths: &[String]) -> Step {
        let call = Call::read("filesystem.getMetadata", json!({ "paths": paths }));
        self.ask(stage, vec![call])
    }

    /// Searches those folders in which the path does not name its file exactly.
    fn search(&mut self, stage: Stage, roots: Vec<String>) -> Step {
        let asked = roots.into_iter().filter_map(|root| {
            let query = query(&self.path, &root)?;
            let query = crate::browse::cut(&query);
            let payload = json!({"cwd": root, "query": query, "limit": MOST_FOUND, "kind": "file"});
            Some((root, Call::read("projects.searchEntries", payload)))
        });
        let (roots, calls): (Vec<_>, Vec<_>) = asked.unzip();
        self.roots = roots;
        if calls.is_empty() {
            self.stage = stage;
            self.came = Vec::new();
            return self.next();
        }
        self.ask(stage, calls)
    }

    /// An answer to the call at `place` of the last step, nothing for one that failed. The next
    /// step once all are here.
    pub fn heard(&mut self, place: usize, answer: Option<Value>) -> Option<Step> {
        *self.came.get_mut(place)? = answer;
        self.left = self.left.saturating_sub(1);
        (self.left == 0).then(|| self.next())
    }

    fn found(&mut self) -> Vec<Search> {
        let came = std::mem::take(&mut self.came).into_iter();
        let roots = std::mem::take(&mut self.roots).into_iter();
        let searches = roots.zip(came).map(|(root, answer)| {
            let entries = answer
                .as_ref()
                .and_then(|answer| answer["entries"].as_array());
            let files = (entries.into_iter().flatten())
                .filter(|entry| entry["kind"] == "file")
                .filter_map(|entry| entry["path"].as_str().map(str::to_owned));
            Search {
                files: files.collect(),
                root,
            }
        });
        searches.collect()
    }

    /// What the server says of the paths, `null` for one where nothing is.
    fn told(&mut self) -> Option<Vec<Value>> {
        let answer = std::mem::take(&mut self.came).pop()??;
        answer["entries"].as_array().cloned()
    }

    /// Whether it is certain that nothing is at the path that was asked about.
    fn nothing_there(&mut self) -> bool {
        self.told()
            .is_some_and(|told| told.first().is_some_and(Value::is_null))
    }

    fn next(&mut self) -> Step {
        match self.stage {
            Stage::Written => {
                if !self.nothing_there() {
                    return Step::Done(None);
                }
                self.search(Stage::Own, vec![self.cwd.clone()])
            }
            Stage::Own => {
                self.own = self.found().pop().unwrap_or_else(|| Search {
                    root: self.cwd.clone(),
                    files: Vec::new(),
                });
                if let Some(file) = own_match(&self.path, &self.cwd, &self.own.files) {
                    return Step::Done(Some(file.clone()));
                }
                if self.others.is_empty() && self.groups.is_empty() {
                    return self.last();
                }
                if bare(&self.path) {
                    let whole = resolved(&self.path, &self.cwd);
                    return self.stat(Stage::Named, &[whole]);
                }
                self.in_projects()
            }
            Stage::Named => {
                if !self.nothing_there() {
                    return Step::Done(None);
                }
                self.in_projects()
            }
            Stage::Projects => {
                self.projects = self.found();
                let searches: Vec<&Search> =
                    std::iter::once(&self.own).chain(&self.projects).collect();
                match project_match(&self.path, &searches) {
                    Some(file) => Step::Done(Some(file)),
                    None => self.in_group(),
                }
            }
            Stage::Agent => {
                let told = self.told().unwrap_or_default();
                let there = told.iter().position(|entry| entry["kind"] == "file");
                if let Some(root) = there.and_then(|at| self.group.get(at)) {
                    return Step::Done(Some(resolved(&self.exact, root)));
                }
                self.in_folder(0)
            }
            Stage::AgentName(at) => {
                if let Some(search) = self.found().pop()
                    && let Some(file) = own_match(&self.path, &search.root, &search.files)
                {
                    return Step::Done(Some(resolved(file, &search.root)));
                }
                self.in_folder(at + 1)
            }
        }
    }

    fn in_projects(&mut self) -> Step {
        let others = std::mem::take(&mut self.others);
        if others.is_empty() {
            return self.in_group();
        }
        self.search(Stage::Projects, others)
    }

    /// The next of the agent's groups of folders.
    fn in_group(&mut self) -> Step {
        let Some(group) = self.groups.pop_front() else {
            return self.last();
        };
        let paths: Vec<String> = { group.iter() }
            .map(|root| resolved(&self.exact, root))
            .collect();
        self.group = group;
        self.stat(Stage::Agent, &paths)
    }

    fn in_folder(&mut self, at: usize) -> Step {
        let folder = self.group.get(at).filter(|_| at < MOST_SEARCHED);
        match folder.filter(|_| bare(&self.path)).cloned() {
            Some(folder) => self.search(Stage::AgentName(at), vec![folder]),
            None => self.in_group(),
        }
    }

    fn last(&self) -> Step {
        Step::Done(folded_match(&self.path, &self.own, &self.projects))
    }
}

#[cfg(test)]
mod tests;
