//! What was not sent, kept while the app is away: what of the window's state goes to disk, how it
//! comes back, and the thread that writes it. The files are `talia_native_client::unsent`'s.

use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use talia_native_client::catalog;
use talia_native_client::connection::State as Connection;
use talia_native_client::send::Outgoing;
use talia_native_client::store::Store;
use talia_native_client::unsent::{Editing, Lost, Message, Shelf, Unsent, file_name, over_limit};

use super::Main;
use super::attached_words;
use super::notices::Notice;

/// Writing waits for a pause as long as this one, as the web app's does.
const PAUSE: Duration = Duration::from_millis(300);
/// After this many changes without such a pause it writes all the same.
const MOST_PUT_OFF: u32 = 30;
/// How long a quit waits for the disk.
const QUIT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct State {
    /// None in scenes, and in tests that script the server.
    keeper: Option<Keeper>,
    /// What was last given to the keeper; none before the first time.
    kept: Option<Vec<Unsent>>,
    /// Messages the server has not taken yet, by thread.
    sending: Vec<(String, Outgoing)>,
    /// New threads read from disk, whose project the list does not show yet.
    waiting: Vec<Unsent>,
    /// Files read from disk that the server does not have yet: thread and tag.
    pub(super) uploads: Vec<(String, u64)>,
    /// Prompts put aside, the newest first.
    stash: Vec<Unsent>,
    /// Queued messages that were being written anew when the app ended or was paired again, by
    /// thread, until the thread's queue is here.
    pub(super) edits: HashMap<String, Editing>,
    /// What did not come back of the draft of a thread, by the name of its file, until a message
    /// is sent from there.
    gone: HashMap<String, Lost>,
    warned: bool,
}

/// Why a message that was pressed, and that the server did not answer for, is in its field again.
pub(super) const CLOSED: &str = "talia was closed before the server answered.";

impl State {
    /// What was on its way, or waited, on a screen this one takes the place of.
    pub(super) fn take_over(&mut self, old: Self) {
        self.sending = old.sending;
        self.waiting = old.waiting;
        self.uploads = old.uploads;
        self.stash = old.stash;
        self.edits = old.edits;
        self.gone = old.gone;
    }

    pub(super) fn stashed(&self) -> &[Unsent] {
        &self.stash
    }

    pub(super) fn put_aside(&mut self, one: Unsent) {
        self.stash.insert(0, one);
    }

    pub(super) fn take_aside(&mut self, id: &str) -> Option<Unsent> {
        let at = self.stash.iter().position(|one| one.thread == id)?;
        Some(self.stash.remove(at))
    }
}

enum Order {
    /// The drafts as they are now; `at_once` when more than words changed.
    Keep {
        all: Vec<Unsent>,
        at_once: bool,
    },
    Flush(mpsc::Sender<()>),
}

/// The thread that writes, so that the one that draws never waits for the disk.
struct Keeper {
    orders: Option<mpsc::Sender<Order>>,
    writer: Option<thread::JoinHandle<()>>,
    failed: Arc<Mutex<Option<String>>>,
}

impl Keeper {
    fn start(shelf: Shelf) -> Self {
        let (orders, taken) = mpsc::channel();
        let failed = Arc::new(Mutex::new(None));
        let tell = Arc::clone(&failed);
        let writer = thread::spawn(move || write(shelf, &taken, &tell));
        Self {
            orders: Some(orders),
            writer: Some(writer),
            failed,
        }
    }

    fn send(&self, order: Order) {
        if let Some(orders) = &self.orders {
            // A writer that is gone has said why.
            let _ = orders.send(order);
        }
    }

    fn failure(&self) -> Option<String> {
        let mut failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        failed.take()
    }
}

