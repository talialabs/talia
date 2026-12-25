//! The browser's tabs: one program for each profile (`native/web-linux/tabs.c`), which has all of its
//! tabs and all that it keeps.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::io::{self, BufRead as _, BufReader};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;

use rune::{El, Pixels, SurfaceFit, Tx, Waker, el};
use talia_native_client::browser_extras::Scheme;
use talia_native_display::program::{self, Does as Runs};
use talia_native_display::{Heard, Screen, Size, Tell};

use super::super::tab::{
    Clear, Does, Failed, News, Opened, Place, Profile, Question, Tab, failure,
};
use super::super::{Lost, Web, is_web};
use super::{Focus, cursor, lock, not_started, sized, takes_input, wake, writer};
use crate::app::App;
use crate::app::browser::PAGE;

/// The numbers that `tabs.c` gives to what pages open begin here.
const FIRST_OF_PAGES: u32 = 1 << 30;
/// So much is kept for an app that does not ask, as when the server of the tab is out of sight.
const MOST_NEWS: usize = 200;

/// The programs that run.
#[derive(Default)]
pub(super) struct Browsers(RefCell<HashMap<Profile, Runs_>>);

/// One of them. A profile that is kept runs on without a tab: the next is there at once, and never
/// do two write into its folder. Incognito ends with its last tab, and all it had with it.
enum Runs_ {
    On(Rc<Browser>),
    WithTabs(Weak<Browser>),
}

impl Runs_ {
    fn browser(&self) -> Option<Rc<Browser>> {
        match self {
            Self::On(browser) => Some(Rc::clone(browser)),
            Self::WithTabs(browser) => browser.upgrade(),
        }
        .filter(|browser| !lock(&browser.told).is_gone)
    }
}

impl Browsers {
    pub(super) fn open(&self, opened: Opened) -> Result<Rc<dyn Tab>, Lost> {
        let mut all = self.0.borrow_mut();
        let there = all.get(&opened.profile).and_then(Runs_::browser);
        let browser = if let Some(there) = there {
            there
        } else {
            let started = Browser::start(&opened).map_err(|error| Lost::Engine(error.to_string()));
            let new = Rc::new(started?);
            let runs = match opened.profile {
                Profile::Kept(..) => Runs_::On(Rc::clone(&new)),
                Profile::Incognito(_) => Runs_::WithTabs(Rc::downgrade(&new)),
            };
            all.insert(opened.profile, runs);
            new
        };
        Ok(browser.open(&opened.address))
    }

    pub(super) fn clear(&self, profile: &Profile, what: Clear) {
        let all = self.0.borrow();
        if let Some(browser) = all.get(profile).and_then(Runs_::browser) {
            browser.say("clear", 0, [word(what)]);
        } else if let Profile::Kept(folder, _) = profile {
            let gone = match what {
                Clear::Cookies => return self.clear_unseen(folder, &["data", "cookies.sqlite"]),
                Clear::Cache => return self.clear_unseen(folder, &["cache"]),
                Clear::All => std::fs::remove_dir_all(folder),
            };
            report(gone, folder);
        }
    }

    /// Without a program that has them open, files go as files do.
    #[expect(clippy::unused_self, reason = "only where none runs")]
    fn clear_unseen(&self, folder: &Path, names: &[&str]) {
        for name in names {
            let path = folder.join(name);
            let gone = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            report(gone, &path);
        }
    }
}

fn report(gone: io::Result<()>, path: &Path) {
    if let Err(error) = gone
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!(
            "talia: {} of the browser is not removed: {error}",
            path.display()
        );
    }
}

fn word(what: Clear) -> &'static str {
    match what {
        Clear::Cookies => "cookies",
        Clear::Cache => "cache",
        Clear::All => "all",
    }
}

/// What one tab has said and the app has not heard yet.
#[derive(Debug, Default)]
struct Said {
    /// Only the last counts.
    at: Option<Place>,
    /// Bounded by the program, which asks one thing at a time.
    news: Vec<Line>,
    cursor: rune::Cursor,
    turned: bool,
    is_seen: bool,
    /// The page has asked something and waits. What is typed then is not meant for it, and it would
    /// come out once the answer is there.
    waits: bool,
    picture: Pixels,
}

