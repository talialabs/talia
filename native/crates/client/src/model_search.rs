//! How the web app ranks models against what was typed (`modelSearch.ts`, `searchRanking.ts`):
//! every word must be found in one of a model's names, the first names weigh most, and where a
//! word stands within a name does not count. Smaller is better.

/// What a model can be found by.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Searchable<'a> {
    pub driver: &'a str,
    pub provider: &'a str,
    pub name: &'a str,
    pub slug: &'a str,
    pub short: Option<&'a str>,
    pub backend: Option<&'a str>,
    pub favourite: bool,
}

/// A name typed whole comes first.
const EXACT: i64 = -1000;
/// What a favourite is put ahead by.
const FAVOURITE: i64 = 24;
const MARKERS: [char; 4] = [' ', '-', '_', '/'];

fn low(text: &str) -> String {
    text.trim().to_lowercase()
}

/// Lengths and places are counted as JavaScript counts them.
fn units(text: &str) -> i64 {
    i64::try_from(text.encode_utf16().count()).unwrap_or(i64::MAX)
}

/// The query's letters in order, however far apart: what the gaps and the spread cost.
fn scattered(value: &str, query: &str) -> Option<i64> {
    let mut wanted = query.chars().peekable();
    let (mut at, mut first, mut after, mut gaps) = (0, None, 0, 0);
    for letter in value.chars() {
        let width = i64::try_from(letter.len_utf16()).unwrap_or(1);
        if wanted.peek() == Some(&letter) {
            wanted.next();
            if first.is_some() {
                gaps += at - after;
            }
            let first = *first.get_or_insert(at);
            after = at + width;
            if wanted.peek().is_none() {
                return Some(gaps * 3 + after - first - units(query));
            }
        }
        at += width;
    }
    None
}

/// The word as it stands in a field: whole, at the start, at a word's start, or within.
fn direct(field: &str, word: &str, base: i64) -> Option<i64> {
    if field == word {
        return Some(base);
    }
    if field.starts_with(word) {
        return Some(base + 2);
    }
    let mut found = field.match_indices(word).map(|(at, _)| at).peekable();
    found.peek()?;
    let starts = found.any(|at| field[..at].ends_with(MARKERS));
    Some(base + if starts { 4 } else { 6 })
}

fn score(model: &Searchable<'_>, words: &[&str]) -> Option<i64> {
    let name = low(model.name);
    let short = low(model.short.unwrap_or_default());
    let slug = low(model.slug);
    let query = words.join(" ");
    let collapsed = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    if [&name, &short, &slug]
        .iter()
        .any(|one| query == collapsed(one))
    {
        return Some(EXACT);
    }
    let backend = model.backend.unwrap_or_default();
    let together = [
        model.name,
        model.short.unwrap_or_default(),
        backend,
        model.driver,
        model.provider,
    ];
    let together = together.into_iter().filter(|one| !one.is_empty());
    let together = low(&together.collect::<Vec<_>>().join(" "));
    let fields = [
        name,
        short,
        low(backend),
        low(model.driver),
        low(model.provider),
        together,
        slug,
    ];
    let mut sum = 0;
    for word in words {
        let weighed = || {
            let named = fields.iter().zip([0, 10, 20, 30, 40, 50, 60]);
            named.filter(|(field, _)| !field.is_empty())
        };
        let mut best = weighed().find_map(|(field, base)| direct(field, word, base));
        if best.is_none() && units(word) >= 3 {
            best = weighed()
                .filter_map(|(field, base)| Some(base + 100 + scattered(field, word)?))
                .min();
        }
        sum += best?;
    }
    Some(sum - if model.favourite { FAVOURITE } else { 0 })
}

/// Those the query finds, the best first; equals keep their order, favourites ahead.
pub(crate) fn rank<T>(
    items: Vec<T>,
    query: &str,
    searchable: impl for<'a> Fn(&'a T) -> Searchable<'a>,
) -> Vec<T> {
    let query = low(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut ranked: Vec<(i64, bool, T)> = items
        .into_iter()
        .filter_map(|item| {
            let model = searchable(&item);
            let found = if words.is_empty() {
                0
            } else {
                score(&model, &words)?
            };
            let favourite = model.favourite;
            Some((found, favourite, item))
        })
        .collect();
    ranked.sort_by_key(|(found, favourite, _)| (*found, !*favourite));
    ranked.into_iter().map(|(_, _, item)| item).collect()
}
