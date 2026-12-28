//! An EPUB book (`epubPreview.ts`): its chapters in their order, its table of contents, and the
//! files a chapter is drawn with. A book is a zip of web pages that nobody vouches for: nothing of
//! it is written to disk, no address leads out of it, and every list and file has a limit.

use std::collections::{BTreeSet, HashMap};

use roxmltree::{Document, Node, NodeId, ParsingOptions};
use sha1::{Digest as _, Sha1};
use thiserror::Error;
use url::Url;

use super::archive::{Archive, Refused as Zip};
use crate::outside::percent_decoded;

/// The largest book that is opened unasked (`BINARY_PREVIEW_MAX_BYTES`), and the largest at all.
pub const MAX_BYTES: usize = 50 * 1024 * 1024;
pub const LARGE_BYTES: usize = 256 * 1024 * 1024;
/// The largest chapter or list of a book, and the largest picture or font.
const TEXT_MAX: usize = 8 * 1024 * 1024;
const FILE_MAX: usize = 24 * 1024 * 1024;
/// The most chapters of a book, and lines of its table of contents.
const MOST: usize = 4096;
/// The most elements and attributes one list may have.
const NODES: u32 = 400_000;
/// How far elements stand within each other in a list: what is said of one is looked for in all of it.
const DEEPEST: usize = 128;
/// The most letters of a file's path. A longer one is no file of the book.
const PATH: usize = 1024;
/// The letters of a line of the table of contents.
const NAME: usize = 200;
/// Stands for the top of the book, where paths are put together as a browser does it.
const ROOT: &str = "http://page.invalid/";
/// So much at the start of a font may be scrambled, by the two ways there are.
const IDPF: (&str, usize) = ("http://www.idpf.org/2008/embedding", 1040);
const ADOBE: (&str, usize) = ("http://ns.adobe.com/pdf/enc#RC", 1024);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Refused {
    #[error("This book is too large to preview.")]
    TooLarge,
    #[error("This book has too many files to preview.")]
    TooMany,
    #[error("This EPUB has no readable package.")]
    NoPackage,
    #[error("This EPUB has no chapters or too many chapters to preview.")]
    ChapterCount,
    #[error("This EPUB has no readable chapters or image pages.")]
    NoChapters,
    #[error("This ebook requires a reader that supports its DRM.")]
    Locked,
    #[error("This book is damaged.")]
    Damaged,
}

/// Whether a file of this name is shown as a book.
#[must_use]
pub fn is_book(name: &str) -> bool {
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    ending.is_some_and(|ending| ending.eq_ignore_ascii_case("epub"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    path: String,
    kind: Kind,
    /// Its pages have a size of their own, as those of a picture book.
    fixed: bool,
    /// It is read in its turn, and not only when something leads to it.
    pub linear: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Xhtml,
    Html,
    Picture,
}

/// A line of the table of contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub name: String,
    pub chapter: usize,
    pub anchor: Option<String>,
    /// How many lines it stands under.
    pub depth: usize,
}

/// A chapter, to be drawn as the web page it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub html: String,
    /// Its address in the book: what it names is found from there.
    pub address: String,
    pub is_xml: bool,
    /// The book chooses no colours: the reader may.
    pub is_plain: bool,
    /// How wide a page is that has a size of its own.
    pub width: Option<u32>,
}

#[derive(Debug)]
pub struct Book {
    archive: Archive,
    /// The place of each file in the archive.
    places: HashMap<String, usize>,
    /// The fonts that are scrambled, each with the key and how much of it is.
    scrambled: HashMap<String, (Vec<u8>, usize)>,
    is_plain: bool,
    pub chapters: Vec<Chapter>,
    /// The table of contents, and a line for each chapter that is not in it.
    pub contents: Vec<Line>,
}

/// An entry of the list of the book's files.
struct Item {
    path: Option<String>,
    mime: String,
    properties: String,
    fallback: Option<String>,
}