/// A piece of [`News`] as the thread that reads has it.
#[derive(Debug)]
enum Line {
    News(Words),
    Popup(u32),
}

/// News of words alone, which goes from thread to thread.
#[derive(Debug, PartialEq, Eq)]
enum Words {
    Failed(Failed),
    Crashed,
    Opens(String),
    Closed,
    Asks(Question),
    Asked,
    SignIn(String, String, bool),
    SignedIn,
    Files(bool, String),
    Filed,
    Downloaded(u32, String, u64),
    Broken(String),
    Found(u32),
}

#[derive(Debug, Default)]
struct Told {
    tabs: HashMap<u32, Said>,
    copied: Option<String>,
    was_seen: bool,
    is_gone: bool,
}

struct Browser {
    screen: Screen,
    lines: Sender<String>,
    child: RefCell<Option<Child>>,
    downloads: PathBuf,
    next: Cell<u32>,
    told: Arc<Mutex<Told>>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        // It ends by itself as soon as nobody can speak to it, and writes down what it keeps.
        if let Some(mut child) = self.child.take() {
            let _ = thread::Builder::new().spawn(move || child.wait());
        }
    }
}

fn private(folder: &Path) -> io::Result<()> {
    let mut made = std::fs::DirBuilder::new();
    made.recursive(true).mode(0o700).create(folder)
}

impl Browser {
    fn start(opened: &Opened) -> io::Result<Self> {
        private(&opened.downloads)?;
        // Its numbers begin anew with every program.
        static PROGRAMS: AtomicU32 = AtomicU32::new(0);
        let number = PROGRAMS.fetch_add(1, Ordering::Relaxed);
        let downloads = opened.downloads.join(number.to_string());
        private(&downloads)?;
        let folder = match &opened.profile {
            Profile::Kept(folder, _) => Some(folder.as_path()),
            Profile::Incognito(_) => None,
        };
        if let Some(folder) = folder {
            private(folder)?;
        }
        let told = Arc::new(Mutex::new(Told::default()));
        let (heard, waker) = (Arc::clone(&told), opened.waker.clone());
        let (screen, theirs) = Screen::open(move |said| hear(&heard, said, waker.as_ref()))?;
        let (child, line) = program::start(theirs, Runs::Tabs(folder, &downloads))?;
        let lines = writer(line.try_clone()?)?;
        let (heard, waker) = (Arc::clone(&told), opened.waker.clone());
        thread::Builder::new()
            .name("web-lines".to_owned())
            .spawn(move || {
                let lines = BufReader::new(line).lines();
                for line in lines.map_while(Result::ok) {
                    lock(&heard).hear(&line);
                    wake(waker.as_ref());
                }
            })?;
        Ok(Self {
            screen,
            lines,
            child: RefCell::new(Some(child)),
            downloads,
            next: Cell::new(1),
            told,
        })
    }

    fn say<'a>(&self, word: &str, tab: u32, fields: impl IntoIterator<Item = &'a str>) {
        let mut line = format!("{word} {tab}");
        for field in fields {
            line.push(' ');
            safe(field, &mut line);
        }
        let _ = self.lines.send(line);
    }

    fn open(self: &Rc<Self>, address: &str) -> Rc<dyn Tab> {
        let number = self.next.replace(self.next.get() + 1);
        lock(&self.told).tabs.insert(number, Said::default());
        self.say("open", number, [address]);
        self.tab(number)
    }

    fn tab(self: &Rc<Self>, number: u32) -> Rc<dyn Tab> {
        static PAGES: AtomicU32 = AtomicU32::new(0);
        Rc::new(Page(Rc::new(Inner {
            browser: Rc::clone(self),
            number,
            key: format!("page-{}", PAGES.fetch_add(1, Ordering::Relaxed)),
            size: Cell::new(None),
            seen: Cell::new(false),
        })))
    }
}

/// Percent-encodes a field, as `tabs.c` reads it.
fn safe(field: &str, into: &mut String) {
    for byte in field.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            into.push(byte.into());
        } else {
            let _ = write!(into, "%{byte:02X}");
        }
    }
}

fn plain(field: &str) -> String {
    let bytes: Vec<u8> = percent(field.as_bytes());
    String::from_utf8_lossy(&bytes).into_owned()
}

