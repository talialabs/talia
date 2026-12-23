//! The pictures of a pull request's page: those its texts name and the changed ones of its diff.
//! What the host gives out only to a signed-in request comes through the server
//! (`ChatMarkdownAssetImage`); the rest is got where it is.

use std::collections::HashMap;
use std::sync::Arc;

use rune::Image;
use talia_native_client::attached::{self, Source};
use talia_native_client::pictures::{self, Named};
use talia_native_client::{NOT_REACHED, pull_media};

use super::Main;
use super::viewer::{self, Entry, Origin};

/// How many are kept; past it they are forgotten and got again when they are drawn.
const MOST: usize = 128;

/// One picture: where it is named, and for which repository it is asked.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    /// The folder of the repository on the server.
    pub cwd: String,
    pub repository: String,
    /// As the text or the diff names it.
    pub source: String,
}

enum Shot {
    Asked,
    Decoding(Image, Arc<[u8]>),
    Ready(Image, Arc<[u8]>),
    Failed,
}

#[derive(Default)]
pub struct State {
    shots: HashMap<Key, Shot>,
}

impl State {
    #[must_use]
    pub fn ready(&self, key: &Key) -> Option<(&Image, &Arc<[u8]>)> {
        match self.shots.get(key)? {
            Shot::Ready(image, bytes) => Some((image, bytes)),
            Shot::Asked | Shot::Decoding(..) | Shot::Failed => None,
        }
    }

    #[must_use]
    pub fn failed(&self, key: &Key) -> bool {
        matches!(self.shots.get(key), Some(Shot::Failed))
    }
}

impl Main {
    /// Gets a picture that is on screen and not here.
    pub fn want_pull_picture(&mut self, key: Key) {
        if self.pull_media.shots.contains_key(&key) {
            return;
        }
        if self.pull_media.shots.len() >= MOST {
            self.pull_media.shots.clear();
        }
        self.pull_media.shots.insert(key.clone(), Shot::Asked);
        match pictures::named(&key.source, None) {
            Named::Web(address) => match pull_media::hosted(&address) {
                Some(fetch) => {
                    let call = pull_media::address(&key.cwd, &key.repository, &fetch);
                    self.call(call, move |main, answer| match answer {
                        Ok(answer) => match attached::address(&answer) {
                            Some(path) => {
                                main.get_pull_picture(key, Source::Path(path.to_owned()));
                            }
                            None => main.get_pull_picture(key, Source::Web(fetch)),
                        },
                        Err(refusal) if refusal.tag == NOT_REACHED => {
                            main.pull_media.shots.remove(&key);
                        }
                        // A host whose pictures the server cannot get may give them to anybody.
                        Err(_) => main.get_pull_picture(key, Source::Web(fetch)),
                    });
                }
                None => self.get_pull_picture(key, Source::Web(address)),
            },
            Named::Data(bytes) => self.keep_pull_picture(key, bytes.into()),
            // A pull request names no file of the server's machine.
            Named::File { .. } | Named::Blocked => {
                self.pull_media.shots.insert(key, Shot::Failed);
            }
        }
    }

    fn get_pull_picture(&mut self, key: Key, source: Source) {
        self.get_file(
            source,
            |_| None,
            move |main, file| match file {
                Ok(file) => main.keep_pull_picture(key, file.bytes),
                Err(refusal) if refusal.tag == NOT_REACHED => {
                    main.pull_media.shots.remove(&key);
                }
                Err(_) => {
                    main.pull_media.shots.insert(key, Shot::Failed);
                }
            },
        );
    }

    fn keep_pull_picture(&mut self, key: Key, bytes: Arc<[u8]>) {
        let image = self.cached_image(Arc::clone(&bytes));
        self.pull_media
            .shots
            .insert(key, Shot::Decoding(image, bytes));
    }

    /// True when a picture was decoded since this was last asked.
    pub(crate) fn pull_media_arrived(&mut self) -> bool {
        let mut arrived = false;
        for shot in self.pull_media.shots.values_mut() {
            if let Shot::Decoding(image, bytes) = shot
                && image.is_ready()
            {
                *shot = if image.error().is_some() {
                    Shot::Failed
                } else {
                    Shot::Ready(image.clone(), Arc::clone(bytes))
                };
                arrived = true;
            }
        }
        arrived
    }

    /// One that failed is asked for again when it is shown anew.
    pub fn retry_pull_picture(&mut self, key: &Key) {
        if self.pull_media.failed(key) {
            self.pull_media.shots.remove(key);
        }
    }

    /// Opens a picture of the page over the window.
    pub fn open_pull_picture(&mut self, key: &Key, alt: &str) {
        let Some((_, bytes)) = self.pull_media.ready(key) else {
            return;
        };
        let address = match pictures::named(&key.source, None) {
            Named::Web(address) => Some(address),
            _ => None,
        };
        let entry = Entry {
            origin: Origin::Hosted {
                address,
                bytes: Arc::clone(bytes),
            },
            name: viewer::name_of(&key.source, alt),
        };
        self.open_among(None, vec![entry], 0);
    }
}
