//! Providers, "Advanced": whether the agents' programs are updated by themselves, and how often a
//! provider is looked at (`ProviderSettingsPanel.tsx`). Drawn here for the rows and the stepper
//! that the page Maintenance has too.

use rune::{El, text};
use rune_kit::SelectOption;
use talia_native_client::everywhere::{BACKGROUND, COMPACTION};
use talia_native_client::turns::resume::Mode;
use talia_native_client::upkeep::background::Interval;

use super::background::stepper;
use super::{back_to, section};
use crate::app::settings::Choice;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY};
use crate::preferences_view::{differs, marked};
use crate::settings_page::{Pick, pick, setting_noted, switch};

pub(crate) fn rows(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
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
    let update = setting_noted(
        look,
        "Automatically update provider CLIs",
        "Install newer provider CLIs when no agent is working. Needs provider update checks; \
         pinned or manually installed CLIs are left alone.",
        for_every(look, main, "autoUpdateProviders"),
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
    let health = setting_noted(
        look,
        "Health check interval",
        "Background refresh of status, versions and models. 0 turns it off.",
        for_every(look, main, BACKGROUND),
        reset,
        vec![field],
    )
    .help(
        "This interval is configured here, then the shared Background activity policy decides \
         whether provider probes may run when the timer fires. Custom intervals appear as \
         Advanced in Maintenance settings.",
    );
    let compaction = compaction(look, main, layer);
    section(
        look,
        "providers-advanced",
        "Advanced",
        vec![
            marked(look, main, "provider-auto-update", update),
            marked(look, main, "provider-health-check-interval", health),
            marked(look, main, "compact-idle-threads", compaction),
        ],
    )
}

/// These rows are of no account: unlike all else on the page they hold for every server, which is
/// said where there are several.
fn for_every(look: &Look, main: &Main, key: &str) -> Option<El> {
    if main.settings_go_to().is_empty() {
        return None;
    }
    let same = || {
        text("Changed on all environments")
            .font(TINY)
            .color(look.faint)
    };
    Some(differs(look, main, key).unwrap_or_else(same))
}

/// `CompactIdleThreadsRow`.
fn compaction(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let write = main.may_write_settings();
    let current = main.idle_compaction();
    let said = |mode| match mode {
        Mode::OnReturn => "When you return",
        Mode::BeforeExpiry => "Before the cache expires (beta)",
        Mode::Off => "Never",
    };
    // An older server knows on and off only.
    let never = main.reads_compaction_modes();
    let control = if write {
        let options = Mode::ALL
            .into_iter()
            .map(|mode| {
                SelectOption::new(mode.wire(), said(mode)).disabled(mode == Mode::Off && !never)
            })
            .collect();
        let chosen = Pick {
            choice: Choice::Setting("compact-idle-threads"),
            key: "compact-idle-threads-select",
            name: "Compact idle threads",
            options,
            current: Some(current.wire().to_owned()),
            words: None,
            sign: None,
        };
        pick(look, main, layer, chosen, |main, id| {
            let mode = Mode::ALL.into_iter().find(|mode| mode.wire() == id);
            if let Some(mode) = mode {
                main.set_idle_compaction(mode);
            }
        })
    } else {
        text(said(current))
            .key("compact-idle-threads-select")
            .role("button")
            .label("Compact idle threads")
            .aria_disabled(true)
            .font(SMALL)
            .opacity(0.5)
    };
    let reset = (current != Mode::OnReturn).then(|| {
        let reset = back_to(
            look,
            "reset-compact-idle-threads",
            "Reset compact idle threads to default",
            |main| main.set_idle_compaction(Mode::OnReturn),
        );
        if write {
            reset
        } else {
            reset.aria_disabled(true).opacity(0.5)
        }
    });
    setting_noted(
        look,
        "Compact idle threads",
        "When to compact an idle Claude thread over 200,000 tokens: after you return, just \
         before its prompt cache expires, or never. Each Claude provider can override this.",
        for_every(look, main, COMPACTION),
        reset,
        vec![control],
    )
}