/// What is still to be written is written before the app goes on.
impl Drop for Keeper {
    fn drop(&mut self) {
        self.orders = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

fn write(mut shelf: Shelf, orders: &mpsc::Receiver<Order>, failed: &Mutex<Option<String>>) {
    let mut next: Option<Vec<Unsent>> = None;
    // What a full disk refused: tried again with the next change, and at a quit.
    let mut refused: Option<Vec<Unsent>> = None;
    let mut put_off = 0;
    loop {
        let order = match next {
            None => orders.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(_) => orders.recv_timeout(PAUSE),
        };
        let (done, ends) = match order {
            Ok(Order::Keep { all, at_once }) => {
                next = Some(all);
                put_off += 1;
                if !at_once && put_off < MOST_PUT_OFF {
                    continue;
                }
                (None, false)
            }
            Ok(Order::Flush(done)) => (Some(done), false),
            Err(RecvTimeoutError::Timeout) => (None, false),
            Err(RecvTimeoutError::Disconnected) => (None, true),
        };
        put_off = 0;
        if let Some(all) = next.take().or_else(|| done.as_ref().and(refused.take())) {
            refused = None;
            if let Err(error) = shelf.keep(&all) {
                let mut failed = failed.lock().unwrap_or_else(PoisonError::into_inner);
                *failed = Some(error.to_string());
                refused = Some(all);
            }
        }
        if let Some(done) = done {
            let _ = done.send(());
        }
        if ends {
            return;
        }
    }
}

fn of<'a>(all: &'a mut BTreeMap<String, Unsent>, thread: &str) -> &'a mut Unsent {
    all.entry(thread.to_owned()).or_insert_with(|| Unsent {
        thread: thread.to_owned(),
        ..Unsent::default()
    })
}

/// What of the drafts is not words: which threads have one, and what is on its way.
fn marks(all: &[Unsent]) -> Vec<(&str, usize, bool)> {
    let marked = all
        .iter()
        .map(|one| (one.thread.as_str(), one.sending.len(), one.asked.is_some()));
    marked.collect()
}

fn message(outgoing: &Outgoing) -> Message {
    Message {
        text: outgoing.text.clone(),
        pictures: outgoing.pictures.clone(),
        files: outgoing.files.clone(),
    }
}

/// What is said of drafts that did not come back.
fn lost_words(lost: Lost) -> Option<String> {
    let kept = "what was there is kept in the drafts folder of the app's data";
    match (lost.drafts, lost.parts) {
        (0, 0) => None,
        (0, _) => Some(format!(
            "A picture or a file of a saved draft could not be read and is not in the message; \
             {kept}."
        )),
        _ => Some(format!("A saved draft could not be read; {kept}.")),
    }
}

impl Main {
    /// Keeps what is written for this server from now on, and first brings back what was, unless
    /// the screen this one takes the place of hands it over.
    pub fn keep_unsent_of(&mut self, store: &Store, server: &str, restore: bool) {
        let (shelf, found) = Shelf::open(store, server);
        let lost = restore.then(|| lost_words(shelf.lost())).flatten();
        if restore {
            self.unsent.gone.clone_from(shelf.gone());
        }
        for one in found.into_iter().filter(|_| restore) {
            if one.stashed.is_some() {
                self.unsent.stash.push(one);
            } else if one.new.is_some() {
                self.unsent.waiting.push(one);
            } else {
                self.bring_back(one);
            }
        }
        let stash = &mut self.unsent.stash;
        stash.sort_by_key(|one| std::cmp::Reverse(one.stashed));
        // Over the window, which a restored layout of tabs does not take away, and over the field
        // of each thread it is about whenever that is brought.
        if let Some(lost) = lost {
            self.notify(Notice::error(lost).stays());
        }
        self.every_pane(|main| {
            let said = main.selected.as_deref().and_then(|id| main.field_says(id));
            if said.is_some() {
                main.notice = said;
            }
        });
        self.unsent.keeper = Some(Keeper::start(shelf));
    }

