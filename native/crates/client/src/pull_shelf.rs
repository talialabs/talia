//! The books of the pictures of a pull request's page: what is got, how many at once, and what is
//! let go. A text can name any number of pictures on anybody's server, so everything here has a
//! limit, and nothing that is on the screen is let go and got again.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;

/// How many are got at the same time; the rest stand in line.
pub const AT_ONCE: usize = 6;

/// How many are got for one pull request while it is open, whatever it names.
pub const MOST_PER_PAGE: usize = 300;

/// What the pictures that are here may take together: their files and their pixels.
pub const MOST_BYTES: usize = 192 * 1024 * 1024;

/// With less than this left beside what is on the screen, the room is filled and no more is got.
const FILLED: usize = 4 * 1024 * 1024;

/// What a picture is asked for: it names the page it is shown on.
pub trait OnPage: Clone + Eq + Hash {
    fn page(&self) -> &str;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Miss {
    /// It could not be got or read. A press tries again.
    Failed,
    /// It is something else, such as a video: its address stays a link.
    Other,
    /// The page names more than are got.
    TooMany,
    /// Those on the screen fill the room there is. It is got once it fits, or on a press.
    NoRoom,
}

#[derive(Debug)]
enum Slot<T> {
    Waiting,
    Busy,
    Here { value: T, weight: usize, used: u64 },
    Missing(Miss),
}

#[derive(Debug)]
pub struct Shelf<K, T> {
    slots: HashMap<K, Slot<T>>,
    line: VecDeque<K>,
    busy: usize,
    held: usize,
    tick: u64,
    /// The blocks of the page that are on the screen, each with what it shows.
    seen: HashMap<String, Vec<K>>,
    /// How many were got for each page.
    got: HashMap<String, usize>,
    /// Asked for by name: got though no block shows them.
    wanted: HashSet<K>,
    /// What each one that found no room would have taken.
    needed: HashMap<K, usize>,
}

impl<K, T> Default for Shelf<K, T> {
    fn default() -> Self {
        Self {
            slots: HashMap::new(),
            line: VecDeque::new(),
            busy: 0,
            held: 0,
            tick: 0,
            seen: HashMap::new(),
            got: HashMap::new(),
            wanted: HashSet::new(),
            needed: HashMap::new(),
        }
    }
}

impl<K: OnPage, T> Shelf<K, T> {
    #[must_use]
    pub fn here(&self, key: &K) -> Option<&T> {
        match self.slots.get(key)? {
            Slot::Here { value, .. } => Some(value),
            _ => None,
        }
    }

    #[must_use]
    pub fn missing(&self, key: &K) -> Option<Miss> {
        match self.slots.get(key)? {
            Slot::Missing(miss) => Some(*miss),
            _ => None,
        }
    }

    /// The block `name` is on the screen, or close to it, and shows these.
    pub fn see(&mut self, name: &str, keys: &[K]) {
        self.seen.insert(name.to_owned(), keys.to_vec());
        for key in keys {
            self.line_up(key);
        }
        self.make_way();
    }

    pub fn unsee(&mut self, name: &str) {
        self.seen.remove(name);
        self.make_way();
    }

    /// How many blocks are on the screen.
    #[must_use]
    pub fn watched(&self) -> usize {
        self.seen.len()
    }

    #[must_use]
    pub fn sees(&self, name: &str) -> bool {
        self.seen.contains_key(name)
    }

    fn shown(&self) -> HashSet<&K> {
        self.seen.values().flatten().collect()
    }

    /// Puts it in line to be got though no block shows it.
    pub fn want(&mut self, key: &K) {
        self.wanted.insert(key.clone());
        self.line_up(key);
    }

    /// Whether it is on its way: asked for, and its page not left since.
    #[must_use]
    pub fn on_its_way(&self, key: &K) -> bool {
        matches!(self.slots.get(key), Some(Slot::Busy))
    }

    /// Puts it in line, unless it is here, on its way or known to be missing.
    fn line_up(&mut self, key: &K) {
        self.tick += 1;
        match self.slots.get_mut(key) {
            Some(Slot::Here { used, .. }) => *used = self.tick,
            Some(_) => {}
            None => {
                self.slots.insert(key.clone(), Slot::Waiting);
                self.line.push_back(key.clone());
            }
        }
    }

