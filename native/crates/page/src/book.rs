//! A chapter of a book as a page: read as what it is written in, set as a book is where it does
//! not say how it is to look, and with every link told to the app.

use blitz_dom::{BaseDocument, QualName, UserAgentStylesheet, local_name, ns};
use blitz_html::DocumentHtmlParser;

use crate::host::Chapter;
use crate::source::Look;

/// A column that can be read, whatever the panel's width: Blitz gives the root itself no largest
/// width, so what is beside the column is its padding. The chapter's own styles go before it.
const COLUMN: &str = "
    html { box-sizing: border-box; padding: 24px max(24px, calc(50% - 336px)); line-height: 1.6 }
    body { margin: 0; overflow-wrap: break-word }
    img, svg { max-width: 100% }
    img { height: auto }
    pre { white-space: pre-wrap }
    script { display: none }
";

pub(crate) fn read(base: &mut BaseDocument, html: &str, chapter: &Chapter, look: &Look) {
    if chapter.is_xml {
        DocumentHtmlParser::parse_xml_into_mutator(&mut base.mutate(), html);
    } else {
        DocumentHtmlParser::parse_markup_into_mutator(&mut base.mutate(), html);
    }
    // A link to a place in the page itself is otherwise followed by a scroll nobody hears of.
    let links = base.tree().iter().filter_map(|(id, node)| {
        let element = node.element_data()?;
        (element.name.local == local_name!("a")).then_some(id)
    });
    let links: Vec<_> = links.collect();
    let mut changes = base.mutate();
    for link in links {
        let name = QualName::new(None, ns!(), local_name!("target"));
        changes.set_attribute(link, name, "_blank");
    }
    drop(changes);
    let mut sheet = String::new();
    if chapter.is_plain {
        let scheme = if look.dark { "dark" } else { "light" };
        sheet = format!(
            ":root{{color-scheme:{scheme};{};background:var(--background);color:var(--foreground)}}",
            look.variables
        );
    }
    if !chapter.is_fixed {
        sheet.push_str(COLUMN);
    }
    base.add_user_agent_stylesheet(UserAgentStylesheet::parse(&sheet));
}
