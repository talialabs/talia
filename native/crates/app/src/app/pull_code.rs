//! The Code tab of a pull request's page: what of its diff has been read, which files are
//! marked as viewed, which are folded and which commit is shown.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::Tx;
use rune_kit::diff::{DiffMode, DiffState, FileDiff, LineKind};
use serde_json::Value;
use talia_native_client::changes::tree;
use talia_native_client::commits::refusal_words;
use talia_native_client::pull_code::{self as code, Commit, Folds, Viewed, context, order};
use talia_native_client::pull_review;
use talia_native_client::unloaded::Unloaded;
use talia_native_client::{Call, NOT_REACHED};

use super::Main;
use super::commits::pulls::Shown;
use super::notices::Notice;
use crate::late::Lost;

/// The commits the list of scopes begins with, and how many more "Show more" adds.
pub const COMMITS: usize = 10;

/// The web app keeps it in the browser's storage (`t3code.diffHideTestFiles`).
const HIDE_TESTS: &str = "diffHideTestFiles";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tab {
    #[default]
    Summary,
    Guide,
    Timeline,
    Code,
    Artifacts,
}

/// A file the host kept back, asked for on its own.
#[derive(Debug)]
pub enum Withheld {
    Loading,
    /// Also while it is asked for again.
    Failed(Lost),
    /// There is no text diff of it.
    Empty,
    Read(Box<FileDiff>),
}

/// A file of the diff as it is listed.
#[derive(Debug)]
pub struct File {
    pub path: String,
    pub old_path: Option<String>,
    /// `new`, `deleted`, `rename-pure`, `rename-changed` or `change`.
    pub change: &'static str,
    pub additions: u64,
    pub deletions: u64,
    pub test: bool,
    pub folded: bool,
    revision: Option<String>,
    pub patch: FileDiff,
}

mod link;

/// The Code tab of one pull request.
#[derive(Default)]
pub struct Code {
    commit: Option<String>,
    /// The head and time of change that the diff was read for.
    stamp: Option<(Option<String>, Option<String>)>,
    /// The head of the diff that is shown, which stays the old one until a new one is read.
    read_head: Option<String>,
    /// The server has dropped what it kept, so that what it reads is of the head it is asked for.
    afresh: bool,
    /// Which load of the diff this is: answers to an earlier one are dropped.
    number: u64,
    /// The pages read, each with the cursor it was asked with.
    pub(super) slices: Vec<(Option<String>, code::Page)>,
    /// The page asked for and not answered.
    asking: Option<Option<String>>,
    error: Option<String>,
    /// Why the page after those that are here did not come, also while it is asked for again.
    rest_lost: Option<Lost>,
    /// The diff got no connection to the server: [`Main::lost_on`], and the page that was asked.
    lost: Option<(u64, Option<String>)>,
    /// The same for the marks of the viewed files.
    marks_lost: Option<u64>,
    pub viewed: Viewed,
    pub viewed_error: Option<String>,
    folds: Folds,
    withheld: HashMap<String, Withheld>,
    /// The new text of the files whose unchanged lines were opened, by path.
    texts: HashMap<String, Arc<str>>,
    /// The file whose box was pressed last: a press with Shift marks up to it.
    marked: Option<String>,
    /// The digest of the last link followed: its file is shown even while tests are hidden.
    revealed: Option<String>,
    files: Vec<File>,
    /// How many conversations and held comments stand under lines of each file.
    pub(super) notes: HashMap<usize, usize>,
    hidden_tests: usize,
    /// Counts what changes the files that the view is given.
    version: u64,
    /// The reader asked for all of it again: once the page has been read.
    again: bool,
    /// What the view draws the files from. Two pull requests can be beside each other.
    pub diff: DiffState,
    /// Which version that holds, and whether diffs started open.
    drawn: Option<(u64, bool, bool)>,
}

impl Code {
    #[must_use]
    pub fn notes(&self, file: usize) -> usize {
        self.notes.get(&file).copied().unwrap_or(0)
    }

    #[must_use]
    pub fn files(&self) -> &[File] {
        &self.files
    }

    #[must_use]
    pub fn read_head(&self) -> Option<&str> {
        self.read_head.as_deref()
    }

    #[must_use]
    pub fn hidden_tests(&self) -> usize {
        self.hidden_tests
    }

    #[must_use]
    pub fn commit(&self) -> Option<&str> {
        self.commit.as_deref()
    }

    /// Whether the first page is still to come.
    #[must_use]
    pub fn loading(&self) -> bool {
        self.slices.is_empty() && self.error.is_none()
    }

    /// Why the diff, or the rest of it, could not be read.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[must_use]
    pub(crate) fn rest_lost(&self) -> Option<&Lost> {
        self.rest_lost.as_ref()
    }

