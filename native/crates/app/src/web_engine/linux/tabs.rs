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
use std::time::Duration;

use rune::{El, Pixels, SurfaceFit, Tx, Waker, el};
use talia_native_client::browser::driver::{self, Order, Press};
use talia_native_client::browser_extras::Scheme;
use talia_native_client::browser_import::{Cookie, SameSite};
use talia_native_display::program::{self, Does as Runs};
use talia_native_display::{Heard, Screen, Size, Tell};

use super::super::tab::{
    Cannot, Clear, Does, Downloaded, Failed, Fetched, Found, Frame, Hands, Import, News, Opened,
    Place, Profile, Question, Tab, Tabs, Way, all_gone, failure, is_gone, mark_gone,
    remove_profile,
};
use super::super::{Lost, Web, is_web};
use super::{Focus, cursor, lock, not_started, sized, takes_input, wake, writer};
use crate::app::App;
use crate::app::browser::PAGE;

/// The numbers that `tabs.c` gives to what pages open begin here.
const FIRST_OF_PAGES: u32 = 1 << 30;
/// So much that may be left out is kept for an app that does not ask, as when the server of the tab
/// is out of sight.
const MOST_NEWS: usize = 100;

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
    pub(super) fn open(
        &self,
        opened: Opened,
        boxed: &Arc<Mutex<Tabs>>,
    ) -> Result<Rc<dyn Tab>, Lost> {
        let browser = self.runs(&opened.profile, &opened.downloads, opened.waker, boxed);
        let browser = browser.map_err(|error| Lost::Engine(error.to_string()))?;
        if opened.drives {
            browser.drives();
        }
        browser.with_server(opened.with_server);
        Ok(browser.open(&opened.address, opened.drives))
    }

    /// The program of a profile, which is started where none runs.
    fn runs(
        &self,
        profile: &Profile,
        downloads: &Path,
        waker: Option<Waker>,
        boxed: &Arc<Mutex<Tabs>>,
    ) -> io::Result<Rc<Browser>> {
        let mut all = self.0.borrow_mut();
        if let Some(there) = all.get(profile).and_then(Runs_::browser) {
            return Ok(there);
        }
        let new = Rc::new(Browser::start(
            profile,
            downloads,
            waker,
            Arc::clone(boxed),
        )?);
        let runs = match profile {
            Profile::Kept(..) => Runs_::On(Rc::clone(&new)),
            Profile::Incognito(_) => Runs_::WithTabs(Rc::downgrade(&new)),
        };
        all.insert(profile.clone(), runs);
        Ok(new)
    }

    /// The cookies go to the program over its socket alone. A line is never shown or written down.
    pub(super) fn import(&self, import: Import, boxed: &Arc<Mutex<Tabs>>) {
        if !matches!(import.profile, Profile::Kept(..)) {
            return;
        }
        let browser = self.runs(&import.profile, &import.downloads, import.waker, boxed);
        // Without one the answer is dropped, which says so.
        if let Ok(browser) = browser {
            browser.import(&import.cookies, import.done);
        }
    }

    pub(super) fn clear(&self, profile: &Profile, what: Clear) {
        let all = self.0.borrow();
        if let Some(browser) = all.get(profile).and_then(Runs_::browser) {
            browser.say("clear", 0, [word(what)]);
        } else if let Profile::Kept(folder, _) = profile {
            profile.bring_over();
            let gone = match what {
                Clear::Cookies => return self.clear_unseen(folder, &["data", "cookies.sqlite"]),
                Clear::Cache => return self.clear_unseen(folder, &["cache"]),
                Clear::All => std::fs::remove_dir_all(folder),
            };
            report(gone, folder);
        }
    }

    pub(super) fn forget(&self, server: &Path) -> io::Result<()> {
        let mut all = self.0.borrow_mut();
        let (folders, mut done) = mark_gone(server);
        for folder in folders {
            let of = |profile: &Profile| matches!(profile, Profile::Kept(of, _) if *of == folder);
            let runs = all.extract_if(|profile, _| of(profile)).next();
            if let Some(browser) = runs.and_then(|(_, runs)| runs.browser()) {
                // It writes into its folder until it has ended.
                browser.say("clear", 0, [word(Clear::All)]);
                browser.forgotten.replace(Some(folder));
            } else {
                done = done.and(remove_profile(&folder));
            }
        }
        done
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
    /// Bounded: see [`Told::say`].
    news: Vec<Line>,
    cursor: rune::Cursor,
    turned: bool,
    is_seen: bool,
    /// The page has asked something, or a server for a name, and waits. What is typed then is not
    /// meant for it, and it would come out once the answer is there.
    asks: bool,
    signs_in: bool,
    picture: Pixels,
    /// How many pictures there were.
    drawn: u64,
}

