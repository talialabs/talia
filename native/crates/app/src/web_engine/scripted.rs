//! An engine that runs nothing, for pictures and tests: what a page would say is put into it, and what
//! it is told is kept.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rune::{El, Pixels, SurfaceFit, Waker, el};
use serde_json::Value;

use super::mcp::{Opened, Said};
use super::{Engine, Lost, Web};

/// One page of it.
#[derive(Debug, Default)]
pub struct Page {
    pub address: String,
    pub says: RefCell<Vec<Said>>,
    pub heard: RefCell<Vec<String>>,
    pub ends: RefCell<Option<Lost>>,
    pub ground: Cell<[u8; 3]>,
    pub picture: Pixels,
}

impl Page {
    /// What an app was told since this was last asked.
    ///
    /// # Panics
    /// When that is no call of the script's.
    #[must_use]
    pub fn told(&self) -> Vec<Value> {
        let heard = self.heard.take().into_iter();
        heard
            .map(|script| {
                let inside = script.strip_prefix("taliaSays(");
                let words = inside.and_then(|rest| rest.strip_suffix(')'));
                let words: Option<String> = words.and_then(|one| serde_json::from_str(one).ok());
                let told = words.and_then(|words| serde_json::from_str(&words).ok());
                told.unwrap_or_else(|| panic!("{script}"))
            })
            .collect()
    }
}

/// All that were run, the oldest first.
#[derive(Clone, Debug, Default)]
pub struct Scripted(pub Rc<RefCell<Vec<Rc<Page>>>>);

impl Scripted {
    fn page(&self, address: &str, ground: [u8; 3]) -> Rc<dyn Web> {
        let page = Rc::new(Page {
            address: address.to_owned(),
            ground: Cell::new(ground),
            ..Page::default()
        });
        self.0.borrow_mut().push(Rc::clone(&page));
        Rc::new(page)
    }
}

impl Engine for Scripted {
    fn open(&self, address: &str, _: Option<Waker>) -> Rc<dyn Web> {
        self.page(address, [255; 3])
    }

    fn run(&self, app: Opened) -> Rc<dyn Web> {
        self.page(&app.address, app.ground)
    }
}

impl Web for Rc<Page> {
    fn show(&self, _: &str) {}
    fn reload(&self) {}

    fn tend(&self) -> Result<bool, Lost> {
        self.ends.borrow_mut().take().map_or(Ok(true), Err)
    }

    fn said(&self) -> Vec<Said> {
        self.says.take()
    }

    fn hears(&self, script: String) {
        self.heard.borrow_mut().push(script);
    }

    fn ground(&self, colour: [u8; 3]) {
        self.ground.set(colour);
    }

    fn links(&self) -> Vec<String> {
        Vec::new()
    }

    fn draw(&self, place: El) -> El {
        place.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(&self.picture, SurfaceFit::Fit),
        )
    }
}