    #[must_use]
    pub fn asking(&self) -> bool {
        self.asking.is_some()
    }

    #[must_use]
    pub fn next_cursor(&self) -> Option<&str> {
        self.slices.last()?.1.next_cursor.as_deref()
    }

    /// Whether the host left some of it out.
    #[must_use]
    pub fn truncated(&self) -> bool {
        self.slices.iter().any(|(_, page)| page.truncated)
    }

    #[must_use]
    pub fn withheld(&self, path: &str) -> Option<&Withheld> {
        self.withheld.get(path)
    }

    /// Whether files that the host kept back can be asked for one at a time.
    #[must_use]
    pub fn withheld_readable(&self) -> bool {
        { self.slices.first() }.is_some_and(|(_, page)| page.withheld_files_readable)
    }

    /// Whether the host left this file's lines out.
    #[must_use]
    pub fn omitted(&self, path: &str) -> bool {
        { self.slices.iter() }
            .flat_map(|(_, page)| &page.omitted_file_stats)
            .any(|one| one.path == path)
    }
}

#[derive(Default)]
pub struct State {
    /// The tab chosen on each page, by the page's key.
    pub(super) tabs: HashMap<String, Tab>,
    pub(crate) code: HashMap<String, Code>,
    /// What `pullRequests.activity` answered last, by page.
    pub(super) activity: HashMap<String, Value>,
    pub lines: super::pull_lines::State,
    pub tree: bool,
    pub tree_width: Option<f32>,
    closed: HashSet<String>,
    picked: Option<String>,
    /// The panel's own word on wrapping and white space, where it has one.
    wrap: Option<bool>,
    spaces: Option<bool>,
    /// The list of the commits, and how many it shows.
    pub menu: Option<usize>,
    pub more: bool,
    loads: u64,
    /// The page and the link that is still to be scrolled to.
    reveal: Option<(String, String)>,
}

/// `git diff -w`: the lines of a hunk that differ only in white space are one line, the new one.
fn without_spaces(mut file: FileDiff) -> FileDiff {
    let squeeze = |text: &str| {
        let mut line: String = text
            .chars()
            .filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n'))
            .collect();
        line.push('\n');
        line
    };
    for hunk in &mut file.hunks {
        let has = |kind| hunk.lines.iter().any(|line| line.kind == kind);
        if !has(LineKind::Added) || !has(LineKind::Removed) {
            continue;
        }
        let side = |kind: LineKind| {
            { hunk.lines.iter() }
                .filter(|line| line.kind == kind || line.kind == LineKind::Context)
                .collect::<Vec<_>>()
        };
        let (old, new) = (side(LineKind::Removed), side(LineKind::Added));
        let joined = |lines: &[&rune_kit::diff::Line]| {
            lines
                .iter()
                .map(|line| squeeze(&line.text))
                .collect::<String>()
        };
        let again = FileDiff::from_texts("a", &joined(&old), &joined(&new));
        // Lines the second look does not list are the same on both sides.
        let mut removed = vec![false; old.len()];
        let mut added = vec![false; new.len()];
        for line in again.hunks.iter().flat_map(|hunk| &hunk.lines) {
            match line.kind {
                LineKind::Removed => {
                    if let Some(at) = line.old.and_then(|n| removed.get_mut(n as usize - 1)) {
                        *at = true;
                    }
                }
                LineKind::Added => {
                    if let Some(at) = line.new.and_then(|n| added.get_mut(n as usize - 1)) {
                        *at = true;
                    }
                }
                LineKind::Context => {}
            }
        }
        let (mut i, mut j) = (0, 0);
        let mut lines = Vec::new();
        while i < old.len() || j < new.len() {
            if i < old.len() && removed[i] {
                let mut line = old[i].clone();
                line.kind = LineKind::Removed;
                line.new = None;
                lines.push(line);
                i += 1;
            } else if j < new.len() && added[j] {
                let mut line = new[j].clone();
                line.kind = LineKind::Added;
                line.old = None;
                lines.push(line);
                j += 1;
            } else if i < old.len() && j < new.len() {
                let mut line = new[j].clone();
                line.kind = LineKind::Context;
                line.old = old[i].old;
                lines.push(line);
                i += 1;
                j += 1;
            } else {
                break;
            }
        }
        hunk.lines = lines;
    }
    file
}

pub(super) fn change_of(file: &FileDiff) -> &'static str {
    use rune_kit::diff::FileStatus;
    match file.status {
        FileStatus::Added => "new",
        FileStatus::Deleted => "deleted",
        FileStatus::Renamed | FileStatus::Copied if file.hunks.is_empty() => "rename-pure",
        FileStatus::Renamed | FileStatus::Copied => "rename-changed",
        FileStatus::Modified => "change",
    }
}

