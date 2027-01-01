//! A browser tab's "more" menu, its device toolbar, and what stands there when the address turned
//! out to be a file (`PreviewMoreMenu.tsx`, `BrowserDeviceToolbar.tsx`, `PreviewFileNotShown`).
use talia_native_parts::badge::{Badge, Tone};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::values::PROFILE_WIDE;

use crate::app::notices::Notice;
use rune::{El, Icon, Tx, col, el, row, text};
use rune_kit::{Menu, MenuEntry, MenuItem, TextInput};
use talia_native_client::browser::{Tab, host};
use talia_native_client::browser_extras::{Adjust, PRESETS, Scheme, Shown, Viewport};
use talia_native_client::browser_settings::profiles;

use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::pane_view;

/// The web app's height of the device toolbar.
pub const TOOLBAR: f32 = 38.0;
const MENU: &str = "browser-more";
const DEVICES: &str = "browser-device";
/// From this width the toolbar says what its fields are.
const NAMED: f32 = 560.0;
/// Below this width its fields are as narrow as four digits allow, and the name of the preset gives
/// way: the buttons after them stay in the panel.
const LITTLE: f32 = 360.0;

fn with(app: &mut App, then: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        then(main);
    }
}

fn does(then: impl Fn(&mut Main) + 'static) -> impl Fn(&mut App) + 'static {
    move |app: &mut App| with(app, &then)
}

fn sign(
    look: &Look,
    glyph: &'static Icon,
    key: &'static str,
    label: &'static str,
    then: impl Fn(&mut Main) + 'static,
) -> El {
    IconButton::new(glyph, label)
        .size(Square::Xs)
        .icon_size(14.0)
        .build(look.paint())
        .key(key)
        .on_press(does(then))
}

/// An item of the "more" menu that closes it.
fn item(words: &'static str, key: &str, then: impl Fn(&mut Main) + 'static) -> MenuItem {
    MenuItem::new(words).key(key).on_select(does(move |main| {
        main.show_browser_menu(None);
        then(main);
    }))
}

/// The row with the zoom and its three buttons.
fn zoom(look: &Look, tab: &str, now: f64) -> El {
    let step = |key, glyph, label, inwards: Option<bool>| {
        let tab = tab.to_owned();
        sign(look, glyph, key, label, move |main| {
            main.browser_zoom(&tab, inwards);
        })
    };
    row()
        .key("browser-zoom")
        .h(30.0)
        .px(8.0)
        .gap(4.0)
        .items_center()
        .child(text("Zoom").font(SMALL).color(look.text).grow(1.0))
        .child(step(
            "browser-zoom:out",
            &icons::MINUS,
            "Zoom out",
            Some(false),
        ))
        .child(
            text(format!("{:.0}%", now * 100.0))
                .font(TINY)
                .color(look.muted)
                .min_w(40.0),
        )
        .child(step("browser-zoom:in", &icons::PLUS, "Zoom in", Some(true)))
        .child(step(
            "browser-zoom:reset",
            &icons::RESET,
            "Reset zoom",
            None,
        ))
}

/// The "more" menu of the tab, closed or open.
fn menu(look: &Look, main: &Main, tab: &Tab) -> Menu {
    let shown = &tab.shown;
    let adjust = |words, key: &str, change: Adjust| {
        let tab = tab.id.clone();
        item(words, key, move |main| main.browser_adjust(&tab, change))
    };
    let toolbar = if shown.viewport == Viewport::Fill {
        "Show device toolbar"
    } else {
        "Hide device toolbar"
    };
    let devices = tab.id.clone();
    let schemes = Scheme::ALL.iter().map(|&scheme| {
        let tab = tab.id.clone();
        MenuEntry::item(
            MenuItem::new(scheme.label())
                .key(format!("browser-scheme:{}", scheme.label()))
                .radio(shown.scheme == scheme)
                .on_select(does(move |main| {
                    main.browser_adjust(&tab, Adjust::Scheme(scheme));
                })),
        )
    });
    let mut menu = Menu::new(pane_view::way_back(main, MENU))
        .label("Preview menu")
        .open(main.browser_menu_open(&tab.id))
        .on_close(does(|main| main.show_browser_menu(None)))
        .item(adjust(
            "Hard reload",
            "browser-hard-reload",
            Adjust::HardReload,
        ))
        .item(item(toolbar, "browser-device-toggle", move |main| {
            main.toggle_browser_devices(&devices);
        }))
        .item(
            MenuItem::new("Appearance")
                .key("browser-appearance")
                .submenu(schemes.collect(), main.browser_appearance())
                .on_submenu(|app: &mut App, open: bool| {
                    with(app, |main| main.show_browser_appearance(open));
                }),
        )
        .separator()
        .custom(zoom(look, &tab.id, shown.zoom()))
        .separator();
    menu = menu.group_label(format!("Profile: {}", profile_of(main, shown)));
    menu.item(adjust(
        "Clear cookies",
        "browser-clear-cookies",
        Adjust::ClearCookies,
    ))
    .item(adjust(
        "Clear cache",
        "browser-clear-cache",
        Adjust::ClearCache,
    ))
}

/// The devices that the toolbar lists.
fn presets(main: &Main, tab: &Tab) -> Menu {
    let now = &tab.shown.viewport;
    let choose = |words: String, key: &str, on: bool, preset: Option<&'static str>| {
        let tab = tab.id.clone();
        MenuItem::new(words)
            .key(key)
            .radio(on)
            .on_select(does(move |main| {
                main.show_browser_presets(None);
                main.browser_pick_preset(&tab, preset);
            }))
    };
    let mut menu = Menu::new(pane_view::way_back(main, DEVICES))
        .label("Browser device preset")
        .open(main.browser_presets_open(&tab.id))
        .on_close(does(|main| main.show_browser_presets(None)))
        .item(choose(
            "Responsive".into(),
            "browser-preset:responsive",
            now.preset().is_none(),
            None,
        ))
        .group_label("Standard");
    for (id, name, width, height) in PRESETS {
        let on = now.preset() == Some(name);
        let item = choose(name.into(), &format!("browser-preset:{id}"), on, Some(id));
        menu = menu.item(item.shortcut(format!("{width} × {height}")));
    }
    menu
}