impl Book {
    /// Reads a book that is no longer than `largest`.
    ///
    /// # Errors
    ///
    /// When it is none, is protected, or is over a limit.
    pub fn read(bytes: Vec<u8>, largest: usize) -> Result<Self, Refused> {
        if bytes.len() > largest {
            return Err(Refused::TooLarge);
        }
        let archive = Archive::zip(bytes).map_err(|refused| match refused {
            Zip::TooMany => Refused::TooMany,
            Zip::Locked => Refused::Locked,
            _ => Refused::Damaged,
        })?;
        let mut places = HashMap::new();
        for (index, entry) in archive.entries.iter().enumerate() {
            if !entry.directory && entry.path.len() <= PATH {
                places.entry(entry.path.clone()).or_insert(index);
            }
        }
        let mut book = Self {
            archive,
            places,
            scrambled: HashMap::new(),
            is_plain: true,
            chapters: Vec::new(),
            contents: Vec::new(),
        };
        if book.places.contains_key("META-INF/license.lcpl") {
            return Err(Refused::Locked);
        }
        let container = book.text("META-INF/container.xml");
        let container = container.ok_or(Refused::NoPackage)?;
        let package = with_xml(&container, |container| {
            let full = named(container, "rootfile")
                .next()?
                .attribute("full-path")?;
            book.resolve("", full).map(|(path, _)| path)
        });
        let package = package.flatten().ok_or(Refused::NoPackage)?;
        let text = book.text(&package).ok_or(Refused::NoPackage)?;
        with_xml(&text, |root| book.open(&package, root)).ok_or(Refused::NoPackage)??;
        Ok(book)
    }

    fn open(&mut self, package: &str, root: Node<'_, '_>) -> Result<(), Refused> {
        self.find_scrambled(root)?;
        let spine = named(root, "spine").next();
        let spine = spine.ok_or(Refused::ChapterCount)?;
        let turns: Vec<_> = named(spine, "itemref").take(MOST + 1).collect();
        if turns.is_empty() || turns.len() > MOST {
            return Err(Refused::ChapterCount);
        }
        let mut items = HashMap::new();
        for item in named(root, "item") {
            let said = |name: &str| item.attribute(name).unwrap_or_default().to_owned();
            let path = self.resolve(package, &said("href")).map(|(path, _)| path);
            let one = Item {
                path,
                mime: said("media-type").to_ascii_lowercase(),
                properties: said("properties"),
                fallback: item.attribute("fallback").map(str::to_owned),
            };
            items.insert(said("id"), one);
        }
        let layout = named(root, "meta")
            .find(|meta| meta.attribute("property") == Some("rendition:layout"))
            .is_some_and(|meta| words(meta) == "pre-paginated");
        // What leads to a file that stands for another one leads to that one's chapter.
        let mut at: HashMap<String, usize> = HashMap::new();
        for turn in turns {
            let id = turn.attribute("idref").unwrap_or_default();
            let Some((path, kind)) = shown(&items, id) else {
                continue;
            };
            let properties = turn.attribute("properties").unwrap_or_default();
            let has = |name: &str| properties.split_whitespace().any(|one| one == name);
            let index = self.chapters.len();
            let own = items.get(id).and_then(|item| item.path.clone());
            for path in own.into_iter().chain([path.clone()]) {
                at.entry(path).or_insert(index);
            }
            self.chapters.push(Chapter {
                path,
                kind,
                fixed: !has("rendition:layout-reflowable")
                    && (layout || has("rendition:layout-pre-paginated")),
                linear: turn.attribute("linear") != Some("no"),
            });
        }
        if self.chapters.is_empty() {
            return Err(Refused::NoChapters);
        }
        let nav = items
            .values()
            .find(|item| has_word(&item.properties, "nav"));
        let ncx = spine.attribute("toc").and_then(|id| items.get(id));
        let mut contents = Vec::new();
        for (item, is_nav) in [(nav, true), (ncx, false)] {
            let path = item.and_then(|item| item.path.clone());
            let Some((path, text)) = path.and_then(|path| Some((path.clone(), self.text(&path)?)))
            else {
                continue;
            };
            let to = |href: &str| {
                let (path, anchor) = self.resolve(&path, href)?;
                Some((*at.get(&path)?, anchor))
            };
            contents = with_xml(&text, |root| {
                if is_nav {
                    lines_of_nav(root, &to)
                } else {
                    lines_of_ncx(root, &to)
                }
            })
            .unwrap_or_default();
            if !contents.is_empty() {
                break;
            }
        }
        self.contents = with_unnamed(contents, self.chapters.len());
        let sheets = items.values().filter(|item| item.mime == "text/css");
        let sheets: BTreeSet<&str> = sheets.filter_map(|item| item.path.as_deref()).collect();
        self.is_plain = !self.chooses_colours(&sheets);
        Ok(())
    }

