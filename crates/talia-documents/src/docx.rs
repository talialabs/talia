//! A Word document: its main part with notes put where they are referenced,
//! styles deciding what is hidden and what is a heading.

use std::collections::HashMap;

use crate::js::re;
use crate::output::Writer;
use crate::package::{Package, posix};
use crate::parse::{Context, WordStyles, xml};
use crate::stop::{Flow, Stop};
use crate::walk;
use crate::word::{self, ComplexScript, NotePart, Tasks, Visibility};
use crate::xml::tree::{Child, Id, Node, ROOT, Tree};

/// `numbering.xml` is optional: a damaged one does not hide the document.
fn tasks(package: &Package<'_>, path: &str) -> Flow<Tasks> {
    let Some(source) = package
        .source(path)
        .filter(|source| re!(r"[☐☑☒]|&#").is_match(source))
    else {
        return Ok(Tasks::default());
    };
    let mut context = Context::new(package.format, package.cancel);
    match xml(source, &mut context) {
        Ok(tree) => Ok(Tasks::new(&tree)),
        Err(Stop::Cancelled) => Err(Stop::Cancelled),
        Err(_) => Ok(Tasks::default()),
    }
}

#[derive(Clone)]
enum Outline {
    Level(u8),
    BasedOn(String),
}

/// The level a style takes along its `basedOn` chain.
fn outline_level(outlines: &mut HashMap<String, Option<Outline>>, id: &str) -> Option<u8> {
    let mut id = id.to_owned();
    let mut outline = match outlines.get(&id) {
        Some(Some(Outline::BasedOn(base))) => Some(Outline::BasedOn(base.clone())),
        Some(Some(Outline::Level(level))) => return Some(*level),
        _ => return None,
    };
    let mut visited = std::collections::HashSet::new();
    while let Some(Outline::BasedOn(base)) = outline.clone() {
        if !visited.insert(id.clone()) {
            break;
        }
        id = base;
        outline = outlines.get(&id).cloned().flatten();
    }
    let level = match outline {
        Some(Outline::Level(level)) => Some(level),
        _ => None,
    };
    for style in visited {
        outlines.insert(style, level.map(Outline::Level));
    }
    level
}

/// Heading styles, by outline level and by Word's English names.
fn apply_headings(doc: &mut Tree, styles: &Tree) -> Flow {
    let mut outlines = HashMap::new();
    let mut headings = HashMap::new();
    for style in styles.all(ROOT, &["style"], &[])? {
        let kind = styles.attr(style, "type").unwrap_or("paragraph");
        let id = styles.attr(style, "styleId").filter(|id| !id.is_empty());
        let (Some(id), "paragraph") = (id, kind) else {
            continue;
        };
        let value = |name| {
            styles
                .named(style, name)
                .and_then(|it| styles.attr(it, "val"))
        };
        let outline = styles
            .node(style)
            .word_outline_heading_level
            .map(Outline::Level)
            .or_else(|| value("basedOn").map(|base| Outline::BasedOn(base.to_owned())));
        if outline.is_some() {
            outlines.insert(id.to_owned(), outline);
        }
        // Word localizes style ids while keeping built-in English names.
        let level = value("name").and_then(|name| {
            re!(r"^(?i-u:heading) ([1-6])$")
                .captures(name)
                .and_then(|found| found.get(1))
        });
        if let Some(level) = level {
            let heading = format!("Heading{}", level.as_str());
            if id != heading {
                headings.insert(id.to_owned(), heading);
            }
        }
    }
    if outlines.is_empty() && headings.is_empty() {
        return Ok(());
    }
    for style in doc.all(ROOT, &["pStyle"], &["pPrChange"])? {
        let id = doc.attr(style, "val").unwrap_or_default().to_owned();
        if let Some(level) = outline_level(&mut outlines, &id) {
            doc.node_mut(style).word_outline_heading_level = Some(level);
        } else if let Some(heading) = headings.get(&id) {
            doc.node_mut(style)
                .attrs
                .insert("val".to_owned(), heading.clone());
        }
    }
    Ok(())
}

