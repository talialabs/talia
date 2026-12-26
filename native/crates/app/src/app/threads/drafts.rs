//! What is written and not sent, as the thread list shows it (`sidebar/SidebarDraftBlock.tsx` and
//! the mark of a thread's row): the new threads something is in, throwing that away, and the way
//! back (`lib/discardComposerDraft.ts`).
//!
//! Throwing away deletes what a person wrote. It is moved, whole, into the offer of "Undo"
//! (`app/notices/undo.rs`) and lives as long as that; nothing else of any thread is touched.

use rune::PointerPress;
use talia_native_client::glance::drafts::{has_content, preview};
use talia_native_client::places::files::{File, Upload};
use talia_native_client::review::Record;
use talia_native_client::send::Picture;
use talia_native_client::shell::ThreadRow;

use super::{Draft, Stage};
use crate::app::Main;
use crate::field::Chosen;

/// The row of a new thread that something is written in.
pub struct DraftRow {
    pub id: String,
    pub project: String,
    /// The one line it says of what is written.
    pub preview: String,
    pub open: bool,
}

/// The menu of a draft's row.
pub struct DraftMenu {
    pub thread: String,
    pub at: PointerPress,
    /// "Copy" is open.
    pub copy: bool,
}

#[derive(Default)]
pub(super) struct State {
    /// The new thread the keyboard is on, and what its row said when the keyboard came to it: the
    /// row does not change under the hand that writes, and a thread that was empty then has none.
    arrived: Option<(String, Option<String>)>,
    menu: Option<DraftMenu>,
}

/// What was thrown away of one thread.
pub(crate) struct Discarded {
    thread: String,
    words: String,
    pictures: Vec<Picture>,
    files: Vec<File>,
    comments: Vec<Record>,
    doubt: Option<String>,
    new: Option<New>,
}

impl Discarded {
    pub(crate) fn files(&self) -> &[File] {
        &self.files
    }

    /// The new thread that was thrown away, if it is this one: what is answered for it meanwhile
    /// is for its way back.
    pub(crate) fn new_thread_mut(&mut self, id: &str) -> Option<&mut Draft> {
        let new = self.new.as_mut().filter(|_| self.thread == id);
        new.map(|new| &mut *new.draft)
    }
}

/// The new thread itself, which goes with its words.
struct New {
    draft: Box<Draft>,
    chosen: Option<Chosen>,
    /// It was open, and is again when its way back is taken and nothing else was opened.
    open: bool,
}

impl Main {
    /// The words of the thread's own message, wherever they are: its field may hold the words
    /// of a queued message.
    #[must_use]
    pub fn own_words(&self, thread: &str) -> String {
        let shown = self.pane_of(thread).and_then(|pane| {
            self.with_pane(pane, |main| {
                let own = main.own_words_while_editing().map(str::to_owned);
                own.unwrap_or_else(|| main.draft_words())
            })
        });
        shown.unwrap_or_else(|| self.drafts.get(thread).cloned().unwrap_or_default())
    }

    pub(crate) fn set_own_words(&mut self, thread: &str, words: &str) {
        if let Some(pane) = self.pane_of(thread) {
            self.in_pane(pane, |main| {
                if let Some(own) = main.kept_while_editing() {
                    words.clone_into(own);
                } else {
                    main.leave_quotes();
                    main.set_draft_words(words);
                }
            });
        } else if words.is_empty() {
            self.drafts.remove(thread);
        } else {
            self.drafts.insert(thread.to_owned(), words.to_owned());
        }
    }

    /// The pictures and files that wait to go with the thread's next message.
    fn attachments(&self, thread: &str) -> usize {
        let pictures = self.field.pictures.get(thread).map_or(0, Vec::len);
        pictures + self.attached_files().get(thread).map_or(0, Vec::len)
    }

    pub(super) fn holds_words(&self, thread: &str) -> bool {
        has_content(&self.own_words(thread), self.attachments(thread))
    }

    /// Whether the thread's row says that something of it is not sent. The open one's does not:
    /// its field is there to see (`useThreadHasUnsentDraft`), unless a window of the thread, such
    /// as a file, covers the conversation. With `here` this is the server with the keyboard:
    /// elsewhere no thread is the open one, also not the one that was left open there.
    #[must_use]
    pub fn unsent_mark(&self, thread: &str, here: bool) -> bool {
        if self.pane_of(thread).is_some() {
            let open = here && self.thread_id() == Some(thread);
            return !open && self.holds_words(thread);
        }
        let words = self.drafts.get(thread).map_or("", String::as_str);
        has_content(words, self.attachments(thread))
    }

    pub(in crate::app) fn holds_content(&self, draft: &Draft) -> bool {
        draft.launching.is_some() || self.holds_words(&draft.row.id)
    }

