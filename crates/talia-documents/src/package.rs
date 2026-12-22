//! The parts of an archive held as text, under the limits on what an archive
//! may expand to (`readArchiveParts`).

use std::collections::{HashMap, HashSet};

use encoding_rs::{UTF_8, UTF_16BE, UTF_16LE};

use crate::parse::{Context, WordStyles, odf, xml};
use crate::stop::{Cancel, Flow, Stop};
use crate::word::{ComplexScript, Visibility};
use crate::xml::tree::{Held, ROOT, Tree};
use crate::zip::{Archive, Entry};
use crate::{Format, MAX_EXPANDED, MAX_OUTPUT};

const MAX_ENTRIES: u64 = 2048;
const MAX_RATIO: u64 = 200;

fn decode(data: &[u8]) -> String {
    // A BOM, or the zero byte beside the first `<`, tells UTF-16's two orders.
    let encoding = match data {
        [0xff, 0xfe, ..] | [b'<', 0, ..] => UTF_16LE,
        [0xfe, 0xff, ..] | [0, b'<', ..] => UTF_16BE,
        _ => UTF_8,
    };
    encoding.decode_with_bom_removal(data).0.into_owned()
}

fn part_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        ["xml", "rels", "xhtml", "xht", "html", "htm", "opf", "svg"]
            .iter()
            .any(|it| extension.eq_ignore_ascii_case(it))
    })
}

fn fold(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// POSIX paths between parts, as `node:path` computes them.
pub(crate) mod posix {
    pub fn normalize(path: &str) -> String {
        let absolute = path.starts_with('/');
        let mut segments: Vec<&str> = Vec::new();
        for segment in path.split('/') {
            match segment {
                "" | "." => {}
                ".." if segments.last().is_some_and(|last| *last != "..") => {
                    segments.pop();
                }
                ".." if absolute => {}
                _ => segments.push(segment),
            }
        }
        let mut out = segments.join("/");
        if out.is_empty() && !absolute {
            out.push('.');
        }
        if path.ends_with('/') && !segments.is_empty() {
            out.push('/');
        }
        if absolute {
            out.insert(0, '/');
        }
        out
    }

    pub fn dirname(path: &str) -> String {
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() {
            return if path.starts_with('/') { "/" } else { "." }.to_owned();
        }
        match trimmed.rfind('/') {
            None => ".".to_owned(),
            Some(0) => "/".to_owned(),
            Some(at) => trimmed[..at].to_owned(),
        }
    }

    pub fn basename(path: &str) -> &str {
        let trimmed = path.trim_end_matches('/');
        trimmed.rsplit('/').next().unwrap_or(trimmed)
    }

    pub fn join(parts: &[&str]) -> String {
        let joined: Vec<&str> = parts.iter().copied().filter(|it| !it.is_empty()).collect();
        normalize(&joined.join("/"))
    }

    /// `resolve` from an absolute directory, without its leading slash.
    pub fn resolve(directory: &str, target: &str) -> String {
        let full = if target.starts_with('/') {
            normalize(target)
        } else {
            normalize(&format!("{directory}/{target}"))
        };
        full.trim_matches('/').to_owned()
    }
}

/// The attributes of a `Relationship` element.
#[derive(Debug, Clone, Default)]
pub(crate) struct Relationship {
    pub id: Option<String>,
    pub kind: Option<String>,
    pub target: Option<String>,
    pub external: bool,
}

impl Relationship {
    /// The target of the relationship with this id, if it names one.
    pub fn target_of<'r>(relations: &'r [Self], id: Option<&str>) -> Option<&'r str> {
        relations
            .iter()
            .find(|rel| rel.id.as_deref() == id)?
            .target
            .as_deref()
            .filter(|target| !target.is_empty())
    }
}

/// The longest target a relationship may name. A part name of a real document
/// is a few dozen bytes.
const MAX_TARGET: usize = 64 * 1024;

pub(crate) struct Package<'a> {
    pub format: Format,
    pub cancel: &'a Cancel,
    archive: Archive<'a>,
    files: HashMap<String, String>,
    /// Entries of an EPUB that are read only if its package names them.
    others: HashMap<String, Entry>,
    /// Part names compare without ASCII case; exact names win.
    folded: HashMap<String, String>,
    expanded: u64,
    /// Said at the end of the text.
    pub notes: Vec<String>,
    noted: usize,
    pub complex_script: Option<ComplexScript>,
    pub odf: Option<odf::Styles>,
    pub layers: Option<HashSet<String>>,
    /// What the trees of this document that are alive hold together.
    held: Held,
}

