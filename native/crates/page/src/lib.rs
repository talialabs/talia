//! A page an agent showed (`html_render`, `html_preview`), laid out, run and painted here instead
//! of by a browser on the server. Blitz does the work; this crate fits it to the app: the app's
//! look and fonts, what a person does with mouse and keys, and what the page wants of the app.
//!
//! What this cannot show as a browser would is left out, and [`Page::lacks`] says so. Nothing is
//! ever fetched for a page: one that is a file gets those beside it from the app ([`Beside`]).

mod book;
mod canvas;
mod damage;
mod engine;
mod fonts;
mod host;
mod input;
mod source;

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use anyrender::{AntiAliasing, ImageRenderer as _, PaintScene as _, Scene};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::{
    BaseDocument, BoundingRect, Document, DocumentConfig, Node, NodeId, PlainDocument,
    UserAgentStylesheet, local_name,
};
use blitz_html::{DocumentHtmlParser, HtmlProvider};
use blitz_traits::events::{BlitzPointerId, UiEvent};
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_traits::time::Timestamp;
use blitz_vibey_script::ScriptDocument;
use kurbo::{Affine, Rect};
use peniko::{Color, Fill};
use serde::{Deserialize, Serialize};

pub use blitz_traits::net::Bytes;
pub use blitz_vibey_script::ConsoleMessages;
pub use engine::Engine;
pub use fonts::Fonts;
pub use host::{BESIDE, Beside, Chapter, Keys, Told};
pub use input::{Held, Input, Mouse};
pub use source::Look;

use host::{Host, Scripts};

/// The height a page is told of until its own is known, as on the server (`crates/talia-preview`).
const FIRST_HEIGHT: f32 = 600.0;

/// How long a page's scripts may still draw its first picture (`requestAnimationFrame`, short
/// timers), in the page's own time.
const FIRST_DRAWING: Duration = Duration::from_millis(100);

/// No page is painted taller than this many of the screen's pixels: a chapter of a book may be long.
pub const TALLEST: u32 = 1 << 20;

/// What a loop may do before it is taken for endless and its script is stopped.
const LOOPS: u64 = 20_000_000;

/// What of a page this crate does not show as a browser does. The rest of it is shown.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unsupported {
    #[error("it has a <{0}>")]
    Element(String),
    #[error("its styles use {0}")]
    Style(&'static str),
    #[error("it needs {0}")]
    Outside(String),
    #[error("a script failed: {0}")]
    Script(String),
    #[error("it is empty")]
    Empty,
}

/// How wide a page is, in CSS pixels, and how many of the screen's make one of them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub width: f32,
    pub scale: f32,
}

impl Size {
    /// How many of the screen's pixels a page of this size is wide.
    #[must_use]
    pub fn pixels(self) -> u32 {
        self.physical(self.width)
    }

    fn physical(self, css: f32) -> u32 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            clippy::cast_sign_loss,
            reason = "clamped first"
        )]
        let pixels = (css * self.scale).ceil().clamp(1.0, TALLEST as f32) as u32;
        pixels
    }
}

/// A part of the page that scrolls by itself, in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scroller {
    /// Left, top, width and height.
    pub place: [f32; 4],
    /// How far it can still go: left, right, up and down.
    pub room: [f32; 4],
}

enum Kind {
    Still(Box<PlainDocument>),
    Run(Box<ScriptDocument>),
}

impl Kind {
    fn document(&mut self) -> &mut dyn Document {
        match self {
            Self::Still(doc) => &mut **doc,
            Self::Run(doc) => &mut **doc,
        }
    }
}

/// A page that is open. All times are on one clock of the caller's that never goes back.
pub struct Page {
    kind: Kind,
    host: Arc<Host>,
    /// What its scripts draw.
    canvases: canvas::Shared,
    /// It came from the server's tools and stands on the app's ground. Others, such as a file
    /// somebody saved, have one of their own.
    is_of_the_server: bool,
    prefers_dark: bool,
    size: Size,
    height: f32,
    /// Whether the page is told its own height as the window's. Not when it then grows again,
    /// as with an element of `height: 50vh` beside others.
    follows: bool,
    /// The picture as it was last recorded, and how large the page was then.
    scene: Scene,
    recorded: (u32, u32),
    /// Something may look different since then.
    is_stale: bool,
    /// The rows that are different since [`Page::changes`] was last asked.
    changed: Option<(f64, f64)>,
    hint: Option<String>,
    /// A script listens for keys.
    hears: bool,
    /// A script wants to know what comes of each layout.
    looks: bool,
    /// What [`Told::Keys`] said last.
    takes_keys: Keys,
    /// When it last did something by itself.
    ticked: Duration,
    /// The first thing in it that is not shown as in a browser.
    lacks: Option<Unsupported>,
}