    /// Everything that the server has not.
    pub(super) fn unsent_now(&self) -> Vec<Unsent> {
        let mut all = BTreeMap::new();
        for (thread, text) in &self.drafts {
            text.clone_into(&mut of(&mut all, thread).written.text);
        }
        // While a queued message is edited the field holds that one's words: the thread's own are
        // beside it.
        let fields = self.of_panes(|main| {
            let own = main.own_words_while_editing().map(str::to_owned);
            let text = own.unwrap_or_else(|| main.draft_words());
            Some((main.selected.clone()?, text))
        });
        for (open, text) in fields.into_iter().flatten() {
            if !text.is_empty() {
                of(&mut all, &open).written.text = text;
            }
        }
        for (thread, words) in self.side_drafts() {
            of(&mut all, thread).written.text = words;
        }
        for (thread, pictures) in &self.field.pictures {
            if !pictures.is_empty() {
                of(&mut all, thread).written.pictures.clone_from(pictures);
            }
        }
        for (thread, files) in self.attached_files() {
            if !files.is_empty() {
                of(&mut all, thread).written.files.clone_from(files);
            }
        }
        for (key, pictures, files) in self.answer_files_under_way() {
            let written = &mut of(&mut all, &key).written;
            written.pictures.extend_from_slice(pictures);
            written.files.extend_from_slice(files);
        }
        for (thread, chosen) in &self.field.chosen {
            if chosen.model.is_some() || chosen.access.is_some() {
                let one = of(&mut all, thread);
                one.model = chosen.model.as_ref().map(catalog::selection);
                one.access = chosen.access.map(str::to_owned);
            }
        }
        for (thread, record) in &self.field.replies {
            of(&mut all, thread).reply = Some(record.clone());
        }
        // One that is not back yet, then those in the panes, which are newer.
        let waiting = self.unsent.edits.iter();
        let waiting = waiting.map(|(thread, edit)| (thread.clone(), edit.clone()));
        let in_panes = self.of_all_panes(Self::queued_edits);
        let in_panes = in_panes.into_iter().flatten().chain(self.side_edits());
        for (thread, edit) in waiting.chain(in_panes) {
            of(&mut all, &thread).editing = Some(edit);
        }
        self.unsent_rounds(&mut all);
        self.unsent_answers(&mut all);
        for (thread, one) in &mut all {
            if self.is_unread_link(thread, &one.written.text) {
                one.written.text.clear();
            }
        }
        self.unsent_new_threads(&mut all);
        for (thread, outgoing) in &self.unsent.sending {
            of(&mut all, thread).sending.push(message(outgoing));
        }
        for (thread, one) in &mut all {
            one.unsure = !one.written.is_empty() && self.may_have_arrived(thread);
            let messages = [&one.written].into_iter().chain(&one.asked);
            let texts: Vec<&str> = { messages.chain(&one.sending) }
                .map(|message| message.text.as_str())
                .chain(one.editing.iter().map(|edit| edit.text.as_str()))
                .chain({ one.answering.iter() }.flat_map(|half| {
                    let answers = half.answers.iter();
                    answers.map(|(_, answer)| answer.custom.as_str())
                }))
                .collect();
            one.comments = self.linked_line_comments(thread, &texts);
            one.records = self.context_records(&texts.join("\n"));
        }
        for one in self.unsent.waiting.iter().chain(&self.unsent.stash) {
            all.insert(one.thread.clone(), one.clone());
        }
        all.into_values().filter(|one| !one.is_empty()).collect()
    }

    /// What stands over the field of a thread when it is brought: what is not known of a message
    /// of it, and what did not come back of its draft.
    pub(super) fn field_says(&self, thread: &str) -> Option<String> {
        let doubt = self.doubts_of(thread);
        let gone = self.unsent.gone.get(&file_name(thread));
        match (gone.copied().and_then(lost_words), doubt) {
            (Some(gone), Some(doubt)) => Some(format!("{gone} {doubt}")),
            (gone, doubt) => gone.or(doubt),
        }
    }

    /// A message was sent from the thread, or it is gone: what did not come back is done with.
    pub(super) fn forget_gone_draft(&mut self, thread: &str) {
        self.unsent.gone.remove(&file_name(thread));
    }