/// A piece of [`News`] as the thread that reads has it.
#[derive(Debug)]
enum Line {
    News(Words),
    Popup {
        number: u32,
        is_window: bool,
        by_agent: bool,
    },
}

/// News of words alone, which goes from thread to thread.
#[derive(Debug, PartialEq)]
enum Words {
    Failed(Failed),
    Crashed(u32),
    Opens(String, bool),
    Closed,
    Asks(Question),
    Asked,
    SignIn(String, String, bool),
    SignedIn,
    Files(bool, String),
    Filed,
    Downloaded(u32, Fetched, u64),
    Broken(Fetched),
    Found(u32),
    Local(u64, Option<Cannot>),
    Looked(u64, Result<String, String>),
    Driven(driver::Heard),
}

fn fetched(name: String, url: String, took: &str) -> Fetched {
    let took = Duration::from_millis(took.parse().unwrap_or_default());
    Fetched { name, url, took }
}

impl Words {
    /// Of these only the last of a kind counts.
    fn kind(&self) -> Option<u8> {
        Some(match self {
            Self::Failed(_) => 0,
            Self::Crashed(_) => 1,
            Self::Closed => 2,
            Self::Asks(_) | Self::Asked => 3,
            Self::SignIn(..) | Self::SignedIn => 4,
            Self::Files(..) | Self::Filed => 5,
            Self::Broken(_) => 6,
            Self::Found(_) => 7,
            Self::Local(..) => 8,
            Self::Opens(..) | Self::Downloaded(..) | Self::Looked(..) | Self::Driven(_) => {
                return None;
            }
        })
    }
}

#[derive(Debug, Default)]
struct Told {
    tabs: HashMap<u32, Said>,
    /// What the program is told of downloads and new tabs that nobody will hear of, since the tab
    /// they are of was closed meanwhile.
    unwanted: Vec<String>,
    copied: Option<String>,
    /// The last wish whose door is not used any more, until some tab has heard it.
    free: Option<u64>,
    was_seen: bool,
    is_gone: bool,
    /// Who waits for the cookies of an import, by its number. They go with the program.
    imports: HashMap<u32, Sender<Vec<usize>>>,
}

struct Browser {
    screen: Screen,
    lines: Sender<String>,
    child: RefCell<Option<Child>>,
    downloads: PathBuf,
    next: Cell<u32>,
    waker: Option<Waker>,
    told: Arc<Mutex<Told>>,
    boxed: Arc<Mutex<Tabs>>,
    /// It has the scripts for the tabs that agents work in.
    drives: Cell<bool>,
    /// Its folder, when the server of the profile was removed.
    forgotten: RefCell<Option<PathBuf>>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        // It ends by itself as soon as nobody can speak to it, and writes down what it keeps.
        let forgotten = self.forgotten.take();
        if let Some(mut child) = self.child.take() {
            let _ = thread::Builder::new().spawn(move || {
                let _ = child.wait();
                // The same server can be there again, with a new folder.
                if let Some(folder) = forgotten.filter(|folder| is_gone(folder)) {
                    report(remove_profile(&folder), &folder);
                }
            });
        }
    }
}

pub(super) fn sweep(profiles: &Path) {
    for folder in all_gone(profiles) {
        report(remove_profile(&folder), &folder);
    }
}

fn private(folder: &Path) -> io::Result<()> {
    let mut made = std::fs::DirBuilder::new();
    made.recursive(true).mode(0o700).create(folder)
}