/// Where an element is. An empty one, as books have them to mark a place, has none of its own: it is
/// where the next element with a place is, else where the one is that it stands in.
fn place_of(doc: &BaseDocument, of: NodeId) -> Option<BoundingRect> {
    let place = |id| {
        // Blitz panics when it is asked where a text or a comment is.
        doc.get_node(id).filter(|node| node.is_element())?;
        let rect = doc.get_client_bounding_rect(id)?;
        (rect.width > 0.0 || rect.height > 0.0).then_some(rect)
    };
    let mut at = of;
    loop {
        if let Some(rect) = place(at) {
            return Some(rect);
        }
        let above = doc.get_node(at)?.parent?;
        let beside = &doc.get_node(above)?.children;
        let after = beside.iter().skip_while(|one| **one != at).skip(1);
        let after = after.filter_map(|one| doc.get_node(*one));
        // Another mark may be between them; a text is part of what they stand in.
        let mut after =
            after.take_while(|node| node.text_data().is_none() || node.is_whitespace_node());
        if let Some(rect) = after.find_map(|node| place(node.id)) {
            return Some(rect);
        }
        at = above;
    }
}

impl Page {
    /// Reads, lays out and runs a page. What it has that this crate cannot show as a browser does
    /// is left out or stands in a plain box, and [`Page::lacks`] says so.
    ///
    /// # Errors
    ///
    /// When there is nothing in it.
    pub fn open(
        html: &str,
        look: &Look,
        fonts: &Fonts,
        engine: &mut Engine,
        size: Size,
        now: Duration,
    ) -> Result<Self, Unsupported> {
        Self::open_file(html, None, look, fonts, engine, size, now)
    }

    /// [`Page::open`] of a page that is a file, with what lies beside it. [`Page::wants`] says what
    /// it asked for that was not given.
    ///
    /// # Errors
    ///
    /// When there is nothing in it.
    pub fn open_file(
        html: &str,
        beside: Option<Beside>,
        look: &Look,
        fonts: &Fonts,
        engine: &mut Engine,
        size: Size,
        now: Duration,
    ) -> Result<Self, Unsupported> {
        let chapter = beside.as_ref().and_then(|beside| beside.chapter.clone());
        let base_url = beside.is_some().then(|| {
            let address = chapter.as_ref().map_or("", |chapter| &chapter.address);
            format!("{BESIDE}{address}")
        });
        let host = Arc::new(Host::new(beside));
        let scheme = if look.dark {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        };
        let mut base = BaseDocument::new(DocumentConfig {
            viewport: Some(Viewport::new(
                size.physical(size.width),
                size.physical(FIRST_HEIGHT),
                size.scale,
                scheme,
            )),
            base_url,
            net_provider: Some(host.clone()),
            navigation_provider: Some(host.clone()),
            shell_provider: Some(host.clone()),
            html_parser_provider: Some(Arc::new(HtmlProvider)),
            font_ctx: Some(fonts.context()),
            time_origin: Timestamp::from_duration(now),
            ..DocumentConfig::default()
        });
        match &chapter {
            Some(chapter) => book::read(&mut base, html, chapter, look),
            None => {
                let html = source::fitted(html, look);
                DocumentHtmlParser::parse_into_mutator(&mut base.mutate(), &html);
            }
        }
        let (runs, lacks) = runs(&base);
        let runs = runs && chapter.is_none();
        base.add_user_agent_stylesheet(UserAgentStylesheet::parse(STANDS_IN));
        if let Some(schemes) = told_schemes(&base) {
            let sheet = format!(":root{{color-scheme:{schemes}}}");
            base.add_user_agent_stylesheet(UserAgentStylesheet::parse(&sheet));
        }
        // The pictures in the page are read before a script asks for their size.
        base.handle_messages();
        let canvases = canvas::Shared::new(fonts.context());
        let kind = if runs {
            let mut doc = engine
                .take(base)
                .with_virtual_time()
                .with_fetcher(Scripts(host.clone()))
                .with_host(canvases.clone());
            doc.runtime_limits_mut().set_loop_iteration_limit(LOOPS);
            Kind::Run(Box::new(doc))
        } else {
            Kind::Still(Box::new(PlainDocument(base)))
        };
        let mut page = Self {
            kind,
            host,
            canvases,
            is_of_the_server: source::is_of_the_server(html),
            prefers_dark: look.dark,
            size,
            height: FIRST_HEIGHT,
            follows: true,
            scene: Scene::new(),
            recorded: (0, 0),
            is_stale: true,
            changed: None,
            hint: None,
            hears: false,
            looks: false,
            takes_keys: Keys::None,
            ticked: now,
            lacks,
        };
        page.start(look, now)?;
        Ok(page)
    }

