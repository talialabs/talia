//! A presentation: each slide in the order the presentation lists them, with
//! its speaker notes.

use crate::js::{self, re};
use crate::output::Writer;
use crate::package::{Package, Relationship, posix};
use crate::stop::{Flow, Stop};
use crate::walk::{self, Part};
use crate::xml::tree::{Child, Id, ROOT, Tree};

/// A notes page also holds the slide image, number, date, header and footer.
fn placeholder(tree: &Tree, id: Id) -> Flow<bool> {
    if tree.name(id) != "sp" {
        return Ok(false);
    }
    let kind = tree
        .all(id, &["ph"], &[])?
        .first()
        .and_then(|&it| tree.attr(it, "type"));
    Ok(matches!(
        kind,
        Some("sldImg" | "sldNum" | "dt" | "hdr" | "ftr")
    ))
}

fn drop_placeholders(tree: &mut Tree, id: Id) -> Flow {
    tree.cancel.check()?;
    let children = std::mem::take(&mut tree.node_mut(id).children);
    let mut kept = Vec::with_capacity(children.len());
    for child in children {
        if let Child::Node(element) = child {
            if placeholder(tree, element)? {
                continue;
            }
            drop_placeholders(tree, element)?;
        }
        kept.push(child);
    }
    tree.node_mut(id).children = kept;
    Ok(())
}

/// LibreOffice saves a slide number field as a placeholder.
fn number_fields(slide: &mut Tree, number: i64) -> Flow {
    for field in slide.all(ROOT, &["fld"], &[])? {
        if slide.attr(field, "type") != Some("slidenum") {
            continue;
        }
        for run in slide.element_list(field) {
            let placeholder = slide.name(run) == "t"
                && slide
                    .node(run)
                    .children
                    .iter()
                    .all(|child| matches!(child, Child::Text(_)))
                && slide.joined(run) == "<number>";
            if placeholder {
                slide.node_mut(run).children = vec![Child::Text(number.to_string())];
            }
        }
    }
    Ok(())
}

fn first_slide_number(value: Option<&str>) -> i64 {
    value
        .filter(|value| re!(r"^[\t\n\r ]*[+-]?[0-9]+[\t\n\r ]*$").is_match(value))
        .map(js::number)
        .filter(|number| (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(number))
        // Whole and within 32 bits.
        .map_or(1, |number| number as i64)
}

/// The attribute of a slide's entry that is in the relationship namespace.
fn relationship_id<'t>(tree: &'t Tree, slide: Id, inherited: &[Option<Id>]) -> Option<&'t str> {
    for (name, value) in &tree.node(slide).attrs {
        let Some(prefix) = name.strip_suffix(":id") else {
            continue;
        };
        let binding = format!("xmlns:{prefix}");
        let namespace = tree.attr(slide, &binding).or_else(|| {
            inherited
                .iter()
                .flatten()
                .find_map(|&it| tree.attr(it, &binding))
        });
        if matches!(
            namespace,
            Some(
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
                    | "http://purl.oclc.org/ooxml/officeDocument/relationships"
            )
        ) {
            return Some(value);
        }
    }
    tree.attr(slide, "r:id").or_else(|| tree.attr(slide, "id"))
}

fn notes(package: &mut Package<'_>, slide: &str, out: &mut Writer) -> Flow {
    let path = Package::relationships_of(slide);
    if !package.has(&path) {
        return Ok(());
    }
    let directory = format!("/{}", posix::dirname(slide));
    for rel in package.relationships(&path)? {
        let notes = rel
            .kind
            .as_deref()
            .is_some_and(|kind| kind.ends_with("/notesSlide"));
        let Some(target) = rel.target.as_deref().filter(|it| !it.is_empty()) else {
            continue;
        };
        if !notes || rel.external {
            continue;
        }
        let mut page = package.read(&posix::resolve(&directory, target))?;
        drop_placeholders(&mut page, ROOT)?;
        if !walk::has_cell_text(&page, ROOT)? {
            continue;
        }
        out.push(Part::text("Notes:\n"))?;
        walk::separated(&page, ROOT, &mut |part| out.push(part))?;
    }
    Ok(())
}

pub(crate) fn read(package: &mut Package<'_>, out: &mut Writer) -> Flow {
    let presentation_path = package.main_part("ppt/presentation.xml")?;
    let directory = format!("/{}", posix::dirname(&presentation_path));
    let relations = package.relations(&Package::relationships_of(&presentation_path))?;
    let tree = package.read(&presentation_path)?;
    let presentation = tree.elements(ROOT).next();
    let slide_list = tree.named_opt(presentation, "sldIdLst");
    let first = first_slide_number(presentation.and_then(|it| tree.attr(it, "firstSlideNum")));
    let slides: Vec<Option<String>> = slide_list.map_or_else(Vec::new, |list| {
        tree.elements(list)
            .filter(|&it| tree.name(it) == "sldId")
            .map(|slide| {
                relationship_id(&tree, slide, &[slide_list, presentation]).map(str::to_owned)
            })
            .collect()
    });
    // Not kept beside the trees of each slide.
    drop(tree);
    for (index, id) in (1_i64..).zip(slides) {
        package.cancel.check()?;
        out.push(Part::Text(format!("\n\n## Slide {index}\n").into()))?;
        let Some(target) = Relationship::target_of(&relations, id.as_deref()) else {
            package.skip(&format!("slide relationship {index}"));
            continue;
        };
        let name = posix::resolve(&directory, target);
        let mut content = package.read_text(&name, None)?;
        number_fields(&mut content, index + first - 1)?;
        walk::separated(&content, ROOT, &mut |part| out.push(part))?;
        if content.node(ROOT).truncated {
            return Err(Stop::Truncated);
        }
        notes(package, &name, out)?;
    }
    Ok(())
}