    /// Whether one of these style sheets does. Those of more than [`TEXT_MAX`] together may.
    fn chooses_colours(&self, sheets: &BTreeSet<&str>) -> bool {
        let sizes = sheets.iter().map(|path| self.listed(path));
        sizes.sum::<u64>() > TEXT_MAX as u64 || { sheets.iter() }
            .filter_map(|path| self.text(path))
            .any(|sheet| has_colours(&sheet))
    }

    /// Which fonts are scrambled. Anything else that is protected cannot be read.
    fn find_scrambled(&mut self, package: Node<'_, '_>) -> Result<(), Refused> {
        let Some(text) = self.text("META-INF/encryption.xml") else {
            return Ok(());
        };
        let unique = package
            .document()
            .root_element()
            .attribute("unique-identifier");
        let id = named(package, "identifier").find(|one| one.attribute("id") == unique);
        let id: String = id.map(all_words).unwrap_or_default();
        let id: String = id.split_ascii_whitespace().collect();
        let found = with_xml(&text, |root| {
            let mut found = Vec::new();
            for one in named(root, "EncryptedData") {
                let way = named(one, "EncryptionMethod").next();
                let Some(way) = way.and_then(|way| way.attribute("Algorithm")) else {
                    continue;
                };
                let (key, most) = if way == IDPF.0 {
                    (Some(Sha1::digest(id.as_bytes()).to_vec()), IDPF.1)
                } else if way == ADOBE.0 {
                    (uuid(&id), ADOBE.1)
                } else {
                    return Err(Refused::Locked);
                };
                let file = named(one, "CipherReference").next();
                let file = file.and_then(|file| self.resolve("", file.attribute("URI")?));
                if let (Some((path, _)), Some(key)) = (file, key) {
                    found.push((path, (key, most)));
                }
            }
            Ok(found)
        });
        self.scrambled = found.unwrap_or(Err(Refused::Locked))?.into_iter().collect();
        Ok(())
    }

    /// Where a book begins.
    #[must_use]
    pub fn first(&self) -> usize {
        let first = self.chapters.iter().position(|chapter| chapter.linear);
        first.unwrap_or_default()
    }

    /// A chapter as a web page.
    ///
    /// # Errors
    ///
    /// When it is damaged or too long.
    pub fn page(&self, index: usize) -> Result<Page, Refused> {
        let chapter = self.chapters.get(index).ok_or(Refused::Damaged)?;
        let address = address(&chapter.path).ok_or(Refused::Damaged)?;
        if chapter.kind == Kind::Picture {
            let name = address.rsplit('/').next().unwrap_or(&address);
            let name = name.replace('&', "&amp;");
            return Ok(Page {
                html: format!("<body style=\"text-align:center\"><img src=\"{name}\" alt=\"\">"),
                address,
                is_xml: false,
                is_plain: false,
                width: None,
            });
        }
        let html = self.text(&chapter.path).ok_or(Refused::Damaged)?;
        Ok(Page {
            address,
            is_xml: chapter.kind == Kind::Xhtml,
            is_plain: self.is_plain && !chapter.fixed && !chooses_colours(&html),
            width: chapter.fixed.then(|| width_of(&html)).flatten(),
            html,
        })
    }

    /// The file a chapter names by this address, which goes from the top of the book.
    #[must_use]
    pub fn file(&self, address: &str) -> Option<Vec<u8>> {
        let (path, _) = self.resolve("", address)?;
        let mut bytes = self.bytes(&path, FILE_MAX)?;
        if let Some((key, most)) = self.scrambled.get(&path) {
            let key = key.iter().cycle();
            for (byte, key) in bytes.iter_mut().take(*most).zip(key) {
                *byte ^= key;
            }
        }
        Some(bytes)
    }

