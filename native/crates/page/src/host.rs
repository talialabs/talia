//! What a page asks of the world around it. There is none but the app: nothing is fetched, and
//! what a page wants of the app is written down until the app reads it.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use blitz_traits::navigation::{NavigationOptions, NavigationProvider};
use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request, Url};
use blitz_traits::shell::{ClipboardError, ShellProvider};
use blitz_vibey_script::{DefaultScriptFetcher, FetchError, ScriptFetcher};
use cursor_icon::CursorIcon;
use serde::{Deserialize, Serialize};

/// The keys a page has a use for outside of its fields for text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Keys {
    #[default]
    None,
    /// Those that move a slider: the arrows, Home, End, PageUp and PageDown.
    Steps,
    /// All that are no shortcut, for a script that listens.
    All,
}

/// Something the page wants of the app, or that the app has to know.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Told {
    /// The mouse has this shape from now on, by its name in CSS.
    Cursor(String),
    /// A link was followed.
    Link(String),
    /// This goes to the clipboard.
    Copy(String),
    /// The page waits for the clipboard's text ([`crate::Input::Paste`]).
    Paste,
    /// Whether a field for text has the keyboard.
    Typing(bool),
    /// Which keys something else has a use for: a slider that was pressed, or a script.
    Keys(Keys),
    /// What a `title` under the mouse says, to be shown beside the mouse; `None`: no more.
    Hint(Option<String>),
    /// How far down the place is that was asked for, in whole CSS pixels ([`crate::Input::Find`]).
    /// `None`: there is none of that name.
    Found(Option<u32>),
}

/// Where a page that is a file lies, as it is told: no such host exists.
pub const BESIDE: &str = "http://page.invalid/";

/// The files that lie beside a page that is a file itself, by their addresses from its folder on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Beside {
    /// `None`: there is no such file.
    pub files: BTreeMap<String, Option<Bytes>>,
    /// Those are all there will be: any other is missing.
    pub is_all: bool,
    /// The page is a chapter of a book, which lies in that folder.
    pub chapter: Option<Chapter>,
}

/// A chapter of a book. It is read, not run: its scripts do nothing, and every link in it is told.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    /// Its address from the top of the book on: what it names is found from there.
    pub address: String,
    pub is_xml: bool,
    /// It chooses no colours of its own and gets those of the app.
    pub is_plain: bool,
    /// Its pages have a size of their own, and no margins are added.
    pub is_fixed: bool,
}

/// What a page gets for an address.
enum Found {
    Bytes(Bytes),
    /// A browser would not have it either.
    Missing,
    /// It is not of the page's folder.
    Outside,
}

#[derive(Default)]
struct State {
    /// The files it asked for that it was not given.
    wanted: Vec<String>,
    told: Vec<Told>,
    outside: Option<String>,
    redraws: u32,
}

#[derive(Default)]
pub(crate) struct Host {
    state: Mutex<State>,
    beside: Option<Beside>,
}

impl Host {
    pub(crate) fn new(beside: Option<Beside>) -> Self {
        Self {
            beside,
            ..Self::default()
        }
    }

    /// The files beside the page it asked for and was not given.
    pub(crate) fn wanted(&self) -> Vec<String> {
        self.state().wanted.clone()
    }

    fn find(&self, url: &Url) -> Found {
        let beside = self.beside.as_ref().zip(url.as_str().strip_prefix(BESIDE));
        let Some((beside, path)) = beside else {
            self.refused(url);
            return Found::Outside;
        };
        let path = path.split(['?', '#']).next().unwrap_or_default();
        match beside.files.get(path) {
            Some(Some(bytes)) => return Found::Bytes(bytes.clone()),
            None if !beside.is_all => {
                let mut state = self.state();
                if !state.wanted.iter().any(|one| one == path) {
                    state.wanted.push(path.to_owned());
                }
            }
            _ => {}
        }
        Found::Missing
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn tell(&self, told: Told) {
        self.state().told.push(told);
    }

    pub(crate) fn told(&self) -> Vec<Told> {
        std::mem::take(&mut self.state().told)
    }

    /// The first address outside the page it wanted something from.
    pub(crate) fn outside(&self) -> Option<String> {
        self.state().outside.clone()
    }

    /// How often a redraw was asked for since the last question.
    pub(crate) fn redraws(&self) -> u32 {
        std::mem::take(&mut self.state().redraws)
    }

    fn refused(&self, url: &Url) {
        self.state().outside.get_or_insert_with(|| url.to_string());
    }
}

impl NetProvider for Host {
    fn fetch(&self, _: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.to_string();
        if request.url.scheme() != "data" {
            match self.find(&request.url) {
                Found::Bytes(bytes) => handler.bytes(url, bytes),
                Found::Missing => handler.error(url, "there is no such file".to_owned()),
                Found::Outside => {
                    handler.error(url, "pages are drawn without a network".to_owned());
                }
            }
            return;
        }
        let decoded = data_url::DataUrl::process(&url)
            .ok()
            .and_then(|data| data.decode_to_vec().ok());
        match decoded {
            Some((bytes, _)) => handler.bytes(url, Bytes::from(bytes)),
            None => handler.error(url, "not a data: address".to_owned()),
        }
    }
}

impl NavigationProvider for Host {
    fn navigate_to(&self, options: NavigationOptions) {
        self.tell(Told::Link(options.url.to_string()));
    }
}

impl ShellProvider for Host {
    fn request_redraw(&self) {
        self.state().redraws += 1;
    }

    fn set_cursor(&self, icon: Option<CursorIcon>) {
        let name = icon.unwrap_or_default().name().to_owned();
        self.tell(Told::Cursor(name));
    }

    fn set_ime_enabled(&self, is_enabled: bool) {
        self.tell(Told::Typing(is_enabled));
    }

    fn request_clipboard_text(&self) -> Result<(), ClipboardError> {
        self.tell(Told::Paste);
        Ok(())
    }

    fn set_clipboard_text(&self, text: String) -> Result<(), ClipboardError> {
        self.tell(Told::Copy(text));
        Ok(())
    }
}

/// Scripts that are not in the page's own text.
pub(crate) struct Scripts(pub(crate) std::sync::Arc<Host>);

impl ScriptFetcher for Scripts {
    fn fetch(&self, url: &Url) -> Result<String, FetchError> {
        if url.scheme() == "data" {
            return DefaultScriptFetcher.fetch(url);
        }
        match self.0.find(url) {
            Found::Bytes(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
            Found::Missing | Found::Outside => Err(FetchError::Forbidden(url.clone())),
        }
    }
}