    /// What the row of a new thread says; none where it has no row.
    fn draft_says(&self, draft: &Draft) -> Option<String> {
        let id = &draft.row.id;
        let (mut words, mut count) = (self.own_words(id), self.attachments(id));
        // What it was asked for with, while no answer says that it was started.
        if let Some(asked) = &draft.launching
            && !has_content(&words, count)
        {
            words.clone_from(&asked.text);
            count = asked.pictures.len() + asked.files.len();
        }
        let terminal = self.terminal_label(id);
        (has_content(&words, count) || terminal.is_some())
            .then(|| preview(&words, count, terminal.as_deref()))
    }

    /// The row of a new thread, for its card.
    pub(crate) fn draft_thread(&self, id: &str) -> Option<&ThreadRow> {
        self.threads.find(id).map(|draft| &draft.row)
    }

    /// The new threads that stand at the head of the list, the latest begun first.
    #[must_use]
    pub fn listed_drafts(&self) -> Vec<DraftRow> {
        self.drafts_begun(true)
            .into_iter()
            .map(|(_, row)| row)
            .collect()
    }

    /// The same, each with when it was begun. With `here` this is the server with the keyboard:
    /// elsewhere no draft is the open one.
    pub(crate) fn drafts_begun(&self, here: bool) -> Vec<(u64, DraftRow)> {
        let mut listed: Vec<(u64, usize, DraftRow)> = { self.threads.drafts.iter().enumerate() }
            .filter(|(_, draft)| {
                matches!(draft.stage, Stage::Writing | Stage::Asked(_))
                    && self.view.shell.thread(&draft.row.id).is_none()
                    && self.in_scope(&draft.row.project_id)
            })
            .filter_map(|(at, draft)| {
                let id = &draft.row.id;
                let open = here && self.thread_id() == Some(id.as_str());
                let says = match &self.threads.listed.arrived {
                    Some((of, says)) if open && of == id => says.clone(),
                    _ => self.draft_says(draft),
                };
                let row = DraftRow {
                    id: id.clone(),
                    project: draft.row.project_id.clone(),
                    preview: says?,
                    open,
                };
                Some((draft.begun, at, row))
            })
            .collect();
        listed.sort_by_key(|(begun, at, _)| std::cmp::Reverse((*begun, *at)));
        { listed.into_iter() }
            .map(|(begun, _, row)| (begun, row))
            .collect()
    }

    /// The keyboard goes to another server: when it is back, the row says what is written by then.
    /// The menu of a row is not left open.
    pub(in crate::app) fn leave_draft_row(&mut self) {
        self.threads.listed = State::default();
    }

    /// Keeps what the open new thread's row says from when the keyboard came to it.
    pub(crate) fn drafts_tick(&mut self) {
        let open = self.thread_id();
        let of = self.threads.listed.arrived.as_ref().map(|(of, _)| of);
        if of.map(String::as_str) == open {
            return;
        }
        let arrived = open
            .and_then(|id| self.threads.find(id))
            .map(|draft| (draft.row.id.clone(), self.draft_says(draft)));
        self.threads.listed.arrived = arrived;
    }

    /// "Discard draft": of a new thread, the thread with all that is in it; of another, what is
    /// written and attached. The model and access chosen for it stay.
    pub fn discard_draft(&mut self, thread: &str) {
        self.threads.listed.menu = None;
        let started = self.view.shell.thread(thread).is_some();
        let new = self.threads.find(thread).filter(|_| !started);
        // One that the server is being asked to start is not thrown away.
        if new.is_some_and(|draft| matches!(draft.stage, Stage::Sending(_) | Stage::Started)) {
            return;
        }
        let new = new.is_some();
        if !new && !self.holds_words(thread) {
            return;
        }
        let open = self.thread_id() == Some(thread);
        self.drop_recording_of(thread);
        let words = self.own_words(thread);
        // The field is emptied before the pane goes, so that nothing puts the words back.
        self.set_own_words(thread, "");
        self.forget_coming(thread);
        let pictures = self.field.take(thread);
        let files = self.take_files(thread);
        let comments = self.take_line_comments(thread, &words);
        let doubt = self.doubts.remove(thread);
        self.forget_gone_draft(thread);
        if let Some(pane) = self.pane_of(thread) {
            self.in_pane(pane, |main| {
                let line = main.notice.as_ref();
                if (doubt.as_ref())
                    .is_some_and(|doubt| line.is_some_and(|line| line.contains(doubt)))
                {
                    main.notice = None;
                }
                main.mark_line_comments();
            });
        }
        let new = new.then(|| {
            let chosen = self.field.chosen.remove(thread);
            self.close_thread_tab(thread, |main| {
                main.new_tab();
                main.leave_thread();
            });
            let drafts = &mut self.threads.drafts;
            let at = drafts.iter().position(|draft| draft.row.id == thread);
            at.map(|at| New {
                draft: Box::new(drafts.remove(at)),
                chosen,
                open,
            })
        });
        let kept = Discarded {
            thread: thread.to_owned(),
            words,
            pictures,
            files,
            comments,
            doubt,
            new: new.flatten(),
        };
        self.offer_draft_back(thread, kept);
        // Nothing else looks whether a server that is out of sight has something to write.
        self.keep_unsent();
    }

