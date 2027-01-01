//! Badges and keys.

use rune::{El, col, row, text};
use talia_native_parts::badge::{Badge, Size, Tone};
use talia_native_parts::keys::Keys;

use super::{Look, Part, Story, Then, piece, story};
use crate::{CHEVRON, Gallery, SMALL, color};

/// Each badge in its three sizes, with an icon and as a count, and the keys of both systems.
#[derive(Clone, Copy)]
pub struct Every;

impl Part for Every {
    fn draw(self, page: &Gallery) -> El {
        let paint = page.paint();
        let line = || row().gap(8.0).items_center();
        let named = |name| text(name).font(SMALL).color(paint.muted).w(120.0);
        let kinds = [
            ("plain", "Draft", Tone::Plain),
            ("outline", "Private", Tone::Outline),
            ("of", "Failed", Tone::Of(paint.red)),
            (
                "label",
                "good first issue",
                Tone::Label(Some(color("#c02060"))),
            ),
        ];
        let kinds = kinds.map(|(name, words, tone)| {
            let one = Badge::new(words).tone(tone);
            let sizes = [Size::Small, Size::Default, Size::Large];
            line()
                .child(named(name))
                .children(sizes.map(|size| one.clone().size(size).build(paint)))
                .child(one.icon(&CHEVRON).build(paint))
                .children(["1", "128"].map(|count| Badge::new(count).tone(tone).build(paint)))
        });
        let long = "A label with a name too long to stand whole in a row";
        let long = Badge::new(long).tone(Tone::Label(Some(color("#1b4ed8"))));
        let bindings: [&[&str]; 5] = [
            &["⇧", "⌘", "N"],
            &["⌘", "Enter"],
            &["Ctrl", "Shift", "N"],
            &["Ctrl", "+"],
            &["Esc"],
        ];
        let floats = bindings.map(|caps| Keys::new(caps.iter().copied()).build(paint));
        let alone = bindings.map(|caps| Keys::new(caps.iter().copied()).alone().build(paint));
        let keys = |name, keys: [El; 5]| line().gap(16.0).child(named(name)).children(keys);
        col()
            .padding(16.0)
            .gap(10.0)
            .children(kinds)
            .child(line().child(named("long")).child(long.build(paint)))
            .child(keys("keys", floats))
            .child(keys("keys alone", alone))
    }
}

pub(super) fn stories(stories: &mut Vec<Story>) {
    // In the narrow one only the label from outside gives way.
    for (name, room) in [
        ("badge-all", (560.0, 260.0)),
        ("badge-narrow", (260.0, 260.0)),
    ] {
        stories.push(story(name, room, piece(Every), Then::Still(Look::Rest)));
    }
}
