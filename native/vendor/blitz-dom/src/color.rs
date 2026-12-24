//! Colours in the words of CSS, for what is painted by itself.

use blitz_traits::node_id::NodeId;
use cssparser::Parser;
use std::borrow::Cow;
use style::Atom;
use style::color::{AbsoluteColor, ColorSpace};
use style::properties::ComputedValues;
use style::stylesheets::CssRuleType;
use style::values::specified::Color;
use stylo_taffy::CopyStyleGetters;

use crate::BaseDocument;

/// The style engine does not know `accent-color`, but keeps and hands down any `--name`.
const ACCENT: &str = "blitz-accent-color";

/// A style sheet, or a part of one, with `accent-color` under a name that is kept.
pub(crate) fn keep_accent_color(css: &str) -> Cow<'_, str> {
    const NAME: &str = "accent-color";
    if !css.contains(NAME) {
        return Cow::Borrowed(css);
    }
    let mut kept = String::with_capacity(css.len() + 16);
    let mut rest = css;
    while let Some(at) = rest.find(NAME) {
        let (before, after) = (&rest[..at], &rest[at + NAME.len()..]);
        let is_whole = !before.ends_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_');
        kept.push_str(before);
        if is_whole && after.trim_start().starts_with(':') {
            kept.push_str("--");
            kept.push_str(ACCENT);
        } else {
            kept.push_str(NAME);
        }
        rest = after;
    }
    kept.push_str(rest);
    Cow::Owned(kept)
}

/// The name a script sets a property under that is kept under another one.
pub(crate) fn kept_property_name(name: &str) -> &str {
    match name {
        "accent-color" => "--blitz-accent-color",
        _ => name,
    }
}

fn srgb(color: &AbsoluteColor) -> [f32; 4] {
    *color.to_color_space(ColorSpace::Srgb).raw_components()
}

impl BaseDocument {
    /// The colour in sRGB, with its alpha, that these words stand for where text has the colour
    /// `current`.
    pub fn parse_color(&self, css: &str, current: [f32; 4]) -> Option<[f32; 4]> {
        let context = self.stylo_parser_context(CssRuleType::Style);
        let mut parser = Parser::new(css);
        let color =
            Color::parse_and_compute(&context, &mut parser, Some(self.stylist.device())).ok()?;
        let [r, g, b, a] = current;
        let current = AbsoluteColor::new(ColorSpace::Srgb, r, g, b, a);
        Some(srgb(&color.resolve_to_absolute(&current)))
    }

    /// The colour of the element's text.
    pub fn text_color(&self, node_id: NodeId) -> Option<[f32; 4]> {
        let style = self.get_node(node_id)?.primary_styles()?;
        Some(srgb(&style.clone_color()))
    }

    /// What `accent-color` says for an element with these styles; None for `auto`.
    pub fn accent_color(&self, style: &ComputedValues) -> Option<[f32; 4]> {
        let all = style.custom_properties();
        let value = all.get_for_cssom(&Atom::from(ACCENT))?.to_variable_value();
        self.parse_color(value.css_text().trim(), srgb(&style.clone_color()))
    }
}
