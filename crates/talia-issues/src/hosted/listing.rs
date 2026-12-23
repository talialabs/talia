//! TanStack Source lists open and closed issues apart, newest first by
//! creation (`tanStackSourceListing.ts`): the two are merged here. A row is
//! handed out only once every state with more pages has been read past it, and
//! the cursor says the last row handed out and, per state, the page to read
//! from next.

use std::collections::HashSet;
use std::future::Future;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::future::try_join_all;
use indexmap::IndexMap;

use crate::tracker::TrackerError;

/// Where a row stands among the others: when it was made, then its number.
pub(super) type Place = (i64, i64);

pub(super) trait Row {
    fn place(&self) -> Place;
}

/// A page of one state: its rows and where the next one is.
pub(super) struct Read<R> {
    pub items: Vec<R>,
    pub next: Option<String>,
}

/// Per state the page to read from: `""` is the first, `None` means the state
/// has nothing more.
#[derive(Default)]
struct Cursor {
    after: Option<Place>,
    pages: IndexMap<String, Option<String>>,
}

impl Cursor {
    fn encode(&self) -> String {
        let after = match self.after {
            Some((at, number)) => format!("{at}.{number}"),
            None => "_".to_owned(),
        };
        self.pages.iter().fold(after, |text, (state, page)| {
            let page = match page.as_deref() {
                None => "-".to_owned(),
                Some("") => "0".to_owned(),
                Some(page) => format!("p{}", URL_SAFE_NO_PAD.encode(page)),
            };
            format!("{text}~{state}:{page}")
        })
    }

    /// `None` for one that was not handed out here, which starts over.
    fn decode(text: &str) -> Option<Self> {
        let mut parts = text.split('~');
        let head = parts.next()?;
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        let after = match head {
            "_" => None,
            _ => {
                let (at, number) = head.split_once('.')?;
                if !digits(at) || !digits(number) {
                    return None;
                }
                Some((at.parse().ok()?, number.parse().ok()?))
            }
        };
        let mut pages = IndexMap::new();
        for entry in parts {
            let (state, page) = entry.split_once(':')?;
            if state.is_empty() || !state.bytes().all(|b| b.is_ascii_lowercase()) {
                return None;
            }
            let page = match page {
                "-" => None,
                "0" => Some(String::new()),
                _ => {
                    let encoded = page.strip_prefix('p')?;
                    let bytes = URL_SAFE_NO_PAD.decode(encoded).ok()?;
                    Some(String::from_utf8_lossy(&bytes).into_owned())
                }
            };
            pages.insert(state.to_owned(), page);
        }
        Some(Self { after, pages })
    }
}

/// What one state gave: its new rows, each with the page it was on.
struct State<R> {
    name: &'static str,
    rows: Vec<(R, String)>,
    next: Option<String>,
    oldest: Option<Place>,
}

pub(super) struct Merged<R> {
    pub items: Vec<R>,
    pub next: Option<String>,
}

pub(super) struct Listing<'a> {
    pub states: &'a [&'static str],
    pub cursor: Option<&'a str>,
    pub limit: usize,
    pub max_pages: usize,
}

impl Listing<'_> {
    /// `keep` drops rows a host-side filter could not; they still move the
    /// cursor.
    pub(super) async fn read<R, F>(
        self,
        read_page: impl Fn(&'static str, Option<String>) -> F,
        keep: impl Fn(&R) -> bool,
    ) -> Result<Merged<R>, TrackerError>
    where
        R: Row,
        F: Future<Output = Result<Read<R>, TrackerError>>,
    {
        let resumed = self.cursor.and_then(Cursor::decode);
        let after = resumed.as_ref().and_then(|cursor| cursor.after);
        let is_new = |place: Place| after.is_none_or(|after| after > place);
        let resumed = resumed.map(|cursor| cursor.pages).unwrap_or_default();
        let read_state = |name: &'static str| {
            let (read_page, resumed, is_new) = (&read_page, &resumed, &is_new);
            async move {
                let mut page = resumed.get(name).cloned().flatten().unwrap_or_default();
                let mut state = State {
                    name,
                    rows: Vec::new(),
                    next: None,
                    oldest: None,
                };
                let mut pages = 0;
                loop {
                    let asked = (!page.is_empty()).then(|| page.clone());
                    let read = read_page(name, asked).await?;
                    pages += 1;
                    state.oldest = read.items.last().map(Row::place).or(state.oldest);
                    state.next = match read.items.is_empty() {
                        true => None,
                        false => read.next,
                    };
                    let new = read.items.into_iter().filter(|row| is_new(row.place()));
                    state.rows.extend(new.map(|row| (row, page.clone())));
                    let Some(next) = &state.next else { break };
                    page.clone_from(next);
                    if state.rows.len() > self.limit || pages >= self.max_pages {
                        break;
                    }
                }
                Ok::<_, TrackerError>(state)
            }
        };
        let wanted = self
            .states
            .iter()
            .filter(|state| !matches!(resumed.get(**state), Some(None)));
        let reads = try_join_all(wanted.map(|state| read_state(state))).await?;
        // Rows older than the oldest one read from a state that has more may
        // yet be beaten by its next page, so they wait for a later call.
        let cutoff = reads
            .iter()
            .filter(|state| state.next.is_some())
            .filter_map(|state| state.oldest)
            .max();
        let mut merged: Vec<Place> = reads
            .iter()
            .flat_map(|state| state.rows.iter().map(|(row, _)| row.place()))
            .filter(|place| cutoff.is_none_or(|cutoff| *place >= cutoff))
            .collect();
        merged.sort_by(|a, b| b.cmp(a));
        let mut seen = HashSet::new();
        // A row that changed state between the reads of two states is in both.
        merged.retain(|place| seen.insert(place.1));
        let mut names = Vec::new();
        let mut held: IndexMap<i64, R> = IndexMap::new();
        for state in reads {
            names.push((
                state.name,
                state
                    .rows
                    .iter()
                    .map(|(row, page)| (row.place(), page.clone()))
                    .collect::<Vec<_>>(),
                state.next,
            ));
            for (row, _) in state.rows {
                held.entry(row.place().1).or_insert(row);
            }
        }
        let mut items = Vec::new();
        let mut consumed = 0_usize;
        for place in &merged {
            if items.len() >= self.limit {
                break;
            }
            consumed += 1;
            if let Some(row) = held.shift_remove(&place.1)
                && keep(&row)
            {
                items.push(row);
            }
        }
        let last = consumed.checked_sub(1).map(|at| merged[at]);
        let mut pages = resumed;
        for (name, rows, next) in names {
            let pending = rows
                .into_iter()
                .find(|(place, _)| last.is_none_or(|last| last > *place));
            pages.insert(name.to_owned(), pending.map(|(_, page)| page).or(next));
        }
        let more = pages.values().any(Option::is_some) || consumed < merged.len();
        let next = more.then(|| {
            Cursor {
                after: last.or(after),
                pages,
            }
            .encode()
        });
        Ok(Merged { items, next })
    }
}