    /// The next to get, if fewer than [`AT_ONCE`] are on their way. Who takes it says [`done`].
    ///
    /// [`done`]: Self::done
    pub fn next_key(&mut self) -> Option<K> {
        if self.busy >= AT_ONCE || self.line.is_empty() {
            return None;
        }
        let shown: HashSet<&K> = self.seen.values().flatten().collect();
        // While what is on the screen fills the room, more would be got only to be thrown away.
        // How large one is shows once it is here, so one that would not fit says nothing of the
        // next.
        let full = self.pinned(&shown) + FILLED > MOST_BYTES;
        while let Some(key) = self.line.pop_front() {
            if !matches!(self.slots.get(&key), Some(Slot::Waiting)) {
                continue;
            }
            // Scrolled past before its turn, or its block is gone: asked again when seen.
            if !shown.contains(&key) && !self.wanted.contains(&key) {
                self.slots.remove(&key);
                continue;
            }
            // A press is tried whatever the room.
            if full && !self.wanted.contains(&key) {
                self.needed.insert(key.clone(), FILLED);
                self.slots.insert(key, Slot::Missing(Miss::NoRoom));
                continue;
            }
            let got = self.got.entry(key.page().to_owned()).or_default();
            if *got >= MOST_PER_PAGE {
                self.slots.insert(key, Slot::Missing(Miss::TooMany));
                continue;
            }
            *got += 1;
            self.busy += 1;
            self.slots.insert(key.clone(), Slot::Busy);
            return Some(key);
        }
        None
    }

    /// What those of `shown` that are here take: they are not let go.
    fn pinned(&self, shown: &HashSet<&K>) -> usize {
        let pinned = self.slots.iter().filter_map(|(key, slot)| match slot {
            Slot::Here { weight, .. } if shown.contains(key) => Some(*weight),
            _ => None,
        });
        pinned.sum()
    }

