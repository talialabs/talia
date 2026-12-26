//! What a browser tab of the panel asks of the person besides its pictures (files, a sign-in, a
//! download to keep), and where the agent's pointer is.
//!
//! It hears the tab's socket beside `app/browser.rs`. The files themselves are read and written
//! only by `talia_native_client::browser_files`.

use crate::app::notices::Notice;
use std::path::{Path, PathBuf};

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Refusal;
use talia_native_client::browser_extras::{
    self, Adjust, Chooser, Download, SIDE, Said, Viewport, download_path, held, still_held, takes,
    upload_path, zoom_step,
};
use talia_native_client::browser_files::Job;
use talia_native_client::browser_settings;
use talia_native_client::client::NOT_REACHED;
use talia_native_client::time::Millis;

use super::Main;
use crate::browser_extras_more::TOOLBAR;

/// The web app's: how long the pointer stays bright after it moved.
const POINTER_ACTIVE: Millis = 700;
/// Cards of downloads at once. One that was saved and seen makes room; the others wait.
pub const MOST_OFFERED: usize = 3;

/// A sign-in a page's server asks for, and what has been typed.
pub struct Asked {
    pub challenge: String,
    pub message: String,
    pub username: TextEdit,
    /// Masked; gone as soon as it is sent.
    pub password: TextEdit,
}

fn secret() -> TextEdit {
    TextEdit::new("").secure()
}

/// Where a download that is offered stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Saving {
    Offered,
    Saving,
    Saved(PathBuf),
    Failed(String),
}

/// A download a tab has made.
pub struct Offered {
    pub thread: String,
    pub tab: String,
    pub download: Download,
    pub state: Saving,
    /// The card saying where it was saved has been drawn.
    pub seen: bool,
}

/// Lets the oldest go that the person is done with. Never one that is offered, saving, failed or
/// not yet seen.
fn trim(offered: &mut Vec<Offered>) {
    while offered.len() > MOST_OFFERED {
        let done = |one: &Offered| one.seen && matches!(one.state, Saving::Saved(_));
        let Some(at) = offered.iter().position(done) else {
            break;
        };
        offered.remove(at);
    }
}

/// The server may have done it, and its answer was lost.
fn unknown(refusal: &Refusal) -> bool {
    refusal.tag == NOT_REACHED && !refusal.never_sent()
}

/// The agent's pointer, in the page's points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointer {
    pub at: (f64, f64),
    pub click: bool,
    /// Moved less than a moment ago.
    pub active: bool,
    /// When that moment began: the first look at the clock after it moved.
    since: Option<Millis>,
}

/// The downloads of all tabs.
#[derive(Default)]
pub struct Kept {
    pub offered: Vec<Offered>,
}

impl Kept {
    /// Those of the screen this one takes the place of. What was still coming there never
    /// answers here.
    pub(super) fn take_over(&mut self, old: Kept) {
        self.offered = old.offered;
        for one in &mut self.offered {
            if one.state == Saving::Saving {
                one.state = Saving::Failed("The download broke off.".to_owned());
            }
        }
    }
}

/// What is one pane's: what its tab asks, and its menus.
#[derive(Default)]
pub struct State {
    /// The watched socket that the picker, the sign-in and the pointer are of.
    watch: u64,
    chooser: Option<Chooser>,
    /// The picker whose files are on their way.
    sending: Option<String>,
    sign_in: Option<Asked>,
    pointer: Option<Pointer>,
    /// The tab whose "more" menu is open, and whether its "Appearance" is.
    menu: Option<String>,
    appearance: bool,
    /// The tab whose list of devices is open.
    presets: Option<String>,
    devices: Devices,
}

/// The device toolbar's fields, and the shape they are locked to.
#[derive(Default)]
pub struct Devices {
    pub width: TextEdit,
    pub height: TextEdit,
    /// The tab and the size that the fields were last filled from.
    of: Option<(String, u32, u32)>,
    /// Width over height.
    lock: Option<f64>,
    /// A change of size is on its way.
    pending: bool,
}