    /// Puts into the window what was read for a thread.
    fn bring_back(&mut self, one: Unsent) {
        let thread = one.thread;
        if let Some(edit) = one.editing {
            self.unsent.edits.insert(thread.clone(), edit);
        }
        for half in one.answering {
            self.bring_back_answer(&thread, half);
        }
        self.keep_records(one.records);
        if let Some(reply) = one.reply {
            self.field.replies.insert(thread.clone(), reply);
        }
        self.restore_line_comments(&thread, one.comments);
        let unsent = !one.sending.is_empty() || one.unsure;
        // What was on its way when the app ended is taken as not arrived: it goes back into the
        // field, before what was written since.
        let mut texts = Vec::new();
        let (mut pictures, mut files) = (Vec::new(), Vec::new());
        for mut message in one.sending.into_iter().chain([one.written]) {
            if !message.text.is_empty() {
                texts.push(message.text);
            }
            pictures.append(&mut message.pictures);
            files.append(&mut message.files);
        }
        // Their chips say what they are, so they are known before the words are shown.
        let pictures: Vec<_> = { pictures.into_iter() }
            .map(|picture| self.name_picture(picture))
            .collect();
        attached_words::note_all(&pictures, &files);
        if !texts.is_empty() {
            self.put_back(&thread, texts.join("\n\n"));
        }
        // What was on its way may have arrived.
        if unsent {
            let said = self.doubt_message(&thread, CLOSED);
            // It is that thread's: one that is not shown says it when it is brought.
            if let Some(pane) = self.pane_of(&thread) {
                self.in_pane(pane, |main| main.notice = Some(said));
            }
        }
        for picture in &pictures {
            self.make_thumbnail(picture);
        }
        self.field.give_back(&thread, pictures);
        for tag in self.restore_files(&thread, files) {
            self.unsent.uploads.push((thread.clone(), tag));
        }
        self.field
            .restore(&thread, one.model, one.access.as_deref());
    }

    /// What waits for the server's list, or for a connection.
    pub(super) fn bring_back_waiting(&mut self) {
        let projects = &self.view.shell.projects;
        // The copy of the list on this computer will do: what was written is shown at once.
        let (ready, waiting): (Vec<Unsent>, Vec<Unsent>) = std::mem::take(&mut self.unsent.waiting)
            .into_iter()
            .partition(|one| {
                let project = one.new.as_ref().map(|new| new.project.as_str());
                projects.iter().any(|one| Some(one.id.as_str()) == project)
            });
        self.unsent.waiting = waiting;
        for mut one in ready {
            let Some(new) = one.new.take() else { continue };
            // A thread the list has was started: what was asked for is done with. Else it is the
            // field's again, and only a person sends it.
            let started = self.view.shell.thread(&one.thread).is_some();
            let asked = one.asked.take();
            let thread = one.thread.clone();
            self.bring_back(one);
            if !started {
                self.restore_new_thread(&thread, &new, asked);
            }
        }
        self.settle_asked();
        if matches!(self.view.connection, Connection::Connected { .. }) {
            for (thread, tag) in std::mem::take(&mut self.unsent.uploads) {
                self.upload_file(thread, tag);
            }
        }
    }

    pub(super) fn sending(&mut self, thread: &str, message: &Outgoing) {
        let sending = (thread.to_owned(), message.clone());
        self.unsent.sending.push(sending);
    }

    /// The words of the thread's messages that are on their way.
    pub(super) fn sending_words<'a>(&'a self, thread: &'a str) -> impl Iterator<Item = &'a str> {
        let sending = self.unsent.sending.iter();
        let of_it = sending.filter(move |(one, _)| one == thread);
        of_it.map(|(_, message)| message.text.as_str())
    }

    /// The server has the message, or it has come back.
    pub(super) fn sending_ended(&mut self, thread: &str, message: &Outgoing) {
        let mut sending = self.unsent.sending.iter();
        if let Some(at) = sending.position(|(one, sent)| one == thread && sent == message) {
            self.unsent.sending.remove(at);
        }
    }

    /// Sends a file that the server does not have, now or once it can be reached.
    pub(super) fn upload_when_connected(&mut self, thread: String, tag: u64) {
        if matches!(self.view.connection, Connection::Connected { .. }) {
            self.upload_file(thread, tag);
        } else {
            self.unsent.uploads.push((thread, tag));
        }
    }

