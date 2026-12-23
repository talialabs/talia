//! The colours of code put on a look: for Markdown's code blocks, the diffs and the file pane
//! (`talia_native_client::code_colours` says which they are).

use rune::hex;
use rune_kit::syntax::{Syntax, SyntaxTheme};
use serde_json::Value;
use talia_native_client::code_colours;
use talia_native_client::themes::Mode;

use crate::look::Look;

/// Rune's kinds, in the order of `CodeColours::kinds`.
const KINDS: [Syntax; code_colours::KINDS] = [
    Syntax::Keyword,
    Syntax::String,
    Syntax::Number,
    Syntax::Comment,
    Syntax::Type,
    Syntax::Function,
    Syntax::Property,
    Syntax::Punctuation,
    Syntax::Inserted,
    Syntax::Deleted,
    Syntax::Parameter,
    Syntax::Heading,
    Syntax::Link,
    Syntax::Operator,
    Syntax::Regex,
    Syntax::Attribute,
    Syntax::Variable,
];

/// `syntax` is that of the theme the look wears, if it has one.
pub(crate) fn wear(look: &mut Look, syntax: Option<&Value>) {
    let mode = if look.kit.dark {
        Mode::Dark
    } else {
        Mode::Light
    };
    let colours = code_colours::of(mode, syntax);
    let mut theme = SyntaxTheme::from_kit(&look.kit);
    let mut markdown = look.markdown.clone();
    for (kind, paint) in KINDS.into_iter().zip(&colours.kinds) {
        // Added and removed lines keep the colours this device chose for diffs.
        if !colours.themed && matches!(kind, Syntax::Inserted | Syntax::Deleted) {
            continue;
        }
        if let Some(color) = hex(&paint.color) {
            theme = theme.with(kind, color);
            markdown = markdown.syntax(kind, color);
            if paint.bold {
                theme = theme.with_weight(kind, 700.0);
            }
        }
    }
    if let Some(color) = colours.foreground.as_deref().and_then(hex) {
        markdown = markdown.code_block_text(color);
    }
    look.code_theme = theme;
    look.markdown = markdown;
}
