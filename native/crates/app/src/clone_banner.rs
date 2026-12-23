//! Over the message field while the project's repository is being cloned, or after it could not be.

use rune::{El, col, icon, row, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::places::clones::Phase;

use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY};

pub fn view(look: &Look, main: &Main) -> Option<El> {
    let clone = main.open_clone()?;
    let name = clone.name();
    let (title, said) = match clone.phase {
        Phase::Running => (format!("Cloning {name}"), clone.progress()),
        Phase::Cancelled => (
            format!("Cancelled cloning {name}"),
            "Retry to bring in the repository.".to_owned(),
        ),
        Phase::Failed | Phase::Done => (
            format!("Failed to clone {name}"),
            clone.error.clone().unwrap_or_default(),
        ),
    };
    let failed = clone.phase == Phase::Failed;
    let button = |words: &str, key: &str, press: fn(&mut App)| {
        Button::new(words)
            .variant(ButtonVariant::Ghost)
            .on_press(press)
            .build(&look.kit)
            .key(key.to_owned())
    };
    let buttons = if clone.phase == Phase::Running {
        vec![button("Cancel", "cancel-clone", |app| {
            if let Some(main) = app.main_mut() {
                main.cancel_clone();
            }
        })]
    } else {
        vec![
            button("Remove project", "remove-clone", |app| {
                let now = app.time();
                if let Some(main) = app.main_mut() {
                    main.remove_clone(now);
                }
            }),
            button("Retry", "retry-clone", |app| {
                if let Some(main) = app.main_mut() {
                    main.retry_clone();
                }
            }),
        ]
    };
    let ink = if failed { look.failed } else { look.muted };
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(title.clone())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate(),
        )
        .child(text(said).font(TINY).color(ink).wrap());
    Some(
        row()
            .key("clone-banner")
            .role("group")
            .label(title)
            .px(14.0)
            .py(8.0)
            .gap(10.0)
            .items_center()
            .child(icon(&icons::DOWNLOAD, 16.0).color(ink))
            .child(words)
            .children(buttons),
    )
}