    /// Throws away what was written for a thread that is gone.
    pub(super) fn forget_unsent(&mut self, thread: &str) {
        self.drop_recording_of(thread);
        self.each_pane(|main| main.forget_queued_edit(thread));
        if let Some(pane) = self.pane_of(thread) {
            self.in_pane(pane, |main| {
                main.park();
                main.end_queued_edit(None);
                main.leave_quotes();
                main.set_draft_words("");
            });
        }
        self.drafts.remove(thread);
        self.asks.retain(|_, ask| ask.thread != thread);
        self.forget_sent(thread);
        self.side_forget(thread);
        self.unsent.edits.remove(thread);
        self.forget_doubt(thread);
        self.forget_gone_draft(thread);
        self.fresh.remove(thread);
        self.forget_line_comments(thread);
        self.forget_keys(thread);
        self.field.forget(thread);
        self.forget_gone(thread);
        self.forget_answer_files_of(thread);
        self.field.take(thread);
        let files = self.take_files(thread);
        self.release_uploads(&files);
        self.unsent.sending.retain(|(one, _)| one != thread);
    }

    /// Writes what there is and keeps no longer: another screen takes this one's place.
    pub(crate) fn stop_keeping(&mut self) {
        self.flush_unsent();
        self.keep_pull_talk();
        self.unsent.keeper = None;
    }

    /// Something that is attached is on this screen alone.
    pub(super) fn attachments_too_large(&self) -> bool {
        self.unsent.warned
    }

    /// Gives the writer what changed. True when there is something new to say.
    pub(crate) fn keep_unsent(&mut self) -> bool {
        let Some(failure) = self.unsent.keeper.as_ref().map(Keeper::failure) else {
            return false;
        };
        let mut said = false;
        if let Some(why) = failure {
            self.notify(Notice::error("Drafts could not be saved").text(why));
            said = true;
        }
        let now = self.unsent_now();
        if self.unsent.kept.as_ref() != Some(&now) {
            let too_much = over_limit(&now);
            if too_much && !self.unsent.warned {
                self.notify(
                    Notice::warning("Draft attachment could not be saved locally")
                        .text("It may be lost when the app quits."),
                );
                said = true;
            }
            self.unsent.warned = too_much;
            if let Some(keeper) = &self.unsent.keeper {
                // A message that goes or is taken must not be a pause behind on the disk.
                let before = self.unsent.kept.as_deref().map(marks);
                let at_once = before != Some(marks(&now));
                keeper.send(Order::Keep {
                    all: now.clone(),
                    at_once,
                });
            }
            self.unsent.kept = Some(now);
        }
        said
    }