fn percent(mut rest: &[u8]) -> Vec<u8> {
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let mut bytes = Vec::with_capacity(rest.len());
    while let Some((&first, more)) = rest.split_first() {
        let coded = match more {
            [high, low, ..] if first == b'%' => digit(*high).zip(digit(*low)),
            _ => None,
        };
        match coded.and_then(|(high, low)| u8::try_from(high * 16 + low).ok()) {
            Some(byte) => {
                bytes.push(byte);
                rest = &more[2..];
            }
            None => {
                bytes.push(first);
                rest = more;
            }
        }
    }
    bytes
}

/// From the display: pictures, what was copied, and the program's end.
fn hear(told: &Mutex<Told>, heard: Heard, waker: Option<&Waker>) {
    let mut told = lock(told);
    match heard {
        Heard::Shown(tab, shown) => {
            told.was_seen = true;
            let Some(said) = told.tabs.get_mut(&tab) else {
                return;
            };
            let picture = said.picture.clone();
            let first = !std::mem::replace(&mut said.is_seen, true);
            said.turned |= first;
            drop(told);
            let (width, height) = (shown.width, shown.height);
            picture.set(width, height, shown.into_rgba());
            // It draws itself anew; only the first is news to the app.
            if !first {
                return;
            }
        }
        Heard::Copied(text) => {
            told.copied = Some(text);
            drop(told);
        }
        Heard::Gone => {
            told.is_gone = true;
            drop(told);
        }
    }
    wake(waker);
}

impl Told {
    fn hear(&mut self, line: &str) {
        self.was_seen = true;
        let mut fields = line.split(' ').map(plain);
        let word = fields.next().unwrap_or_default();
        let mut field = || fields.next().unwrap_or_default();
        let Ok(tab) = field().parse::<u32>() else {
            return;
        };
        let yes = |field: String| field == "1";
        if word == "popup" {
            let Ok(new) = field().parse::<u32>() else {
                return;
            };
            if new >= FIRST_OF_PAGES && self.tabs.contains_key(&tab) {
                self.tabs.insert(new, Said::default());
                self.say(tab, Line::Popup(new));
            }
            return;
        }
        let Some(said) = self.tabs.get_mut(&tab) else {
            return;
        };
        let news = match word.as_str() {
            "at" => {
                said.at = Some(Place {
                    begun: field().parse().unwrap_or_default(),
                    url: field(),
                    title: field(),
                    loading: yes(field()),
                    back: yes(field()),
                    forward: yes(field()),
                });
                return;
            }
            "cursor" => {
                said.cursor = cursor(&field());
                said.turned = true;
                return;
            }
            "failed" => {
                let (begun, url, kind, code) = (field(), field(), field(), field());
                let (code, description) =
                    failure(&kind, code.parse().unwrap_or_default(), &field());
                Words::Failed(Failed {
                    begun: begun.parse().unwrap_or_default(),
                    url,
                    code,
                    description,
                })
            }
            "crashed" => Words::Crashed,
            "opens" => {
                let address = field();
                if !is_web(&address) {
                    return;
                }
                Words::Opens(address)
            }
            "closed" => Words::Closed,
            "ask" => {
                let kind = field();
                let kinds = ["alert", "confirm", "prompt", "beforeunload"];
                let Some(kind) = kinds.into_iter().find(|one| *one == kind) else {
                    return;
                };
                let (message, default) = (field(), field());
                said.waits = true;
                Words::Asks(Question {
                    kind,
                    message,
                    default,
                })
            }
            "asked" => {
                said.waits = false;
                Words::Asked
            }
            "auth" => {
                said.waits = true;
                Words::SignIn(field(), field(), yes(field()))
            }
            "authed" => {
                said.waits = false;
                Words::SignedIn
            }
            "files" => Words::Files(yes(field()), field()),
            "filed" => Words::Filed,
            "downloaded" => {
                let (number, name, size) = (field(), field(), field());
                let (Ok(number), Ok(size)) = (number.parse(), size.parse()) else {
                    return;
                };
                Words::Downloaded(number, name, size)
            }
            "broken" => Words::Broken(field()),
            "found" => Words::Found(field().parse().unwrap_or_default()),
            _ => return,
        };
        self.say(tab, Line::News(news));
    }

    fn say(&mut self, tab: u32, line: Line) {
        if let Some(said) = self.tabs.get_mut(&tab)
            && said.news.len() < MOST_NEWS
        {
            said.news.push(line);
        }
    }
}