    /// The chapter an address leads to, and the place in it.
    #[must_use]
    pub fn leads_to(&self, address: &str) -> Option<(usize, Option<String>)> {
        let (path, anchor) = self.resolve("", address)?;
        let mut chapters = self.chapters.iter();
        let index = chapters.position(|chapter| chapter.path == path)?;
        Some((index, anchor))
    }

    /// How much is unpacked to get the file of this address, also when nothing comes of it.
    #[must_use]
    pub fn cost(&self, address: &str) -> usize {
        let path = self.resolve("", address).map(|(path, _)| path);
        let size = path.map_or(0, |path| self.listed(&path));
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        // A larger one is not unpacked at all.
        if size > FILE_MAX { 0 } else { size }
    }

    /// The size of a file as the archive lists it: no more of it is unpacked.
    fn listed(&self, path: &str) -> u64 {
        let index = self.places.get(path);
        let entry = index.and_then(|index| self.archive.entries.get(*index));
        entry.map_or(0, |entry| entry.size)
    }

    fn bytes(&self, path: &str, limit: usize) -> Option<Vec<u8>> {
        let index = *self.places.get(path)?;
        self.archive.member_within(index, limit).ok()
    }

    fn text(&self, path: &str) -> Option<String> {
        self.bytes(path, TEXT_MAX).map(|bytes| text_of(&bytes))
    }

    /// The file `href` names in the file `base`, and the place in it. None when the book has no
    /// such file: an address of another machine is none of its.
    fn resolve(&self, base: &str, href: &str) -> Option<(String, Option<String>)> {
        let base = Url::parse(ROOT).ok()?.join(&address(base)?).ok()?;
        let to = base.join(href.trim()).ok()?;
        let anchor = to.fragment().filter(|anchor| !anchor.is_empty());
        let anchor = anchor.map(|one| percent_decoded(one).unwrap_or_else(|| one.to_owned()));
        let raw = to.as_str().strip_prefix(ROOT)?;
        let raw = raw.split(['?', '#']).next().unwrap_or_default();
        let known = |path: &String| self.places.contains_key(path);
        // Some books have a file whose name is written with the signs of an address.
        let path = percent_decoded(raw).filter(known);
        let path = path.or_else(|| Some(raw.to_owned()).filter(known))?;
        Some((path, anchor))
    }
}

/// A path as an address writes it.
fn address(path: &str) -> Option<String> {
    if path.is_empty() {
        return Some(String::new());
    }
    let mut url = Url::parse(ROOT).ok()?;
    url.path_segments_mut()
        .ok()?
        .clear()
        .extend(path.split('/'));
    url.as_str().strip_prefix(ROOT).map(str::to_owned)
}

/// The file that is shown for an entry of the list: itself, or what it says stands for it.
fn shown(items: &HashMap<String, Item>, id: &str) -> Option<(String, Kind)> {
    let mut item = items.get(id)?;
    // A file may name itself, or go round.
    for _ in 0..16 {
        let kind = match item.mime.as_str() {
            "application/xhtml+xml" => Some(Kind::Xhtml),
            "text/html" | "application/x-dtbook+xml" | "text/x-oeb1-document" => Some(Kind::Html),
            mime if mime.starts_with("image/") => Some(Kind::Picture),
            _ => None,
        };
        if let (Some(kind), Some(path)) = (kind, &item.path) {
            return Some((path.clone(), kind));
        }
        item = items.get(item.fallback.as_ref()?)?;
    }
    None
}

/// Does something with what an XML text says; none when it cannot be read. One that names texts of
/// its own is not read: a short one can repeat a long text until the memory is full.
fn with_xml<T>(text: &str, does: impl FnOnce(Node<'_, '_>) -> T) -> Option<T> {
    if text.contains("<!ENTITY") {
        return None;
    }
    let text = known_signs(text);
    let options = ParsingOptions {
        allow_dtd: true,
        nodes_limit: NODES,
        ..ParsingOptions::default()
    };
    let document = Document::parse_with_options(&text, options).ok()?;
    is_flat(&document).then(|| does(document.root()))
}

