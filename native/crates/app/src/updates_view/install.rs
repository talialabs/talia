//! The part of a provider about its program on the server: install, progress, cancel, remove. It
//! takes only the provider, so that a page outside the settings can show it too (it then says
//! which providers it shows: `Main::watch_installs`).

use rune::{El, col, el, row, text};
use talia_native_client::updates::install::{Kind, Progress};
use talia_native_parts::button::Variant;

use super::button;
use crate::app::Main;
use crate::app::updates::install::Part;
use crate::look::{Look, SMALL_MEDIUM, TINY, TITLE};
use crate::settings_page::card;
use crate::sign_in_view::{alert, words};

fn bar(look: &Look, progress: &Progress) -> El {
    let measure = match progress.percent {
        Some(percent) => format!("{}  {percent}%", progress.measure),
        None => progress.measure.clone(),
    };
    col()
        .key("install-progress")
        .gap(6.0)
        .role("status")
        .label(format!("{}. {measure}", progress.title))
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(look.spinner(12.0, look.muted))
                .child(
                    text(progress.title.clone())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(text(measure).font(TINY.mono()).color(look.muted)),
        )
        .child(
            row()
                .h(4.0)
                .radius(2.0)
                .fill(look.line)
                .child(el().grow(progress.filled).fill(look.done))
                .child(el().grow(1.0 - progress.filled)),
        )
}

fn buttons(look: &Look, part: &Part) -> Vec<El> {
    let id = part.subject.instance.clone();
    let mut buttons = Vec::new();
    if part.shown.cancel.is_some() {
        buttons.push(button(
            look,
            "install-cancel",
            "Cancel installation",
            Variant::Secondary,
            !part.off,
            move |main| main.cancel_install(&id),
        ));
        return buttons;
    }
    if part.shown.remove {
        let id = id.clone();
        buttons.push(button(
            look,
            "install-remove",
            "Remove downloaded runtime",
            Variant::Ghost,
            !part.off && !part.held,
            move |main| main.ask_remove_install(&id),
        ));
    }
    if let Some(label) = &part.shown.install {
        buttons.push(button(
            look,
            "install-start",
            label,
            Variant::Secondary,
            !part.off && !part.held,
            move |main| main.start_install(&id),
        ));
    }
    buttons
}

/// The card, if this provider's program is one that can be installed from here.
pub(crate) fn install(look: &Look, main: &Main, instance: &str) -> Option<El> {
    let part = main.install_part(instance)?;
    if part.read_only {
        // As the web app: Antigravity says that there is nothing to do, a managed Codex shows
        // what is there, and a vendor's script has no part of the page.
        let (title, said) = match part.subject.kind {
            Kind::Antigravity => (
                "Setup unavailable",
                "Provider setup is read-only.".to_owned(),
            ),
            Kind::Codex => ("Runtime", part.shown.description.clone()),
            Kind::Script => return None,
        };
        let said = col()
            .px(16.0)
            .py(14.0)
            .gap(4.0)
            .child(text(title).font(TITLE).color(look.text))
            .child(words(look, said));
        return Some(card(look, vec![said]).key("install"));
    }
    let shown = &part.shown;
    let mut rows = Vec::new();
    if shown.enable {
        let (id, driver) = (instance.to_owned(), part.subject.driver.clone());
        let enable = format!("Enable {}", part.subject.name);
        rows.push(
            col()
                .px(16.0)
                .py(14.0)
                .gap(6.0)
                .child(words(
                    look,
                    format!(
                        "Enable {} on {} to sign in.",
                        part.subject.name,
                        main.machine_name()
                    ),
                ))
                .child(row().child(button(
                    look,
                    "install-enable",
                    &enable,
                    Variant::Secondary,
                    true,
                    move |main| main.enable_provider(&id, &driver, true),
                ))),
        );
    }
    let mut block = col()
        .px(16.0)
        .py(14.0)
        .gap(10.0)
        .child(
            row()
                .gap(12.0)
                .items_center()
                // The buttons go under the words where these would have no room.
                .flex_wrap()
                .justify_end()
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .flex_basis(180.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(text("Runtime").font(TITLE).color(look.text))
                        .child(
                            words(look, shown.description.clone())
                                .key("install-description")
                                .role("status")
                                .label(shown.description.clone()),
                        ),
                )
                .children(buttons(look, &part)),
        )
        .children(shown.progress.as_ref().map(|one| bar(look, one)));
    // A Windows server runs other commands, which are not known here.
    let windows = main.server_config().value()["environment"]["platform"]["os"] == "windows";
    if let Some(command) = shown.runs.filter(|_| !windows) {
        let said = format!("Runs the official installer on {}:", main.machine_name());
        block = block.child(
            col()
                .key("install-runs")
                .gap(2.0)
                .child(words(look, said.clone()))
                .child(
                    text(command)
                        .font(TINY.mono())
                        .color(look.muted)
                        .wrap_anywhere()
                        .label(format!("{said} {command}"))
                        .key("install-command"),
                ),
        );
    }
    if let Some(note) = shown.note {
        block = block.child(words(look, note).key("install-note"));
    }
    if let Some(path) = &shown.path {
        let line = text(path.clone())
            .font(TINY.mono())
            .color(look.muted)
            .wrap_anywhere()
            .label(path.clone());
        block = block.child(line.key("install-path"));
    }
    let grey = (shown.cancel.is_some() && part.off)
        || ((shown.install.is_some() || shown.remove) && (part.off || part.held));
    if let Some(why) = part.why.filter(|_| grey) {
        block = block.child(words(look, why).key("install-why").label(why));
    }
    if let Some((message, failed)) = &shown.message {
        let line = text(message.clone())
            .font(TINY)
            .color(if *failed { look.failed } else { look.muted })
            .wrap()
            .key("install-message")
            .role(if *failed { "alert" } else { "status" })
            .label(message.clone());
        block = block.child(line);
    }
    if let Some(doing) = part.pending {
        block = block.child(words(look, format!("{doing}.")).role("status"));
    }
    if let Some(why) = part.lost.as_ref().or(part.error.as_ref()) {
        block = block.child(alert(look, why).key("install-problem").label(why.clone()));
    }
    if part.lost.is_some() {
        let id = instance.to_owned();
        block = block.child(row().child(button(
            look,
            "install-reread",
            "Retry setup status",
            Variant::Secondary,
            true,
            move |main| main.reread_install(&id),
        )));
    }
    rows.push(block);
    Some(card(look, rows).key("install"))
}