struct Inner {
    browser: Rc<Browser>,
    number: u32,
    /// Its own among all pages. The room of the page before, taken over at the same size, would not
    /// be laid out again, and this page would never hear how large it is.
    key: String,
    size: Cell<Option<Size>>,
    seen: Cell<bool>,
}

struct Page(Rc<Inner>);

impl fmt::Debug for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Page")
            .field("number", &self.0.number)
            .field("size", &self.0.size)
            .finish_non_exhaustive()
    }
}

impl Inner {
    fn tell(&self, tell: Tell) {
        if matches!(tell, Tell::Key { down: true, .. }) {
            let told = lock(&self.browser.told);
            if told.tabs.get(&self.number).is_some_and(|tab| tab.waits) {
                return;
            }
        }
        self.browser.screen.tell(self.number, tell);
    }

    fn say<'a>(&self, word: &str, fields: impl IntoIterator<Item = &'a str>) {
        self.browser.say(word, self.number, fields);
    }

    fn laid_out(&self, [_, _, width, height]: [f32; 4], scale: f32) {
        if let Some(size) = sized(width, height, scale)
            && self.size.replace(Some(size)) != Some(size)
        {
            self.tell(Tell::Size(size));
        }
    }

    fn news(&self, line: Line) -> News {
        match line {
            Line::Popup(number) => {
                self.browser.say("take", number, []);
                News::Popup(self.browser.tab(number))
            }
            Line::News(words) => match words {
                Words::Failed(failed) => News::Failed(failed),
                Words::Crashed => News::Crashed,
                Words::Opens(address) => News::Opens(address),
                Words::Closed => News::Closed,
                Words::Asks(question) => News::Asks(question),
                Words::Asked => News::Asked,
                Words::SignIn(host, realm, again) => News::SignIn { host, realm, again },
                Words::SignedIn => News::SignedIn,
                Words::Files(several, kinds) => News::Files(several, kinds),
                Words::Filed => News::Filed,
                Words::Downloaded(number, name, size) => News::Downloaded {
                    number,
                    name,
                    size,
                    file: self.browser.downloads.join(number.to_string()),
                },
                Words::Broken(name) => News::Broken(name),
                Words::Found(count) => News::Found(count),
            },
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        lock(&self.browser.told).tabs.remove(&self.number);
        self.say("close", []);
        self.tell(Tell::Closed);
    }
}

impl Web for Page {
    fn show(&self, address: &str) {
        self.0.say("go", [address]);
    }

    fn reload(&self) {
        self.0.say("reload", []);
    }

    fn tend(&self) -> Result<bool, Lost> {
        let told = lock(&self.0.browser.told);
        match (told.is_gone, told.was_seen) {
            (false, _) => Ok(true),
            (true, true) => Err(Lost::Page("The browser ended unexpectedly.".to_owned())),
            (true, false) => Err(not_started()),
        }
    }

    fn turned(&self) -> bool {
        let mut told = lock(&self.0.browser.told);
        let said = told.tabs.get_mut(&self.0.number);
        said.is_some_and(|said| std::mem::take(&mut said.turned))
    }

    fn copied(&self) -> Option<String> {
        lock(&self.0.browser.told).copied.take()
    }

    fn links(&self) -> Vec<String> {
        Vec::new()
    }

    fn draw(&self, place: El) -> El {
        let (picture, cursor) = {
            let told = lock(&self.0.browser.told);
            let said = told.tabs.get(&self.0.number);
            said.map(|said| (said.picture.clone(), said.cursor))
                .unwrap_or_default()
        };
        let page = Rc::clone(&self.0);
        let place = place.clip_rounded(0.0).child(
            el().key(self.0.key.clone())
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(&picture, SurfaceFit::Fit)
                .on_layout_tx(move |_: &mut App, rect: [f32; 4], tx: &mut Tx| {
                    page.laid_out(rect, tx.scale());
                }),
        );
        let page = Rc::clone(&self.0);
        takes_input(
            place,
            Rc::new(move |tell| page.tell(tell)),
            Focus::InPane(PAGE),
        )
        .cursor(cursor)
    }
}

