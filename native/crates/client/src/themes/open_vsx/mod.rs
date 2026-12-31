//! The search for themes in Open VSX, and the import of one of its extensions
//! (`openVsxThemes.ts`). The web app asks the registry itself, from the page; so does the app, from
//! the device. Only themes under an open licence are offered.

mod package;
mod plist;
#[cfg(test)]
mod tests;
mod web;

use std::time::Duration;

use futures_util::future::join_all;
use serde_json::{Map, Value};
use tokio::sync::oneshot;
use url::Url;

pub use web::{Answer, Net, Trouble, Web};

use super::{Refused, Theme};

const SEARCH: &str = "https://open-vsx.org/api/-/search";
const LARGEST_PACKAGE: u64 = 20 * 1024 * 1024;
const LARGEST_SEARCH: u64 = 512 * 1024;
const LARGEST_DETAIL: u64 = 256 * 1024;
const LARGEST_MANIFEST: u64 = 256 * 1024;
const PATIENCE: Duration = Duration::from_secs(10);
/// For all of an import: a server that sends a little at a time never passes the limit of one piece.
const LONGEST_IMPORT: Duration = Duration::from_secs(120);
const ASKED_FOR: usize = 16;
/// How long a name or a publisher may be, and a description, as they are shown.
const LONGEST_NAME: usize = 100;
const LONGEST_DESCRIPTION: usize = 300;
const SHOWN: usize = 8;
const LICENSES: [&str; 9] = [
    "0BSD",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "CC0-1.0",
    "ISC",
    "MIT",
    "MPL-2.0",
    "Unlicense",
];

/// What people search for often.
pub const SUGGESTED: [&str; 4] = ["Dracula", "Catppuccin", "Nord", "Tokyo Night"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Downloads,
    Rating,
    Newest,
    Relevance,
}

impl Sort {
    pub const ALL: [Self; 4] = [Self::Downloads, Self::Rating, Self::Newest, Self::Relevance];

    #[must_use]
    pub fn value(self) -> &'static str {
        match self {
            Self::Downloads => "downloadCount",
            Self::Rating => "rating",
            Self::Newest => "timestamp",
            Self::Relevance => "relevance",
        }
    }

    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Downloads => "Most downloaded",
            Self::Rating => "Best rated",
            Self::Newest => "Newest",
            Self::Relevance => "Most relevant",
        }
    }
}

/// An extension with color themes.
#[derive(Clone, Debug, PartialEq)]
pub struct Extension {
    /// `publisher.name`.
    pub id: String,
    pub collection_id: String,
    pub name: String,
    pub publisher: String,
    pub description: String,
    pub downloads: f64,
    /// Its repository or page, where that is an `https` address.
    pub source: Option<String>,
    pub version: String,
    pub license: String,
    pub(crate) manifest: Url,
    pub(crate) checksum: Url,
    pub(crate) package: Url,
}

impl Extension {
    /// The host of [`Self::source`], to say where it leads before it is opened.
    #[must_use]
    pub fn source_host(&self) -> Option<String> {
        let url = Url::parse(self.source.as_deref()?).ok()?;
        url.host_str().map(str::to_owned)
    }

    /// One of a test's or a scene's: nothing of it can be downloaded.
    #[must_use]
    pub fn made_up(publisher: &str, name: &str, description: &str, downloads: f64) -> Self {
        let id = format!("{publisher}.{}", name.to_lowercase().replace(' ', "-"));
        let nowhere = Url::parse("https://open-vsx.invalid/");
        #[expect(clippy::expect_used, reason = "a constant address")]
        let nowhere = nowhere.expect("an address");
        Self {
            collection_id: package::collection_id(&id),
            id,
            name: name.to_owned(),
            publisher: publisher.to_owned(),
            description: description.to_owned(),
            downloads,
            source: Some(format!("https://github.com/{publisher}")),
            version: "1.0.0".to_owned(),
            license: "MIT".to_owned(),
            manifest: nowhere.clone(),
            checksum: nowhere.clone(),
            package: nowhere,
        }
    }
}

/// Why a search or an import came to nothing.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{words}")]
pub struct Failure {
    pub words: String,
    /// The registry was not reached at all.
    pub unreachable: bool,
}

fn said(words: impl Into<String>) -> Failure {
    Failure {
        words: words.into(),
        unreachable: false,
    }
}

impl From<Refused> for Failure {
    fn from(refused: Refused) -> Self {
        said(refused.0)
    }
}