/// Whether no element stands deeper than [`DEEPEST`].
fn is_flat(document: &Document<'_>) -> bool {
    // Each comes after the one it stands in.
    let mut depths: HashMap<NodeId, usize> = HashMap::new();
    document.descendants().all(|node| {
        let above = node.parent().and_then(|parent| depths.get(&parent.id()));
        let depth = above.map_or(0, |above| above + 1);
        if node.is_element() {
            depths.insert(node.id(), depth);
        }
        depth <= DEEPEST
    })
}

/// The signs web pages have names for and XML does not know.
fn known_signs(text: &str) -> String {
    let mut text = text.to_owned();
    for (name, sign) in [
        ("&nbsp;", "\u{a0}"),
        ("&ndash;", "\u{2013}"),
        ("&mdash;", "\u{2014}"),
        ("&hellip;", "\u{2026}"),
        ("&lsquo;", "\u{2018}"),
        ("&rsquo;", "\u{2019}"),
        ("&ldquo;", "\u{201c}"),
        ("&rdquo;", "\u{201d}"),
        ("&copy;", "\u{a9}"),
    ] {
        if text.contains(name) {
            text = text.replace(name, sign);
        }
    }
    text
}

/// The elements of this name in it, whatever they are said to belong to.
fn named<'a, 'input: 'a>(
    within: Node<'a, 'input>,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'input>> {
    let all = within.descendants();
    all.filter(move |node| node.is_element() && node.tag_name().name() == name)
}

fn has_word(words: &str, word: &str) -> bool {
    words.split_whitespace().any(|one| one == word)
}

/// All it says.
fn all_words(node: Node<'_, '_>) -> String {
    // The text of an element is that of its first child too, so only the texts themselves count.
    let texts = node.descendants().filter(Node::is_text);
    texts.filter_map(|text| text.text()).collect()
}

/// What it says on one line, or the start of that.
fn words(node: Node<'_, '_>) -> String {
    let texts = node.descendants().filter(Node::is_text);
    let mut line = String::new();
    let (mut letters, mut is_apart) = (0, false);
    for sign in texts.filter_map(|text| text.text()).flat_map(str::chars) {
        if letters >= NAME {
            break;
        }
        if sign.is_whitespace() {
            is_apart = !line.is_empty();
            continue;
        }
        if std::mem::take(&mut is_apart) {
            line.push(' ');
            letters += 1;
        }
        line.push(sign);
        letters += 1;
    }
    line
}

type Leads<'a> = dyn Fn(&str) -> Option<(usize, Option<String>)> + 'a;

fn lines_of_nav(root: Node<'_, '_>, to: &Leads<'_>) -> Vec<Line> {
    let is_contents = |nav: &Node<'_, '_>| {
        let mut said = nav.attributes().filter(|one| one.name() == "type");
        said.any(|one| has_word(one.value(), "toc"))
    };
    let Some(nav) = named(root, "nav").find(is_contents) else {
        return Vec::new();
    };
    let links = named(nav, "a").filter_map(|link| {
        let (chapter, anchor) = to(link.attribute("href")?)?;
        let lists = link.ancestors().take_while(|one| *one != nav);
        let lists = lists.filter(|one| one.tag_name().name() == "ol").count();
        let mut name = words(link);
        if name.is_empty() {
            // A picture may stand there.
            let said = link.attribute("aria-label").or(link.attribute("title"));
            said.unwrap_or_default().trim().clone_into(&mut name);
        }
        Some(Line {
            name,
            chapter,
            anchor,
            depth: lists.saturating_sub(1),
        })
    });
    links
        .filter(|line| !line.name.is_empty())
        .take(MOST)
        .collect()
}

fn lines_of_ncx(root: Node<'_, '_>, to: &Leads<'_>) -> Vec<Line> {
    let points = named(root, "navPoint").filter_map(|point| {
        let child = |name: &str| {
            let mut children = point.children();
            children.find(|one| one.tag_name().name() == name)
        };
        let (chapter, anchor) = to(child("content")?.attribute("src")?)?;
        let above = point.ancestors().skip(1);
        let above = above.filter(|one| one.tag_name().name() == "navPoint");
        Some(Line {
            name: words(child("navLabel")?),
            chapter,
            anchor,
            depth: above.count(),
        })
    });
    points
        .filter(|line| !line.name.is_empty())
        .take(MOST)
        .collect()
}