/// The button of the address row that opens the "more" menu.
#[must_use]
pub fn more(look: &Look, main: &Main, tab: &Tab) -> El {
    let id = tab.id.clone();
    let trigger = IconButton::new(&icons::DOTS, "Preview menu")
        .size(Square::Xs)
        .icon_size(14.0)
        .on(main.browser_menu_open(&id))
        .build(look.paint());
    menu(look, main, tab)
        .trigger(trigger)
        .on_toggle(does(move |main| {
            let open = main.browser_menu_open(&id);
            main.show_browser_menu((!open).then_some(&id));
        }))
        .build_trigger(&look.kit)
}

fn open(app: &mut App, tx: &mut Tx, url: &str) {
    if tx.open_url(url).is_err() {
        with(app, |main| {
            main.notify(Notice::error("Could not open the address in your browser."));
        });
    }
}

/// The name of the tab's profile. What has gone from the settings since has none.
fn profile_of(main: &Main, shown: &Shown) -> String {
    let made = shown.made_profile.as_ref().map(|id| {
        let mut all = profiles::all(main.device()).into_iter();
        let found = all.find(|one| one.id == *id);
        found.map_or_else(|| "Removed profile".to_owned(), |one| one.name)
    });
    made.unwrap_or_else(|| shown.profile.unwrap_or("Default").to_owned())
}

/// The profile of a tab that is not the one new tabs get.
#[must_use]
pub fn badge(look: &Look, main: &Main, tab: &Tab) -> Option<El> {
    let id = match (&tab.shown.made_profile, tab.shown.profile) {
        (Some(id), _) => id.as_str(),
        (None, Some("Incognito")) => profiles::INCOGNITO_ID,
        (None, _) => profiles::DEFAULT_ID,
    };
    (id != profiles::default_id(main.device())).then(|| {
        Badge::new(profile_of(main, &tab.shown))
            .tone(Tone::Outline)
            .cut_at(PROFILE_WIDE)
            .build(look.paint())
            .key("browser-profile")
    })
}

/// One of the two fields of the size.
fn side(look: &Look, main: &Main, width: bool, tab: &str, off: bool) -> El {
    let little = main.page.area.is_some_and(|area| area.width < LITTLE);
    let devices = main.browser_devices();
    let edit = if width {
        &devices.width
    } else {
        &devices.height
    };
    let (valid, pane) = (main.browser_size_valid(), main.pane());
    let (label, key) = if width {
        ("Viewport width", "browser-width")
    } else {
        ("Viewport height", "browser-height")
    };
    let tab = tab.to_owned();
    TextInput::new(edit)
        .label(label)
        .width(Some(if little { 46.0 } else { 58.0 }))
        .height(26.0)
        .text_style(SMALL)
        .invalid(!valid)
        .read_only(off)
        .on_edit(move |app: &mut App| {
            app.text_in(pane, |pane| Some(pane.extras.device_field(width)))
        })
        .on_submit(move |app: &mut App, _: &mut Tx| {
            with(app, |main| main.browser_apply_size(&tab));
        })
        .build(&look.kit)
        .key(key)
}