/// The body of a `GET`, with the words for an answer that is none or too long.
async fn get(
    web: &impl Web,
    url: Url,
    most: u64,
    unavailable: &str,
    too_large: &str,
) -> Result<Vec<u8>, Failure> {
    match web.ask(url, false, most).await {
        Ok(answer) if !answer.ok => Err(said(unavailable)),
        Ok(answer) if answer.body.len() as u64 > most => Err(said(too_large)),
        Ok(answer) => Ok(answer.body),
        Err(Trouble::TooLarge) => Err(said(too_large)),
        Err(Trouble::Proxy) => Err(Failure {
            words: "The proxy that is set on this computer does not lead to Open VSX.".to_owned(),
            unreachable: true,
        }),
        Err(Trouble::Unreachable) => Err(Failure {
            words: unavailable.to_owned(),
            unreachable: true,
        }),
    }
}

async fn in_time<T>(work: impl Future<Output = Result<T, Failure>>) -> Result<T, Failure> {
    let done = tokio::time::timeout(PATIENCE, work).await;
    done.unwrap_or_else(|_| Err(said("Open VSX took too long to respond.")))
}

/// An address the registry gives for one of its own files.
fn own(value: Option<&Value>) -> Option<Url> {
    let url = Url::parse(value?.as_str()?).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    (url.scheme() == "https" && host == "open-vsx.org").then_some(url)
}

fn public(value: Option<&Value>) -> Option<String> {
    let value = value?;
    let raw = value.as_str().or_else(|| value.get("url")?.as_str())?;
    let url = Url::parse(raw).ok()?;
    let plain = url.scheme() == "https" && url.username().is_empty() && url.password().is_none();
    plain.then(|| url.to_string())
}