impl Devices {
    #[must_use]
    pub fn pending(&self) -> bool {
        self.pending
    }

    #[must_use]
    pub fn locked(&self) -> bool {
        self.lock.is_some()
    }

    /// The size the fields say, the locked shape's other side following the one that was typed.
    /// `None` when the server would not take it.
    fn typed(&self) -> Option<(u32, u32)> {
        let (_, width, height) = self.of.as_ref()?;
        let typed_width: u32 = self.width.text.trim().parse().ok()?;
        let typed_height: u32 = self.height.text.trim().parse().ok()?;
        let side = |side| (SIDE.0..=SIDE.1).contains(&side);
        if !side(typed_width) || !side(typed_height) {
            return None;
        }
        let size = match self.lock {
            Some(ratio) if typed_width != *width => held(ratio, typed_width, true),
            Some(ratio) if typed_height != *height => held(ratio, typed_height, false),
            _ => (typed_width, typed_height),
        };
        takes(size.0, size.1).then_some(size)
    }

    /// Fills the fields for a tab's size. A field that was being typed in keeps its words.
    fn fill(&mut self, tab: &str, width: u32, height: u32) {
        let now = (tab.to_owned(), width, height);
        if self.of.as_ref() == Some(&now) {
            return;
        }
        let same_tab = self.of.as_ref().filter(|of| of.0 == tab).cloned();
        if let Some((_, old_width, old_height)) = same_tab {
            if *self.width.text == old_width.to_string() {
                self.width = TextEdit::new(width.to_string());
            }
            if *self.height.text == old_height.to_string() {
                self.height = TextEdit::new(height.to_string());
            }
            self.lock = self.lock.map(|ratio| still_held(ratio, width, height));
        } else {
            self.width = TextEdit::new(width.to_string());
            self.height = TextEdit::new(height.to_string());
            self.lock = None;
        }
        self.of = Some(now);
    }

    /// The fields say the tab's size again.
    fn reset(&mut self) {
        if let Some((tab, width, height)) = self.of.take() {
            self.width = TextEdit::new(width.to_string());
            self.height = TextEdit::new(height.to_string());
            self.of = Some((tab, width, height));
        }
    }
}

impl State {
    /// The fields of the sign-in, for their editing.
    pub fn sign_in_mut(&mut self) -> Option<&mut Asked> {
        self.sign_in.as_mut()
    }

    /// A field of the size, for its editing.
    pub fn device_field(&mut self, width: bool) -> &mut TextEdit {
        if width {
            &mut self.devices.width
        } else {
            &mut self.devices.height
        }
    }
}

impl Main {
    /// The number of the watched socket, if what is kept here belongs to it.
    fn extras_live(&self) -> bool {
        self.browser_watched()
            .is_some_and(|(number, ..)| number == self.extras.watch)
    }

    #[must_use]
    pub fn browser_chooser(&self) -> Option<&Chooser> {
        self.extras.chooser.as_ref().filter(|_| self.extras_live())
    }

    /// The files of the picker are on their way.
    #[must_use]
    pub fn browser_sending(&self) -> bool {
        self.browser_chooser()
            .is_some_and(|chooser| self.extras.sending.as_ref() == Some(&chooser.id))
    }

    #[must_use]
    pub fn browser_sign_in(&self) -> Option<&Asked> {
        self.extras.sign_in.as_ref().filter(|_| self.extras_live())
    }

    #[must_use]
    pub fn browser_pointer(&self) -> Option<Pointer> {
        self.extras.pointer.filter(|_| self.extras_live())
    }