/// The places of these files in review order.
fn ordered(files: &[FileDiff]) -> Vec<usize> {
    let sides = |file: &FileDiff, skip: LineKind| {
        let mut lines = Vec::new();
        let mut hunks = Vec::new();
        for hunk in &file.hunks {
            hunks.push(lines.len());
            let shown = hunk.lines.iter().filter(|line| line.kind != skip);
            lines.extend(shown.map(|line| line.text.clone()));
        }
        (lines, hunks)
    };
    let held: Vec<_> = { files.iter() }
        .map(|file| (sides(file, LineKind::Removed), sides(file, LineKind::Added)))
        .collect();
    let of: Vec<order::File<'_>> = { files.iter().zip(&held) }
        .map(|(file, (added, removed))| order::File {
            path: file.path(),
            added: order::Side {
                lines: added.0.iter().map(String::as_str).collect(),
                hunks: added.1.clone(),
            },
            removed: order::Side {
                lines: removed.0.iter().map(String::as_str).collect(),
                hunks: removed.1.clone(),
            },
        })
        .collect();
    order::review_order(&of)
}

impl State {
    /// A comment that was being written goes with the person to the new screen.
    pub(super) fn take_over(&mut self, old: Self) {
        self.lines = old.lines;
        self.activity.extend(old.activity);
    }
}

impl Main {
    #[must_use]
    pub fn pull_tab(&self) -> Tab {
        let chosen = self
            .shown_pull()
            .and_then(|shown| self.pull_code.tabs.get(&shown.key).copied());
        chosen.unwrap_or_default()
    }

    pub fn choose_pull_tab(&mut self, tab: Tab) {
        let Some(shown) = self.shown_pull() else {
            return;
        };
        self.disarm_pulls();
        self.pull_code.menu = None;
        self.pull_code.more = false;
        self.pull_code.tabs.insert(shown.key, tab);
        self.follow_pull_code();
        self.load_pull_guide();
    }

    /// The Code tab of the page that is shown.
    #[must_use]
    pub fn pull_code(&self) -> Option<&Code> {
        self.pull_code.code.get(&self.shown_pull()?.key)
    }

    fn pull_code_mut(&mut self) -> Option<(Shown, &mut Code)> {
        let shown = self.shown_pull()?;
        let code = self.pull_code.code.get_mut(&shown.key)?;
        Some((shown, code))
    }

    /// The commits of the pull request, the newest first.
    #[must_use]
    pub fn pull_commits(&self) -> Vec<Commit> {
        let provider = { self.pull_page() }
            .and_then(|page| page.detail.as_ref())
            .map(|detail| detail.provider.clone());
        let activity =
            { self.shown_pull() }.and_then(|shown| self.pull_code.activity.get(&shown.key));
        match (provider, activity) {
            (Some(provider), Some(activity)) => code::commits(&provider, activity),
            _ => Vec::new(),
        }
    }

    /// What a page's activity said, for the tabs that show it.
    pub(crate) fn hear_pull_activity(&mut self, key: &str, answer: &Value) {
        self.pull_code
            .activity
            .insert(key.to_owned(), answer.clone());
        self.drop_posted_pull_held(key);
        self.mark_pull_lines();
    }

    /// Reads what the Code tab shows, unless it has been read for what the page shows. To be
    /// called whenever the view, the tab or an answer changes.
    /// A setting of diffs changed: the Code tabs that are open are drawn by it.
    pub(super) fn follow_pull_settings(&mut self) {
        for code in self.pull_code.code.values_mut() {
            code.version += 1;
        }
        self.follow_pull_code();
    }

    pub(crate) fn follow_pull_code(&mut self) {
        self.follow_pull_artifacts();
        let Some(shown) = self.shown_pull() else {
            // The lists are of the pane with the keyboard.
            if self.is_front() {
                self.pull_code.menu = None;
                self.pull_code.more = false;
            }
            return;
        };
        // The guide quotes the same diff.
        if !matches!(
            self.pull_code.tabs.get(&shown.key),
            Some(Tab::Code | Tab::Guide)
        ) {
            return;
        }
        let Some(page) = self.pull_page_of(&shown.key) else {
            return;
        };
        let Some(detail) = page.detail.as_ref().filter(|d| d.capabilities.diff) else {
            return;
        };
        if page.reading {
            return;
        }
        let stamp = (detail.head_sha.clone(), detail.updated_at.clone());
        let marks = detail.capabilities.viewed_files.is_some();
        let beside = self.of_all_panes(|main| main.shown_pull().map(|shown| shown.key));
        let code = self.pull_code.code.entry(shown.key.clone()).or_default();
        if code.again || code.stamp.as_ref() != Some(&stamp) {
            let again = std::mem::take(&mut code.again);
            if again {
                code.slices.clear();
                code.withheld.clear();
                code.texts.clear();
                code.version += 1;
            }
            // Files read by themselves are of the old commits.
            if code
                .stamp
                .as_ref()
                .is_some_and(|(head, _)| *head != stamp.0)
            {
                code.withheld.clear();
                code.texts.clear();
                code.version += 1;
            }
            code.stamp = Some(stamp);
            // One that only the other pages hold is not read again for this.
            for (other, code) in &mut self.pull_code.code {
                if *other != shown.key && !beside.contains(&Some(other.clone())) {
                    code.stamp = None;
                    code.slices.clear();
                    code.files.clear();
                    code.withheld.clear();
                    code.asking = None;
                }
            }
            self.load_pull_diff(&shown);
            if marks {
                self.read_viewed(&shown);
            }
        }
        self.reread_lost_diff(&shown);
        self.draw_pull_code();
        self.mark_pull_lines();
        self.want_guide_files();
    }