impl Browser {
    fn start(
        profile: &Profile,
        downloads: &Path,
        waker: Option<Waker>,
        boxed: Arc<Mutex<Tabs>>,
    ) -> io::Result<Self> {
        private(downloads)?;
        // Its numbers begin anew with every program.
        static PROGRAMS: AtomicU32 = AtomicU32::new(0);
        let number = PROGRAMS.fetch_add(1, Ordering::Relaxed);
        let downloads = downloads.join(number.to_string());
        private(&downloads)?;
        let folder = match profile {
            Profile::Kept(folder, _) => Some(folder.as_path()),
            Profile::Incognito(_) => None,
        };
        if let Some(folder) = folder {
            if is_gone(folder) {
                remove_profile(folder)?;
            }
            profile.bring_over();
            private(folder)?;
        }
        let told = Arc::new(Mutex::new(Told::default()));
        let (heard, wakes) = (Arc::clone(&told), waker.clone());
        let (screen, theirs) = Screen::open(move |said| hear(&heard, said, wakes.as_ref()))?;
        let (child, line) = program::start(theirs, Runs::Tabs(folder, &downloads))?;
        let lines = writer(line.try_clone()?)?;
        let (heard, wakes) = (Arc::clone(&told), waker.clone());
        thread::Builder::new()
            .name("web-lines".to_owned())
            .spawn(move || {
                let lines = BufReader::new(line).lines();
                for line in lines.map_while(Result::ok) {
                    lock(&heard).hear(&line);
                    wake(wakes.as_ref());
                }
            })?;
        Ok(Self {
            screen,
            lines,
            child: RefCell::new(Some(child)),
            downloads,
            next: Cell::new(1),
            waker,
            told,
            boxed,
            drives: Cell::new(false),
            forgotten: RefCell::default(),
        })
    }

