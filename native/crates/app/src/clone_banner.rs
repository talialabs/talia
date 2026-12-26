//! In the pill over the message field while the project's repository is being cloned, or after it could not be.

use rune::Tx;
use talia_native_client::places::clones::Phase;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::{App, Main};
use crate::icons;
use crate::look::Look;
use crate::notices_over_view::Said;
use crate::pill_view::once_still;

pub(crate) fn view(look: &Look, main: &Main) -> Option<Said> {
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
    let button = |words: &str, key: &str, press: fn(&mut App, &mut Tx)| {
        Button::new(words)
            .variant(Variant::Ghost)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(once_still(press))
            .key(key.to_owned())
    };
    let buttons = if clone.phase == Phase::Running {
        vec![button("Cancel", "cancel-clone", |app, _| {
            if let Some(main) = app.main_mut() {
                main.cancel_clone();
            }
        })]
    } else {
        vec![
            button("Remove project", "remove-clone", |app, _| {
                let now = app.time();
                if let Some(main) = app.main_mut() {
                    main.remove_clone(now);
                }
            }),
            button("Retry", "retry-clone", |app, _| {
                if let Some(main) = app.main_mut() {
                    main.retry_clone();
                }
            }),
        ]
    };
    let ink = if failed { look.failed } else { look.muted };
    Some(Said {
        key: "clone-banner",
        sign: &icons::DOWNLOAD,
        ink,
        title,
        more: Some(said).filter(|said| !said.is_empty()),
        body: None,
        ends: buttons,
        alert: failed,
        brief: false,
    })
}