    /// A text message of the watched socket, before the panel reads it.
    pub(super) fn browser_extras_said(&mut self, message: &Value) {
        let Some((number, thread, tab)) = self.browser_watched() else {
            return;
        };
        let (thread, tab) = (thread.to_owned(), tab.to_owned());
        let state = &mut self.extras;
        if state.watch != number {
            state.watch = number;
            state.chooser = None;
            state.sign_in = None;
            state.pointer = None;
        }
        if let Some(asked) = browser_extras::sign_in(message) {
            match asked {
                None => state.sign_in = None,
                // The same question again: what is typed stays.
                Some(asked)
                    if state
                        .sign_in
                        .as_ref()
                        .is_some_and(|old| old.challenge == asked.challenge) => {}
                Some(asked) => {
                    state.sign_in = Some(Asked {
                        challenge: asked.challenge,
                        message: asked.message,
                        username: TextEdit::new(""),
                        password: secret(),
                    });
                }
            }
            if message["controller"] == "you" {
                state.pointer = None;
            }
            return;
        }
        if message["type"] == "pointer" {
            if let (Some(x), Some(y)) = (message["x"].as_f64(), message["y"].as_f64()) {
                state.pointer = Some(Pointer {
                    at: (x, y),
                    click: message["phase"] == "click",
                    active: true,
                    since: None,
                });
            }
            return;
        }
        match browser_extras::said(message) {
            Some(Said::Chooser(chooser)) => state.chooser = Some(chooser),
            Some(Said::ChooserClosed(id)) => {
                if state.chooser.as_ref().is_some_and(|open| open.id == id) {
                    state.chooser = None;
                }
            }
            Some(Said::Download(download)) => {
                self.offer_browser_download(Offered {
                    thread,
                    tab,
                    download,
                    state: Saving::Offered,
                    seen: false,
                });
            }
            None => {}
        }
    }

    /// Every viewer of the tab is told, and a socket that reconnects may be again.
    pub(super) fn offer_browser_download(&mut self, new: Offered) {
        let offered = &mut self.browser_extras.offered;
        if !{ offered.iter() }.any(|one| one.download.id == new.download.id) {
            offered.push(new);
            trim(offered);
        }
    }

    /// Whether the dialog of a page's sign-in holds something typed.
    pub(super) fn signs_in(&self) -> bool {
        self.extras.sign_in.as_ref().is_some_and(|asked| {
            !(asked.username.text.is_empty() && asked.password.text.is_empty())
        })
    }

    /// Empties that dialog's fields.
    pub(super) fn wipe_sign_in(&mut self) {
        if let Some(asked) = &mut self.extras.sign_in {
            asked.username = TextEdit::new("");
            asked.password = secret();
        }
    }

    /// The socket broke or is over: the server offers a picker that is still open again.
    pub(super) fn browser_extras_lost(&mut self) {
        let state = &mut self.extras;
        state.chooser = None;
        state.sign_in = None;
        state.pointer = None;
    }

    /// When the pointer is to fade.
    pub(super) fn browser_extras_due(&self) -> Option<Millis> {
        let pointer = self.extras.pointer.filter(|one| one.active)?;
        Some(pointer.since? + POINTER_ACTIVE)
    }

    pub(super) fn fade_browser_pointer(&mut self, now: Millis) {
        if let Some(pointer) = &mut self.extras.pointer
            && now >= *pointer.since.get_or_insert(now) + POINTER_ACTIVE
        {
            pointer.active = false;
        }
    }

    /// The picker that is shown: the watched socket's number and the picker's id.
    #[must_use]
    pub fn browser_picker(&self) -> Option<(u64, String)> {
        let chooser = self.browser_chooser()?;
        Some((self.extras.watch, chooser.id.clone()))
    }

    /// The page is this person's to use: nobody else's answer is theirs to give.
    fn browser_is_yours(&self) -> bool {
        let control = self
            .page
            .live
            .as_ref()
            .and_then(|live| live.control.as_ref());
        control.is_some_and(|control| control.yours())
    }

    /// Files dropped on the picker `asked`. One that takes one file gets none of several: which
    /// of them was meant is not known, and the others are not to leave this machine.
    pub fn browser_files_dropped(&mut self, asked: &(u64, String), files: Vec<PathBuf>) {
        let one = self.browser_chooser().is_some_and(|open| !open.multiple);
        if one && files.len() > 1 {
            self.notify(Notice::error("The page takes one file."));
        } else if !files.is_empty() {
            self.browser_files_chosen(asked, files);
        }
    }

