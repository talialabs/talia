//! The chapters of a book in the order its package lists them.

use std::collections::{HashMap, HashSet};

use crate::output::Writer;
use crate::package::{Package, posix};
use crate::stop::{Flow, Stop};
use crate::walk::{self, Part};
use crate::xml::tree::ROOT;
use crate::{js, paths};

/// What a chapter can be fetched as.
#[derive(Default)]
struct Item {
    media_type: Option<String>,
    fallback: Option<String>,
    href: Option<String>,
}

impl Item {
    fn is_text_document(&self) -> bool {
        matches!(
            self.media_type.as_deref(),
            Some("application/xhtml+xml" | "image/svg+xml")
        )
    }
}

/// Where the package is: the name the container gives, decoded or not.
struct Rootfile<'p, 'a> {
    package: &'p Package<'a>,
    /// Whether a part without an XML name may be read as the package.
    lazy: bool,
}

impl Rootfile<'_, '_> {
    fn lazy(&self, name: &str) -> bool {
        self.lazy && self.package.has_unread(name)
    }

    fn found(&self, name: &str) -> bool {
        self.package.has(name) || self.lazy(name)
    }

    fn resolve(&self, name: &str) -> String {
        if let Some(decoded) = paths::decode_component(name) {
            if self.package.holds(&decoded) || self.lazy(&decoded) {
                return decoded;
            }
            if !self.found(name) {
                let normalized = posix::normalize(&decoded);
                if self.package.holds(&normalized) || self.lazy(&normalized) {
                    return normalized;
                }
            }
        }
        name.to_owned()
    }
}

/// The part an item's link names, preferring the decoded path but allowing a
/// literal `%` in the name of an entry.
fn chapter_path(
    package: &Package<'_>,
    directory: &str,
    href: &str,
    text_document: bool,
    required: bool,
) -> Option<String> {
    let raw = href.split(['?', '#']).next().unwrap_or_default();
    let literal = posix::join(&[directory, raw]);
    let available = |name: &str| package.has(name) || (text_document && package.has_unread(name));
    let Some(decoded) = paths::decode_component(raw) else {
        return available(&literal).then_some(literal);
    };
    let decoded = posix::join(&[directory, &decoded]);
    if available(&decoded) {
        Some(decoded)
    } else if decoded != literal && available(&literal) {
        Some(literal)
    } else {
        (!required).then_some(decoded)
    }
}

fn package_path(package: &mut Package<'_>) -> Flow<Option<String>> {
    let (full_path, media_type) = {
        let container = package.read("META-INF/container.xml")?;
        let found = container.all(ROOT, &["rootfile"], &[])?;
        let attr = |key| {
            found
                .first()
                .and_then(|&it| container.attr(it, key))
                .map(str::to_owned)
        };
        (attr("full-path").unwrap_or_default(), attr("media-type"))
    };
    let rootfile = js::trim(&full_path);
    if rootfile.is_empty() {
        return Ok(None);
    }
    let media_type = media_type.map(|it| js::trim(&it).to_lowercase());
    let search = Rootfile {
        package,
        lazy: media_type.is_none_or(|it| it.is_empty() || it == "application/oebps-package+xml"),
    };
    let mut found = search.resolve(rootfile);
    // The padding can belong to the name of the entry itself.
    if full_path != found && !search.found(&found) {
        let literal = search.resolve(&full_path);
        if search.found(&literal) {
            found = literal;
        }
    }
    if search.lazy(&found) {
        package.load_unread(&found)?;
    }
    Ok(Some(found))
}

pub(crate) fn read(package: &mut Package<'_>, out: &mut Writer) -> Flow {
    let Some(rootfile) = package_path(package)? else {
        if package.notes.is_empty() {
            package.skip("EPUB package");
        }
        return Ok(());
    };
    let directory = posix::dirname(&rootfile);
    let mut items: HashMap<String, Item> = HashMap::new();
    let mut spine = Vec::new();
    {
        let tree = package.read(&rootfile)?;
        for element in tree.all(ROOT, &["item"], &[])? {
            let trimmed = |key| tree.attr(element, key).map(|it| js::trim(it).to_owned());
            let given = |key| trimmed(key).filter(|it| !it.is_empty());
            if let Some(id) = given("id") {
                let item = Item {
                    media_type: given("media-type").map(|it| it.to_lowercase()),
                    fallback: given("fallback"),
                    href: given("href"),
                };
                items.insert(id, item);
            }
        }
        for element in tree.all(ROOT, &["itemref"], &[])? {
            let idref = tree.attr(element, "idref").map_or("", js::trim);
            spine.push(idref.to_owned());
        }
    }
    for (index, idref) in spine.iter().enumerate() {
        let index = index + 1;
        package.cancel.check()?;
        out.push(Part::Text(format!("\n\n## Chapter {index}\n").into()))?;
        let mut source = items.get(idref);
        let mut seen = HashSet::new();
        let mut text_document = false;
        let mut name = None;
        while let Some(item) = source {
            package.cancel.check()?;
            text_document = item.is_text_document();
            let readable = item.fallback.is_none() || item.media_type.is_none() || text_document;
            if let Some(href) = item.href.as_deref().filter(|_| readable) {
                let required = item.fallback.is_some();
                name = chapter_path(package, &directory, href, text_document, required);
                if name.is_some() {
                    break;
                }
            }
            source = item
                .fallback
                .as_deref()
                .filter(|&it| seen.insert(it))
                .and_then(|it| items.get(it));
        }
        let Some(name) = name else {
            package.skip(&format!("chapter {index}"));
            continue;
        };
        if text_document {
            package.load_unread(&name)?;
        }
        let chapter = package.read_text(&name, None)?;
        walk::separated(&chapter, ROOT, &mut |part| out.push(part))?;
        if chapter.node(ROOT).truncated {
            return Err(Stop::Truncated);
        }
    }
    Ok(())
}