/// The table of contents with a line for each chapter it does not name, at its place.
fn with_unnamed(mut lines: Vec<Line>, chapters: usize) -> Vec<Line> {
    let mut is_named = vec![false; chapters];
    for line in &lines {
        is_named[line.chapter] = true;
    }
    let mut all = Vec::with_capacity(lines.len() + chapters);
    let mut unnamed = (0..chapters).filter(|chapter| !is_named[*chapter]);
    let mut next = unnamed.next();
    let line_of = |chapter: usize| Line {
        name: format!("Chapter {}", chapter + 1),
        chapter,
        anchor: None,
        depth: 0,
    };
    for line in lines.drain(..) {
        while let Some(chapter) = next.filter(|chapter| *chapter < line.chapter) {
            all.push(line_of(chapter));
            next = unnamed.next();
        }
        all.push(line);
    }
    all.extend(next.into_iter().chain(unnamed).map(line_of));
    all
}

/// The key of a book that is named by a UUID.
fn uuid(id: &str) -> Option<Vec<u8>> {
    let id = id.to_ascii_lowercase();
    let id = id.strip_prefix("urn:uuid:").unwrap_or(&id).replace('-', "");
    let byte = |at: usize| u8::from_str_radix(id.get(at..at + 2)?, 16).ok();
    let is_one = id.len() == 32 && id.is_ascii();
    is_one.then(|| (0..32).step_by(2).map(byte).collect())?
}

/// Its text: what it is written in is said by its first bytes, else it is UTF-8.
fn text_of(bytes: &[u8]) -> String {
    let wide = |bytes: &[u8], from: fn([u8; 2]) -> u16| {
        let pairs = bytes.chunks_exact(2).map(|two| from([two[0], two[1]]));
        String::from_utf16_lossy(&pairs.collect::<Vec<_>>())
    };
    match bytes {
        [0xff, 0xfe, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => wide(rest, u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Whether a style sheet, or styles in an element, say a colour for the text or for what is behind
/// it.
fn has_colours(css: &str) -> bool {
    let belongs = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    ["color", "background", "background-color"]
        .into_iter()
        .any(|name| {
            css.match_indices(name).any(|(at, _)| {
                let after = css[at + name.len()..].trim_start();
                let Some(value) = after.strip_prefix(':') else {
                    return false;
                };
                let value = value.trim_start();
                let is_none = ["inherit", "transparent", "currentcolor", "initial", "none"]
                    .into_iter()
                    .any(|none| {
                        let start = value.get(..none.len());
                        start.is_some_and(|start| start.eq_ignore_ascii_case(none))
                    });
                !css[..at].ends_with(belongs) && !is_none
            })
        })
}

/// Whether a chapter does so by itself.
fn chooses_colours(html: &str) -> bool {
    let mut sheets = html.split("<style").skip(1);
    let mut inline = html.split("style=").skip(1);
    sheets.any(|rest| has_colours(rest.split("</style").next().unwrap_or(rest)))
        || inline.any(|rest| {
            let Some(quote) = rest.chars().next().filter(|one| matches!(one, '"' | '\'')) else {
                return false;
            };
            has_colours(rest[1..].split(quote).next().unwrap_or_default())
        })
        || html.contains("bgcolor=")
        || html.contains("<font ")
}

/// How wide the page says that it is (`<meta name="viewport" content="width=…">`).
fn width_of(html: &str) -> Option<u32> {
    let meta = html.split("<meta").skip(1);
    let mut meta = meta.map(|rest| rest.split('>').next().unwrap_or(rest));
    let meta = meta.find(|meta| meta.contains("viewport"))?;
    let (_, value) = meta.split_once("width")?;
    let value = value.trim_start().strip_prefix('=')?.trim_start();
    let end = value.find(|c: char| !c.is_ascii_digit());
    let width = value[..end.unwrap_or(value.len())].parse().ok()?;
    (100..=4096).contains(&width).then_some(width)
}
