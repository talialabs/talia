//! Providers, "Advanced": whether the agents' programs are updated by themselves, and how often a
//! provider is looked at (`ProviderSettingsPanel.tsx`). Drawn here for the rows and the stepper
//! that the page Maintenance has too.

use rune::El;
use talia_native_client::upkeep::background::Interval;

use super::background::stepper;
use super::{back_to, section};
use crate::app::{App, Main};
use crate::look::Look;
use crate::preferences_view::marked;
use crate::settings_page::{setting, switch};

pub(crate) fn rows(look: &Look, main: &Main) -> El {
    let on = main.auto_updates_providers();
    let control = switch(look, on)
        .key("provider-auto-update")
        .label("Automatically update provider CLIs");
    let control = if main.may_manage_providers() {
        control.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.set_auto_updates_providers(!on);
            }
        })
    } else {
        control.aria_disabled(true).opacity(0.5)
    };
    let update = setting(
        look,
        "Automatically update provider CLIs",
        "Install newer provider CLIs when no agent is working. Needs provider update checks; \
         pinned or manually installed CLIs are left alone.",
        None,
        vec![control],
    );
    let write = main.may_write_settings();
    let reset = main.health_interval_changed().then(|| {
        let reset = back_to(
            look,
            "reset-provider-health-check-interval",
            "Reset provider health check interval to default",
            Main::reset_provider_health_interval,
        );
        if write {
            reset
        } else {
            reset.aria_disabled(true).opacity(0.5)
        }
    });
    let names = [
        "Decrease provider health check interval",
        "Provider health check interval in seconds",
        "Increase provider health check interval",
    ];
    let field = stepper(look, main, Interval::ProviderHealth, names, !write);
    let health = setting(
        look,
        "Health check interval",
        "Background refresh of status, versions and models. 0 turns it off.",
        reset,
        vec![field],
    )
    .help(
        "This interval is configured here, then the shared Background activity policy decides \
         whether provider probes may run when the timer fires. Custom intervals appear as \
         Advanced in Maintenance settings.",
    );
    section(
        look,
        "providers-advanced",
        "Advanced",
        vec![
            marked(look, main, "provider-auto-update", update),
            marked(look, main, "provider-health-check-interval", health),
        ],
    )
}