    fn say<'a>(&self, word: &str, tab: u32, fields: impl IntoIterator<Item = &'a str>) {
        let unwanted = std::mem::take(&mut lock(&self.told).unwanted);
        for line in unwanted {
            let _ = self.lines.send(line);
        }
        let mut line = format!("{word} {tab}");
        for field in fields {
            line.push(' ');
            safe(field, &mut line);
        }
        let _ = self.lines.send(line);
    }

    fn import(&self, cookies: &[Cookie], done: Sender<Vec<usize>>) {
        let number = self.next.replace(self.next.get() + 1);
        {
            let mut told = lock(&self.told);
            // It ended meanwhile, and will not answer.
            if told.is_gone {
                return;
            }
            told.imports.insert(number, done);
        }
        let flag = |is: bool| if is { "1" } else { "0" };
        for one in cookies {
            let dot = if one.is_for_domain { "." } else { "" };
            let domain = format!("{dot}{}", one.host);
            let expires = one.expires.map(|at| format!("{at:.0}")).unwrap_or_default();
            let same_site = match one.same_site {
                SameSite::Strict => "strict",
                SameSite::Lax | SameSite::Unspecified => "lax",
                SameSite::None => "none",
            };
            let fields = [
                &*one.name, &one.value, &domain, &one.path, &expires, same_site,
            ];
            let flags = [flag(one.secure), flag(one.http_only)];
            self.say("cookie", number, fields.into_iter().chain(flags));
        }
        self.say("cookies", number, []);
    }

    fn with_server(&self, is: bool) {
        self.say("here", 0, [if is { "1" } else { "0" }]);
    }

    fn drives(&self) {
        if !self.drives.replace(true) {
            self.say("drives", 0, [driver::PAGE, driver::CONSOLE]);
        }
    }

    fn open(self: &Rc<Self>, address: &str, drives: bool) -> Rc<dyn Tab> {
        let number = self.next.replace(self.next.get() + 1);
        lock(&self.told).tabs.insert(number, Said::default());
        let drives = drives.then_some("1");
        self.say("open", number, [address].into_iter().chain(drives));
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
            framed: Cell::new(0),
            frames: RefCell::default(),
            hands: RefCell::default(),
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
fn hear(all: &Mutex<Told>, heard: Heard, waker: Option<&Waker>) {
    let mut told = lock(all);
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
            // Once it is there: whoever counts them finds it.
            if let Some(said) = lock(all).tabs.get_mut(&tab) {
                said.drawn += 1;
            }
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
            told.imports.clear();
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
            if new < FIRST_OF_PAGES {
                return;
            }
            if self.tabs.contains_key(&tab) {
                self.tabs.insert(new, Said::default());
                let line = Line::Popup {
                    number: new,
                    is_window: yes(field()),
                    by_agent: yes(field()),
                };
                self.say(tab, line);
            } else {
                self.unwanted.push(format!("close {new}"));
            }
            return;
        }
        if word == "imported" {
            if let Some(done) = self.imports.remove(&tab) {
                let refused = field();
                let refused = refused.split(',').filter_map(|at| at.parse().ok());
                let _ = done.send(refused.collect());
            }
            return;
        }
        if word == "free" {
            self.free = field().parse().ok();
            return;
        }
        let Some(said) = self.tabs.get_mut(&tab) else {
            if word == "downloaded"
                && let Ok(number) = field().parse::<u32>()
            {
                self.unwanted.push(format!("drop 0 {number}"));
            }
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
            "crashed" => Words::Crashed(field().parse().unwrap_or_default()),
            "opens" => {
                let address = field();
                if !is_web(&address) {
                    return;
                }
                Words::Opens(address, yes(field()))
            }
            "closed" => Words::Closed,
            "ask" => {
                let kind = field();
                let kinds = ["alert", "confirm", "prompt", "beforeunload"];
                let Some(kind) = kinds.into_iter().find(|one| *one == kind) else {
                    return;
                };
                let (message, default) = (field(), field());
                said.asks = true;
                Words::Asks(Question {
                    kind,
                    message,
                    default,
                })
            }
            "asked" => {
                said.asks = false;
                Words::Asked
            }
            "auth" => {
                said.signs_in = true;
                Words::SignIn(field(), field(), yes(field()))
            }
            "authed" => {
                said.signs_in = false;
                Words::SignedIn
            }
            "files" => Words::Files(yes(field()), field()),
            "filed" => Words::Filed,
            "downloaded" => {
                let (number, size) = (field(), field());
                let (Ok(number), Ok(size)) = (number.parse(), size.parse()) else {
                    return;
                };
                Words::Downloaded(number, fetched(field(), field(), &field()), size)
            }
            "broken" => Words::Broken(fetched(field(), field(), &field())),
            "found" => Words::Found(field().parse().unwrap_or_default()),
            "local" => {
                let Ok(wish) = field().parse() else {
                    return;
                };
                let cannot = match field().as_str() {
                    "" => None,
                    "proxy" => Some(Cannot::Proxy),
                    _ => Some(Cannot::Guard),
                };
                Words::Local(wish, cannot)
            }
            "looked" => {
                let Ok(number) = field().parse() else {
                    return;
                };
                let (went_well, text) = (yes(field()), field());
                Words::Looked(number, if went_well { Ok(text) } else { Err(text) })
            }
            word => match driven(word, &mut field) {
                Some(heard) => Words::Driven(heard),
                None => return,
            },
        };
        self.say(tab, Line::News(news));
    }

    fn say(&mut self, tab: u32, line: Line) {
        let Some(said) = self.tabs.get_mut(&tab) else {
            return;
        };
        let kind = |line: &Line| match line {
            Line::News(words) => words.kind(),
            Line::Popup { .. } => None,
        };
        if let Some(new) = kind(&line) {
            said.news.retain(|one| kind(one) != Some(new));
        }
        // The program holds back new tabs and downloads by itself, and only it can take them back.
        if matches!(line, Line::News(Words::Opens(..))) && said.news.len() >= MOST_NEWS {
            return;
        }
        said.news.push(line);
    }
}

/// The words of `drive.c`.
fn driven(word: &str, field: &mut dyn FnMut() -> String) -> Option<driver::Heard> {
    let number = field().parse::<u64>().ok()?;
    let begun = u32::try_from(number).unwrap_or_default();
    let came = |text: String, why: &str| match text.is_empty() {
        true => Err(why.to_owned()),
        false => Ok(text),
    };
    Some(match word {
        "said" => driver::Heard::Said(number, field()),
        "ran" => {
            let (went_well, text) = (field() == "1", field());
            let ran = if went_well { Ok(text) } else { Err(text) };
            driver::Heard::Ran(number, ran)
        }
        "pictured" => driver::Heard::Pictured(number, came(field(), "The page was not drawn")),
        "begun" => driver::Heard::Begun {
            begun,
            url: field(),
        },
        "came" => driver::Heard::Came {
            begun,
            url: field(),
            status: field().parse().ok().filter(|status| *status > 0),
            back: field() == "1",
            forward: field() == "1",
        },
        "fetches" => driver::Heard::Fetches(begun),
        _ => return None,
    })
}