    /// Writes what is still to be written and waits for it, at a quit.
    pub fn flush_unsent(&mut self) {
        self.keep_unsent();
        if let Some(keeper) = &self.unsent.keeper {
            let (done, written) = mpsc::channel();
            keeper.send(Order::Flush(done));
            let _ = written.recv_timeout(QUIT);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use talia_native_client::review::Record;
    use talia_native_client::shell::{ThreadRow, ThreadState};
    use talia_native_client::thread::Queued;

    use super::*;
    use crate::app::Server;

    /// A screen in whose field a queued message is edited, over the thread's own words.
    fn editing() -> (Main, String) {
        let mut thread = crate::scenes::thread_of(Vec::new(), &[]);
        let queued = Queued {
            message: String::new(),
            run: "run".into(),
            text: "queued words".into(),
            attachments: Vec::new(),
            editable: true,
            held: false,
            joins: None,
        };
        thread.queued = vec![queued].into();
        let id = thread.id.clone();
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.selected = Some(id.clone());
        main.view.thread = Some(Arc::new(thread));
        main.draft.replace_text("my own words");
        main.edit_queued("run");
        assert_eq!(main.draft_words(), "queued words");
        (main, id)
    }

    #[test]
    fn the_threads_own_words_are_kept_while_a_queued_message_is_edited() {
        let (main, id) = editing();
        let kept = main.unsent_now();
        assert_eq!(kept.len(), 1);
        assert_eq!(
            (&kept[0].thread, &*kept[0].written.text),
            (&id, "my own words")
        );
    }

    #[test]
    fn nothing_is_kept_of_a_deleted_thread_whose_queued_message_was_edited() {
        let (mut main, id) = editing();
        main.forget_unsent(&id);
        assert_eq!(main.unsent_now(), []);
        assert_eq!(main.draft_words(), "");
    }

    #[test]
    fn a_draft_that_cannot_be_read_is_said() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let drafts = folder.path().join("app/servers/server1/drafts");
        std::fs::create_dir_all(&drafts).expect("a folder");
        std::fs::write(drafts.join("0.json"), "{\"version\":1,\"thr").expect("a file");
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.keep_unsent_of(&store, "server1", true);
        let said = &main.notices_said()[0].1;
        assert!(
            said.starts_with("A saved draft could not be read"),
            "{said}"
        );
        assert!(drafts.join("0.json.bad").exists());
    }

    /// A server out of sight is not looked at for what there is to write.
    #[test]
    fn a_draft_thrown_away_or_taken_back_is_written_at_once() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let (mut main, id) = editing();
        main.end_queued_edit(None);
        let row = ThreadRow::sample(&id, "Lamp", "Lighthouse", ThreadState::Idle, 0);
        Arc::make_mut(&mut main.view.shell).threads.push(row.into());
        main.keep_unsent_of(&store, "server1", true);
        main.keep_unsent();
        let kept = |main: &Main| -> Vec<String> {
            let kept = main.unsent.kept.iter().flatten();
            kept.map(|one| one.written.text.clone()).collect()
        };
        assert_eq!(kept(&main), ["my own words"]);
        main.discard_draft(&id);
        assert_eq!(kept(&main), Vec::<String>::new());
        assert!(main.undo_last_thread_action());
        assert_eq!(kept(&main), ["my own words"]);
    }

    /// Half a draft of the thread "two", in the folder of `store`.
    fn damaged(folder: &std::path::Path) -> std::path::PathBuf {
        let drafts = folder.join("app/servers/server1/drafts");
        std::fs::create_dir_all(&drafts).expect("a folder");
        let file = drafts.join(file_name("two"));
        std::fs::write(file, "{\"version\":1,\"thr").expect("a file");
        drafts
    }