    /// Puts back in line what is on the screen and found no room, where it now fits.
    fn make_way(&mut self) {
        if self.needed.is_empty() {
            return;
        }
        let shown: HashSet<&K> = self.seen.values().flatten().collect();
        let mut taken = self.pinned(&shown);
        let back: Vec<K> = (self.needed.iter())
            .filter(|(key, weight)| {
                let way = shown.contains(*key) && taken + **weight <= MOST_BYTES;
                if way {
                    taken += **weight;
                }
                way
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in back {
            self.needed.remove(&key);
            self.slots.remove(&key);
            self.line_up(&key);
        }
    }

    /// What became of one that [`next`](Self::next) gave, with the bytes it takes. Returns what
    /// was let go for it.
    pub fn done(&mut self, key: &K, outcome: Result<(T, usize), Miss>) -> Vec<T> {
        // Its page was left meanwhile, and its place given up with it.
        if !matches!(self.slots.get(key), Some(Slot::Busy)) {
            return outcome.map(|(value, _)| value).into_iter().collect();
        }
        self.busy = self.busy.saturating_sub(1);
        let (value, weight) = match outcome {
            Ok(got) => got,
            Err(miss) => {
                self.slots.insert(key.clone(), Slot::Missing(miss));
                return Vec::new();
            }
        };
        let mut gone = Vec::new();
        while self.held + weight > MOST_BYTES {
            let Some(oldest) = self.oldest_unseen() else {
                break;
            };
            if let Some(Slot::Here { value, weight, .. }) = self.slots.remove(&oldest) {
                self.held -= weight;
                gone.push(value);
            }
        }
        if self.held + weight > MOST_BYTES {
            self.needed.insert(key.clone(), weight);
            self.slots.insert(key.clone(), Slot::Missing(Miss::NoRoom));
            gone.push(value);
        } else {
            self.tick += 1;
            self.held += weight;
            let used = self.tick;
            let slot = Slot::Here {
                value,
                weight,
                used,
            };
            self.slots.insert(key.clone(), slot);
        }
        gone
    }

    fn oldest_unseen(&self) -> Option<K> {
        let shown = self.shown();
        let held = self.slots.iter().filter_map(|(key, slot)| match slot {
            Slot::Here { used, .. } if !shown.contains(key) => Some((*used, key)),
            _ => None,
        });
        held.min_by_key(|(used, _)| *used)
            .map(|(_, key)| key.clone())
    }

    /// Lets go of everything of the pages that are not among `open`.
    pub fn keep_pages(&mut self, open: &[String]) -> Vec<T> {
        let gone: Vec<K> = { self.slots.keys() }
            .filter(|key| !open.iter().any(|page| page == key.page()))
            .cloned()
            .collect();
        let mut values = Vec::new();
        for key in &gone {
            match self.slots.remove(key) {
                Some(Slot::Here { value, weight, .. }) => {
                    self.held -= weight;
                    values.push(value);
                }
                // Its place is free for the page that is open.
                Some(Slot::Busy) => self.busy = self.busy.saturating_sub(1),
                _ => {}
            }
            self.wanted.remove(key);
            self.needed.remove(key);
        }
        self.line.retain(|key| self.slots.contains_key(key));
        self.got.retain(|page, _| open.contains(page));
        if !gone.is_empty() {
            self.seen.retain(|_, keys| {
                keys.iter()
                    .any(|key| open.iter().any(|one| one == key.page()))
            });
            self.make_way();
        }
        values
    }

    /// One that could not be got may be had now: it is got if it is on the screen, else once it is.
    pub fn forget_failed(&mut self, key: &K) {
        if self.missing(key) == Some(Miss::Failed) {
            self.slots.remove(key);
            if self.shown().contains(key) || self.wanted.contains(key) {
                self.line_up(key);
            }
        }
    }

    /// A press on one that could not be got.
    pub fn retry(&mut self, key: &K) {
        if matches!(self.missing(key), Some(Miss::Failed | Miss::NoRoom)) {
            self.needed.remove(key);
            self.slots.remove(key);
            self.want(key);
        }
    }

    #[must_use]
    pub fn held(&self) -> usize {
        self.held
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, Hash)]
    struct Name(&'static str, usize);

    impl OnPage for Name {
        fn page(&self) -> &str {
            self.0
        }
    }

    type Books = Shelf<Name, usize>;

    fn names(page: &'static str, count: usize) -> Vec<Name> {
        (0..count).map(|number| Name(page, number)).collect()
    }

    /// Gets all that stand in line, each taking `weight`; how many, and what was let go.
    fn run(books: &mut Books, weight: usize) -> (usize, Vec<usize>) {
        let (mut got, mut gone) = (0, Vec::new());
        while let Some(key) = books.next_key() {
            got += 1;
            gone.extend(books.done(&key, Ok((key.1, weight))));
        }
        (got, gone)
    }

    #[test]
    fn pull_shelf_gets_six_at_once_and_each_once() {
        let mut books = Books::default();
        let all = names("a", 200);
        books.see("text", &all);
        let first: Vec<Name> = std::iter::from_fn(|| books.next_key()).collect();
        assert_eq!(first.len(), AT_ONCE);
        for key in &first {
            books.done(key, Ok((key.1, 10)));
        }
        let (got, gone) = run(&mut books, 10);
        // More than 128 on a page: every one once, none again while it is shown.
        assert_eq!((got + AT_ONCE, gone.len()), (200, 0));
        books.see("text", &all);
        assert_eq!(books.next_key(), None);
    }

    #[test]
    fn pull_shelf_stops_at_the_limit_of_a_page() {
        let mut books = Books::default();
        books.see("text", &names("a", MOST_PER_PAGE + 5));
        assert_eq!(run(&mut books, 1).0, MOST_PER_PAGE);
        let past = Name("a", MOST_PER_PAGE);
        assert_eq!(books.missing(&past), Some(Miss::TooMany));
        books.retry(&past);
        assert_eq!(books.next_key(), None);
    }

    #[test]
    fn pull_shelf_lets_go_of_the_oldest_that_is_not_seen() {
        let mut books = Books::default();
        let third = MOST_BYTES / 3;
        books.see("one", &names("a", 1));
        books.see("two", &[Name("a", 1)]);
        books.see("three", &[Name("a", 2)]);
        assert_eq!(run(&mut books, third).1, Vec::<usize>::new());
        books.unsee("one");
        books.see("four", &[Name("a", 3)]);
        assert_eq!(run(&mut books, third).1, [0]);
        assert!(books.held() <= MOST_BYTES);
        // All that are here are seen: the next is not got rather than one of them again.
        books.see("five", &[Name("a", 4)]);
        assert_eq!(run(&mut books, third), (0, Vec::new()));
        assert_eq!(books.missing(&Name("a", 4)), Some(Miss::NoRoom));
        // While there is no room the next is not downloaded either; once there is, it is.
        books.see("six", &[Name("a", 5)]);
        assert_eq!(books.next_key(), None);
        assert_eq!(books.missing(&Name("a", 5)), Some(Miss::NoRoom));
        books.unsee("two");
        assert_eq!(run(&mut books, third).0, 1);
        assert!(books.held() <= MOST_BYTES);
    }

    #[test]
    fn pull_shelf_one_too_large_refuses_no_smaller_one() {
        let mut books = Books::default();
        let third = MOST_BYTES / 3;
        books.see("two", &names("a", 2));
        run(&mut books, third);
        books.see("large", &[Name("a", 2)]);
        // How large it is shows once it is here, and then it is let go.
        assert_eq!(run(&mut books, third + 1), (1, vec![2]));
        assert_eq!(books.missing(&Name("a", 2)), Some(Miss::NoRoom));
        books.unsee("large");
        books.see("small", &[Name("a", 3)]);
        assert_eq!(run(&mut books, FILLED).0, 1);
        assert_eq!(books.here(&Name("a", 3)), Some(&3));
    }

    #[test]
    fn pull_shelf_gets_nothing_that_no_block_shows() {
        let mut books = Books::default();
        books.see("text", &names("a", 20));
        let first: Vec<Name> = std::iter::from_fn(|| books.next_key()).collect();
        // Scrolled past, or another tab is shown: the line is not got.
        books.unsee("text");
        for key in &first {
            books.done(key, Ok((key.1, 10)));
        }
        assert_eq!(books.next_key(), None);
        books.see("text", &names("a", 20));
        assert_eq!(run(&mut books, 10).0, 20 - AT_ONCE);
    }

    #[test]
    fn pull_shelf_gives_the_places_of_a_left_page_to_the_open_one() {
        let mut books = Books::default();
        books.see("text", &names("a", 9));
        let busy: Vec<Name> = std::iter::from_fn(|| books.next_key()).collect();
        books.see("other", &names("b", 9));
        books.unsee("text");
        books.keep_pages(&["b".to_owned()]);
        assert!(!books.on_its_way(&busy[0]));
        let now: Vec<Name> = std::iter::from_fn(|| books.next_key()).collect();
        assert_eq!(now.len(), AT_ONCE);
        assert!(now.iter().all(|key| key.0 == "b"), "{now:?}");
        // What comes back for the left page takes no place of theirs.
        assert_eq!(books.done(&busy[0], Ok((0, 5))), [0]);
        assert_eq!(books.next_key(), None);
    }

    #[test]
    fn pull_shelf_keeps_a_failure_until_it_is_pressed() {
        let mut books = Books::default();
        books.see("text", &names("a", 1));
        let key = books.next_key().expect("one");
        books.done(&key, Err(Miss::Failed));
        books.see("text", &names("a", 1));
        assert_eq!(books.next_key(), None);
        books.retry(&key);
        assert_eq!(books.next_key(), Some(key));
    }

    #[test]
    fn pull_shelf_frees_the_pages_that_are_left() {
        let mut books = Books::default();
        books.see("text", &names("a", 3));
        run(&mut books, 5);
        books.see("other", &names("b", 2));
        let busy = books.next_key().expect("one");
        assert_eq!(books.keep_pages(&["b".to_owned()]).len(), 3);
        assert_eq!(books.held(), 0);
        // What was on its way for a page that is left is given back.
        assert_eq!(books.keep_pages(&[]), Vec::<usize>::new());
        assert_eq!(books.done(&busy, Ok((9, 5))), [9]);
        assert_eq!(books.next_key(), None);
    }
}