struct Inner {
    browser: Rc<Browser>,
    number: u32,
    /// Its own among all pages. The room of the page before, taken over at the same size, would not
    /// be laid out again, and this page would never hear how large it is.
    key: String,
    size: Cell<Option<Size>>,
    seen: Cell<bool>,
    /// Which of its pictures was the last [`News::Frame`], and those that nobody heard yet.
    framed: Cell<u64>,
    frames: RefCell<Vec<News>>,
    hands: RefCell<Hands>,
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
            if told
                .tabs
                .get(&self.number)
                .is_some_and(|tab| tab.asks || tab.signs_in)
            {
                return;
            }
        }
        match &tell {
            Tell::Pointer(x, y, _) => self.hands.borrow_mut().moves(*x, *y),
            Tell::Button(_, is_down, _) => self.hands.borrow_mut().button(*is_down),
            Tell::PointerLeft => self.hands.borrow_mut().leaves(),
            _ => {}
        }
        self.browser.screen.tell(self.number, tell);
    }

    fn say<'a>(&self, word: &str, fields: impl IntoIterator<Item = &'a str>) {
        self.browser.say(word, self.number, fields);
    }

    fn drive(&self, order: Order) {
        let yes = |is| if is { "1" } else { "0" };
        match order {
            Order::Reply(question, words) => self.say("reply", [&*question.to_string(), &words]),
            Order::Run(number, body) => self.say("run", [&*number.to_string(), &body]),
            Order::Picture(number) => self.say("picture", [&*number.to_string()]),
            Order::Kill => self.say("kill", []),
            Order::Pointer(at) => {
                let press = match at.press {
                    Press::Move => "move",
                    Press::Down => "down",
                    Press::Up => "up",
                };
                let numbers = [at.x.to_string(), at.y.to_string()].into_iter();
                let more = [
                    at.button.into(),
                    at.buttons.into(),
                    at.clicks,
                    at.modifiers.into(),
                ];
                let numbers: Vec<_> = numbers.chain(more.map(|one| one.to_string())).collect();
                let numbers = numbers.iter().map(String::as_str);
                self.say("point", std::iter::once(press).chain(numbers));
            }
            Order::Key(key) => {
                let sign = if key.gdk.is_empty() {
                    &key.key
                } else {
                    key.gdk
                };
                let (number, held) = (key.linux.to_string(), key.modifiers.to_string());
                self.say("key", [yes(key.is_down), sign, &number, &held]);
            }
            // Those have words of their own.
            Order::Go(_)
            | Order::Back
            | Order::Forward
            | Order::Stop
            | Order::Reload { .. }
            | Order::Answer(..)
            | Order::NoFiles => {}
            // The app's own.
            Order::Film(..) => {}
        }
    }

    /// What was drawn last, and how many pictures there were with it.
    fn picture(&self) -> Option<(u64, Frame)> {
        let (picture, drawn) = {
            let told = lock(&self.browser.told);
            let said = told.tabs.get(&self.number)?;
            (said.picture.clone(), said.drawn)
        };
        let scale = self.size.get().map_or(1.0, |size| f64::from(size.scale));
        let (width, height, rgba) = picture.to_rgba()?;
        let frame = Frame {
            rgba: Arc::new(rgba),
            size: (width, height),
            points: (f64::from(width) / scale, f64::from(height) / scale),
        };
        Some((drawn, frame))
    }

    /// The same for a recording. Nothing of it is asked of the program, which draws each change as it comes,
    /// also of a page that is worked in and not looked at.
    fn frame(&self, anew: bool) {
        let drawn = {
            let told = lock(&self.browser.told);
            let Some(said) = told.tabs.get(&self.number) else {
                return;
            };
            said.drawn
        };
        let is_other = self.framed.get() != drawn;
        let frame =
            { (is_other || anew).then(|| self.picture()).flatten() }.map(|(drawn, frame)| {
                self.framed.set(drawn);
                frame
            });
        let mut said = self.frames.borrow_mut();
        said.extend(self.hands.borrow_mut().takes(anew));
        said.push(News::Frame(frame));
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
            Line::Popup {
                number,
                is_window,
                by_agent,
            } => {
                self.browser.say("take", number, []);
                News::Popup {
                    tab: self.browser.tab(number),
                    is_window,
                    by_agent,
                }
            }
            Line::News(words) => match words {
                Words::Failed(failed) => News::Failed(failed),
                Words::Crashed(begun) => News::Crashed(begun),
                Words::Opens(url, by_agent) => News::Opens { url, by_agent },
                Words::Closed => News::Closed,
                Words::Asks(question) => News::Asks(question),
                Words::Asked => News::Asked,
                Words::SignIn(host, realm, again) => News::SignIn { host, realm, again },
                Words::SignedIn => News::SignedIn,
                Words::Files(several, kinds) => News::Files(several, kinds),
                Words::Filed => News::Filed,
                Words::Downloaded(number, what, size) => News::Downloaded {
                    what,
                    size,
                    file: Downloaded::new(
                        self.browser.downloads.join(number.to_string()),
                        File(Rc::clone(&self.browser), number),
                    ),
                },
                Words::Broken(what) => News::Broken(what),
                Words::Found(0) => News::Found(Found::Nowhere),
                Words::Found(count) => News::Found(Found::In(count)),
                Words::Local(wish, cannot) => News::Local { wish, cannot },
                Words::Looked(number, came) => News::Looked(number, came),
                Words::Driven(heard) => News::Driven(heard),
            },
        }
    }
}