    fn start(&mut self, look: &Look, now: Duration) -> Result<(), Unsupported> {
        if let Kind::Run(doc) = &mut self.kind {
            let scheme = if look.dark { "dark" } else { "light" };
            doc.eval(&format!("__page.start(\"{scheme}\")"));
            doc.execute_scripts();
            let until = Timestamp::from_duration(now + FIRST_DRAWING);
            // Each round is a timer or a frame; a page that never rests is drawn as it then is.
            for _ in 0..12 {
                doc.poll(None);
                match doc.next_deadline().filter(|next| *next <= until) {
                    Some(next) => doc.advance_clock_to(next),
                    None => break,
                }
            }
            let needs = self.canvases.needs().map(Unsupported::Outside);
            // A browser does not have what was in a missing script either.
            let lacks_script = lacks_script(&doc.inner());
            let counts = |error: &String| !(lacks_script && error.contains(" is not defined"));
            let error = doc.take_js_errors().into_iter().find(counts);
            let error = error.map(Unsupported::Script);
            // What its scripts have put into it.
            let (_, more) = runs(&doc.inner());
            self.lacks = self.lacks.take().or(needs).or(error).or(more);
            doc.eval("__page.started()");
            self.messages();
        }
        self.settle(now);
        let outside = self.host.outside().map(Unsupported::Outside);
        self.lacks = self.lacks.take().or(outside);
        if self.document().try_root_element().is_none() {
            return Err(Unsupported::Empty);
        }
        Ok(())
    }

    /// The files beside it that it asked for and was not given ([`Beside::is_all`]).
    #[must_use]
    pub fn wants(&self) -> Vec<String> {
        self.host.wanted()
    }

    /// What of it is not shown as in a browser.
    #[must_use]
    pub fn lacks(&self) -> Option<&Unsupported> {
        self.lacks.as_ref()
    }

    /// What its scripts wrote to the console and the errors nothing caught, since the last
    /// question: the first of them, and how many more there were.
    pub fn said(&mut self) -> ConsoleMessages {
        match &mut self.kind {
            Kind::Still(_) => ConsoleMessages::default(),
            Kind::Run(doc) => doc.take_console(),
        }
    }