    #[test]
    fn what_did_not_come_back_is_said_over_the_field_of_its_thread() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        damaged(folder.path());
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.keep_unsent_of(&store, "server1", true);
        assert_eq!(main.notice, None);
        main.switch("one");
        assert_eq!(main.notice, None);
        for _ in 0..2 {
            main.switch("two");
            let said = main.notice.clone().expect("a sentence");
            assert!(
                said.starts_with("A saved draft could not be read"),
                "{said}"
            );
            main.switch("one");
            assert_eq!(main.notice, None);
        }
    }

    #[test]
    fn what_is_not_known_to_be_sent_is_said_of_its_own_thread_only() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let one = Unsent {
            thread: "one".to_owned(),
            sending: vec![Message {
                text: "Is it on?".to_owned(),
                ..Message::default()
            }],
            ..Unsent::default()
        };
        let (mut shelf, _) = Shelf::open(&store, "server1");
        shelf.keep(&[one]).expect("kept");
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.selected = Some("two".to_owned());
        main.keep_unsent_of(&store, "server1", true);
        assert_eq!(main.notice, None);
        main.switch("one");
        let said = main.notice.clone().expect("a sentence");
        assert!(said.starts_with("It is not known whether"), "{said}");
        assert_eq!(main.draft_words(), "Is it on?");
        main.switch("two");
        assert_eq!(main.notice, None);
    }

    #[test]
    fn a_picture_of_a_draft_that_cannot_be_read_is_said() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let drafts = folder.path().join("app/servers/server1/drafts");
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.selected = Some("one".to_owned());
        main.keep_unsent_of(&store, "server1", true);
        let png = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        assert!(main.take_picture("one", "shot.png", png, None));
        main.flush_unsent();
        let named = |end: &str| {
            let all = std::fs::read_dir(&drafts).expect("the drafts");
            all.map(|one| one.expect("an entry").path())
                .filter(|path| path.to_string_lossy().ends_with(end))
                .collect::<Vec<_>>()
        };
        for blob in named(".blob") {
            std::fs::remove_file(blob).expect("removed");
        }
        let mut again = Main::new(Server::Scripted(Vec::new()));
        again.keep_unsent_of(&store, "server1", true);
        again.switch("one");
        let said = again.notice.clone().expect("a sentence");
        assert!(
            said.starts_with("A picture or a file of a saved draft could not be read"),
            "{said}"
        );
        assert_eq!(named(".bad").len(), 1);
    }

    /// The app quits with what `editing` has written anew, and starts on a thread whose queue
    /// is `queued`.
    fn started_again(queued: &[Queued]) -> Main {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let (mut main, id) = editing();
        main.keep_unsent_of(&store, "a server", true);
        main.set_draft_words("queued words, written anew");
        main.flush_unsent();

        let mut thread = crate::scenes::thread_of(Vec::new(), &[]);
        thread.queued = queued.to_vec().into();
        let mut again = Main::new(Server::Scripted(Vec::new()));
        again.selected = Some(id);
        again.keep_unsent_of(&store, "a server", true);
        // Kept while the thread's queue is not here yet, for another quit.
        assert!(again.unsent_now()[0].editing.is_some());
        again.view.thread = Some(Arc::new(thread));
        again.watch_queued_edit(None);
        again
    }

    #[test]
    fn a_queued_message_that_was_being_edited_is_edited_on_after_a_restart() {
        let waits = Queued {
            message: String::new(),
            run: "run".into(),
            text: "queued words".into(),
            attachments: Vec::new(),
            editable: true,
            held: false,
            joins: None,
        };
        let mut main = started_again(&[waits]);
        assert_eq!(main.editing_queued(), Some("run"));
        assert_eq!(main.draft_words(), "queued words, written anew");
        main.cancel_queued_edit();
        assert_eq!(main.draft_words(), "my own words");
    }

    #[test]
    fn an_edit_of_a_message_that_no_longer_waits_goes_into_the_field_after_a_restart() {
        let main = started_again(&[]);
        assert_eq!(main.editing_queued(), None);
        assert_eq!(
            main.draft_words(),
            "queued words, written anew\n\nmy own words"
        );
        assert!(main.notice.is_some());
    }

    #[test]
    fn a_comment_is_kept_with_the_words_that_link_to_it() {
        let comment = |id: &str| Record {
            context_id: id.into(),
            kind: "review-comment".into(),
            label: "lamp.rs L2".into(),
            text: "Why here?".into(),
            ..Record::default()
        };
        let (linked, other) = (comment("review-comment_1"), comment("review-comment_2"));
        let words = format!("Look {}", linked.link());
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.drafts.insert("t".into(), words.clone());
        main.restore_line_comments("t", vec![linked.clone(), other]);
        let kept = main.unsent_now();
        assert_eq!(kept[0].comments, [linked]);

        let mut again = Main::new(Server::Scripted(Vec::new()));
        again.bring_back(kept[0].clone());
        let context = again.review_context("t", &words).expect("a context");
        assert_eq!(context["records"][0]["text"], "Why here?");
        again.forget_unsent("t");
        assert_eq!(again.review_context("t", &words), None);
    }

    #[test]
    fn a_terminal_record_stays_with_a_stashed_prompt_and_a_screen_taken_over() {
        let record = serde_json::json!({"contextId": "terminal_1", "text": "seen"});
        let link = "[Terminal 1 line 1](t3-context://v1/terminal/terminal_1)";
        let words = format!("see {link}");
        let (mut main, id) = editing();
        main.end_queued_edit(None);
        main.draft.replace_text(&words);
        main.keep_records(vec![record.clone()]);
        assert!(main.stash_key());
        assert_eq!(main.draft_words(), "");
        let kept = main.unsent_now();
        assert_eq!(kept.len(), 1, "{id}");
        assert_eq!(kept[0].records, std::slice::from_ref(&record));

        let mut again = Main::new(Server::Scripted(Vec::new()));
        again.take_over_records(&mut main);
        assert_eq!(again.context_records(&words), [record]);
    }
}