impl<'a> Package<'a> {
    pub fn open(data: &'a [u8], format: Format, cancel: &'a Cancel) -> Flow<Self> {
        let archive = Archive::open(data)?;
        if archive.count > MAX_ENTRIES {
            return Err(Stop::Truncated);
        }
        let mut package = Self {
            format,
            cancel,
            archive,
            files: HashMap::new(),
            others: HashMap::new(),
            folded: HashMap::new(),
            expanded: 0,
            notes: Vec::new(),
            noted: 0,
            complex_script: None,
            odf: None,
            layers: None,
            held: Held::default(),
        };
        let mut names = Vec::new();
        while let Some(entry) = package.archive.next_entry()? {
            cancel.check()?;
            if entry.encrypted {
                return Err(Stop::Invalid("Encrypted archive"));
            }
            if part_name(&entry.name) {
                if !package.files.contains_key(&entry.name) {
                    names.push(entry.name.clone());
                }
                package.load(&entry)?;
            } else if format == Format::Epub {
                package.others.insert(entry.name.clone(), entry);
            }
        }
        for name in names {
            package.folded.entry(fold(&name)).or_insert(name);
        }
        Ok(package)
    }

    fn load(&mut self, entry: &Entry) -> Flow {
        if entry.uncompressed > 1024.max(entry.compressed.saturating_mul(MAX_RATIO)) {
            return Err(Stop::Truncated);
        }
        self.expanded = self.expanded.saturating_add(entry.uncompressed);
        if self.expanded > MAX_EXPANDED {
            return Err(Stop::Truncated);
        }
        let data = self.archive.content(entry, self.cancel)?;
        self.files.insert(entry.name.clone(), decode(&data));
        Ok(())
    }

    pub fn part<'n>(&'n self, name: &'n str) -> &'n str {
        if self.files.contains_key(name) {
            return name;
        }
        self.folded.get(&fold(name)).map_or(name, String::as_str)
    }

    pub fn has(&self, name: &str) -> bool {
        self.files.contains_key(self.part(name))
    }

    /// Whether a part of exactly this name is held.
    pub fn holds(&self, name: &str) -> bool {
        self.files.contains_key(name)
    }

    /// Whether an EPUB's entry of this name is still to be read.
    pub fn has_unread(&self, name: &str) -> bool {
        self.others.contains_key(name)
    }

    /// Reads such an entry, if there is one.
    pub fn load_unread(&mut self, name: &str) -> Flow {
        if let Some(entry) = self.others.remove(name) {
            self.load(&entry)?;
        }
        Ok(())
    }

    pub fn source(&self, name: &str) -> Option<&str> {
        self.files.get(self.part(name)).map(String::as_str)
    }

    /// Takes the `…/content.xml` parts, which are embedded objects: their
    /// sources, and the names they answer to without ASCII case.
    pub fn take_objects(&mut self) -> (HashMap<String, String>, HashMap<String, String>) {
        let object = |name: &str| fold(name).ends_with("/content.xml");
        let sources = self.files.extract_if(|name, _| object(name)).collect();
        let folded = self
            .folded
            .iter()
            .filter(|(folded, _)| object(folded))
            .map(|(folded, name)| (folded.clone(), name.clone()))
            .collect();
        (sources, folded)
    }

    /// A part can be named again and again by one long name, so notes stop
    /// once they alone pass what the text can hold.
    pub fn skip(&mut self, what: &str) {
        if self.noted > 4 * MAX_OUTPUT {
            return;
        }
        let note = format!("\n[Skipped document part: {what} (missing or invalid XML).]\n");
        self.noted += note.len();
        self.notes.push(note);
    }

