//! Words alone that are pressed.

use rune::El;
use talia_native_parts::link::{Link, Tone};

use super::{LOOKS, Look, PIECE, Part, Story, Then, alone, piece, story};
use crate::{CHEVRON, Gallery};

/// Words with an icon.
#[derive(Clone, Copy)]
struct Words {
    tone: Tone,
    words: &'static str,
    disabled: bool,
}

impl Part for Words {
    fn draw(self, page: &Gallery) -> El {
        let link = Link::new(self.words)
            .tone(self.tone)
            .icon(&CHEVRON)
            .disabled(self.disabled)
            .name(PIECE);
        alone(link.build(page.paint()))
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    const BOX: (f32, f32) = (104.0, 44.0);
    let of = |tone, words, disabled| Words {
        tone,
        words,
        disabled,
    };
    for (name, tone) in [
        ("default", Tone::Default),
        ("muted", Tone::Muted),
        ("destructive", Tone::Destructive),
        ("picker", Tone::Picker),
    ] {
        for (look_name, look) in LOOKS {
            stories.push(story(
                format!("link-{name}-{look_name}"),
                BOX,
                piece(of(tone, "Send it", false)),
                Then::Still(look),
            ));
        }
        stories.push(story(
            format!("link-{name}-disabled"),
            BOX,
            piece(of(tone, "Send it", true)),
            Then::Still(Look::Rest),
        ));
    }
    let long = "What it does takes more words than there is room for";
    stories.push(story(
        "link-long-narrow-pointer",
        (160.0, 44.0),
        piece(of(Tone::Default, long, false)),
        Then::Still(Look::Pointer),
    ));
}
