//! The download button of a file of a message and of every video and sound in a chat, and "Save
//! video". The client writes the file into the folder for downloads as it comes, from the server
//! that has it or from the web (`client/src/media_files.rs`), so that its size does not matter.

use std::path::PathBuf;

use talia_native_client::attached;
use talia_native_client::browser_files::Job;
use talia_native_client::pictures::{self, Named};
use talia_native_client::{Call, Refusal};

use super::Main;
use super::notices::Notice;
use super::viewer::{Origin, no_file, played_origin};

/// Where a file is got from.
enum Place {
    /// The server is asked with this for a path of its own to it.
    Server(Call),
    Web(String),
}

/// What is said of one download, from the press to its end.
struct Told {
    notice: u64,
    failed: String,
}

impl Told {
    fn failed(self, main: &mut Main, refusal: Refusal) {
        let why = Notice::error(self.failed).text(refusal.text);
        main.replace_notice(self.notice, why);
    }
}

impl Main {
    /// The button of a video or a sound: `key` is what its player is kept under.
    pub fn download_played(&mut self, folder: PathBuf, key: &str, name: &str) {
        let (beside, origin) = played_origin(key);
        let failed = format!("Could not download {name}");
        self.download_media(folder, beside, &origin, name, failed);
    }

    /// The button of a sent file's card.
    pub fn download_attachment(&mut self, folder: PathBuf, id: &str, name: &str) {
        let origin = Origin::Attachment(id.to_owned());
        let failed = format!("Could not download {name}");
        self.download_media(folder, None, &origin, name, failed);
    }

    /// Saves the file into `folder`, as a browser downloads. `failed` is what is said when it
    /// cannot be had. A picture is not saved here.
    pub(super) fn download_media(
        &mut self,
        folder: PathBuf,
        beside: Option<&str>,
        origin: &Origin,
        name: &str,
        failed: String,
    ) {
        let place = self.place_of_media(beside, origin);
        self.download_from_place(place, folder, name, failed);
    }

    /// The same for a file the server gives a path to when it is asked with `call`.
    pub(super) fn download_served(
        &mut self,
        call: Call,
        folder: PathBuf,
        name: &str,
        failed: String,
    ) {
        self.download_from_place(Some(Place::Server(call)), folder, name, failed);
    }

    fn download_from_place(
        &mut self,
        place: Option<Place>,
        folder: PathBuf,
        name: &str,
        failed: String,
    ) {
        let name = name.to_owned();
        let notice = self.notify(Notice::loading(format!("Downloading {name}…")));
        let told = Told { notice, failed };
        match place {
            None => told.failed(self, no_file()),
            Some(Place::Web(address)) => {
                let job = Job::Web {
                    address,
                    folder,
                    name,
                };
                self.keep_media(job, told);
            }
            Some(Place::Server(call)) => self.call(call, move |main, answer| {
                let path = answer.and_then(|answer| {
                    let path = attached::address(&answer).map(str::to_owned);
                    path.ok_or_else(no_file)
                });
                match path {
                    Ok(path) => main.keep_media(Job::Served { path, folder, name }, told),
                    Err(refusal) => told.failed(main, refusal),
                }
            }),
        }
    }

    fn place_of_media(&self, beside: Option<&str>, origin: &Origin) -> Option<Place> {
        let source = match origin {
            Origin::Attachment(id) => return Some(Place::Server(attached::ask(id))),
            Origin::Tab(key) => {
                let call = self.seen().players.asked(key)?;
                return Some(Place::Server(call.clone()));
            }
            Origin::Named { source, .. } => source,
            _ => return None,
        };
        match pictures::named(source, self.folder_of(beside).as_deref()) {
            Named::Web(address) => Some(Place::Web(address)),
            Named::File { path, relative } => {
                let thread = beside.or_else(|| self.thread_id())?;
                let call = pictures::file_address(thread, &path, relative);
                Some(Place::Server(call))
            }
            Named::Data(_) | Named::Blocked => None,
        }
    }

    fn keep_media(&mut self, job: Job, told: Told) {
        self.browser_file(job, move |main, saved| match saved {
            Ok(saved) => {
                let path = saved["path"].as_str().unwrap_or_default();
                let done = Notice::success("File downloaded").text(path);
                main.replace_notice(told.notice, done);
            }
            Err(refusal) => told.failed(main, refusal),
        });
    }
}
