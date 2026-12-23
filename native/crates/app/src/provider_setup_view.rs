//! The "Runtime" row at the head of a provider's "Setup": whether its program is installed on the
//! server's machine, and the buttons that install it, cancel that, and remove what was downloaded.

use rune::{El, col, el, row, text};
use rune_kit::ButtonVariant;
use talia_native_client::provider_setup;

use crate::app::Main;
use crate::app::provider_setup::Row;
use crate::icons;
use crate::look::{Look, SMALL, TITLE};
use crate::providers_view::sign;
use crate::sign_in_view::{alert, button, words};

/// The rows of one instance; none where the server cannot install its program.
pub(crate) fn rows(look: &Look, main: &Main, id: &str, driver: &str) -> Vec<El> {
    let Some(one) = main.provider_setup_row(id) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    if one.off {
        rows.push(turn_on(look, main, id, driver, &one.name));
    }
    rows.push(runtime(look, id, &one));
    rows
}

fn turn_on(look: &Look, main: &Main, id: &str, driver: &str, name: &str) -> El {
    let about = format!(
        "Enable {name} on {} to install and sign in.",
        main.server_label()
    );
    let (id, driver) = (id.to_owned(), driver.to_owned());
    col()
        .key("provider-install-off")
        .px(16.0)
        .py(12.0)
        .gap(6.0)
        .child(text("Setup").font(TITLE).color(look.text))
        .child(words(look, about))
        .child(row().child(button(
            look,
            "provider-install-enable",
            &format!("Enable {name}"),
            ButtonVariant::Neutral,
            false,
            move |main| main.enable_provider(&id, &driver, true),
        )))
}

fn runtime(look: &Look, id: &str, one: &Row) -> El {
    let mut buttons = row()
        .key("provider-install-buttons")
        .gap(8.0)
        .items_center();
    let mut any = false;
    if let Some(operation) = one.cancels.clone() {
        let id = id.to_owned();
        any = true;
        buttons = buttons.child(button(
            look,
            "provider-install-cancel",
            "Cancel installation",
            ButtonVariant::Neutral,
            one.held,
            move |main| main.cancel_provider_install(&id, &operation),
        ));
    } else if let Some(label) = &one.offers {
        any = true;
        if one.removes {
            let id = id.to_owned();
            let held = one.held;
            buttons = buttons.child(sign(
                look,
                &icons::TRASH,
                "provider-install-remove".to_owned(),
                "Remove downloaded runtime".to_owned(),
                move |main| {
                    if !held {
                        main.ask_remove_runtime(&id);
                    }
                },
            ));
        }
        let id = id.to_owned();
        buttons = buttons.child(button(
            look,
            "provider-install",
            label,
            ButtonVariant::Neutral,
            one.held,
            move |main| main.start_provider_install(&id),
        ));
    }
    let mut part = col()
        .key("provider-install-row")
        .px(16.0)
        .py(12.0)
        .gap(6.0)
        .child(text("Runtime").font(TITLE).color(look.text))
        .child(
            words(look, one.description.clone())
                .key("provider-install-state")
                .role("status"),
        )
        .children(any.then_some(buttons));
    let install = one.install.as_ref();
    let running = install.and_then(|install| provider_setup::progress(install, &one.name));
    if let Some(progress) = running {
        let percent = progress.percent.map(|percent| format!("{percent}%"));
        let figures = match &percent {
            Some(percent) => format!("{}  {percent}", progress.size),
            None => progress.size.clone(),
        };
        let bar = row()
            .key("provider-install-bar")
            .h(4.0)
            .radius(2.0)
            .fill(look.line)
            .role("progressbar")
            .label(format!("{} download", one.name))
            .child(el().grow(progress.share).h(4.0).radius(2.0).fill(look.text))
            .child(el().grow(1.0 - progress.share));
        part = part.child(
            col()
                .key("provider-install-progress")
                .gap(6.0)
                .child(
                    row()
                        .gap(12.0)
                        .items_center()
                        .child(
                            text(progress.title)
                                .role("status")
                                .font(SMALL)
                                .color(look.text),
                        )
                        .child(el().grow(1.0))
                        .child(text(figures).font(SMALL.mono()).color(look.muted)),
                )
                .child(bar),
        );
    } else if let Some(install) = install
        && let Some(message) = install.message.clone()
    {
        part = part.child(if install.phase == "failed" {
            alert(look, &message).key("provider-install-message")
        } else {
            words(look, message)
                .role("status")
                .key("provider-install-message")
        });
    }
    if let Some(problem) = &one.problem {
        part = part.child(alert(look, problem).key("provider-install-problem"));
    }
    part.children(one.unread.then(|| {
        row().key("provider-install-retry-row").child(button(
            look,
            "provider-install-retry",
            "Retry setup status",
            ButtonVariant::Neutral,
            false,
            Main::retry_provider_setup,
        ))
    }))
}