    fn document(&mut self) -> blitz_dom::DocGuardMut<'_> {
        self.kind.document().inner_mut()
    }

    /// Lays out what has changed, and tells the scripts that look at it.
    fn lay_out(&mut self, at: Timestamp) {
        self.kind.document().resolve_and_settle(at, None);
        if let (Kind::Run(doc), true) = (&mut self.kind, self.looks) {
            doc.eval("__page.laid()");
            doc.resolve_and_settle(at, None);
        }
    }

    /// Lays out what has changed, and tells the page its new height.
    fn settle(&mut self, now: Duration) {
        let at = Timestamp::from_duration(now);
        if let Kind::Run(doc) = &mut self.kind {
            doc.advance_clock_to(at);
        }
        self.lay_out(at);
        let height = self.measure();
        if self.follows && self.told_height() != self.size.physical(height) {
            self.tell_height(height);
            self.lay_out(at);
            if (self.measure() - height).abs() > 1.0 {
                self.follows = false;
                self.tell_height(FIRST_HEIGHT);
                self.lay_out(at);
            }
        }
        self.height = self.measure();
        let mut doc = self.document();
        if doc.viewport_scroll().y != 0.0 {
            doc.set_viewport_scroll(blitz_dom::Point { x: 0.0, y: 0.0 });
        }
        drop(doc);
        self.is_stale = true;
    }

    fn told_height(&mut self) -> u32 {
        self.document().viewport().window_size.1
    }

    fn tell_height(&mut self, height: f32) {
        let height = self.size.physical(height);
        self.document().viewport_mut().window_size.1 = height;
    }

    /// As the server measures it: what can be scrolled to, or the root element when that is
    /// less than the window.
    fn measure(&mut self) -> f32 {
        let doc = self.document();
        let Some(root) = doc.try_root_element() else {
            return 0.0;
        };
        let layout = root.final_layout();
        layout.size.height.max(root.scroll_height())
    }

    /// The page's height in CSS pixels.
    #[must_use]
    pub fn height(&self) -> f32 {
        self.height
    }

    /// The size of the whole page on the screen, in its pixels.
    #[must_use]
    pub fn pixels(&self) -> (u32, u32) {
        (
            self.size.physical(self.size.width),
            self.size.physical(self.height),
        )
    }

    /// Gives the page another width or another sharpness.
    pub fn resize(&mut self, size: Size, now: Duration) {
        if size == self.size {
            return;
        }
        self.size = size;
        self.follows = true;
        // A script that draws as tall as the window gets the same one as at first, or its drawing
        // would be another part of the last one each time.
        let height = match &self.kind {
            Kind::Still(_) => size.physical(self.height),
            Kind::Run(_) => size.physical(FIRST_HEIGHT),
        };
        let mut doc = self.document();
        let mut viewport = doc.viewport_mut();
        viewport.window_size = (size.physical(size.width), height);
        viewport.hidpi_scale = size.scale;
        drop(viewport);
        drop(doc);
        if let Kind::Run(doc) = &mut self.kind {
            doc.resolve_and_settle(Timestamp::from_duration(now), None);
            doc.eval("__page.resized()");
        }
        self.settle(now);
    }

    /// Something a person did. Says whether the page may look different now.
    pub fn input(&mut self, input: Input, now: Duration) -> bool {
        // The wheel turns what the mouse was last seen over, which may have been elsewhere.
        if let Input::Wheel(mouse, ..) = &input {
            self.input(Input::Move(*mouse), now);
        }
        let at = Timestamp::from_duration(now);
        if let Kind::Run(doc) = &mut self.kind {
            doc.advance_clock_to(at);
        }
        if let Input::Find(anchor) = &input {
            let found = self.find(anchor);
            self.host.tell(Told::Found(found));
            return false;
        }
        let mouse = input.mouse();
        let is_leaving = matches!(input, Input::Leave(_));
        let focused = match input {
            Input::Focus(is) => Some(is),
            _ => None,
        };
        self.host.redraws();
        if let Some(event) = input.event() {
            let event = UiEvent::new(event, at);
            self.kind.document().handle_ui_event(event);
        }
        // The mouse is only held by an element while a button is down.
        if is_leaving || mouse.is_some_and(|mouse| mouse.buttons == 0) {
            let mut doc = self.document();
            doc.release_pointer_capture(BlitzPointerId::MOUSE, None);
        }
        if let (Kind::Run(doc), Some(is)) = (&mut self.kind, focused) {
            doc.eval(&format!("__page.focused({is})"));
        }
        // A page with scripts asks for a redraw after every event, whether or not it changed.
        let asked = self.host.redraws();
        let changed = match &mut self.kind {
            Kind::Still(_) => asked > 0,
            Kind::Run(doc) => {
                asked > 1
                    || focused.is_some()
                    || doc.next_frame_deadline().is_some()
                    || self.canvases.is_changed(&doc.inner())
            }
        };
        if changed {
            self.settle(now);
        }
        self.messages();
        self.find_keys();
        if mouse.is_some() || is_leaving {
            self.find_hint();
        }
        changed
    }

    /// How far down the element is that has this name.
    fn find(&mut self, anchor: &str) -> Option<u32> {
        let doc = self.document();
        let rect = place_of(&doc, doc.get_fragment_target(anchor)?)?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped first"
        )]
        let top = rect.y.clamp(0.0, f64::from(TALLEST)) as u32;
        Some(top)
    }

    /// When the page next does something by itself: a timer, or the next frame of an animation.
    pub fn wakes_at(&mut self) -> Option<Duration> {
        let soonest = self.ticked + SHORTEST;
        match &mut self.kind {
            Kind::Still(doc) => {
                let doc = &doc.0;
                let frame = doc.is_animating().then(|| doc.frame_time() + FRAME);
                frame.or_else(|| doc.needs_wakeup_at())
            }
            Kind::Run(doc) => doc.next_deadline(),
        }
        .map(|due| due.since_origin().max(soonest))
    }

    /// Lets the page do what is due by itself. Says whether it may look different now.
    pub fn tick(&mut self, now: Duration) -> bool {
        let at = Timestamp::from_duration(now);
        self.ticked = now;
        self.host.redraws();
        let ran = match &mut self.kind {
            Kind::Still(doc) => doc.0.is_animating(),
            Kind::Run(doc) => {
                let animates = doc.inner().is_animating();
                doc.advance_clock_to(at);
                doc.poll(None) | animates
            }
        };
        let changed = ran || self.host.redraws() > 0;
        if changed {
            self.settle(now);
        }
        self.messages();
        changed
    }

    /// What the page's scripts said with `__blitz_send_message` (`prelude.js`).
    fn messages(&mut self) {
        let Kind::Run(doc) = &mut self.kind else {
            return;
        };
        // An error after the page was opened leaves it as it is, as in a browser.
        doc.take_js_errors();
        for message in doc.take_messages() {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            enum Message {
                Link(String),
                Copy(String),
                Keys,
                Looks,
            }
            match serde_json::from_str(&message) {
                Ok(Message::Link(address)) => self.host.tell(Told::Link(address)),
                Ok(Message::Copy(text)) => self.host.tell(Told::Copy(text)),
                Ok(Message::Keys) => self.hears = true,
                Ok(Message::Looks) => self.looks = true,
                Err(_) => {}
            }
        }
    }

    fn find_keys(&mut self) {
        let takes = if self.hears {
            Keys::All
        } else if self.document().is_range_focused() {
            Keys::Steps
        } else {
            Keys::None
        };
        if std::mem::replace(&mut self.takes_keys, takes) != takes {
            self.host.tell(Told::Keys(takes));
        }
    }

    fn find_hint(&mut self) {
        let doc = self.document();
        let mut node = doc.get_hover_node_id().and_then(|id| doc.get_node(id));
        let mut hint = None;
        while let Some(at) = node {
            hint = own_hint(&doc, at);
            if hint.is_some() {
                break;
            }
            node = at.parent.and_then(|id| doc.get_node(id));
        }
        drop(doc);
        let hint = hint.filter(|text| !text.is_empty());
        if hint != self.hint {
            self.hint.clone_from(&hint);
            self.host.tell(Told::Hint(hint));
        }
    }

    /// What the page wants of the app since the last question.
    pub fn told(&mut self) -> Vec<Told> {
        self.host.told()
    }

    /// The text that is marked, if any is.
    pub fn marked(&mut self) -> Option<String> {
        self.document().get_selected_text()
    }

    /// The parts that scroll by themselves and have somewhere to go.
    pub fn scrollers(&mut self) -> Vec<Scroller> {
        let doc = self.document();
        let mut found = Vec::new();
        for (id, node) in doc.tree().iter() {
            if !node.is_scroll_container() {
                continue;
            }
            let layout = node.final_layout();
            let (wide, tall) = (layout.scroll_width(), layout.scroll_height());
            if wide < 1.0 && tall < 1.0 {
                continue;
            }
            let Some(rect) = doc.get_client_bounding_rect(id) else {
                continue;
            };
            let at = node.scroll_offset();
            #[expect(clippy::cast_possible_truncation, reason = "far below what f32 holds")]
            let scroller = Scroller {
                place: [
                    rect.x as f32,
                    rect.y as f32,
                    rect.width as f32,
                    rect.height as f32,
                ],
                room: [
                    at.x as f32,
                    wide - at.x as f32,
                    at.y as f32,
                    tall - at.y as f32,
                ],
            };
            found.push(scroller);
        }
        found
    }

    /// Every element from `<body>` down with its box (left, top, width and height in CSS pixels),
    /// in the order of the text: what `querySelectorAll('body, body *')` finds in a browser.
    pub fn places(&mut self) -> Vec<(String, [f64; 4])> {
        fn walk(doc: &BaseDocument, node: &Node, found: &mut Vec<(String, [f64; 4])>) {
            if let Some(element) = node.element_data() {
                let rect = doc.get_client_bounding_rect(node.id);
                let place = rect.map_or([0.0; 4], |r| [r.x, r.y, r.width, r.height]);
                found.push((element.name.local.to_string(), place));
            }
            for child in node.children.iter().filter_map(|id| doc.get_node(*id)) {
                walk(doc, child, found);
            }
        }
        let doc = self.document();
        let mut found = Vec::new();
        if let Some(body) = doc.find_body_node() {
            walk(&doc, body, &mut found);
        }
        found
    }

    /// The words in the element with this id.
    pub fn text(&mut self, id: &str) -> Option<String> {
        let doc = self.document();
        let node = doc.get_node(doc.get_element_by_id(id)?)?;
        Some(node.text_content())
    }

    /// Whether what a browser has behind the page is dark.
    fn is_dark(&mut self) -> bool {
        let doc = self.kind.document().inner();
        let root = doc.try_root_element();
        let style = root.and_then(|root| root.primary_styles());
        let schemes = style.map_or(0, |style| style.slow_clone_color_scheme().raw_bits());
        let (has_light, has_dark) = (schemes & 1 != 0, schemes & 2 != 0);
        has_dark && (self.prefers_dark || !has_light)
    }

    /// Records the page's picture anew if it may be another one.
    fn record(&mut self) {
        if !std::mem::take(&mut self.is_stale) {
            return;
        }
        let size = self.pixels();
        let mut scene = Scene::new();
        // The app's ground shows through a page in a frame, unless the page is of the other scheme.
        let is_dark = self.is_dark();
        if !self.is_of_the_server || is_dark != self.prefers_dark {
            let color = if is_dark {
                Color::from_rgb8(18, 18, 18)
            } else {
                Color::WHITE
            };
            let all = Rect::new(0.0, 0.0, size.0.into(), size.1.into());
            let edges = AntiAliasing::Enabled;
            scene.fill(Fill::NonZero, Affine::IDENTITY, color, None, &all, edges);
        }
        let mut doc = self.kind.document().inner_mut();
        self.canvases.show(&mut doc);
        blitz_paint::paint_scene(&mut scene, &mut doc, 1.0, size.0, size.1, 0, 0);
        drop(doc);
        let changed = if size == self.recorded {
            damage::rows(&self.scene, &scene)
        } else {
            Some((0.0, f64::from(size.1)))
        };
        if let Some((top, bottom)) = changed {
            let before = self.changed.unwrap_or((top, bottom));
            self.changed = Some((before.0.min(top), before.1.max(bottom)));
        }
        self.scene = scene;
        self.recorded = size;
    }

    /// The rows, in the screen's pixels, that look different since this was last asked; all of
    /// them the first time and when the page has got another size.
    pub fn changes(&mut self) -> Option<Range<u32>> {
        self.record();
        let (top, bottom) = self.changed.take()?;
        let most = f64::from(self.recorded.1);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped first"
        )]
        let rows = top.clamp(0.0, most) as u32..bottom.clamp(0.0, most) as u32;
        (!rows.is_empty()).then_some(rows)
    }

    /// Paints some of the page's rows, counted in the screen's pixels from its top, as RGBA with
    /// four bytes each.
    pub fn paint(&mut self, painter: &mut Painter, rows: Range<u32>, into: &mut Vec<u8>) {
        self.record();
        let top = f64::from(rows.start);
        let height = rows.end.saturating_sub(rows.start).max(1);
        painter.paint(self.recorded.0, height, into, |to| {
            self.scene.replay(to, Affine::translate((0.0, -top)));
        });
    }
}

