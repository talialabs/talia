//! What a page asks of the world around it. There is none but the app: nothing is fetched, and
//! what a page wants of the app is written down until the app reads it.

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
}

#[derive(Default)]
struct State {
    told: Vec<Told>,
    outside: Option<String>,
    redraws: u32,
}

#[derive(Default)]
pub(crate) struct Host(Mutex<State>);

impl Host {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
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
            self.refused(&request.url);
            handler.error(url, "pages are drawn without a network".to_owned());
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
        self.0.refused(url);
        Err(FetchError::Forbidden(url.clone()))
    }
}