/// The row over a page that has a size of its own.
#[must_use]
pub fn toolbar(look: &Look, main: &Main, tab: &Tab) -> Option<El> {
    let now = &tab.shown.viewport;
    now.size()?;
    let devices = main.browser_devices();
    let off = devices.pending();
    let wide = main.page.area.is_some_and(|area| area.width >= NAMED);
    let named = wide.then(|| text("Dimensions").font(TINY).color(look.muted).pr(4.0));
    let trigger = Button::new(now.preset().unwrap_or("Responsive"))
        .size(Size::Xs)
        .variant(Variant::Ghost)
        .trailing(&icons::CHEVRON_DOWN)
        .on(main.browser_presets_open(&tab.id))
        .build(look.paint())
        .label("Browser device preset");
    let id = tab.id.clone();
    let preset = presets(main, tab)
        .trigger(trigger)
        .on_toggle(does(move |main| {
            let open = main.browser_presets_open(&id);
            main.show_browser_presets((!open).then_some(&id));
        }))
        .build_trigger(&look.kit)
        .min_w(0.0)
        .shrink();
    let (lock_sign, lock_words) = if devices.locked() {
        (&icons::LINK, "Unlock viewport aspect ratio")
    } else {
        (&icons::LINK_OPEN, "Lock viewport aspect ratio")
    };
    let of = |then: fn(&mut Main, &str)| {
        let tab = tab.id.clone();
        move |main: &mut Main| then(main, &tab)
    };
    let lock = sign(
        look,
        lock_sign,
        "browser-lock",
        lock_words,
        of(Main::lock_browser_shape),
    )
    .a11y_selected(devices.locked());
    let left = tab.id.clone();
    Some(
        row()
            .key("browser-devices")
            // Leaving the toolbar applies what was typed.
            .on_focus_within_change(move |app: &mut App, within: bool, _: &mut Tx| {
                if !within {
                    with(app, |main| main.browser_apply_size(&left));
                }
            })
            .role("toolbar")
            .label("Browser device toolbar")
            .h(TOOLBAR)
            .px(6.0)
            .gap(2.0)
            .items_center()
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
            .children(named)
            .child(preset)
            .child(side(look, main, true, &tab.id, off))
            .child(text("×").font(TINY).color(look.muted))
            .child(side(look, main, false, &tab.id, off))
            .child(lock)
            .child(sign(
                look,
                &icons::ROTATE,
                "browser-rotate",
                "Rotate viewport",
                of(Main::rotate_browser_page),
            ))
            .child(el().grow(1.0))
            .child(sign(
                look,
                &icons::CLOSE,
                "browser-devices:close",
                "Close device toolbar",
                of(Main::close_browser_devices),
            )),
    )
}

/// The menus of the pane's page, over everything.
pub fn menus(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(tab) = main
        .page
        .live
        .as_ref()
        .and_then(|live| main.browser_tab(&live.tab))
    else {
        return;
    };
    let look = app.look(dark);
    menu(look, main, tab).build_overlay(&look.kit, layer);
    presets(main, tab).build_overlay(&look.kit, layer);
}

/// The address was a file: it was downloaded instead of shown.
#[must_use]
pub fn not_shown(look: &Look, tab: &Tab, can_save: bool) -> Option<El> {
    let (id, name) = tab.shown.download.clone()?;
    tab.failure.as_ref()?;
    let from = host(&tab.url).unwrap_or_else(|| tab.url.clone());
    let url = tab.url.clone();
    let outside = Button::new("Open in browser")
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| open(app, tx, &url))
        .key("browser-file:open");
    let tab = tab.id.clone();
    let save = can_save.then(|| {
        let name = name.clone();
        Button::new("Download")
            .variant(Variant::Default)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(move |app: &mut App| {
                let Some(folder) = app.downloads.clone() else {
                    return;
                };
                with(app, |main| {
                    main.save_browser_file(&tab, &id, &name, &folder);
                });
            })
            .key("browser-file:download")
    });
    Some(
        col()
            .key("browser-notice")
            .role("status")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .center()
            .gap(8.0)
            .px(24.0)
            .fill(look.panel)
            .child(
                text("This file can’t be shown here")
                    .font(TITLE)
                    .color(look.text)
                    .wrap(),
            )
            .child(
                text(format!("{name} from {from} was downloaded instead."))
                    .font(SMALL)
                    .color(look.muted)
                    .wrap(),
            )
            .child(row().gap(8.0).child(outside).children(save)),
    )
}