    /// Asks once more for what of the diff was lost with the connection.
    fn reread_lost_diff(&mut self, shown: &Shown) {
        let Some(code) = self.pull_code.code.get(&shown.key) else {
            return;
        };
        let diff = code.lost.clone();
        let diff = diff.filter(|(on, _)| self.reached_since(Some(*on)));
        let marks = self.reached_since(code.marks_lost);
        let afresh = code.afresh;
        if let Some((_, cursor)) = diff {
            if afresh {
                self.ask_pull_slice(shown, cursor);
            } else {
                self.load_pull_diff(shown);
            }
        }
        if marks {
            self.read_viewed(shown);
        }
        let code = self.pull_code.code.get(&shown.key);
        let rest = code.filter(|code| code.asking.is_none() && code.next_cursor().is_some());
        let rest = rest.and_then(|code| code.rest_lost.as_ref());
        if rest.is_some_and(|lost| self.asks_anew(lost)) {
            self.load_more_pull_diff();
        }
        let withheld = { self.pull_code.code.get(&shown.key) }
            .into_iter()
            .flat_map(|code| &code.withheld);
        let again: Vec<String> = withheld
            .filter(|(_, one)| matches!(one, Withheld::Failed(lost) if self.asks_anew(lost)))
            .map(|(path, _)| path.clone())
            .collect();
        for path in again {
            self.load_withheld(&path);
        }
    }

    /// What the forge of the page that is shown is called.
    pub(crate) fn pull_host(&self) -> String {
        let detail = self.pull_page().and_then(|page| page.detail.as_ref());
        detail.map_or_else(
            || "the host".to_owned(),
            |detail| pull_review::host_label(&[], "", &detail.provider),
        )
    }

    /// The first page, for a new load.
    fn load_pull_diff(&mut self, shown: &Shown) {
        self.pull_code.loads += 1;
        let number = self.pull_code.loads;
        let Some(code) = self.pull_code.code.get_mut(&shown.key) else {
            return;
        };
        code.number = number;
        code.asking = Some(None);
        code.error = None;
        code.rest_lost = None;
        code.lost = None;
        code.afresh = false;
        // Files read by themselves may be of older commits than what is read now.
        code.withheld.clear();
        code.version += 1;
        // The server keeps a diff for minutes, whatever was pushed since.
        let payload = serde_json::json!({ "reference": shown.payload });
        let shown = shown.clone();
        // It only drops what the server has kept, so it can wait for a connection as a read does.
        self.call(
            Call::read(talia_native_client::commits::pulls::INVALIDATE, payload),
            move |main, answer| {
                let lost = answer.as_ref().err().and_then(|one| main.lost_on(one));
                let Some(code) = main.pull_code.code.get_mut(&shown.key) else {
                    return;
                };
                if code.number != number {
                    return;
                }
                code.asking = None;
                match answer {
                    Ok(_) => {
                        code.afresh = true;
                        main.ask_pull_slice(&shown, None);
                    }
                    Err(refusal) => {
                        code.error = Some(refusal_words(&refusal));
                        code.lost = lost.map(|on| (on, None));
                    }
                }
            },
        );
    }