    /// The files that the dialog gave. It was opened for the picker `asked`: no other gets them.
    pub fn browser_files_chosen(&mut self, asked: &(u64, String), files: Vec<PathBuf>) {
        if self.browser_picker().as_ref() == Some(asked) && self.browser_is_yours() {
            self.browser_answer_chooser(files);
        } else {
            self.notify(Notice::error(FILES_DROPPED));
        }
    }

    /// Answers the page's picker with the chosen files; none cancels it.
    pub fn browser_answer_chooser(&mut self, files: Vec<PathBuf>) {
        let Some((_, thread, tab)) = self.browser_watched() else {
            return;
        };
        let Some(chooser) = self.browser_chooser() else {
            return;
        };
        if self.browser_sending() {
            return;
        }
        if self.watches_here() {
            return self.gives_files_here(files);
        }
        let id = chooser.id.clone();
        let path = upload_path(thread, tab, &id);
        self.extras.sending = Some(id.clone());
        let cancel = files.is_empty();
        self.browser_file(Job::Upload { path, files }, move |main, answer| {
            let state = &mut main.extras;
            if state.sending.as_ref() == Some(&id) {
                state.sending = None;
            }
            match answer {
                Ok(_) => {
                    if state.chooser.as_ref().is_some_and(|open| open.id == id) {
                        state.chooser = None;
                    }
                }
                // The picker stays, to try again.
                Err(refusal) => {
                    main.notify(Notice::error(not_answered(&refusal, cancel)));
                }
            }
        });
    }

    /// Signs in with what was typed, or dismisses the question.
    /// `challenge` is the question that was read; a newer one is not answered by it.
    pub fn answer_browser_sign_in(&mut self, challenge: &str, accept: bool) {
        if self.watches_here() {
            // Another can have come in the page's place since it was last heard.
            self.tick_here(self.browser.here.now);
        }
        let Some(asked) = self.browser_sign_in() else {
            return;
        };
        if asked.challenge != challenge {
            return;
        }
        let username = asked.username.text.to_string();
        let password = asked.password.text.to_string();
        if self.watches_here() {
            return self.signs_in_here(accept.then_some((username, password)));
        }
        let message = browser_extras::answer_sign_in(
            &asked.challenge,
            accept.then_some((username.as_str(), password.as_str())),
        );
        if self.tell_browser_raw(message)
            && let Some(asked) = &mut self.extras.sign_in
        {
            asked.password = secret();
        }
    }

    /// Saves an offered download into `folder`.
    pub fn save_browser_download(&mut self, id: &str, folder: &Path) {
        let Some(offered) = self
            .browser_extras
            .offered
            .iter_mut()
            .find(|one| one.download.id == id)
        else {
            return;
        };
        if matches!(offered.state, Saving::Saving | Saving::Saved(_)) {
            return;
        }
        offered.state = Saving::Saving;
        let name = offered.download.name.clone();
        let path = download_path(&offered.thread, &offered.tab, id);
        let folder = folder.to_owned();
        let here = self.job_here(id, folder.clone(), name.clone());
        let job = here.unwrap_or(Job::Download { path, folder, name });
        let id = id.to_owned();
        self.browser_file(job, move |main, answer| {
            let offered = main.browser_extras.offered.iter_mut();
            let Some(offered) = offered.into_iter().find(|one| one.download.id == id) else {
                return;
            };
            offered.state = match answer {
                Ok(saved) => Saving::Saved(saved["path"].as_str().unwrap_or_default().into()),
                Err(refusal) => Saving::Failed(refusal.text),
            };
            if matches!(offered.state, Saving::Saved(_)) {
                main.drops_here(&id);
            }
        });
    }

    /// The card that says where this one was saved has been drawn.
    pub fn see_browser_download(&mut self, id: &str) {
        let offered = self.browser_extras.offered.iter_mut();
        if let Some(one) = offered.into_iter().find(|one| one.download.id == id) {
            one.seen = true;
        }
    }