    /// A part as a tree. One that is missing or broken is noted and read as
    /// empty.
    pub fn read_with(
        &mut self,
        name: &str,
        word_styles: WordStyles<'_>,
        partial: bool,
    ) -> Flow<Tree> {
        self.cancel.check()?;
        let mut complex_script = self.complex_script.take();
        if let Some(complex) = &mut complex_script {
            complex.next_part();
        }
        let mut odf = self.odf.take();
        let mut layers = self.layers.take();
        let result = match self.source(name).filter(|data| !data.is_empty()) {
            None => Err(Stop::Invalid("Missing document part")),
            Some(data) => xml(
                data,
                &mut Context {
                    word_styles,
                    complex_script: complex_script.as_mut(),
                    odf: odf.as_mut(),
                    layers: layers.as_mut(),
                    held: self.held.clone(),
                    partial,
                    ..Context::new(self.format, self.cancel)
                },
            ),
        };
        self.complex_script = complex_script;
        self.odf = odf;
        self.layers = layers;
        match result {
            Ok(tree) => Ok(tree),
            Err(Stop::Truncated | Stop::NodeLimit) => Err(Stop::Truncated),
            Err(Stop::Cancelled) => Err(Stop::Cancelled),
            Err(_) => {
                self.skip(name);
                Ok(Tree::new(self.cancel.clone()))
            }
        }
    }

    /// A part that decides structure or visibility, which fails whole.
    pub fn read(&mut self, name: &str) -> Flow<Tree> {
        self.read_with(name, WordStyles::None, false)
    }

    /// A part of text: past the node limit, what was read stays.
    pub fn read_text(&mut self, name: &str, visibility: Option<&mut Visibility>) -> Flow<Tree> {
        let styles = match visibility {
            Some(visibility) => {
                visibility.next_part();
                WordStyles::Visibility(visibility)
            }
            None => WordStyles::None,
        };
        self.read_with(name, styles, true)
    }

    pub fn relationships(&mut self, name: &str) -> Flow<Vec<Relationship>> {
        let tree = self.read(name)?;
        let found = tree.all(ROOT, &["Relationship"], &[])?;
        // A target is normalized each time it is followed.
        if found
            .iter()
            .any(|&it| tree.attr(it, "Target").map_or(0, str::len) > MAX_TARGET)
        {
            return Err(Stop::Invalid("A relationship target is too long"));
        }
        Ok(found
            .into_iter()
            .map(|it| {
                let attr = |key| tree.attr(it, key).map(str::to_owned);
                Relationship {
                    id: attr("Id"),
                    kind: attr("Type"),
                    target: attr("Target"),
                    external: tree.attr(it, "TargetMode") == Some("External"),
                }
            })
            .collect())
    }

    /// The internal relationships of a part by their id, the last of an id
    /// winning, as a `Map` of them holds them.
    pub fn relations(&mut self, name: &str) -> Flow<Vec<Relationship>> {
        let mut found: Vec<Relationship> = Vec::new();
        let mut places: HashMap<Option<String>, usize> = HashMap::new();
        for rel in self.relationships(name)? {
            if rel.external {
                continue;
            }
            match places.get(&rel.id) {
                Some(&at) => found[at] = rel,
                None => {
                    places.insert(rel.id.clone(), found.len());
                    found.push(rel);
                }
            }
        }
        Ok(found)
    }

    /// The part the package relationship names as main.
    pub fn main_part(&mut self, fallback: &str) -> Flow<String> {
        let target = if self.has("_rels/.rels") {
            self.relationships("_rels/.rels")?
                .into_iter()
                .find(|rel| {
                    rel.kind
                        .as_deref()
                        .is_some_and(|kind| kind.ends_with("/officeDocument"))
                        && !rel.external
                })
                .and_then(|rel| rel.target)
        } else {
            None
        };
        let main = target
            .filter(|target| !target.is_empty())
            .map(|target| posix::normalize(&target))
            .map(|target| target.strip_prefix('/').unwrap_or(&target).to_owned());
        Ok(match main {
            Some(main) if !main.is_empty() && self.has(&main) => main,
            _ => fallback.to_owned(),
        })
    }

    /// The relationships part of a part.
    pub fn relationships_of(name: &str) -> String {
        posix::join(&[
            &posix::dirname(name),
            "_rels",
            &format!("{}.rels", posix::basename(name)),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::posix;

    #[test]
    fn paths_between_parts() {
        assert_eq!(posix::resolve("/word", "../styles.xml"), "styles.xml");
        assert_eq!(posix::resolve("/.", "slides/a.xml"), "slides/a.xml");
        assert_eq!(
            posix::normalize("/word/./document.xml"),
            "/word/document.xml"
        );
        assert_eq!(posix::join(&[".", "_rels", "a.rels"]), "_rels/a.rels");
    }
}