    fn ask_pull_slice(&mut self, shown: &Shown, cursor: Option<String>) {
        let (host, over) = (self.pull_host(), self.connection_number());
        let Some(code) = self.pull_code.code.get_mut(&shown.key) else {
            return;
        };
        if code.asking.is_some() {
            return;
        }
        code.asking = Some(cursor.clone());
        code.error = None;
        if let Some(lost) = &mut code.rest_lost {
            lost.asked = true;
        }
        code.lost = None;
        let number = code.number;
        let payload = code::diff_payload(
            &shown.payload,
            cursor.as_deref(),
            code.commit.as_deref(),
            None,
        );
        let key = shown.key.clone();
        self.call(Call::read(code::DIFF, payload), move |main, answer| {
            let lost = answer.as_ref().err().and_then(|one| main.lost_on(one));
            main.keeping_spoken(|main| {
                let Some(code) = main.pull_code.code.get_mut(&key) else {
                    return;
                };
                if code.number != number {
                    return;
                }
                code.asking = None;
                code.lost = lost.map(|on| (on, cursor.clone()));
                let refused =
                    { answer.as_ref().err() }.map(|refusal| Lost::of_host(refusal, &host, over));
                code.rest_lost = refused.filter(|_| cursor.is_some());
                let read = answer
                    .map_err(|refusal| refusal_words(&refusal))
                    .and_then(|answer| {
                        serde_json::from_value::<code::Page>(answer)
                            .map_err(|_| "The server's answer could not be read.".to_owned())
                    });
                match read {
                    Ok(page) => {
                        // A new head with the same patch still changes where comments stand.
                        let mut moved = false;
                        if cursor.is_none() {
                            let head = code.stamp.as_ref().and_then(|stamp| stamp.0.clone());
                            moved = code.read_head != head;
                            code.read_head = head;
                        }
                        let at = code.slices.iter().position(|(held, _)| *held == cursor);
                        match at {
                            // A page that has changed takes the later ones with it: their cursors
                            // are of the diff it was part of.
                            Some(at) if code.slices[at].1 != page => {
                                code.slices.truncate(at);
                                code.slices.push((cursor, page));
                            }
                            Some(_) if !moved => return,
                            // The later pages were of the old head.
                            Some(at) => code.slices.truncate(at + 1),
                            None => code.slices.push((cursor, page)),
                        }
                        code.version += 1;
                    }
                    Err(reason) => {
                        if cursor.is_some() && code.rest_lost.is_none() {
                            let why = Unloaded::again(&reason);
                            code.rest_lost = Some(Lost::new(why, false, over));
                        }
                        code.error = Some(reason);
                    }
                }
                main.follow_pull_code();
            });
        });
    }

    /// "Load more files", and "Retry" after it failed.
    pub fn load_more_pull_diff(&mut self) {
        let Some((shown, code)) = self.pull_code_mut() else {
            return;
        };
        let cursor = code.next_cursor().map(str::to_owned);
        if !code.afresh {
            if code.asking.is_none() {
                self.load_pull_diff(&shown);
            }
        } else if cursor.is_some() || code.slices.is_empty() {
            self.ask_pull_slice(&shown, cursor);
        }
    }

    /// Reads all of it again, from the host.
    pub fn refresh_pull_code(&mut self) {
        if let Some((_, code)) = self.pull_code_mut() {
            code.again = true;
        }
        self.refresh_pull();
    }

    /// One commit's changes, or all of them.
    pub fn choose_pull_commit(&mut self, commit: Option<String>) {
        self.pull_code.menu = None;
        let Some((_, code)) = self.pull_code_mut() else {
            return;
        };
        if code.commit == commit {
            return;
        }
        code.commit = commit;
        code.folds = Folds::default();
        code.stamp = None;
        code.again = true;
        self.follow_pull_code();
    }

    /// Unchanged lines were asked for in a file of which only the patch is here: reads it.
    pub fn read_pull_context(&mut self, index: usize) {
        let Some(shown) = self.shown_pull() else {
            return;
        };
        let Some(code) = self.pull_code.code.get(&shown.key) else {
            return;
        };
        let Some(file) = code.files.get(index) else {
            return;
        };
        let mut payload = shown.payload.clone();
        if let Some(commit) = &code.commit {
            payload["commit"] = commit.as_str().into();
        }
        payload["changeType"] = change_of(&file.patch).into();
        payload["oldPath"] = file.old_path.as_ref().unwrap_or(&file.path).as_str().into();
        payload["newPath"] = file.path.as_str().into();
        let (key, path, number) = (shown.key.clone(), file.path.clone(), code.number);
        self.call(
            Call::read(context::CONTENTS, payload),
            move |main, answer| {
                // As the host sent it: white space may be hidden in what is shown.
                let source = main.pull_source_of(&key, &path);
                let Some(code) = main.pull_code.code.get_mut(&key) else {
                    return;
                };
                if code.number != number {
                    return;
                }
                let Some(index) = code.files.iter().position(|file| file.path == path) else {
                    return;
                };
                let text = answer
                    .map_err(|refusal| refusal_words(&refusal))
                    .and_then(|answer| {
                        let old = answer["oldContents"].as_str();
                        let new = answer["newContents"].as_str();
                        let (Some(old), Some(new)) = (old, new) else {
                            return Err("The server's answer could not be read.".to_owned());
                        };
                        let fits = source.is_some_and(|source| {
                            context::reproduces(&super::pull_lines::hunks(&source), old, new)
                        });
                        if fits {
                            Ok(Arc::<str>::from(new))
                        } else {
                            Err(
                                "The file has changed since this diff was read. Refresh the \
                                 page to read it again."
                                    .to_owned(),
                            )
                        }
                    });
                match text {
                    Ok(text) => {
                        code.diff.attach_file_text(index, Arc::clone(&text));
                        code.texts.insert(path, text);
                    }
                    Err(why) => {
                        code.diff.fail_file_text(index);
                        main.notify(Notice::error("Could not open the lines").text(why));
                    }
                }
            },
        );
    }