/// A note's body as one element, which every reference to it shares.
fn note_element(doc: &mut Tree, body: Vec<NotePart>) -> Id {
    let mut children = vec![Child::Text("[Note: ".to_owned())];
    for part in body {
        children.push(match part {
            NotePart::Text(text) => Child::Text(text),
            NotePart::Picture(description) => Child::Node(doc.push(Node {
                name: "pic".to_owned(),
                image_description: Some(description),
                ..Node::default()
            })),
        });
    }
    children.push(Child::Text("]".to_owned()));
    doc.push(Node {
        name: "#note".to_owned(),
        children,
        ..Node::default()
    })
}

pub(crate) fn read(package: &mut Package<'_>, out: &mut Writer) -> Flow {
    let main = package.main_part("word/document.xml")?;
    let relationships = Package::relationships_of(&main);
    let relations = if package.has(&relationships) {
        package.relationships(&relationships)?
    } else {
        Vec::new()
    };
    let target = |kind: &str| {
        let suffix = format!("/{kind}");
        relations
            .iter()
            .find(|rel| {
                rel.kind.as_deref().is_some_and(|it| it.ends_with(&suffix)) && !rel.external
            })
            .and_then(|rel| rel.target.as_deref())
            .filter(|target| !target.is_empty())
    };
    let directory = format!("/{}", posix::dirname(&main));
    let styles_path = posix::resolve(&directory, target("styles").unwrap_or("styles.xml"));
    let styles = if package.has(&styles_path) {
        Some(package.read_with(&styles_path, WordStyles::Definitions, false)?)
    } else {
        None
    };
    let mut visibility = None;
    if let Some(styles) = &styles {
        package.complex_script = Some(ComplexScript::new(styles)?);
        visibility = Visibility::new(styles)?;
    }
    let numbering = posix::resolve(&directory, target("numbering").unwrap_or("numbering.xml"));
    let tasks = tasks(package, &numbering)?;
    let mut doc = package.read_text(&main, visibility.as_mut())?;
    if let Some(styles) = &styles {
        word::apply_style_scripts(&mut doc, ROOT, styles)?;
    }
    word::omit_field_codes(&mut doc, ROOT)?;
    let mut notes_cut = false;
    let mut notes_budget = word::NOTES_BUDGET;
    // Footnotes and endnotes live in their own parts.
    for kind in ["footnote", "endnote"] {
        let Some(path) =
            target(&format!("{kind}s")).map(|target| posix::resolve(&directory, target))
        else {
            continue;
        };
        if path.is_empty() || !package.has(&path) {
            continue;
        }
        let mut notes = package.read_text(&path, visibility.as_mut())?;
        notes_cut |= notes.node(ROOT).truncated;
        if let Some(styles) = &styles {
            word::apply_style_scripts(&mut notes, ROOT, styles)?;
        }
        let mut bodies = HashMap::new();
        for note in notes.all(ROOT, &[kind], &[])? {
            word::omit_field_codes(&mut notes, note)?;
            tasks.apply(&mut notes, note)?;
            let mut body = Vec::new();
            word::note_body(&notes, note, &mut notes_budget, &mut body)?;
            if let Some(id) = notes.attr(note, "id")
                && !body.is_empty()
            {
                bodies.insert(id.to_owned(), body);
            }
        }
        let mut elements: HashMap<String, Id> = HashMap::new();
        for reference in doc.all(ROOT, &[&format!("{kind}Reference")], &[])? {
            let id = doc.attr(reference, "id").unwrap_or_default().to_owned();
            let element = match elements.get(&id) {
                Some(element) => *element,
                None => {
                    let Some(body) = bodies.remove(&id) else {
                        continue;
                    };
                    let element = note_element(&mut doc, body);
                    elements.insert(id, element);
                    element
                }
            };
            doc.node_mut(reference).children = vec![Child::Node(element)];
        }
    }
    tasks.apply(&mut doc, ROOT)?;
    if let Some(styles) = &styles {
        apply_headings(&mut doc, styles)?;
    }
    let cut = doc.node(ROOT).truncated;
    walk::separated(&doc, ROOT, &mut |part| out.push(part))?;
    if cut || notes_cut {
        return Err(Stop::Truncated);
    }
    Ok(())
}