    fn cannot_take_back(&self, one: &Discarded) -> Option<&'static str> {
        let id = &one.thread;
        let has = self.view.shell.thread(id).is_some();
        match &one.new {
            None if !has => Some("The thread is gone."),
            // A thread that was started meanwhile takes the words; else it needs its project.
            Some(new) if !has && self.project(&new.draft.row.project_id).is_none() => {
                Some("The project is gone.")
            }
            _ if self.holds_words(id) => Some("The draft has new content."),
            _ => None,
        }
    }

    /// Puts back what was thrown away, or says why not and hands it back.
    pub(crate) fn take_back_draft(
        &mut self,
        one: Box<Discarded>,
    ) -> Result<(), (&'static str, Box<Discarded>)> {
        if let Some(why) = self.cannot_take_back(&one) {
            return Err((why, one));
        }
        let one = *one;
        let id = one.thread;
        let started = self.view.shell.thread(&id).is_some();
        // A thread whose start was never answered comes back even so: what was asked for is
        // then taken out of its words, as it would have been.
        let new = one
            .new
            .filter(|new| !started || new.draft.unconfirmed.is_some());
        let open = new.as_ref().is_some_and(|new| new.open);
        let writes = new.is_some() && !started;
        if let Some(mut new) = new {
            // What was asked of another machine for it ended as it was thrown away.
            new.draft.route.preparing = false;
            self.threads.drafts.push(*new.draft);
            if let Some(chosen) = new.chosen {
                self.field.chosen.insert(id.clone(), chosen);
            }
        }
        // Where the keyboard is on it again the row says what comes back.
        self.threads.listed.arrived = None;
        self.set_own_words(&id, &one.words);
        self.field.give_back(&id, one.pictures);
        // Those the server does not have go up again under a new tag, so that a late answer to
        // the upload from before says nothing of this one. The others keep theirs, which is how
        // a launch without an answer knows them.
        let mut files = one.files;
        let mut missing = Vec::new();
        for file in &mut files {
            if !matches!(file.upload, Upload::Done(_)) {
                // What that one left on the server, or still brings, is not to stay.
                self.release_sent_anew(std::slice::from_ref(file));
                self.tag_files(std::slice::from_mut(file));
                missing.push(file.tag);
            }
        }
        self.give_files_back(&id, files);
        for tag in missing {
            self.upload_when_connected(id.clone(), tag);
        }
        self.restore_line_comments(&id, one.comments);
        if let Some(doubt) = one.doubt {
            self.doubts.insert(id.clone(), doubt);
        }
        if started {
            self.settle_unanswered();
        }
        // Its folder's branches may have been answered while it was away.
        if writes {
            self.ask_refs(&id);
        }
        if open && !started && self.thread_id().is_none() {
            self.give_tab_to(&id);
            self.open_thread(&id);
        } else if let Some(pane) = self.pane_of(&id) {
            self.in_pane(pane, Self::mark_line_comments);
        }
        self.keep_unsent();
        Ok(())
    }

    pub fn open_draft_row_menu(&mut self, thread: &str, at: PointerPress) {
        self.threads.menu = None;
        self.close_row_menu();
        self.close_menu();
        self.threads.listed.menu = Some(DraftMenu {
            thread: thread.to_owned(),
            at,
            copy: false,
        });
    }

    #[must_use]
    pub fn draft_row_menu(&self) -> Option<&DraftMenu> {
        self.threads.listed.menu.as_ref()
    }

    pub fn show_draft_copy(&mut self, open: bool) {
        if let Some(menu) = &mut self.threads.listed.menu {
            menu.copy = open;
        }
    }

    pub fn close_draft_row_menu(&mut self) {
        self.threads.listed.menu = None;
    }

    /// The project of a new thread.
    #[must_use]
    pub fn thread_project(&self, thread: &str) -> Option<String> {
        let draft = self.threads.find(thread)?;
        Some(draft.row.project_id.clone())
    }

    /// Where the new thread will work, and the branch chosen for it, for "Copy".
    #[must_use]
    pub fn draft_places(&self, thread: &str) -> (Option<String>, Option<String>) {
        let Some(draft) = self.threads.find(thread) else {
            return (None, None);
        };
        let path = { draft.worktree.clone() }.or_else(|| {
            let project = self.project(&draft.row.project_id)?;
            Some(project.workspace_root)
        });
        let branch = draft.base().map(|base| base.name.clone());
        (path.filter(|path| !path.is_empty()), branch)
    }
}