    pub fn dismiss_browser_download(&mut self, id: &str) {
        self.browser_extras
            .offered
            // One that is saving stays, to say how it ended.
            .retain(|one| one.download.id != id || one.state == Saving::Saving);
        if !{ self.browser_extras.offered.iter() }.any(|one| one.download.id == id) {
            self.drops_here(id);
        }
    }

    #[must_use]
    pub fn browser_menu_open(&self, tab: &str) -> bool {
        self.extras.menu.as_deref() == Some(tab)
    }

    pub fn show_browser_menu(&mut self, tab: Option<&str>) {
        self.extras.menu = tab.map(str::to_owned);
        self.extras.appearance = false;
    }

    #[must_use]
    pub fn browser_appearance(&self) -> bool {
        self.extras.appearance
    }

    pub fn show_browser_appearance(&mut self, open: bool) {
        self.extras.appearance = open;
    }

    #[must_use]
    pub fn browser_presets_open(&self, tab: &str) -> bool {
        self.extras.presets.as_deref() == Some(tab)
    }

    pub fn show_browser_presets(&mut self, tab: Option<&str>) {
        self.extras.presets = tab.map(str::to_owned);
    }

    #[must_use]
    pub fn browser_devices(&self) -> &Devices {
        &self.extras.devices
    }

    #[must_use]
    pub fn browser_size_valid(&self) -> bool {
        self.extras.devices.typed().is_some()
    }

    /// Fills the toolbar's fields from the tab that is shown.
    pub(super) fn sync_browser_extras(&mut self) {
        let Some((_, _, tab)) = self.browser_watched() else {
            return;
        };
        let tab = tab.to_owned();
        let size = self
            .browser_tab(&tab)
            .and_then(|tab| tab.shown.viewport.size());
        match size {
            Some((width, height)) => self.extras.devices.fill(&tab, width, height),
            None => {
                self.extras.devices.of = None;
                self.extras.devices.lock = None;
            }
        }
    }

    /// Changes how the server's browser shows the tab.
    pub fn browser_adjust(&mut self, tab: &str, change: Adjust) {
        if self.adjusts_here(tab, change) {
            return;
        }
        let Some(thread) = self.thread_id() else {
            return;
        };
        let call = browser_extras::adjust(thread, tab, change);
        self.call(call, |main, answer| {
            if let Err(refusal) = answer {
                let what = if unknown(&refusal) {
                    "It is not known whether the browser tab was changed."
                } else {
                    "Unable to change the browser tab."
                };
                main.notify(Notice::error(format!("{what} {}", refusal.text)));
            }
        });
    }

    /// A step of zoom in or out; `None` is back to 100%.
    pub fn browser_zoom(&mut self, tab: &str, inwards: Option<bool>) {
        let Some(now) = self.browser_tab(tab).map(|tab| tab.shown.zoom()) else {
            return;
        };
        let next = inwards.map_or(1.0, |inwards| zoom_step(now, inwards));
        self.browser_adjust(tab, Adjust::Zoom(next));
    }

    /// Gives the tab's page a size, and keeps the lock once the server has taken it.
    fn resize_browser_page(&mut self, tab: &str, viewport: &Viewport, lock: Option<f64>) {
        if self.extras.devices.pending {
            return;
        }
        let Some(thread) = self.thread_id() else {
            return;
        };
        let call = browser_extras::resize(thread, tab, viewport);
        self.extras.devices.pending = true;
        self.call(call, move |main, answer| {
            main.extras.devices.pending = false;
            match answer {
                Ok(_) => main.extras.devices.lock = lock,
                Err(refusal) => {
                    let what = if unknown(&refusal) {
                        "It is not known whether the browser viewport was resized."
                    } else {
                        "Unable to resize browser viewport."
                    };
                    main.notify(Notice::error(format!("{what} {}", refusal.text)));
                }
            }
            main.sync_browser_extras();
        });
    }

    fn browser_viewport(&self, tab: &str) -> Option<Viewport> {
        self.browser_tab(tab).map(|tab| tab.shown.viewport.clone())
    }

