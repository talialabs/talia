//! A thread from a pull request: the dialog's state, the requests the list of refs offers, and
//! what a checkout gives the new thread (`PullRequestThreadDialog`, `usePullRequestDraftThread`).

use std::collections::HashMap;

use rune::{TextEdit, WakeKey};
use talia_native_client::Call;
use talia_native_client::commits::{Term, refusal_words};
use talia_native_client::pull_list::{Entry, LIST};
use talia_native_client::starts::pull::{self, Found, Prepared};
use talia_native_client::threads::{Mode, Ref};
use talia_native_client::time::Millis;

use crate::app::Main;
use crate::app::notices::Notice;
use crate::app::threads::Stage;

/// The wake of the field's wait.
pub(crate) const WAKE: WakeKey = WakeKey::new(38);
/// How long the field rests before its reference is resolved.
const DEBOUNCE_MS: Millis = 450;

#[derive(Default)]
pub struct Pulls {
    /// By the new thread each was opened for.
    dialogs: HashMap<String, Dialog>,
    /// What a request resolved to, by the folder and the reference.
    found: HashMap<(String, String), Found>,
    /// The open requests of a project, for its list of refs.
    open: Option<(String, Vec<Entry>)>,
    /// How many dialogs and checkouts there were: an answer for one that is over is let go.
    opened: u64,
    /// The checkout that each new thread waits for, the last one asked for it
    /// (`trackPendingDraftCheckout`).
    running: HashMap<String, Running>,
}

struct Running {
    number: u64,
    /// The message over the window that says it, for a link's checkout: put away, the checkout
    /// is let go.
    said: Option<u64>,
}

const MOVED: &str = "Draft changed while preparing this message. Review it and send again.";

pub struct Dialog {
    number: u64,
    cwd: String,
    pub field: TextEdit,
    /// What the field held when it was last looked at.
    seen: String,
    /// The field was typed in, so what is wrong with it is said.
    pub dirty: bool,
    /// When the field's reference is taken up.
    due: Option<Millis>,
    /// The reference that is resolved, or being resolved.
    settled: Option<String>,
    asking: bool,
    /// Why it could not be resolved.
    failed: Option<String>,
    /// A checkout runs: in a new worktree or not.
    pub preparing: Option<bool>,
    /// Why a reference could not be checked out.
    refused: Option<(String, String)>,
}

impl Dialog {
    /// The project's folder, where the request is looked up.
    #[must_use]
    pub fn cwd(&self) -> &str {
        &self.cwd
    }
}

/// What the dialog shows of its reference.
pub struct Shown<'a> {
    /// The field's text as a reference.
    pub reference: Option<String>,
    pub found: Option<&'a Found>,
    pub resolving: bool,
    /// Why the checkout or the resolution failed.
    pub refusal: Option<&'a str>,
}

impl Pulls {
    /// The dialog of that number, which an answer is for.
    fn numbered(&mut self, number: u64) -> Option<&mut Dialog> {
        self.dialogs.values_mut().find(|one| one.number == number)
    }

    /// What a dialog shows.
    #[must_use]
    pub fn shown<'a>(&'a self, dialog: &'a Dialog) -> Shown<'a> {
        let reference = pull::reference(&dialog.field.text);
        let found = reference.as_ref().and_then(|one| {
            let at = (dialog.cwd.clone(), one.clone());
            self.found.get(&at)
        });
        let resolving = reference.is_some()
            && found.is_none()
            && (dialog.due.is_some() || dialog.settled != reference || dialog.asking);
        let refused = dialog.refused.as_ref();
        let refused = refused.filter(|(of, _)| Some(of) == reference.as_ref());
        let failed = dialog.failed.as_deref();
        let refusal = refused
            .map(|(_, why)| why.as_str())
            .or_else(|| failed.filter(|_| !resolving && found.is_none()));
        Shown {
            reference,
            found,
            resolving,
            refusal,
        }
    }
}