/// The interval between the frames of an animation.
const FRAME: Duration = Duration::from_millis(16);

/// The shortest interval between two things a page does by itself, as browsers have it for timers
/// that set one another off.
const SHORTEST: Duration = Duration::from_millis(4);

/// Turns pages into pixels. It keeps pictures it has unpacked, so one serves all pages.
#[derive(Default)]
pub struct Painter(Option<((u32, u32), VelloCpuImageRenderer)>);

impl Painter {
    fn paint(
        &mut self,
        width: u32,
        height: u32,
        into: &mut Vec<u8>,
        draw: impl FnOnce(&mut <VelloCpuImageRenderer as anyrender::ImageRenderer>::ScenePainter<'_>),
    ) {
        let (size, renderer) = self
            .0
            .get_or_insert_with(|| ((width, height), VelloCpuImageRenderer::new(width, height)));
        if *size == (width, height) {
            renderer.reset();
        } else {
            renderer.resize(width, height);
            *size = (width, height);
        }
        renderer.render_to_vec(draw, into);
    }
}

/// What the `title` of an element says, or the `<title>` in a drawing's shape.
fn own_hint(doc: &BaseDocument, node: &Node) -> Option<String> {
    let element = node.element_data()?;
    if let Some(title) = element.attr(local_name!("title")) {
        return Some(title.trim().to_owned());
    }
    if element.name.ns != blitz_dom::ns!(svg) {
        return None;
    }
    let mut children = node.children.iter().filter_map(|id| doc.get_node(*id));
    children
        .find(|child| child.data.is_element_with_tag_name(&local_name!("title")))
        .map(|title| title.text_content().trim().to_owned())
}

/// Elements Blitz has no picture for.
const UNKNOWN: [&str; 15] = [
    "audio",
    "embed",
    "filter",
    "foreignObject",
    "frameset",
    "iframe",
    "legend",
    "math",
    "meter",
    "object",
    "progress",
    "ruby",
    "select",
    "textPath",
    "video",
];

/// What stands in the place of what there is no picture of. A list to choose from shows what is
/// chosen.
const STANDS_IN: &str = "
    video, audio[controls], iframe, embed { display: inline-block; box-sizing: border-box;
        max-width: 100%; border: 1px solid rgba(128, 128, 128, 0.5); border-radius: 6px;
        background: rgba(128, 128, 128, 0.12) }
    audio { display: none }
    audio[controls] { width: 300px; height: 34px }
    audio > * { display: none }
    select { display: inline-block; padding: 1px 6px; border-radius: 4px;
        border: 1px solid rgba(128, 128, 128, 0.7) }
    select option { display: none }
    select option:first-child { display: block }
    select:has(option[selected]) option { display: none }
    select option[selected], select:has(option[selected]) option[selected] { display: block }
    progress, meter { display: inline-block; width: 160px; height: 8px; border-radius: 4px;
        background: rgba(128, 128, 128, 0.4) }
";

/// What Blitz does not know in a style sheet, or draws otherwise than browsers.
const UNKNOWN_STYLES: [&str; 27] = [
    "-webkit-box",
    "-webkit-line-clamp",
    "-webkit-slider-runnable-track",
    "-webkit-slider-thumb",
    "@container",
    "brightness(",
    "column-count",
    "column-width",
    "columns",
    "container-type",
    "contrast(",
    "field-sizing",
    "grayscale(",
    "hue-rotate(",
    "initial-letter",
    "invert(",
    "line-clamp",
    "perspective",
    "preserve-3d",
    "rotate3d(",
    "rotateX(",
    "rotateY(",
    "saturate(",
    "sepia(",
    "shape-outside",
    "translateZ(",
    "writing-mode",
];

/// The first word in a style sheet that Blitz can't do as it should.
fn unknown_style(css: &str) -> Option<&'static str> {
    let belongs = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    UNKNOWN_STYLES.into_iter().find(|word| {
        css.match_indices(word).any(|(at, _)| {
            let is_start = !css[..at].ends_with(belongs) || word.starts_with(['-', '@']);
            let is_end = word.ends_with('(') || !css[at + word.len()..].starts_with(belongs);
            // A class may go by such a name.
            is_start && is_end && !css[..at].ends_with(['.', '#'])
        })
    })
}

