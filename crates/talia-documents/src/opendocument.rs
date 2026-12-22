//! `odt`, `ods` and `odp`: the text of `content.xml`, under the styles and
//! hidden layers that `styles.xml` declares.

use std::collections::HashSet;

use crate::Format;
use crate::output::Writer;
use crate::package::Package;
use crate::parse::{Context, odf, xml};
use crate::stop::{Flow, Stop};
use crate::walk::{self, Part};
use crate::xml::tree::{Child, Node, ROOT, Tree};

/// Fills the styles and layers from `styles.xml`. A partial or oversized one
/// must not hide an otherwise readable document, so it counts for nothing.
fn named_styles(package: &mut Package<'_>) -> Flow {
    let mut styles = odf::Styles::default();
    let mut layers = (package.format == Format::Odp).then(HashSet::new);
    if let Some(source) = package.source("styles.xml") {
        let mut context = Context {
            odf: Some(&mut styles),
            layers: layers.as_mut(),
            ..Context::new(package.format, package.cancel)
        };
        match xml(source, &mut context) {
            Ok(_) => {}
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
            Err(_) => {
                styles = odf::Styles::default();
                if let Some(layers) = &mut layers {
                    layers.clear();
                }
            }
        }
    }
    styles.formulas = formulas(package);
    package.odf = Some(styles);
    package.layers = layers;
    Ok(())
}

/// The parts that are formulas. Upstream writes one where its object is
/// drawn, in `.odt` and `.odp`; until MathML is read, the place says so.
fn formulas(package: &Package<'_>) -> HashSet<String> {
    if package.format == Format::Ods {
        return HashSet::new();
    }
    package.objects_holding("http://www.w3.org/1998/Math/MathML")
}

fn write_text_document(content: &Tree, out: &mut Writer) -> Flow {
    let body = content
        .elements(ROOT)
        .next()
        .and_then(|document| content.named(document, "body"));
    let start = body.unwrap_or(ROOT);
    walk::separated(content, start, &mut |part| out.push(part))
}

/// A sheet name is a heading, not a row of cells.
fn single_line(name: &str) -> String {
    crate::js::re!(r"[\t\r\n]+")
        .replace_all(name, " ")
        .into_owned()
}

fn write_sheets(content: &Tree, out: &mut Writer) -> Flow {
    for sheet in content.all(ROOT, &["table"], &[])? {
        let name = content
            .attr(sheet, "name")
            .filter(|name| !crate::js::blank(name))
            .unwrap_or("Untitled");
        let heading = format!("\n\n## Sheet: {}\n", single_line(name));
        out.push(Part::Text(heading.into()))?;
        walk::table(content, sheet, &mut |part| out.push(part))?;
    }
    Ok(())
}

fn write_slides(content: &mut Tree, out: &mut Writer) -> Flow {
    for (index, page) in (1_u32..).zip(content.all(ROOT, &["page"], &[])?) {
        out.push(Part::Text(format!("\n\n## Slide {index}\n").into()))?;
        // Impress saves slide fields as placeholders and names an untitled
        // slide `pageN`.
        let title = content
            .node(page)
            .odf_slide_name
            .as_deref()
            .filter(|name| !name.is_empty() && *name != format!("page{index}"))
            .map_or_else(|| format!("Slide {index}"), str::to_owned);
        // Every field of the page shows the same element: a name can be long
        // and the fields many.
        let title = content.push(Node {
            name: "#title".to_owned(),
            children: vec![Child::Text(title)],
            ..Node::default()
        });
        for field in content.all(page, &["page-number", "page-name"], &[])? {
            if content.name(field) == "page-number" && content.joined(field) == "<number>" {
                content.node_mut(field).children = vec![Child::Text(index.to_string())];
            }
            if content.node(field).odf_slide_name_field {
                content.node_mut(field).children = vec![Child::Node(title)];
            }
        }
        let notes = content.named(page, "notes");
        if let Some(notes) = notes {
            content
                .node_mut(page)
                .children
                .retain(|child| !matches!(child, Child::Node(id) if *id == notes));
        }
        walk::separated(content, page, &mut |part| out.push(part))?;
        if let Some(notes) = notes
            && walk::has_cell_text(content, notes)?
        {
            out.push(Part::text("\nNotes:\n"))?;
            walk::separated(content, notes, &mut |part| out.push(part))?;
        }
    }
    Ok(())
}

pub(crate) fn read(package: &mut Package<'_>, out: &mut Writer) -> Flow {
    named_styles(package)?;
    let mut content = package.read_text("content.xml", None)?;
    let cut = content.node(ROOT).truncated;
    match package.format {
        Format::Odt => write_text_document(&content, out)?,
        Format::Ods => write_sheets(&content, out)?,
        _ => write_slides(&mut content, out)?,
    }
    if cut {
        return Err(Stop::Truncated);
    }
    Ok(())
}
