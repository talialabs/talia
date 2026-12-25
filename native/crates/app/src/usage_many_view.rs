//! The header's choice of machines (`UsageEnvironmentFilter`).

use rune::{El, col, icon, row, text};
use rune_kit::{Menu, MenuItem};

use crate::app::usage::Metric;
use crate::app::usage_many::{Status, Together};
use crate::app::{App, Main, pins};
use crate::icons;
use crate::look::{Look, SMALL};
use crate::pin_view::pin;

/// "All environments", and the list that says which of them the page counts.
pub fn filter(look: &Look, main: &Main, together: &Together, layer: &mut Vec<El>) -> El {
    let many = main.usage.many();
    let all = many.all_chosen();
    let chosen: Vec<_> = together.machines.iter().filter(|one| one.2).collect();
    let words = match chosen.as_slice() {
        _ if all => "All environments".to_owned(),
        [one] => one.1.clone(),
        several => format!("{} environments", several.len()),
    };
    // Limits are those of the providers: a scan of transcripts says nothing about them.
    let status = main.usage.metric != Metric::Limits;
    let trouble = status
        && chosen
            .iter()
            .any(|one| matches!(one.3, Status::Unavailable | Status::UpdateRequired));
    let trigger = row()
        .key("usage-machines-trigger")
        .h(28.0)
        .px(8.0)
        .gap(4.0)
        .items_center()
        .radius(7.0)
        .role("button")
        .focusable(true)
        .label(if trouble {
            format!("{words}, some environments could not report usage")
        } else {
            words.clone()
        })
        .hover_fill(look.hover)
        .child(text(words).font(SMALL).color(look.muted).truncate())
        .child(if trouble {
            icon(&icons::WARNING, 14.0).color(look.failed)
        } else {
            icon(&icons::CHEVRON_DOWN, 14.0).color(look.faint)
        });
    let mut menu = Menu::new("usage-machines")
        .label("Environments")
        .trigger(trigger)
        .open(many.open())
        .item(
            MenuItem::new("All environments")
                .key("usage-machines-all")
                .checked(all)
                .close_on_select(false)
                .on_select(move |app: &mut App| app.choose_all_usage_machines(!all)),
        )
        .separator();
    for (at, (id, label, on, state, pinned)) in together.machines.iter().enumerate() {
        if pins::boundary(together.machines.iter().map(|row| row.4), at) {
            menu = menu.separator_keyed("usage-machines-pinned");
        }
        let id = id.clone();
        let mut item = MenuItem::new(label.as_str())
            .key(format!("usage-machine-{id}"))
            .checked(*on)
            .close_on_select(false)
            .lead(pin(look, format!("usage-pin-{id}"), &id, label, *pinned));
        if status {
            item = item.shortcut(state.words());
        }
        menu = menu.item(item.on_select(move |app: &mut App| app.toggle_usage_machine(&id)));
    }
    // The prices are those of the chosen environments.
    let menu = menu.separator_keyed("usage-machines-prices").item(
        MenuItem::new("Edit prices")
            .key("usage-prices-open")
            .icon(&icons::SLIDERS)
            .on_select(|app: &mut App| {
                app.open_usage_machines(false);
                if let Some(main) = app.main_mut() {
                    main.open_prices(None);
                }
            }),
    );
    let trigger = menu
        .on_toggle(|app: &mut App| {
            let open = app.main().is_some_and(|main| !main.usage.many().open());
            app.open_usage_machines(open);
        })
        .on_close(|app: &mut App| app.open_usage_machines(false))
        .build(&look.kit, layer);
    col().child(trigger)
}