/// Kinds of `<input>` it draws as a line to write on, which they are not.
const UNKNOWN_INPUTS: [&str; 7] = [
    "color",
    "date",
    "datetime-local",
    "file",
    "month",
    "time",
    "week",
];

/// How a style sheet names something of another place without saying how to get there.
const ELSEWHERE: [&str; 5] = [
    "url(//",
    "url('//",
    "url(\"//",
    "@import '//",
    "@import \"//",
];

/// The address of something the element shows or runs that is on another machine, written without
/// the `https:` in front. Blitz takes that for a file beside the page, which is just missing.
fn elsewhere(node: &Node) -> Option<String> {
    let element = node.element_data()?;
    let attr = |name| element.attr(name).map(str::trim);
    let address = match &*element.name.local {
        "script" | "img" | "input" | "source" => attr(local_name!("src")),
        "link" => attr(local_name!("href")).filter(|_| {
            let rel = attr(local_name!("rel")).unwrap_or_default();
            rel.to_ascii_lowercase().contains("stylesheet")
        }),
        "image" => attr(local_name!("href")),
        _ => None,
    };
    if let Some(address) = address.filter(|address| address.starts_with("//")) {
        return Some(address.to_owned());
    }
    let find = |css: &str| {
        let start = ELSEWHERE.iter().find_map(|way| css.find(way))?;
        let address = &css[start + css[start..].find("//")?..];
        let end = address.find(['"', '\'', ')']).unwrap_or(address.len());
        Some(address[..end].to_owned())
    };
    let own = attr(local_name!("style")).and_then(find);
    let is_style = element.name.local == local_name!("style");
    own.or_else(|| is_style.then(|| find(&node.text_content())).flatten())
}