impl Tab for Page {
    fn does(&self, does: Does) {
        let tab = &self.0;
        let yes = |is| if is { "1" } else { "0" };
        match does {
            Does::Go(address) => tab.say("go", [address.as_str()]),
            Does::Back => tab.say("back", []),
            Does::Forward => tab.say("forward", []),
            Does::Stop => tab.say("stop", []),
            Does::Reload => tab.say("reload", []),
            Does::HardReload => tab.say("hard", []),
            Does::Zoom(factor) => tab.say("zoom", [factor.to_string().as_str()]),
            // GTK has one for all of a program: the tab that is seen says it.
            Does::Scheme(scheme, system) => {
                let dark = match scheme {
                    Scheme::Dark => true,
                    Scheme::Light => false,
                    Scheme::System => system,
                };
                let word = if dark { "dark" } else { "light" };
                tab.browser.say("scheme", 0, [word]);
            }
            Does::Seen(is) => {
                if tab.seen.replace(is) != is {
                    tab.say("seen", [yes(is)]);
                }
            }
            Does::Answer(accept, words) => tab.say("answer", [yes(accept), words.as_str()]),
            Does::SignIn(None) => tab.say("sign", []),
            Does::SignIn(Some((name, password))) => {
                tab.say("sign", [name.as_str(), password.as_str()]);
            }
            Does::Give(files) => {
                let files: Vec<_> = files.iter().map(|file| file.to_string_lossy()).collect();
                tab.say("give", files.iter().map(AsRef::as_ref));
            }
            Does::Find(words) if words.is_empty() => tab.say("unfind", []),
            Does::Find(words) => tab.say("find", [words.as_str()]),
            Does::FindOn(on) => tab.say(if on { "next" } else { "previous" }, []),
            Does::Drop(number) => tab.browser.say("drop", 0, [number.to_string().as_str()]),
        }
    }

    fn news(&self) -> Vec<News> {
        let (at, lines) = {
            let mut told = lock(&self.0.browser.told);
            let Some(said) = told.tabs.get_mut(&self.0.number) else {
                return Vec::new();
            };
            (said.at.take(), std::mem::take(&mut said.news))
        };
        let news = lines.into_iter().map(|line| self.0.news(line));
        // Where it is comes last: it is newer than all else that was said.
        news.chain(at.map(News::At)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_program_says_is_heard_for_the_tab_it_is_of() {
        let mut told = Told::default();
        told.tabs.insert(1, Said::default());
        for line in [
            "at 1 2 https%3A%2F%2Fa.example%2F A%20title%20%D0%B6 1 0 1",
            "at 1 3 https%3A%2F%2Fa.example%2Fb  0 1 0",
            "at 9 3 https%3A%2F%2Fnobody.example%2F  0 1 0",
            "popup 1 1073741824",
            "popup 1 5",
            "opens 1 file%3A%2F%2F%2Fetc%2Fpasswd",
            "ask 1 prompt Your%0Aname%3F lamp",
            "ask 1 shout words ",
            "downloaded 1 4 ..%2Fa.txt 17",
            "nonsense",
            "",
        ] {
            told.hear(line);
        }
        assert!(told.tabs[&1].waits);
        told.hear("asked 1");
        let mut said = told.tabs.remove(&1).expect("the tab");
        assert!(!said.waits && matches!(said.news.pop(), Some(Line::News(Words::Asked))));
        let at = said.at.expect("a place");
        assert_eq!((at.begun, at.url.as_str()), (3, "https://a.example/b"));
        assert!(at.back && !at.loading && !at.forward);
        let [
            Line::Popup(1_073_741_824),
            Line::News(asks),
            Line::News(file),
        ] = &said.news[..]
        else {
            panic!("{:?}", said.news)
        };
        let question = Question {
            kind: "prompt",
            message: "Your\nname?".to_owned(),
            default: "lamp".to_owned(),
        };
        assert_eq!(*asks, Words::Asks(question));
        assert_eq!(*file, Words::Downloaded(4, "../a.txt".to_owned(), 17));
        assert!(told.tabs.contains_key(&1_073_741_824));
    }

    #[test]
    fn a_field_comes_back_as_it_went() {
        let words = "100% ж\n a+b";
        let mut line = String::new();
        safe(words, &mut line);
        assert!(!line.contains([' ', '\n']));
        assert_eq!(plain(&line), words);
        assert_eq!(plain("50%"), "50%");
    }
}
