//! What is written and not sent, as the thread list shows it (`sidebar/SidebarDraftBlock.tsx` and
//! the mark of a thread's row): the new threads something is in, throwing that away, and the way
//! back (`lib/discardComposerDraft.ts`).
//!
//! Throwing away deletes what a person wrote. It is moved here, whole, for as long as the message
//! that says so stands; nothing else of any thread is touched.

use rune::PointerPress;
use talia_native_client::glance::drafts::{has_content, preview};
use talia_native_client::places::files::{File, Upload};
use talia_native_client::review::Record;
use talia_native_client::send::Picture;

use super::{Draft, Stage};
use crate::app::Main;
use crate::app::notices::Notice;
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
    discarded: Vec<Discarded>,
    /// The message that offers the way back.
    notice: Option<u64>,
    menu: Option<DraftMenu>,
}

/// What was thrown away of one thread.
struct Discarded {
    thread: String,
    words: String,
    pictures: Vec<Picture>,
    files: Vec<File>,
    comments: Vec<Record>,
    doubt: Option<String>,
    new: Option<New>,
}

/// The new thread itself, which goes with its words.
struct New {
    draft: Box<Draft>,
    chosen: Option<Chosen>,
    /// It was open, and is again when its way back is taken and nothing else was opened.
    open: bool,
}

impl Main {
    /// The words of the thread's own message, wherever they are: its field may hold the answer to
    /// a question or the words of a queued message.
    fn own_words(&self, thread: &str) -> String {
        let shown = self.pane_of(thread).and_then(|pane| {
            self.with_pane(pane, |main| {
                match (main.own_words_while_editing(), &main.asking) {
                    (Some(own), _) => own.to_owned(),
                    (None, Some(asking)) => asking.kept.clone(),
                    (None, None) => main.draft_words(),
                }
            })
        });
        shown.unwrap_or_else(|| self.drafts.get(thread).cloned().unwrap_or_default())
    }

    fn set_own_words(&mut self, thread: &str, words: &str) {
        if let Some(pane) = self.pane_of(thread) {
            self.in_pane(pane, |main| {
                if let Some(own) = main.kept_while_editing() {
                    words.clone_into(own);
                } else if let Some(asking) = &mut main.asking {
                    words.clone_into(&mut asking.kept);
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

    fn holds_words(&self, thread: &str) -> bool {
        has_content(&self.own_words(thread), self.attachments(thread))
    }

    /// Whether the thread's row says that something of it is not sent. The open one's does not:
    /// its field is there to see (`useThreadHasUnsentDraft`).
    #[must_use]
    pub fn unsent_mark(&self, thread: &str) -> bool {
        if self.thread_id() == Some(thread) {
            return false;
        }
        if self.pane_of(thread).is_some() {
            return self.holds_words(thread);
        }
        let words = self.drafts.get(thread).map_or("", String::as_str);
        has_content(words, self.attachments(thread))
    }

    pub(super) fn holds_content(&self, draft: &Draft) -> bool {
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

    /// The new threads that stand at the head of the list, the latest begun first.
    #[must_use]
    pub fn listed_drafts(&self) -> Vec<DraftRow> {
        let mut listed: Vec<(u64, usize, DraftRow)> = { self.threads.drafts.iter().enumerate() }
            .filter(|(_, draft)| {
                matches!(draft.stage, Stage::Writing | Stage::Asked(_))
                    && self.view.shell.thread(&draft.row.id).is_none()
                    && self.in_scope(&draft.row.project_id)
            })
            .filter_map(|(at, draft)| {
                let id = &draft.row.id;
                let open = self.thread_id() == Some(id.as_str());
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
        listed.into_iter().map(|(.., row)| row).collect()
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
        let words = self.own_words(thread);
        // The field is emptied before the pane goes, so that nothing puts the words back.
        self.set_own_words(thread, "");
        let pictures = self.field.take(thread);
        let files = self.take_files(thread);
        let comments = self.take_line_comments(thread);
        let doubt = self.doubts.remove(thread);
        if let Some(pane) = self.pane_of(thread) {
            self.in_pane(pane, |main| {
                if doubt.is_some() && main.notice == doubt {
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
        self.offer_back(Discarded {
            thread: thread.to_owned(),
            words,
            pictures,
            files,
            comments,
            doubt,
            new: new.flatten(),
        });
    }

    /// "Discarded 1 draft", and "Undo". Another one while the message stands goes with it.
    fn offer_back(&mut self, discarded: Discarded) {
        let notice = self.threads.listed.notice;
        let standing = notice.filter(|&id| self.notice_stands(id));
        if standing.is_none() {
            self.threads.listed.discarded.clear();
        }
        self.threads.listed.discarded.push(discarded);
        self.say_discarded(standing);
    }

    fn say_discarded(&mut self, standing: Option<u64>) {
        let title = match self.threads.listed.discarded.len() {
            1 => "Discarded 1 draft".to_owned(),
            count => format!("Discarded {count} drafts"),
        };
        let notice = Notice::success(title).action("Undo", Self::restore_discarded);
        let id = match standing {
            Some(id) => {
                self.replace_notice(id, notice);
                id
            }
            None => self.notify(notice),
        };
        self.threads.listed.notice = Some(id);
    }

    /// `thread.undo`: the way back, while its message stands.
    pub fn undo_discarded(&mut self) -> bool {
        let notice = self.threads.listed.notice;
        let Some(id) = notice.filter(|&id| self.notice_stands(id)) else {
            return false;
        };
        self.dismiss_notice(id);
        self.restore_discarded();
        true
    }

    fn restore_discarded(&mut self) {
        self.threads.listed.notice = None;
        let mut refused = Vec::new();
        let mut why = None;
        for one in std::mem::take(&mut self.threads.listed.discarded) {
            if let Some(reason) = self.cannot_take_back(&one) {
                why = Some(reason);
                refused.push(one);
            } else {
                self.take_back(one);
            }
        }
        if let Some(why) = why {
            self.notify(Notice::error("Failed to restore draft").text(why));
            self.threads.listed.discarded = refused;
            self.say_discarded(None);
        }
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

    fn take_back(&mut self, one: Discarded) {
        let id = one.thread;
        let started = self.view.shell.thread(&id).is_some();
        let new = one.new.filter(|_| !started);
        let open = new.as_ref().is_some_and(|new| new.open);
        if let Some(new) = new {
            self.threads.drafts.push(*new.draft);
            if let Some(chosen) = new.chosen {
                self.field.chosen.insert(id.clone(), chosen);
            }
        }
        // Where the keyboard is on it again the row says what comes back.
        self.threads.listed.arrived = None;
        self.set_own_words(&id, &one.words);
        self.field.give_back(&id, one.pictures);
        let missing: Vec<u64> = { one.files.iter() }
            .filter(|file| !matches!(file.upload, Upload::Done(_)))
            .map(|file| file.tag)
            .collect();
        self.give_files_back(&id, one.files);
        for tag in missing {
            self.upload_when_connected(id.clone(), tag);
        }
        self.restore_line_comments(&id, one.comments);
        if let Some(doubt) = one.doubt {
            self.doubts.insert(id.clone(), doubt);
        }
        if open && self.thread_id().is_none() {
            self.give_tab_to(&id);
            self.open_thread(&id);
            self.ask_refs(&id);
        } else if let Some(pane) = self.pane_of(&id) {
            self.in_pane(pane, Self::mark_line_comments);
        }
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