    pub fn load_withheld(&mut self, path: &str) {
        let (host, over) = (self.pull_host(), self.connection_number());
        let Some((shown, code)) = self.pull_code_mut() else {
            return;
        };
        // Before the server has dropped what it kept, it would give the old file.
        if !code.afresh {
            if code.asking.is_none() {
                self.load_pull_diff(&shown);
            }
            return;
        }
        match code.withheld.get_mut(path) {
            Some(Withheld::Loading | Withheld::Failed(Lost { asked: true, .. })) => return,
            Some(Withheld::Failed(lost)) => lost.asked = true,
            _ => {
                code.withheld.insert(path.to_owned(), Withheld::Loading);
            }
        }
        code.version += 1;
        let number = code.number;
        let payload = code::diff_payload(&shown.payload, None, code.commit.as_deref(), Some(path));
        let (key, path) = (shown.key.clone(), path.to_owned());
        self.call(Call::read(code::DIFF, payload), move |main, answer| {
            main.keeping_spoken(|main| {
                let Some(code) = main.pull_code.code.get_mut(&key) else {
                    return;
                };
                if code.number != number {
                    return;
                }
                let read = answer
                    .map_err(|refusal| Lost::of_host(&refusal, &host, over))
                    .and_then(|answer| {
                        serde_json::from_value::<code::Page>(answer).map_err(|_| {
                            let why = Unloaded::again("The server's answer could not be read.");
                            Lost::new(why, false, over)
                        })
                    });
                let read = match read {
                    Err(lost) => Withheld::Failed(lost),
                    Ok(page) => match rune_kit::diff::parse(&page.patch).into_iter().next() {
                        Some(file) if !file.hunks.is_empty() => Withheld::Read(Box::new(file)),
                        _ => Withheld::Empty,
                    },
                };
                code.withheld.insert(path, read);
                code.version += 1;
                main.follow_pull_code();
            });
        });
        self.follow_pull_code();
    }

    fn read_viewed(&mut self, shown: &Shown) {
        let Some(code) = self.pull_code.code.get_mut(&shown.key) else {
            return;
        };
        let number = code.viewed.read_asked();
        code.marks_lost = None;
        let key = shown.key.clone();
        let call = Call::read(code::FILES_VIEWED, shown.payload.clone());
        self.call(call, move |main, answer| {
            let lost = answer.as_ref().err().and_then(|one| main.lost_on(one));
            let Some(code) = main.pull_code.code.get_mut(&key) else {
                return;
            };
            code.marks_lost = lost;
            match answer {
                Ok(answer) => {
                    if code.viewed.read(number, &answer) {
                        code.viewed_error = None;
                    } else {
                        code.viewed_error = Some("The answer could not be read.".to_owned());
                    }
                }
                Err(refusal) => code.viewed_error = Some(refusal_words(&refusal)),
            }
            code.version += 1;
            main.follow_pull_code();
        });
    }

    /// The "viewed" box of a file. With Shift it takes the files from the one pressed last.
    pub fn toggle_viewed(&mut self, path: &str, range: bool) {
        let expanded = self.changes.expanded_by_default();
        let Some((shown, code)) = self.pull_code_mut() else {
            return;
        };
        let at = |path: &str| code.files.iter().position(|file| file.path == path);
        let Some(index) = at(path) else {
            return;
        };
        let viewed = !code.viewed.is_viewed(path);
        let from = if range {
            code.marked.as_deref().and_then(at).unwrap_or(index)
        } else {
            index
        };
        code.marked = Some(path.to_owned());
        let whole = code.commit.is_none();
        for file in &code.files[from.min(index)..=from.max(index)] {
            // A commit's diff names that commit's version of the file, not the head's.
            let revision = file.revision.clone().filter(|_| whole);
            code.viewed.press(&file.path, viewed, revision);
            let decided = code.folds.decided(file.test, !expanded);
            code.folds
                .choose(&file.path, file.test, decided.then_some(viewed));
        }
        code.version += 1;
        self.write_viewed(&shown);
        self.follow_pull_code();
    }

