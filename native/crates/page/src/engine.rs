//! What runs the pages' scripts, made ready before a page needs it.

use blitz_dom::{BaseDocument, Document as _, DocumentConfig};
use blitz_html::DocumentHtmlParser;
use blitz_vibey_script::ScriptDocument;

/// Browser functions Blitz's scripts lack.
const PRELUDE: &str = include_str!("prelude.js");
const CANVAS: &str = include_str!("canvas.js");

/// A script engine that waits for a page. Starting one takes several times as long as laying out
/// and painting a page, so it is done while nothing else is to do.
#[derive(Default)]
pub struct Engine(Option<ScriptDocument>);

impl Engine {
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.0.is_some()
    }

    /// Starts one, if none waits.
    pub fn prepare(&mut self) {
        self.0.get_or_insert_with(|| {
            let mut blank = BaseDocument::new(DocumentConfig::default());
            DocumentHtmlParser::parse_into_mutator(&mut blank.mutate(), "<!doctype html><html>");
            started(blank)
        });
    }

    /// The engine with this page in it instead of the empty one it was started with.
    pub(crate) fn take(&mut self, page: BaseDocument) -> ScriptDocument {
        // An engine keeps the address it was started with, and the one that waits has none.
        if page.base_url().scheme() != "data" {
            return started(page);
        }
        let Some(mut ready) = self.0.take() else {
            return started(page);
        };
        // While it started it saw the empty page's root element, which it knows by its number.
        let root = |doc: &BaseDocument| doc.try_root_element().map(|root| root.id);
        let is_same = root(&ready.inner()) == root(&page);
        if !is_same {
            return started(page);
        }
        *ready.inner_mut() = page;
        ready
    }
}

fn started(page: BaseDocument) -> ScriptDocument {
    let mut engine = ScriptDocument::from_base_document(page).without_timer_thread();
    engine.eval(PRELUDE);
    engine.eval(CANVAS);
    engine
}