impl Main {
    /// The dialog of the new thread that is open. That of another one waits there, with what was
    /// typed; upstream closes it (`useThreadOverlay` in `ChatOverlayHosts.tsx`).
    #[must_use]
    pub fn checkout_dialog(&self) -> Option<&Dialog> {
        self.starts.pulls.dialogs.get(self.thread_id()?)
    }

    pub fn checkout_dialog_mut(&mut self) -> Option<&mut Dialog> {
        let draft = self.thread_id()?.to_owned();
        self.starts.pulls.dialogs.get_mut(&draft)
    }

    /// Opens the dialog for the new thread that is open, with what was picked or typed in its list
    /// of refs.
    pub fn open_checkout(&mut self, initial: &str) {
        let Some(draft) = self.new_draft().filter(|one| one.stage == Stage::Writing) else {
            return;
        };
        let (id, cwd) = (draft.row.id.clone(), draft.row.root.clone());
        self.threads.menu = None;
        self.starts.pulls.opened += 1;
        let mut field = TextEdit::new(initial);
        field.set_selection(0, initial.len());
        let dialog = Dialog {
            number: self.starts.pulls.opened,
            cwd: cwd.clone(),
            field,
            seen: initial.to_owned(),
            dirty: false,
            due: None,
            settled: None,
            asking: false,
            failed: None,
            preparing: None,
            refused: None,
        };
        self.starts.pulls.dialogs.insert(id, dialog);
        // What it was opened with does not wait.
        self.settle_checkout();
        // The dialog's words are the forge's.
        self.ask_folder(cwd);
    }

    /// Closes the dialog, unless a checkout runs. Says whether it is closed.
    pub fn close_checkout(&mut self) -> bool {
        let dialog = self.checkout_dialog();
        if dialog.is_some_and(|dialog| dialog.preparing.is_some()) {
            return false;
        }
        if let Some(draft) = self.thread_id().map(str::to_owned) {
            self.starts.pulls.dialogs.remove(&draft);
        }
        true
    }

