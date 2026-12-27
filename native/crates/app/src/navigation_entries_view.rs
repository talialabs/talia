//! "Navigation entries" on the page General: which pages have a button in the bottom row of the
//! sidebar (`SidebarNavigationSettings.tsx`).

use rune::El;
use rune_kit::{Menu, MenuItem, Placement};
use talia_native_client::navigation_entries::ID;
use talia_native_parts::button::{Button, Variant};

use crate::app::settings::Choice;
use crate::app::{App, Main};
use crate::icons;
use crate::look::Look;
use crate::pages_view;
use crate::preferences_view::marked;
use crate::settings_page::{reset, setting};

pub(crate) fn row(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let entries: Vec<_> = pages_view::entries(main).collect();
    let total = entries.len();
    let on = { entries.iter() }
        .filter(|&&page| !main.hides_entry(page))
        .count();
    let back = (on < total).then(|| {
        reset(
            look,
            "reset-navigation-entries",
            "Show all navigation entries",
            Main::show_all_entries,
        )
    });
    let button = Button::new(format!("{on} of {total} on"))
        .variant(Variant::Outline)
        .trailing(&icons::CHEVRON_DOWN)
        .icon_size(12.0)
        .build(look.paint())
        .label(format!("Navigation entries: {on} of {total} on"));
    let choice = Choice::Setting(ID);
    let mut menu = Menu::new("navigation-entries-menu")
        .label("Navigation entries")
        .trigger(button)
        .placement(Placement::BottomEnd)
        .open(main.choosing() == Some(choice))
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_choice(choice);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
            }
        });
    for page in entries {
        let item = MenuItem::new(page.title())
            .key(format!("navigation-entry:{}", page.title()))
            .icon(pages_view::sign(page))
            .checked(!main.hides_entry(page))
            .close_on_select(false)
            .on_select(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    let hidden = main.hides_entry(page);
                    main.hide_entry(page, !hidden);
                }
            });
        menu = menu.item(item);
    }
    let drawn = setting(
        look,
        "Navigation entries",
        "Choose which links appear in the sidebar. Settings always stays visible. Saved on this \
         device.",
        back,
        vec![menu.build(&look.kit, layer)],
    );
    marked(look, main, ID, drawn)
}
