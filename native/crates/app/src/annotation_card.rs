//! The card of an annotation's chip, in the message field and under a sent message: the page, what
//! was said of it, its picture, and folded away all of it that the agent gets.

use rune::{Align, El, ScrollSpec, Side, SurfaceFit, Tx, col, el, text};
use serde_json::Value;
use talia_native_client::browser_draw::card::{Card, card};
use talia_native_client::send::Picture;
use talia_native_client::unloaded::Unloaded;

use crate::app::conversation::Loaded;
use crate::app::viewer::{self, UNREADABLE};
use crate::app::{App, Main};
use crate::diff_comments::PEEK;
use crate::late::{self, Stand, What};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::pressed_words;
use crate::{composer, media, pane_view};

const WIDTH: f32 = 440.0;
const PICTURE: f32 = 224.0;

/// The place of a card's picture, which has one size and, with `key`, one key whatever is in it.
fn place(key: &str) -> El {
    media::stands(el())
        .key(key.to_owned())
        .label("Annotated preview crop")
        .w_full()
        .h(PICTURE)
}

/// No screenshot came with the annotation, so there is none to wait for.
fn without(look: &Look) -> El {
    let words = "No screenshot came with this annotation.";
    el().key("annotation-picture")
        .child(text(words).font(TINY).color(look.muted).wrap())
}

/// The picture of an annotation under a sent message, the attachment `id` of it.
pub fn sent_picture(
    look: &Look,
    (main, beside): (&Main, Option<&str>),
    id: Option<&str>,
    loaded: Option<&Loaded>,
) -> El {
    let Some(id) = id else {
        return without(look);
    };
    let at = format!("annotation-picture:{}", media::sent_place(beside, id));
    if let Some(Loaded::Ready(picture)) = loaded {
        let pixels = picture.pixels();
        let place = late::holds_picture(main, place(&at), &at);
        return place.pixels_fit(pixels, SurfaceFit::Fit);
    }
    let size = (WIDTH - 24.0, PICTURE);
    let (key, what) = (viewer::attached_key(id), What::Screenshot);
    let (place, told) = media::missing(look, place(&at), size, (main, &at), &key, what);
    match told {
        true => place.key(at),
        false => place,
    }
}

/// The picture of an annotation in the message field, which is made from the file that is there.
fn written_picture(look: &Look, main: &Main, picture: Option<&Picture>) -> El {
    let Some(picture) = picture else {
        return without(look);
    };
    let place = place("annotation-picture");
    if let Some(pixels) = main.thumbnail(picture) {
        return place.pixels_fit(pixels, SurfaceFit::Fit);
    }
    let stand = Stand {
        why: { main.is_undrawable(picture) }.then(|| Unloaded::for_good(UNREADABLE)),
        ..Stand::default()
    };
    match late::told(What::Screenshot, &stand) {
        Some(told) => late::in_box(look, place, (WIDTH - 24.0, PICTURE), &told, None),
        None => place,
    }
}

/// What a card holds. `open` says whether the fold is, and `fold` is the key that toggles it.
pub fn parts(look: &Look, card: &Card, picture: El, open: bool, fold: &str) -> Vec<El> {
    let line = |words: &str| {
        (!words.is_empty()).then(|| {
            text(words.to_owned())
                .font(SMALL)
                .color(look.text)
                .wrap_anywhere()
        })
    };
    let name = if open {
        "Hide what the agent gets"
    } else {
        "What the agent gets"
    };
    let fold = fold.to_owned();
    let button = pressed_words::act(name)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle(&fold);
            }
        })
        .key("annotation-fold")
        .label(name);
    let told = open.then(|| {
        col()
            .key("annotation-told")
            .max_h(220.0)
            .scroll(ScrollSpec::default())
            .child(
                text(card.told.clone())
                    .font(SMALL.mono().lh(18.0))
                    .color(look.muted)
                    .wrap_anywhere()
                    .selectable(true),
            )
    });
    let title = text(card.title.clone())
        .font(SMALL_MEDIUM)
        .color(look.text)
        .wrap_anywhere();
    [
        Some(picture),
        Some(title),
        line(&card.comment),
        line(&card.summary),
        Some(rune::row().child(button)),
        told,
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The fold's key, of a card in the field or of a message's cards.
pub fn fold_key(of: &str) -> String {
    format!("told:{of}")
}

impl Main {
    /// The annotation whose chip in the message field was pressed, and where.
    fn peeked_annotation(&self) -> Option<(&str, &Value, [f32; 2])> {
        let (id, at) = self.quotes.peek.as_ref()?;
        let record = self.kept_record(id)?;
        let there = self
            .draft
            .pills()
            .any(|(_, link)| link.contains(id.as_str()));
        there.then_some((id.as_str(), record, *at))
    }

    /// A press on an annotation's chip in the message field: its card, where it was pressed.
    pub(crate) fn peek_annotation(&mut self, link: &str, at: [f32; 2]) -> bool {
        let Some(id) = link.split("t3-context://v1/preview-annotation/").nth(1) else {
            return false;
        };
        let id = id.trim_end_matches(')').to_owned();
        if self.kept_record(&id).is_none() {
            return false;
        }
        self.close_comment();
        self.quotes.peek = Some((id, at));
        true
    }
}

/// The card of an annotation's chip in the message field, over the point it was pressed at.
pub fn peek(look: &Look, main: &Main) -> Vec<El> {
    let Some((id, record, [x, y])) = main.peeked_annotation() else {
        return Vec::new();
    };
    let Some(card) = card(record, &[]) else {
        return Vec::new();
    };
    let waiting = main.thread_id().map(|thread| main.pictures_for(thread));
    let picture = (waiting.into_iter().flatten()).find(|picture| picture.name == card.picture);
    let picture = written_picture(look, main, picture);
    let close = |app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.quotes.peek = None;
            pane_view::focus_now(main, tx, composer::FIELD, false);
        }
    };
    let scrim = el()
        .key("annotation-peek-scrim")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .on_press(close);
    let fold = fold_key(id);
    let open = main.open.contains(&fold);
    let panel = col()
        .key(PEEK)
        .role("dialog")
        .label(format!("Preview annotation, {}", card.title))
        .focusable(true)
        .anchored_rect([x, y, 0.0, 0.0], Side::Top, Align::Start, 10.0)
        .w(WIDTH)
        .max_w_full()
        .padding(12.0)
        .gap(6.0)
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .modal_tx(true, close)
        .children(parts(look, &card, picture, open, &fold));
    vec![scrim, panel]
}