/// The colour schemes the page has, as its `<meta name="color-scheme">` says.
fn told_schemes(doc: &BaseDocument) -> Option<String> {
    let mut all = doc
        .tree()
        .iter()
        .filter_map(|(_, node)| node.element_data());
    let told = all.find_map(|element| {
        let is_it = element.name.local == local_name!("meta")
            && element
                .attr(local_name!("name"))
                .is_some_and(|name| name.eq_ignore_ascii_case("color-scheme"));
        is_it.then(|| element.attr(local_name!("content")))?
    })?;
    let is_name = |c: char| c.is_ascii_alphabetic() || c.is_ascii_whitespace();
    told.chars().all(is_name).then(|| told.to_owned())
}

/// Whether the page wants a script that would be beside it, had it been saved with all its files.
fn lacks_script(doc: &BaseDocument) -> bool {
    let mut nodes = doc
        .tree()
        .iter()
        .filter_map(|(_, node)| node.element_data());
    nodes.any(|element| {
        let src = element.attr(local_name!("src"));
        element.name.local == local_name!("script")
            && src.is_some_and(|src| blitz_traits::net::Url::parse(src).is_err())
    })
}

/// Whether the page has scripts, and the first thing in it that cannot be shown.
fn runs(doc: &BaseDocument) -> (bool, Option<Unsupported>) {
    let mut runs = false;
    let mut lacks = None;
    for (_, node) in doc.tree().iter() {
        let Some(element) = node.element_data() else {
            continue;
        };
        let name: &str = &element.name.local;
        lacks = lacks.or_else(|| lack(node));
        runs |= name == "script"
            || element
                .attrs()
                .iter()
                .any(|attr| attr.name.local.starts_with("on"));
    }
    (runs, lacks)
}

/// What of an element cannot be shown as in a browser.
fn lack(node: &Node) -> Option<Unsupported> {
    let element = node.element_data()?;
    let name: &str = &element.name.local;
    if UNKNOWN.contains(&name) {
        return Some(Unsupported::Element(name.to_owned()));
    }
    if let Some(address) = elsewhere(node) {
        return Some(Unsupported::Outside(address));
    }
    let own = element.attr(local_name!("style")).and_then(unknown_style);
    let all = (name == "style").then(|| unknown_style(&node.text_content()));
    if let Some(style) = own.or(all.flatten()) {
        return Some(Unsupported::Style(style));
    }
    let kind = element.attr(local_name!("type"))?.to_ascii_lowercase();
    let is_unknown = name == "input" && UNKNOWN_INPUTS.contains(&kind.as_str());
    is_unknown.then(|| Unsupported::Element(format!("input type={kind}")))
}
