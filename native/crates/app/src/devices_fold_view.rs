//! The buttons of a device that folds, under the others beside its screen: an Android
//! emulator's two, and the iPhone Duo's shapes and stands.

use rune::{El, Icon, Tx, col, el, icon, text};
use talia_native_client::devices::duo::{Command, Pose, Shape};
use talia_native_client::devices::fold::Posture;

use crate::app::{App, Main};
use crate::look::{Look, TINY};

/// The pictures of `DeviceDuoGlyph`.
macro_rules! glyph {
    ($name:ident, $body:literal) => {
        static $name: Icon = Icon {
            name: concat!("talia-", stringify!($name)),
            view: 24.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round">"#,
                $body,
                "</g>"
            ),
        };
    };
}

glyph!(
    CLOSED,
    r#"<rect x="5.8" y="3" width="12.4" height="18" rx="2.2"/><circle cx="15.4" cy="5.7" r=".6" fill="currentColor" stroke="none"/><path d="M10.6 18.2h2.8"/>"#
);
glyph!(
    OPEN,
    r#"<rect x="2.5" y="5" width="19" height="14" rx="2.4"/><path d="M10.5 16.3h3"/>"#
);
glyph!(
    BOOK,
    r#"<path d="M4.6 18.1V5.9Q4.6 4.9 5.9 4.9L12 7.5L18.1 4.9Q19.4 4.9 19.4 5.9V18.1Q19.4 19.1 18.1 19.1L12 16.5L5.9 19.1Q4.6 19.1 4.6 18.1Z"/>"#
);
glyph!(
    CLOSED_TURNED,
    r#"<g transform="rotate(90 12 12)"><rect x="5.8" y="3" width="12.4" height="18" rx="2.2"/><circle cx="15.4" cy="5.7" r=".6" fill="currentColor" stroke="none"/><path d="M10.6 18.2h2.8"/></g>"#
);
glyph!(
    OPEN_TURNED,
    r#"<g transform="rotate(90 12 12)"><rect x="2.5" y="5" width="19" height="14" rx="2.4"/><path d="M10.5 16.3h3"/></g>"#
);
glyph!(
    BOOK_TURNED,
    r#"<g transform="rotate(90 12 12)"><path d="M4.6 18.1V5.9Q4.6 4.9 5.9 4.9L12 7.5L18.1 4.9Q19.4 4.9 19.4 5.9V18.1Q19.4 19.1 18.1 19.1L12 16.5L5.9 19.1Q4.6 19.1 4.6 18.1Z"/></g>"#
);
glyph!(
    LAPTOP,
    r#"<g transform="translate(1 4)"><path d="M2.7351 12.9857 L15.8128 11.4159 L14.4114 3.3787 C14.1943 2.134 13.1275 1.2319 12.0283 1.3639 L2.9308 2.4559 C1.8317 2.5879 1.1167 3.7038 1.3337 4.9485 L2.7351 12.9857 Z M2.7351 12.9857 L15.8128 11.4159 L19.9103 12.8914 C20.5449 13.1199 20.1683 13.4121 19.0692 13.5441 L9.9717 14.6361 C8.8725 14.7681 7.4672 14.6898 6.8326 14.4612 L2.7351 12.9857 Z"/></g>"#
);
glyph!(
    TENT,
    r#"<g transform="translate(1 4)"><path d="M3.2522 2.7267 L18.7478 1.4816 L16.696 9.7017 C16.3782 10.9748 15.0649 12.0915 13.7626 12.1962 L2.983 13.0623 C1.6807 13.167 0.8826 12.2199 1.2004 10.9468 L3.2522 2.7267 Z M3.2522 2.7267 L18.7478 1.4816 L20.7996 10.6909 C21.1174 12.1172 20.3193 13.3581 19.017 13.4628 L8.2374 14.3289 C6.9351 14.4336 5.6218 13.3623 5.304 11.936 L3.2522 2.7267 Z"/></g>"#
);

/// Nothing unless the device folds.
pub(crate) fn rail(look: &Look, main: &Main) -> Option<El> {
    duo(look, main).or_else(|| android(look, main))
}