    /// Sends what was pressed, one write at a time.
    fn write_viewed(&mut self, shown: &Shown) {
        let Some(code) = self.pull_code.code.get_mut(&shown.key) else {
            return;
        };
        let Some(presses) = code.viewed.take() else {
            return;
        };
        let payload = code::set_payload(&shown.payload, &presses);
        let shown = shown.clone();
        let call = Call::change(code::SET_FILES_VIEWED, payload);
        self.call(call, move |main, answer| {
            let Some(code) = main.pull_code.code.get_mut(&shown.key) else {
                return;
            };
            let refused = answer.err();
            code.viewed.wrote(refused.is_none());
            code.version += 1;
            if let Some(refusal) = refused {
                let title = if refusal.tag == NOT_REACHED && !refusal.never_sent() {
                    "No answer came; the files may have been marked"
                } else {
                    "Could not update viewed files"
                };
                main.notify(Notice::error(title).text(refusal_words(&refusal)));
            }
            main.read_viewed(&shown);
            main.write_viewed(&shown);
            main.follow_pull_code();
        });
    }

    pub fn toggle_pull_file(&mut self, index: usize) {
        let Some((_, code)) = self.pull_code_mut() else {
            return;
        };
        let Some(file) = code.files.get(index) else {
            return;
        };
        code.folds.choose(&file.path, file.test, Some(!file.folded));
        code.version += 1;
        self.follow_pull_code();
    }

    /// Folds every file, or opens every one if all are folded.
    pub fn toggle_all_pull_files(&mut self) {
        self.pull_code.more = false;
        let hide = self.hide_tests();
        let Some((_, code)) = self.pull_code_mut() else {
            return;
        };
        let folded = !code.files.iter().all(|file| file.folded);
        let shown: Vec<String> = { code.files.iter() }
            .filter(|file| file.test)
            .map(|file| file.path.clone())
            .collect();
        code.folds.all(folded, hide.then_some(shown.as_slice()));
        code.version += 1;
        self.follow_pull_code();
    }

    /// Whether test files are left out of the changes: of a thread and of a pull request, and kept.
    #[must_use]
    pub fn hide_tests(&self) -> bool {
        self.device().on(HIDE_TESTS)
    }

    pub fn toggle_hide_tests(&mut self) {
        self.pull_code.more = false;
        self.keep_preference(HIDE_TESTS, Value::Bool(!self.hide_tests()));
        if let Some((_, code)) = self.pull_code_mut() {
            code.version += 1;
        }
        self.follow_pull_code();
        // The changes panel of a thread goes by the same setting.
        self.every_pane(Self::follow_diff);
    }

    #[must_use]
    pub fn pull_code_wraps(&self) -> bool {
        self.pull_code.wrap.unwrap_or(!self.changes.unwrapped)
    }

    #[must_use]
    pub fn pull_code_shows_spaces(&self) -> bool {
        self.pull_code.spaces.unwrap_or(self.changes.spaces)
    }

    pub fn toggle_pull_wrap(&mut self) {
        self.pull_code.more = false;
        self.pull_code.wrap = Some(!self.pull_code_wraps());
        self.follow_pull_code();
    }

    pub fn toggle_pull_spaces(&mut self) {
        self.pull_code.more = false;
        self.pull_code.spaces = Some(!self.pull_code_shows_spaces());
        if let Some((_, code)) = self.pull_code_mut() {
            code.version += 1;
        }
        self.follow_pull_code();
    }

    /// The lines of the list beside the diff.
    #[must_use]
    pub fn pull_tree(&self) -> Vec<tree::Line> {
        let files = self.pull_code().map_or(&[][..], Code::files);
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        tree::lines(&paths, &self.pull_code.closed)
    }

    #[must_use]
    pub fn pull_picked(&self) -> Option<&str> {
        self.pull_code.picked.as_deref()
    }

    pub fn toggle_pull_folder(&mut self, path: &str) {
        if !self.pull_code.closed.remove(path) {
            self.pull_code.closed.insert(path.to_owned());
        }
    }

    #[must_use]
    pub fn some_pull_folder_closed(&self) -> bool {
        let files = self.pull_code().map_or(&[][..], Code::files);
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        let folders = tree::folders(&paths);
        { folders.iter() }.any(|folder| self.pull_code.closed.contains(folder))
    }

    pub fn toggle_all_pull_folders(&mut self) {
        let open = self.some_pull_folder_closed();
        let files = self.pull_code().map_or(&[][..], Code::files);
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        for folder in tree::folders(&paths) {
            if open {
                self.pull_code.closed.remove(&folder);
            } else {
                self.pull_code.closed.insert(folder);
            }
        }
    }

    /// A file that another tab leads to: marked in the list and opened, now or once it is read.
    pub(super) fn show_pull_path(&mut self, path: &str) {
        self.pull_code.picked = Some(path.to_owned());
        if let Some((_, code)) = self.pull_code_mut() {
            code.folds.choose(path, code::is_test(path), Some(false));
            code.version += 1;
        }
        self.follow_pull_code();
    }