    /// "Show device toolbar" gives the page the room it has as a size of its own; "Hide" lets
    /// it fill the panel again.
    pub fn toggle_browser_devices(&mut self, tab: &str) {
        let Some(viewport) = self.browser_viewport(tab) else {
            return;
        };
        if viewport != Viewport::Fill {
            self.close_browser_devices(tab);
            return;
        }
        // The size chosen for new tabs, else the room the page has.
        let mut next = browser_settings::viewport(self.device());
        if next == Viewport::Fill {
            let zoom = self.browser_tab(tab).map_or(1.0, |tab| tab.shown.zoom());
            next = self
                .page
                .area
                .map_or(Viewport::Freeform(1024, 768), |area| {
                    browser_extras::fitted(
                        f64::from(area.width) / zoom,
                        f64::from(area.height - TOOLBAR) / zoom,
                    )
                });
        }
        self.resize_browser_page(tab, &next, None);
    }

    pub fn close_browser_devices(&mut self, tab: &str) {
        self.resize_browser_page(tab, &Viewport::Fill, None);
    }

    /// A device of the list; `None` is "Responsive".
    pub fn browser_pick_preset(&mut self, tab: &str, preset: Option<&str>) {
        let Some(now) = self.browser_viewport(tab) else {
            return;
        };
        let lock = self.extras.devices.lock;
        match preset {
            None => {
                if let Viewport::Preset(_, width, height) = now {
                    self.resize_browser_page(tab, &Viewport::Freeform(width, height), lock);
                }
            }
            Some(id) => {
                if let Some(next) = Viewport::of_preset(id) {
                    let shape = next.size().map(|(w, h)| f64::from(w) / f64::from(h));
                    self.resize_browser_page(tab, &next, lock.and(shape));
                }
            }
        }
    }

    pub fn rotate_browser_page(&mut self, tab: &str) {
        let Some(now) = self.browser_viewport(tab) else {
            return;
        };
        // What is typed and not yet applied is what is turned.
        let typed = self.extras.devices.typed();
        let source = match typed {
            Some((width, height)) if Some((width, height)) != now.size() => {
                Viewport::Freeform(width, height)
            }
            _ => now,
        };
        let lock = self.extras.devices.lock.map(f64::recip);
        self.resize_browser_page(tab, &source.turned(), lock);
    }

    pub fn lock_browser_shape(&mut self, tab: &str) {
        let _ = tab;
        let devices = &mut self.extras.devices;
        devices.lock = match devices.lock {
            Some(_) => None,
            None => devices.typed().map(|(w, h)| f64::from(w) / f64::from(h)),
        };
    }

    /// Enter in a field, or the toolbar left: the typed size, if it is another and can be.
    pub fn browser_apply_size(&mut self, tab: &str) {
        let Some(now) = self
            .browser_viewport(tab)
            .and_then(|viewport| viewport.size())
        else {
            return;
        };
        match self.extras.devices.typed() {
            Some(size) if size != now => {
                let lock = self.extras.devices.lock;
                self.resize_browser_page(tab, &Viewport::Freeform(size.0, size.1), lock);
            }
            _ => self.extras.devices.reset(),
        }
    }

    /// Saves the file an address turned out to be.
    pub fn save_browser_file(&mut self, tab: &str, id: &str, name: &str, folder: &Path) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let offered = &mut self.browser_extras.offered;
        if !offered.iter().any(|one| one.download.id == id) {
            offered.push(Offered {
                thread,
                tab: tab.to_owned(),
                download: Download {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    size: 0,
                },
                state: Saving::Offered,
                seen: false,
            });
            trim(offered);
        }
        self.save_browser_download(id, folder);
    }
}

const FILES_DROPPED: &str =
    "The files were not sent: the page that asked for them is no longer the one shown.";

/// What is said of a picker's answer that did not come back well.
fn not_answered(refusal: &Refusal, cancel: bool) -> String {
    let what = match (unknown(refusal), cancel) {
        (true, true) => "It is not known whether the page's file request was cancelled.",
        (true, false) => "It is not known whether the page got the files.",
        (false, true) => "Could not cancel the page's file request.",
        (false, false) => "Could not send the files to the page.",
    };
    format!("{what} {}", refusal.text)
}
