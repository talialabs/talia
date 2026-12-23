//! A link to a file or lines of the shown pull request's diff is followed in the Code tab.

use rune::Tx;
use rune_kit::diff::{DiffState, LineKind, LineRange, LineRef, Side};
use talia_native_client::pull_code::link::{self, Anchor, Range};

use super::Tab;
use crate::app::Main;
use crate::app::pull_lines::line;

impl Main {
    /// Whether the link points into the diff of the pull request shown. Then the Code tab is
    /// opened, and [`Main::answer_pull_reveal`] goes to the file once it is read.
    pub fn reveal_pull_link(&mut self, url: &str) -> bool {
        let Some(shown) = self.shown_pull() else {
            return false;
        };
        let detail = self.pull_page().and_then(|page| page.detail.as_ref());
        let of_this = detail.is_some_and(|detail| {
            let rest = url.strip_prefix(detail.url.as_str());
            detail.capabilities.diff && rest.is_some_and(|rest| rest.starts_with(['/', '?', '#']))
        });
        let Some(anchor) = link::parse(url).filter(|_| of_this) else {
            return false;
        };
        self.choose_pull_tab(Tab::Code);
        self.pull_code.reveal = None;
        let Anchor::File { digest, .. } = anchor else {
            return true;
        };
        // A commit that is not among the pull request's is not asked for.
        let commit = link::commit(url)
            .filter(|id| self.pull_commits().iter().any(|commit| commit.oid == *id));
        self.choose_pull_commit(commit);
        let code = self.pull_code.code.entry(shown.key.clone()).or_default();
        // Shown even while test files are hidden.
        code.revealed = Some(digest);
        code.version += 1;
        self.pull_code.reveal = Some((shown.key, url.to_owned()));
        self.follow_pull_code();
        true
    }

    /// Scrolls to the file of the last link followed, reading more pages until it is there.
    /// True when there is something new to draw.
    pub fn answer_pull_reveal(&mut self, tx: &mut Tx) -> bool {
        let Some((key, url)) = self.pull_code.reveal.clone() else {
            return false;
        };
        if self.shown_pull().is_none_or(|shown| shown.key != key) {
            return false;
        }
        let Some(Anchor::File { digest, range }) = link::parse(&url) else {
            self.pull_code.reveal = None;
            return false;
        };
        if self.pull_tab() != Tab::Code {
            self.pull_code.reveal = None;
            return false;
        }
        let Some(code) = self.pull_code.code.get(&key) else {
            return false;
        };
        if code.error.is_some() {
            self.pull_code.reveal = None;
            return false;
        }
        if code.again || code.loading() || code.asking.is_some() {
            return false;
        }
        self.draw_pull_code();
        let Some(code) = self.pull_code.code.get_mut(&key) else {
            return false;
        };
        let found = { code.files.iter() }.position(|file| link::names(&digest, &file.path));
        let Some(index) = found else {
            if code.next_cursor().is_some() {
                self.load_more_pull_diff();
            } else {
                self.pull_code.reveal = None;
            }
            return true;
        };
        self.pull_code.reveal = None;
        let file = &code.files[index];
        if file.folded {
            code.folds.choose(&file.path, file.test, Some(false));
            code.version += 1;
            self.draw_pull_code();
        }
        let Some(code) = self.pull_code.code.get_mut(&key) else {
            return false;
        };
        let at = range.map(|range| lines(&code.files[index].patch.hunks, range));
        go(&mut code.diff, index, at, tx);
        true
    }
}

/// GitLab's old counter names the line only when that old line was removed.
fn lines(hunks: &[rune_kit::diff::Hunk], range: Range) -> (LineRef, LineRef) {
    let removed = range.old_line.filter(|&old| {
        hunks.iter().any(|hunk| {
            { hunk.lines.iter() }.any(|one| one.kind == LineKind::Removed && one.old == Some(old))
        })
    });
    match removed {
        Some(old) => (LineRef::new(Side::Old, old), LineRef::new(Side::Old, old)),
        None => (line(range.start), line(range.end)),
    }
}

/// To the file, and to its line where that is one of the diff's.
fn go(diff: &mut DiffState, file: usize, at: Option<(LineRef, LineRef)>, tx: &mut Tx) {
    diff.scroll_to_file(file, tx);
    if let Some((start, end)) = at {
        diff.set_selection(Some(LineRange { file, start, end }));
        diff.scroll_to_line(file, start, tx);
    }
}