/// Words of the registry's as they are shown: one line of at most `most` letters, with nothing that
/// rings or turns the writing around.
fn shown_words(raw: &str, most: usize) -> String {
    let turns = |one: char| {
        matches!(
            one,
            '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
    };
    let words = raw.split_whitespace().map(|word| {
        let kept = word.chars().filter(|one| !one.is_control() && !turns(*one));
        kept.take(most).collect::<String>()
    });
    let words: Vec<String> = words.filter(|word| !word.is_empty()).take(most).collect();
    let line: String = words.join(" ").chars().take(most).collect();
    line.trim_end().to_owned()
}

/// `extensionFromDetail`: none where its licence is not one of the open ones.
fn extension(detail: &Value) -> Result<Option<Extension>, Failure> {
    let malformed = || said("Open VSX returned malformed theme details.");
    let Some(files) = detail.get("files").and_then(Value::as_object) else {
        return Err(malformed());
    };
    let text = |key: &str| {
        let held = detail.get(key).and_then(Value::as_str);
        held.unwrap_or_default().trim().to_owned()
    };
    let (publisher, name, version) = (text("namespace"), text("name"), text("version"));
    let shown = Some(shown_words(&text("displayName"), LONGEST_NAME));
    let shown = shown.filter(|one| !one.is_empty());
    let urls = own(files.get("manifest"))
        .zip(own(files.get("sha256")))
        .zip(own(files.get("download")));
    let Some(((manifest, checksum), download)) = urls else {
        return Err(malformed());
    };
    if publisher.is_empty() || name.is_empty() || version.is_empty() {
        return Err(malformed());
    }
    let license = text("license");
    if !LICENSES.contains(&license.as_str()) {
        return Ok(None);
    }
    let id = format!("{publisher}.{name}");
    let description = detail.get("description").and_then(Value::as_str);
    let downloads = detail.get("downloadCount").and_then(Value::as_f64);
    Ok(Some(Extension {
        collection_id: package::collection_id(&id),
        id,
        name: shown.unwrap_or_else(|| shown_words(&name, LONGEST_NAME)),
        // A publisher of the registry's is never changed by this: its manifest has to say the same.
        publisher: shown_words(&publisher, LONGEST_NAME),
        description: shown_words(description.unwrap_or_default(), LONGEST_DESCRIPTION),
        downloads: downloads.unwrap_or(0.0),
        source: ["repository", "homepage", "url"]
            .iter()
            .find_map(|key| public(detail.get(*key))),
        version,
        license,
        manifest,
        checksum,
        package: download,
    }))
}

fn contributions(manifest: &Map<String, Value>) -> Vec<&Map<String, Value>> {
    let themes = manifest
        .get("contributes")
        .and_then(|one| one.get("themes"))
        .and_then(Value::as_array);
    themes
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .collect()
}

fn license_matches(manifest: &Map<String, Value>, license: &str) -> bool {
    manifest
        .get("license")
        .and_then(Value::as_str)
        .is_some_and(|one| one.trim().to_lowercase() == license.to_lowercase())
}

/// The details of one hit: what it is, whether it has themes and whether it can be fetched.
async fn detail(web: &impl Web, publisher: &str, name: &str) -> Result<Option<Extension>, Failure> {
    let unreadable = || said("Open VSX returned unreadable theme details.");
    let mut url = Url::parse("https://open-vsx.org/api").map_err(|_| unreadable())?;
    url.path_segments_mut()
        .map_err(|()| unreadable())?
        .push(publisher)
        .push(name);
    let bytes = get(
        web,
        url,
        LARGEST_DETAIL,
        "Open VSX theme details are unavailable.",
        "Open VSX returned an unexpectedly large detail response.",
    )
    .await?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
    let Some(found) = extension(&value).map_err(|_| unreadable())? else {
        return Ok(None);
    };
    let manifest = get(
        web,
        found.manifest.clone(),
        LARGEST_MANIFEST,
        "manifest unavailable",
        "Open VSX returned an unexpectedly large manifest.",
    );
    let head = web.ask(found.package.clone(), true, LARGEST_PACKAGE);
    let (manifest, head) = futures_util::future::join(manifest, head).await;
    let manifest = manifest.map_err(|_| unreadable())?;
    let head = head.map_err(|_| unreadable())?;
    if !head.ok || head.length.is_some_and(|length| length > LARGEST_PACKAGE) {
        return Ok(None);
    }
    let manifest = package::object(&String::from_utf8_lossy(&manifest), "Extension manifest")
        .map_err(|_| unreadable())?;
    let fits = !contributions(&manifest).is_empty() && license_matches(&manifest, &found.license);
    Ok(fits.then_some(found))
}

/// `searchOpenVsxThemes`: up to eight extensions of the themes category.
///
/// # Errors
/// In the web app's words.
pub async fn search(web: &impl Web, query: &str, sort: Sort) -> Result<Vec<Extension>, Failure> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let mut url = Url::parse(SEARCH).map_err(|_| said("Open VSX search failed."))?;
    url.query_pairs_mut()
        .append_pair("query", query)
        .append_pair("category", "Themes")
        .append_pair("sortBy", sort.value())
        .append_pair("sortOrder", "desc")
        .append_pair("size", "16");
    let bytes = in_time(get(
        web,
        url,
        LARGEST_SEARCH,
        "Open VSX search is unavailable right now.",
        "Open VSX returned an unexpectedly large response.",
    ))
    .await?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| said("Open VSX returned an unreadable response."))?;
    let Some(hits) = value.get("extensions").and_then(Value::as_array) else {
        return Err(said("Open VSX returned an unreadable search response."));
    };
    let named = |hit: &Value| {
        let text = |key: &str| {
            let held = hit.get(key).and_then(Value::as_str);
            held.filter(|one| !one.is_empty()).map(str::to_owned)
        };
        text("namespace").zip(text("name"))
    };
    let identities: Vec<(String, String)> = hits.iter().filter_map(named).collect();
    let asked = identities
        .iter()
        .take(ASKED_FOR)
        .map(|(publisher, name)| in_time(detail(web, publisher, name)));
    let details: Vec<_> = join_all(asked).await;
    if !identities.is_empty() && details.iter().all(Result::is_err) {
        return Err(said("Open VSX theme details are unavailable right now."));
    }
    let found = details.into_iter().filter_map(Result::ok).flatten();
    Ok(found.take(SHOWN).collect())
}

/// Held by whoever waits for an import. Dropping it ends the download.
#[derive(Debug)]
pub struct Waits {
    _held: oneshot::Sender<()>,
}

/// What the import hears of its [`Waits`].
#[derive(Debug)]
pub struct Left(oneshot::Receiver<()>);

#[must_use]
pub fn waiting() -> (Waits, Left) {
    let (held, left) = oneshot::channel();
    (Waits { _held: held }, Left(left))
}

/// [`import`], ended when nobody waits for it any more.
async fn wanted(web: &impl Web, extension: &Extension, left: Left) -> Result<Vec<Theme>, Failure> {
    tokio::select! {
        _ = left.0 => Err(said("The download was stopped.")),
        done = import(web, extension) => done,
    }
}