    /// A file picked in the list is opened and brought to the top of the diff.
    pub fn pick_pull_file(&mut self, index: usize, tx: &mut Tx) {
        let Some(file) = self.pull_code().and_then(|code| code.files.get(index)) else {
            return;
        };
        let (path, folded) = (file.path.clone(), file.folded);
        self.pull_code.picked = Some(path);
        if folded {
            self.toggle_pull_file(index);
        }
        if let Some((_, code)) = self.pull_code_mut() {
            code.diff.scroll_to_file(index, tx);
        }
    }

    /// Makes the list of files from the pages read, and gives it to the view.
    fn draw_pull_code(&mut self) {
        let Some(shown) = self.shown_pull() else {
            return;
        };
        let (spaces, hide, split, wrap, expanded) = (
            self.pull_code_shows_spaces(),
            // The guide quotes tests too.
            self.hide_tests() && self.pull_tab() != Tab::Guide,
            self.changes.split,
            self.pull_code_wraps(),
            self.changes.expanded_by_default(),
        );
        let Some(code) = self.pull_code.code.get_mut(&shown.key) else {
            return;
        };
        let mode = if split {
            DiffMode::Split
        } else {
            DiffMode::Unified
        };
        let drawn = Some((code.version, expanded, hide));
        if code.drawn == drawn {
            code.diff.set_mode(mode);
            code.diff.set_wrap(wrap);
            return;
        }
        let mut stats = HashMap::new();
        for one in code.slices.iter().flat_map(|(_, p)| &p.omitted_file_stats) {
            stats.insert(one.path.clone(), (one.additions, one.deletions));
        }
        let mut revisions = HashMap::new();
        let mut parsed = Vec::new();
        for (_, page) in &code.slices {
            revisions.extend(code::revisions(&page.patch));
            parsed.extend(rune_kit::diff::parse(&page.patch));
        }
        let order = ordered(&parsed);
        let mut parsed: Vec<Option<FileDiff>> = parsed.into_iter().map(Some).collect();
        let mut files = Vec::new();
        code.hidden_tests = 0;
        for at in order {
            let Some(mut patch) = parsed.get_mut(at).and_then(Option::take) else {
                continue;
            };
            let path = patch.path().to_owned();
            let test = code::is_test(&path);
            let linked = code.revealed.as_deref();
            if hide && test && !linked.is_some_and(|d| code::link::names(d, &path)) {
                code.hidden_tests += 1;
                continue;
            }
            let (mut additions, mut deletions) =
                (patch.additions() as u64, patch.deletions() as u64);
            if additions == 0
                && deletions == 0
                && let Some(withheld) = stats.get(&path)
            {
                (additions, deletions) = *withheld;
            }
            if let Some(Withheld::Read(whole)) = code.withheld.get(&path)
                && patch.hunks.is_empty()
            {
                patch = (**whole).clone();
            } else if !spaces {
                patch = without_spaces(patch);
            }
            let stale = code.viewed.is_stale(&path);
            let viewed = code.viewed.is_viewed(&path) && !stale;
            let folded = code.folds.folded(&path, test, viewed, !expanded);
            files.push(File {
                old_path: patch.old_path.clone().filter(|old| *old != path),
                change: change_of(&patch),
                revision: revisions.get(&path).cloned(),
                additions,
                deletions,
                test,
                folded,
                path,
                patch,
            });
        }
        let diff = &mut code.diff;
        diff.set_files(files.iter().map(|file| file.patch.clone()).collect());
        diff.set_mode(mode);
        diff.set_wrap(wrap);
        diff.set_unknown_rest(true);
        diff.clear_attached_texts();
        for (index, file) in files.iter().enumerate() {
            diff.set_collapsed(index, file.folded);
            if let Some(text) = code.texts.get(&file.path) {
                diff.attach_file_text(index, Arc::clone(text));
            }
        }
        code.files = files;
        code.drawn = drawn;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_of_white_space_alone_is_no_change() {
        let patch = "diff --git a/a b/a\nindex 1..2 100644\n--- a/a\n+++ b/a\n@@ -1,3 +1,3 @@\n \
                     one\n-two\n-three\n+  two\n+four\n";
        let file = rune_kit::diff::parse(patch).remove(0);
        let shown = without_spaces(file);
        let kinds: Vec<_> = { shown.hunks[0].lines.iter() }
            .map(|line| (line.kind, line.text.trim_end().to_owned()))
            .collect();
        assert_eq!(
            kinds,
            [
                (LineKind::Context, "one".to_owned()),
                (LineKind::Context, "  two".to_owned()),
                (LineKind::Removed, "three".to_owned()),
                (LineKind::Added, "four".to_owned()),
            ]
        );
    }
}