/// One button of the pill. `press` is left out while it cannot be pressed.
fn button(
    look: &Look,
    key: &'static str,
    name: &'static str,
    picture: &'static Icon,
    pressed: bool,
    off: bool,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    let button = el()
        .key(key)
        .role("button")
        .label(name)
        .help(name)
        .checked(pressed)
        .size(32.0, 32.0)
        .radius(16.0)
        .center()
        .child(icon(picture, 20.0).color(look.muted));
    let button = if pressed {
        button.fill(look.hover)
    } else {
        button
    };
    if off {
        return button.aria_disabled(true).opacity(0.4);
    }
    button
        .focusable(true)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
}

fn pill(look: &Look, buttons: Vec<El>) -> El {
    col()
        .gap(4.0)
        .padding(4.0)
        .radius(20.0)
        .fill(look.card)
        .border(1.0, look.edge)
        .children(buttons)
}

fn group(look: &Look, label: &'static str, pills: Vec<El>, error: Option<&String>) -> El {
    let error = error.map(|error| {
        el().key("device-fold-error")
            .role("alert")
            .label(error.clone())
            .child(text("!").font(TINY).color(look.failed))
    });
    col()
        .key("device-folding")
        .role("group")
        .label(label)
        .gap(8.0)
        .items_center()
        .children(pills)
        .children(error)
}

fn duo(look: &Look, main: &Main) -> Option<El> {
    let duo = main.device_duo()?;
    let control = &main.device.folding.duo;
    let deaf = !main.device.live.as_ref().is_some_and(|live| live.input);
    // A fold waits while the phone leaves a stand or takes one: its frame of the screen changes.
    let waits =
        control.pending() && (duo.stand || matches!(control.requested(), Some(Command::Pose(_))));
    let turned = !duo.vertical;
    let shape = |key, name, picture, shape, degrees: u16| {
        let pressed = !duo.stand && duo.shape == shape;
        button(
            look,
            key,
            name,
            picture,
            pressed,
            deaf || waits,
            move |main| {
                main.set_duo_angle(degrees);
            },
        )
    };
    let half = if duo.vertical { "Book" } else { "Laptop" };
    let shapes = vec![
        shape(
            "device:duo-closed",
            "Closed",
            if turned { &CLOSED_TURNED } else { &CLOSED },
            Shape::Closed,
            0,
        ),
        shape(
            "device:duo-half",
            half,
            if turned { &BOOK_TURNED } else { &BOOK },
            Shape::Half,
            90,
        ),
        shape(
            "device:duo-open",
            "Open",
            if turned { &OPEN_TURNED } else { &OPEN },
            Shape::Open,
            180,
        ),
    ];
    let stand = |key, name, picture, pose| {
        let pressed = duo.hinge.pose == Some(pose);
        button(look, key, name, picture, pressed, deaf, move |main| {
            main.set_duo_stand(pose);
        })
    };
    let stands = vec![
        stand("device:duo-laptop", "Laptop stand", &LAPTOP, Pose::Laptop),
        stand("device:duo-tent", "Tent stand", &TENT, Pose::Tent),
    ];
    let pills = vec![pill(look, shapes), pill(look, stands)];
    Some(group(
        look,
        "iPhone Duo stands",
        pills,
        control.error.as_ref(),
    ))
}

fn android(look: &Look, main: &Main) -> Option<El> {
    let folding = &main.device.folding;
    let fold = folding.fold.filter(|fold| fold.supported)?;
    // As the web app's: only while pictures come.
    let off = folding.pending
        || !main
            .device
            .live
            .as_ref()
            .is_some_and(|live| live.error.is_none());
    let one = |key, name, picture, posture| {
        let pressed = fold.posture == Some(posture);
        button(look, key, name, picture, pressed, off, move |main| {
            main.set_device_fold(posture);
        })
    };
    let buttons = vec![
        one("device:fold", "Fold device", &CLOSED, Posture::Closed),
        one("device:unfold", "Unfold device", &OPEN, Posture::Opened),
    ];
    let pills = vec![pill(look, buttons)];
    let error = folding.error.as_ref();
    Some(group(look, "Android fold controls", pills, error))
}