/// `importOpenVsxThemeExtension`: the themes of an extension, as one collection.
///
/// # Errors
/// In the web app's words, and after two minutes, where the web app waits on.
pub async fn import(web: &impl Web, extension: &Extension) -> Result<Vec<Theme>, Failure> {
    let done = tokio::time::timeout(LONGEST_IMPORT, downloaded(web, extension)).await;
    let bytes = done.unwrap_or_else(|_| {
        Err(said(
            "Open VSX took too long to send this theme. Try again.",
        ))
    })?;
    Ok(package::themes(&bytes, extension)?)
}

/// The package of an extension, checked against its checksum.
async fn downloaded(web: &impl Web, extension: &Extension) -> Result<Vec<u8>, Failure> {
    let manifest = get(
        web,
        extension.manifest.clone(),
        LARGEST_MANIFEST,
        "That Open VSX extension has no readable manifest.",
        "That Open VSX extension manifest is too large.",
    )
    .await?;
    let manifest = package::object(&String::from_utf8_lossy(&manifest), "Extension manifest")?;
    package::counted(&manifest)?;
    let bytes = get(
        web,
        extension.package.clone(),
        LARGEST_PACKAGE,
        "That Open VSX theme could not be downloaded.",
        "That theme extension is too large to import safely.",
    )
    .await?;
    let checksum = get(
        web,
        extension.checksum.clone(),
        256,
        "That Open VSX theme has no readable checksum.",
        "That Open VSX checksum response is invalid.",
    )
    .await?;
    package::checked(&bytes, &String::from_utf8_lossy(&checksum))?;
    Ok(bytes)
}

/// How often something was downloaded, short: `950`, `1.2K`, `3M`, and no higher than `999B`.
#[must_use]
pub fn downloads_words(count: f64) -> String {
    let count = count.clamp(0.0, 999e9);
    for (unit, word) in [(1e9, "B"), (1e6, "M"), (1e3, "K")] {
        if count >= unit * 0.999_95 {
            let tenths = (count / unit * 10.0).round() / 10.0;
            return format!("{tenths}{word}");
        }
    }
    format!("{}", count.round())
}

/// The themes of `collection` that are installed, to see that they stayed as they were while the
/// package came.
#[must_use]
pub fn collection(themes: &[Theme], collection: &str) -> Vec<Theme> {
    let of = |theme: &&Theme| {
        theme
            .collection
            .as_ref()
            .is_some_and(|(id, _)| id == collection)
    };
    themes.iter().filter(of).cloned().collect()
}

/// `replaceCustomThemeCollection`: the library with `themes` in place of the collection's.
///
/// # Errors
/// Where an id is another theme's, or the device keeps no more.
pub fn replaced(
    library: &[Value],
    collection: &str,
    themes: &[Theme],
) -> Result<Vec<Value>, Refused> {
    if themes.is_empty() {
        return super::refused("A theme collection cannot be empty.");
    }
    let of = |held: &Value| held["collection"]["id"].as_str() == Some(collection);
    for (at, theme) in themes.iter().enumerate() {
        let others = library.iter().filter(|held| !of(held));
        let taken = super::is_reserved(&theme.id)
            || super::built_in().iter().any(|one| one.id == theme.id)
            || others
                .into_iter()
                .any(|held| held["id"].as_str() == Some(theme.id.as_str()))
            || themes[..at].iter().any(|one| one.id == theme.id);
        if taken {
            return super::refused(format!(
                "A theme named \"{}\" is already installed.",
                theme.label
            ));
        }
    }
    let at = library.iter().position(of);
    let mut next: Vec<Value> = library.iter().filter(|held| !of(held)).cloned().collect();
    let at = at.unwrap_or(next.len()).min(next.len());
    next.splice(at..at, themes.iter().map(Theme::value));
    if next.len() > super::MOST_THEMES {
        return super::refused(format!(
            "{} themes are installed. Remove one first.",
            super::MOST_THEMES
        ));
    }
    Ok(next)
}

fn run<T>(work: impl Future<Output = Result<T, Failure>>) -> Result<T, Failure> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| said(error.to_string()))?;
    runtime.block_on(work)
}

/// [`search`] of the registry on the net, on a thread that may wait.
///
/// # Errors
/// As [`search`].
pub fn search_now(query: &str, sort: Sort) -> Result<Vec<Extension>, Failure> {
    run(search(&Net::default(), query, sort))
}

/// [`import`] from the registry on the net, on a thread that may wait, until the [`Waits`] of
/// `left` is dropped.
///
/// # Errors
/// As [`import`].
pub fn import_now(extension: &Extension, left: Left) -> Result<Vec<Theme>, Failure> {
    run(wanted(&Net::default(), extension, left))
}