    /// Takes up what was typed once it has rested. Says whether that changed anything, and when to
    /// look again.
    pub(crate) fn checkout_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let Some(dialog) = self.checkout_dialog_mut() else {
            return (false, None);
        };
        if dialog.field.text != dialog.seen {
            dialog.seen.clone_from(&dialog.field.text);
            dialog.dirty = true;
            dialog.due = Some(now.saturating_add(DEBOUNCE_MS));
        }
        if dialog.due.is_some_and(|due| due <= now) {
            self.settle_checkout();
            return (true, None);
        }
        (false, dialog.due)
    }

    /// Resolves the field's reference, if it has one and it is not known yet.
    fn settle_checkout(&mut self) {
        let Some(draft) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let pulls = &mut self.starts.pulls;
        let Some(dialog) = pulls.dialogs.get_mut(&draft) else {
            return;
        };
        let reference = pull::reference(&dialog.field.text);
        dialog.due = None;
        dialog.settled.clone_from(&reference);
        dialog.asking = false;
        dialog.failed = None;
        let Some(reference) = reference else {
            return;
        };
        let at = (dialog.cwd.clone(), reference);
        if pulls.found.contains_key(&at) {
            return;
        }
        dialog.asking = true;
        let number = dialog.number;
        let call = Call::read("git.resolvePullRequest", pull::resolve(&at.0, &at.1));
        self.call(call, move |main, answer| {
            let pulls = &mut main.starts.pulls;
            let failed = match answer.map(|answer| Found::read(&answer)) {
                Ok(Some(found)) => {
                    pulls.found.insert(at.clone(), found);
                    None
                }
                Ok(None) => Some("The server's answer names no pull request.".to_owned()),
                Err(refusal) => Some(refusal_words(&refusal)),
            };
            let dialog = pulls.numbered(number);
            if let Some(dialog) = dialog.filter(|one| one.settled.as_ref() == Some(&at.1)) {
                dialog.asking = false;
                dialog.failed = failed;
            }
        });
    }

    /// Checks the request out, in a new worktree or in the project's folder, once.
    pub fn confirm_checkout(&mut self, worktree: bool) {
        let Some(dialog) = self.checkout_dialog() else {
            return;
        };
        let shown = self.starts.pulls.shown(dialog);
        let (reference, known) = (shown.reference, shown.found.is_some());
        let Some(draft) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(dialog) = self.starts.pulls.dialogs.get_mut(&draft) else {
            return;
        };
        if dialog.preparing.is_some() {
            return;
        }
        let Some(reference) = reference else {
            dialog.dirty = true;
            return;
        };
        if !known {
            return;
        }
        dialog.preparing = Some(worktree);
        dialog.refused = None;
        let (number, cwd) = (dialog.number, dialog.cwd.clone());
        let run = self.begin_checkout(&draft, None);
        let payload = pull::prepare(&cwd, &reference, worktree, &draft);
        let forge = self.starts.folders.get(&cwd);
        let forge = forge.and_then(|one| one.provider.as_ref());
        let forge = forge.map(|(kind, name)| (kind.as_str(), name.as_str()));
        let (_, term) = pull::presentation(&reference, forge);
        // The draft may have been told something else by then.
        self.drop_picks();
        let call = Call::change("git.preparePullRequestThread", payload);
        self.call(call, move |main, answer| {
            let current = main.end_checkout(&draft, run);
            let seen = main.is_in_sight(&draft);
            let dialog = main.starts.pulls.numbered(number);
            let refusal = match answer.map(|answer| Prepared::read(&answer)) {
                Ok(Some(prepared)) => {
                    if dialog.is_some() {
                        main.starts.pulls.dialogs.remove(&draft);
                    }
                    // A later checkout of the same thread has the last word.
                    if current {
                        main.release_held(&draft);
                        main.checked_out(&draft, prepared, term);
                    }
                    return;
                }
                Ok(None) => "The server's answer names no branch.".to_owned(),
                Err(refusal) => refusal_words(&refusal),
            };
            let waits = dialog.is_some();
            if let Some(dialog) = dialog {
                dialog.preparing = None;
                dialog.refused = Some((reference, refusal.clone()));
            }
            // Nobody sees the dialog of a thread that is not open.
            if !(waits && seen) {
                main.notify(Notice::error("Failed to prepare the thread.").text(refusal));
            }
        });
    }

    /// A checkout for the new thread begins. One that ran before changes nothing any more.
    pub(in crate::app) fn begin_checkout(&mut self, draft: &str, said: Option<u64>) -> u64 {
        let before = self.starts.pulls.running.get(draft);
        if let Some(said) = before.and_then(|one| one.said) {
            self.notices.stack.remove(said);
        }
        self.cancel_held(draft);
        // Another request is checked out into it: the dialog that waits there is about the last one.
        if said.is_some() {
            self.starts.pulls.dialogs.remove(draft);
        }
        self.starts.pulls.opened += 1;
        let number = self.starts.pulls.opened;
        let running = Running { number, said };
        self.starts.pulls.running.insert(draft.to_owned(), running);
        number
    }

    pub(in crate::app) fn awaits_checkout(&self, draft: &str) -> bool {
        self.starts.pulls.running.contains_key(draft)
    }

    /// Whether the new thread still waits for a checkout: not for one whose message the person
    /// put away.
    pub(in crate::app) fn checkout_runs(&mut self, draft: &str) -> bool {
        let Some(said) = self.starts.pulls.running.get(draft).map(|one| one.said) else {
            return false;
        };
        said.is_none_or(|said| self.has_notice(said))
    }

    /// A checkout answered. False where the thread waits for another one or for none, and its
    /// answer is to change nothing.
    pub(in crate::app) fn end_checkout(&mut self, draft: &str, number: u64) -> bool {
        let running = self.starts.pulls.running.get(draft);
        if running.is_none_or(|one| one.number != number) {
            return false;
        }
        let running = self.starts.pulls.running.remove(draft);
        let said = running.and_then(|one| one.said);
        if said.is_some_and(|said| self.notices.stack.remove(said).is_none()) {
            self.cancel_held(draft);
            return false;
        }
        true
    }

    /// The new thread goes to another project or machine: what is checked out for it where it
    /// was is not for it, and a send that waited does not go.
    pub(in crate::app) fn leave_checkout(&mut self, draft: &str) {
        let Some(running) = self.starts.pulls.running.remove(draft) else {
            return;
        };
        if let Some(said) = running.said {
            self.notices.stack.remove(said);
        }
        if self.holds_send_of(draft) {
            self.cancel_held(draft);
            self.notice = Some(MOVED.into());
        }
    }

    /// The draft takes the branch and the folder of the checkout.
    pub(in crate::app) fn checked_out(&mut self, draft: &str, prepared: Prepared, term: Term) {
        // One that was thrown away while the server worked takes it for its way back.
        let found = match self.threads.draft_mut(draft) {
            Some(draft) => Some(draft),
            None => self.discarded_draft_mut(draft),
        };
        if let Some(draft) = found {
            draft.mode = Some(if prepared.worktree.is_some() {
                Mode::Worktree
            } else {
                Mode::Checkout
            });
            draft.base = Some(Ref {
                name: prepared.branch.clone(),
                ..Ref::default()
            });
            draft.checkout = Some((prepared.url, prepared.branch));
            draft.hold(prepared.worktree);
        }
        if !prepared.on_head {
            let words = format!(
                "This checkout could not be confirmed at the {}'s latest commit, so its code may \
                 differ. Local commits or uncommitted work keep a checkout where it is.",
                term.long()
            );
            let title = "Checked out, but not confirmed on the latest commit";
            self.notify(Notice::warning(title).text(words));
        }
        self.reload_refs();
    }

    /// Links the started thread to the request that was checked out for it, if it still works on
    /// its branch (`checkoutPullRequestUrlToLink`). The web app only logs a failure; a session that
    /// may not link is told.
    pub(in crate::app) fn link_checkout(&mut self, thread: &str) {
        let Some(draft) = self.threads.draft_mut(thread) else {
            return;
        };
        let checkout = draft.checkout.take();
        let base = draft.base.as_ref().map(|one| one.name.as_str());
        let url = checkout.filter(|(_, branch)| base == Some(branch.as_str()));
        if let Some(link) = url.and_then(|(url, _)| pull::link(thread, &url)) {
            let call = Call::command(link);
            self.call(call, |main, answer| {
                if let Err(refusal) = answer {
                    main.say_denied("Could not link the pull request", &refusal);
                }
            });
        }
    }

    /// Asks for the project's open requests, for its list of refs.
    pub(super) fn ask_open_pulls(&mut self, project: String) {
        let call = Call::read(LIST, pull::open_requests(&project));
        self.call(call, move |main, answer| {
            // The web app's list says nothing of a refusal; it has no requests then.
            if let Ok(answer) = answer {
                main.starts.pulls.open = Some((project, pull::offered(&answer)));
            }
        });
    }

    /// The open requests that the list of refs offers for what was typed.
    #[must_use]
    pub fn offered_pulls(&self) -> Vec<&Entry> {
        let Some(draft) = self.new_draft().filter(|_| !self.session_denies_write()) else {
            return Vec::new();
        };
        let project = &draft.row.project_id;
        let open = self.starts.pulls.open.as_ref();
        let Some((_, entries)) = open.filter(|(of, _)| of == project) else {
            return Vec::new();
        };
        pull::matching(entries, project, &self.starts.search.text)
    }
}