/// A file in the hands of the program, which runs as long as somebody wants it.
struct File(Rc<Browser>, u32);

impl Drop for File {
    fn drop(&mut self) {
        self.0.say("drop", 0, [self.1.to_string().as_str()]);
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        {
            let mut told = lock(&self.browser.told);
            let said = told.tabs.remove(&self.number);
            for line in said.into_iter().flat_map(|said| said.news) {
                match line {
                    Line::News(Words::Downloaded(number, ..)) => {
                        told.unwanted.push(format!("drop 0 {number}"));
                    }
                    // One that nobody heard of has no tab to close it.
                    Line::Popup { number, .. } => {
                        told.tabs.remove(&number);
                        told.unwanted.push(format!("close {number}"));
                    }
                    Line::News(_) => {}
                }
            }
        }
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
            (true, false) => Err(not_started(&self.0.browser.boxed)),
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
        let cursor = {
            let told = lock(&self.0.browser.told);
            let said = told.tabs.get(&self.0.number);
            said.map(|said| said.cursor).unwrap_or_default()
        };
        let page = Rc::clone(&self.0);
        takes_input(
            self.below(place),
            Rc::new(move |tell| page.tell(tell)),
            Focus::InPane(PAGE),
        )
        .cursor(cursor)
    }
}

impl Tab for Page {
    fn below(&self, place: El) -> El {
        let picture = {
            let told = lock(&self.0.browser.told);
            let said = told.tabs.get(&self.0.number);
            said.map(|said| said.picture.clone()).unwrap_or_default()
        };
        let page = Rc::clone(&self.0);
        place.clip_rounded(0.0).child(
            el().key(self.0.key.clone())
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(&picture, SurfaceFit::Fit)
                .on_layout_tx(move |_: &mut App, rect: [f32; 4], tx: &mut Tx| {
                    page.laid_out(rect, tx.scale());
                }),
        )
    }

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
                    if is {
                        // What was copied while nobody looked is not for now.
                        lock(&tab.browser.told).copied = None;
                    }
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
            Does::WithServer(is) => tab.browser.with_server(is),
            Does::Door(Way { wish, proxy }) => {
                let wish = wish.to_string();
                let fields = [Some(wish.as_str()), proxy.as_deref()];
                tab.browser.say("door", 0, fields.into_iter().flatten());
            }
            Does::Driven(order) => tab.drive(order),
            Does::Kept(is) => tab.say("kept", [yes(is)]),
            Does::Frame(anew) => tab.frame(anew),
            Does::Shot => {
                let shot = tab.picture().map(|(_, shot)| shot);
                tab.frames.borrow_mut().push(News::Shot(shot));
                // The program has nothing to say for it.
                wake(tab.browser.waker.as_ref());
            }
            Does::Look(script) => tab.say(
                "look",
                [
                    &*script.number.to_string(),
                    yes(script.is_apart),
                    &script.body,
                ],
            ),
            Does::Size(width, height) => {
                tab.laid_out([0.0, 0.0, width.into(), height.into()], 1.0);
            }
        }
    }

    fn news(&self) -> Vec<News> {
        let (at, lines, free) = {
            let mut told = lock(&self.0.browser.told);
            let Some(said) = told.tabs.get_mut(&self.0.number) else {
                return Vec::new();
            };
            let (at, lines) = (said.at.take(), std::mem::take(&mut said.news));
            (at, lines, told.free.take())
        };
        let news = lines.into_iter().map(|line| self.0.news(line));
        let news = free.map(News::Free).into_iter().chain(news);
        let news = news.chain(self.0.frames.take());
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
            "popup 1 1073741824 1 1",
            "popup 1 5",
            "opens 1 file%3A%2F%2F%2Fetc%2Fpasswd",
            "ask 1 prompt Your%0Aname%3F lamp",
            "ask 1 shout words ",
            "downloaded 1 4 17 ..%2Fa.txt http%3A%2F%2Fa.example%2F4 1500",
            "local 1 70",
            "local 1 80 proxy",
            "local 1 x",
            "came 1 3 https%3A%2F%2Fa.example%2F 0 1 0",
            "said 1 7 %7B%7D",
            "pictured 1 8 ",
            "ran 1 x 1 5",
            "ran 9 9 1 5",
            "free 0 60",
            "nonsense",
            "",
        ] {
            told.hear(line);
        }
        let said = told.tabs.remove(&1).expect("the tab");
        assert!(said.asks && !said.signs_in);
        let at = said.at.expect("a place");
        assert_eq!((at.begun, at.url.as_str()), (3, "https://a.example/b"));
        assert!(at.back && !at.loading && !at.forward);
        let [
            Line::Popup {
                number: 1_073_741_824,
                is_window: true,
                by_agent: true,
            },
            Line::News(asks),
            Line::News(file),
            Line::News(local),
            Line::News(came),
            Line::News(words),
            Line::News(picture),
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
        let what = Fetched {
            name: "../a.txt".to_owned(),
            url: "http://a.example/4".to_owned(),
            took: Duration::from_millis(1500),
        };
        assert_eq!(*file, Words::Downloaded(4, what, 17));
        // Of the wishes only the last counts.
        assert_eq!(*local, Words::Local(80, Some(Cannot::Proxy)));
        let heard = driver::Heard::Came {
            begun: 3,
            url: "https://a.example/".to_owned(),
            status: None,
            back: true,
            forward: false,
        };
        assert_eq!(*came, Words::Driven(heard));
        assert_eq!(
            *words,
            Words::Driven(driver::Heard::Said(7, "{}".to_owned()))
        );
        let Words::Driven(driver::Heard::Pictured(8, Err(_))) = picture else {
            panic!("{picture:?}")
        };
        assert_eq!(told.free, Some(60));
        assert!(told.tabs.contains_key(&1_073_741_824));
    }

    #[test]
    fn an_app_that_does_not_ask_misses_nothing_it_must_answer() {
        let mut told = Told::default();
        told.tabs.insert(1, Said::default());
        for number in 0..500 {
            told.hear("failed 1 3 https%3A%2F%2Fa.example%2F certificate 1 ");
            told.hear("opens 1 https%3A%2F%2Fa.example%2F");
            told.hear("auth 1 a.example%3A443 Door 0");
            told.hear(&format!("ask 1 alert {number} "));
            told.hear("asked 1");
        }
        told.hear("ask 1 alert last ");
        told.hear("downloaded 1 7 3 a.txt http%3A%2F%2Fa.example%2F7 0");
        told.hear("popup 1 1073741824");
        assert!(told.tabs[&1].asks && told.tabs[&1].signs_in);
        told.hear("asked 1");
        assert!(!told.tabs[&1].asks && told.tabs[&1].signs_in);
        let news = &told.tabs[&1].news;
        assert!(news.len() < MOST_NEWS + 8, "{}", news.len());
        assert!(matches!(
            &news[news.len() - 3..],
            [
                Line::News(Words::Downloaded(7, ..)),
                Line::Popup { .. },
                Line::News(Words::Asked)
            ]
        ));
        // A tab that was closed meanwhile wants its file no more.
        told.hear("downloaded 9 8 3 a.txt http%3A%2F%2Fa.example%2F8 0");
        told.hear("popup 9 1073741825");
        assert_eq!(told.unwanted, ["drop 0 8", "close 1073741825"]);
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
