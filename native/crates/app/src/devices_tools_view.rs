//! The tools of the shown device: their buttons beside the screen, and the panel of the web app's
//! `DeviceToolsPanel`, beside the device where there is room and over it where there is not.

use rune::{El, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Menu, MenuItem, Select, SelectOption, TextInput};
use talia_native_client::devices::tools::{self, Action, Decision, Named, Toggle};
use talia_native_client::devices::{Device, HostKind, Platform, Service, Status};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::devices_tools::{Line, Open, Shown};
use crate::app::{App, Main, PaneId};
use crate::devices_view::{sign, trigger};
use crate::floats::Floats as _;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::{icons, settings_page};

/// A text of a pane's tools.
type TextOf = fn(&mut Shown) -> &mut TextEdit;

const PANEL: f32 = 288.0;
/// From this width on the panel is beside the device, not over it.
const BESIDE: f32 = 700.0;

/// The room of the device and its tools, as it was last laid out.
pub(crate) fn measured(app: &mut App, rect: [f32; 4], _: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.device.tools.width = rect[2];
    }
}

fn toggle(app: &mut App, which: Open) {
    if let Some(main) = app.main_mut() {
        main.devices.menu = None;
        main.device.tools.menu = (main.device.tools.menu != Some(which)).then_some(which);
    }
}

fn close_menu(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.device.tools.menu = None;
    }
}

/// A thing done to the device from a press.
fn act(app: &mut App, action: Action) {
    if let Some(main) = app.main_mut() {
        main.device.tools.menu = None;
        main.device_act(action);
    }
}

/// An emulator says nothing of which way it stands, so both ways are offered.
pub(crate) fn turn(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let name = "Rotate device";
    if main.device_tools_disabled() {
        return sign(look, "device:rotate", name, &icons::TURN, true, |_, _| {});
    }
    let choose = |words: &'static str, way: &'static str| {
        MenuItem::new(words)
            .key(format!("device-turn:{words}"))
            .on_select(move |app: &mut App| act(app, Action::Orientation(way)))
    };
    Menu::new("device-turn-menu")
        .label(name)
        .trigger(trigger(look, "device:rotate", name, &icons::TURN))
        .open(main.device.tools.menu == Some(Open::Turn))
        .on_toggle(|app: &mut App| toggle(app, Open::Turn))
        .on_close(close_menu)
        .item(choose("Portrait", "portrait"))
        .item(choose("Landscape", "landscape_left"))
        .build(&look.kit, layer)
}

/// Light or dark, the text size and the panel, where the device's machine runs commands.
pub(crate) fn rail(look: &Look, main: &Main, kind: HostKind, layer: &mut Vec<El>) -> Vec<El> {
    if !kind.runs_commands() {
        return Vec::new();
    }
    let detail = main.device.tools.reading.detail.as_ref();
    let disabled = main.device_tools_disabled();
    let dark = detail.and_then(|detail| detail.dark);
    let (name, picture) = if dark == Some(true) {
        ("Switch device to light mode", &icons::SUN)
    } else {
        ("Switch device to dark mode", &icons::MOON)
    };
    let next = dark != Some(true);
    let appearance = sign(
        look,
        "device:appearance",
        name,
        picture,
        disabled || dark.is_none(),
        move |app: &mut App, _: &mut Tx| act(app, Action::Appearance { dark: next }),
    );
    let divider = el().w(20.0).h(1.0).fill(look.line).key("device:divider");
    let panel = main.device.tools.panel;
    let tools = sign(
        look,
        "device:tools",
        "Device tools",
        &icons::SLIDERS,
        false,
        |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.toggle_device_panel();
            }
        },
    )
    .a11y_selected(panel);
    let tools = if panel { tools.fill(look.hover) } else { tools };
    vec![divider, appearance, size_menu(look, main, layer), tools]
}

fn size_menu(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let name = "Device text size";
    let detail = main.device.tools.reading.detail.as_ref();
    let size = detail.and_then(|detail| detail.text_size);
    if main.device_tools_disabled() || size.is_none() {
        return sign(
            look,
            "device:text",
            name,
            &icons::TEXT_SIZE,
            true,
            |_, _| {},
        );
    }
    let mut menu = Menu::new("device-text-menu")
        .label(name)
        .trigger(trigger(look, "device:text", name, &icons::TEXT_SIZE))
        .open(main.device.tools.menu == Some(Open::RailSize))
        .on_toggle(|app: &mut App| toggle(app, Open::RailSize))
        .on_close(close_menu);
    for &(value, label) in tools::TEXT_SIZES {
        menu = menu.item(
            MenuItem::new(label)
                .key(format!("device-text:{value}"))
                .radio(size == Some(value))
                .on_select(move |app: &mut App| act(app, Action::TextSize(value))),
        );
    }
    menu.build(&look.kit, layer)
}

/// What failed, above the device while the panel is closed.
pub(crate) fn error(look: &Look, main: &Main) -> Option<El> {
    let words = main.device_tools_error()?;
    (!main.device.tools.panel).then(|| failed(look, words))
}

fn failed(look: &Look, words: &str) -> El {
    text(words.to_owned())
        .font(TINY)
        .color(look.failed)
        .wrap()
        .w_full()
        .px(12.0)
        .py(6.0)
        .role("alert")
        .label(words.to_owned())
}

pub(crate) fn panel(
    look: &Look,
    main: &Main,
    service: &Service,
    device: &Device,
    layer: &mut Vec<El>,
) -> Option<El> {
    let state = &main.device.tools;
    if !state.panel || state.target.as_ref() != Some(&device.target()) {
        return None;
    }
    let ios = device.platform == Platform::Ios;
    let disabled = main.device_tools_disabled();
    let detail = state.reading.detail.as_ref();
    let mut body = Vec::new();
    if let Some(words) = main.device_tools_error() {
        body.push(failed(look, words));
    } else if detail.is_none() {
        let words = "Reading device settings…";
        body.push(
            text(words)
                .font(TINY)
                .color(look.muted)
                .px(12.0)
                .py(10.0)
                .role("status"),
        );
    }
    if let Some(words) = diagnostics(service, &device.host) {
        let words = text(words.to_owned()).font(TINY).color(look.muted).wrap();
        body.push(section(look, "Host diagnostics", vec![words]));
    }

    body.push(app_section(look, main, ios));

    let appearance = |dark: bool, words: &'static str| {
        let on = detail.and_then(|detail| detail.dark) == Some(dark);
        let key = format!("device-appearance:{words}");
        segment(look, key, words, on, disabled, move |app| {
            act(app, Action::Appearance { dark });
        })
    };
    let mut settings = vec![
        line(
            look,
            "Appearance",
            row()
                .gap(2.0)
                .role("radiogroup")
                .label("Appearance")
                .child(appearance(false, "Light"))
                .child(appearance(true, "Dark")),
        ),
        line(
            look,
            "Text size",
            choice(
                look,
                state.menu,
                Choice {
                    open: Open::Size,
                    key: "device-size",
                    name: "Text size",
                    options: tools::TEXT_SIZES,
                    current: detail.and_then(|detail| detail.text_size),
                    empty: "Unknown",
                    disabled,
                },
                layer,
                |main, value| main.device_act(Action::TextSize(value)),
            ),
        ),
    ];
    if ios {
        settings.push(line(look, "Liquid Glass", glass(look, main)));
        settings.push(line(
            look,
            "Color filter",
            choice(
                look,
                state.menu,
                Choice {
                    open: Open::Filter,
                    key: "device-filter",
                    name: "Color filter",
                    options: tools::COLOR_FILTERS,
                    current: detail.and_then(|detail| detail.color_filter),
                    empty: "Unknown",
                    disabled,
                },
                layer,
                |main, value| main.device_act(Action::ColorFilter(value)),
            ),
        ));
    } else {
        settings.push(line(
            look,
            "Orientation",
            choice(
                look,
                state.menu,
                Choice {
                    open: Open::Orientation,
                    key: "device-orientation",
                    name: "Orientation",
                    options: tools::ORIENTATIONS,
                    current: None,
                    empty: "Rotate to…",
                    disabled,
                },
                layer,
                |main, value| main.device_act(Action::Orientation(value)),
            ),
        ));
    }
    for &one in Toggle::of(device.platform) {
        let on = detail.and_then(|detail| detail.toggle(one));
        settings.push(line(look, one.name(), switch(look, main, one, on)));
    }
    let title = if ios { "Simulator" } else { "Emulator" };
    body.push(section(look, title, settings));
    let frames = frames_switch(look, main);
    body.push(section(look, "Accessibility", vec![frames]));
    body.push(location(look, main, device.platform, layer));
    body.push(rights(look, main, device.platform, layer));
    if ios {
        body.push(push(look, main));
        body.push(log(look, main));
    }

    let mut head = row()
        .h(36.0)
        .w_full()
        .px(12.0)
        .gap(8.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(text("Tools").font(SMALL_MEDIUM).color(look.text));
    if main.device_tools_pending() {
        head = head.child(text("Working…").font(TINY).color(look.muted).role("status"));
    }
    let close = sign(
        look,
        "device-tools-close",
        "Close tools",
        &icons::CLOSE,
        false,
        |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.toggle_device_panel();
            }
        },
    );
    let head = head.child(el().grow(1.0)).child(close);
    let panel = col()
        .key("device-tools")
        .surface("group")
        .label("Tools")
        .fill(look.card)
        .border_sides([0.0, 0.0, 0.0, 1.0], look.line)
        .child(head)
        .child(
            col()
                .key("device-tools-body")
                .grow(1.0)
                .w_full()
                .min_h(0.0)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .children(body),
        );
    Some(if state.width >= BESIDE {
        panel.w(PANEL).h_full()
    } else {
        let wide = state.width.min(PANEL);
        panel
            .absolute((state.width - wide).max(0.0), 0.0)
            .w(wide)
            .h_full()
    })
}

/// What the device's machine says is amiss while its devices are listed.
fn diagnostics<'a>(service: &'a Service, host: &str) -> Option<&'a str> {
    let state = service.host_states.get(host)?;
    let local = service.host(host)?.kind == HostKind::Local;
    let own = service.detail.as_ref().filter(|_| local);
    let detail = state.detail.as_ref().or(own)?;
    (state.status == Status::Ready).then_some(detail)
}

fn section(look: &Look, title: &'static str, children: Vec<El>) -> El {
    col()
        .key(format!("device-section:{title}"))
        .w_full()
        .gap(8.0)
        .px(12.0)
        .py(10.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(text(title).font(TITLE).color(look.section))
        .children(children)
}

fn line(look: &Look, label: &'static str, control: El) -> El {
    row()
        .w_full()
        .min_h(28.0)
        .gap(12.0)
        .items_center()
        .justify_between()
        .child(text(label).font(TINY).color(look.muted))
        .child(control)
}

struct Choice {
    open: Open,
    key: &'static str,
    name: &'static str,
    options: &'static [Named],
    current: Option<&'static str>,
    empty: &'static str,
    disabled: bool,
}

fn choice(
    look: &Look,
    open: Option<Open>,
    choice: Choice,
    layer: &mut Vec<El>,
    then: impl Fn(&mut Main, &'static str) + Clone + 'static,
) -> El {
    let options: Vec<SelectOption> = (choice.options.iter())
        .map(|&(value, label)| SelectOption::new(value, label))
        .collect();
    let which = choice.open;
    let list = choice.options;
    let mut select = Select::options(choice.key, options)
        .label(choice.name)
        .placeholder(choice.empty)
        .current(choice.current)
        .open(open == Some(which) && !choice.disabled)
        .on_toggle(move |app: &mut App| toggle(app, which))
        .on_close(close_menu)
        .on_choose(move |app: &mut App, id, _| {
            let value = list.iter().find(|one| one.0 == id).map(|one| one.0);
            if let (Some(main), Some(value)) = (app.main_mut(), value) {
                main.device.tools.menu = None;
                // The one that is already so is not asked for again.
                if choice.current != Some(value) {
                    then(main, value);
                }
            }
        });
    if choice.disabled {
        select = select.state(rune_kit::State::Disabled);
    }
    select.build(&look.kit, layer)
}

fn input(
    edit: &TextEdit,
    name: &str,
    placeholder: &str,
    disabled: bool,
    (pane, of): (PaneId, TextOf),
) -> TextInput {
    TextInput::new(edit)
        .label(name)
        .placeholder(placeholder)
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .read_only(disabled)
        .on_edit(move |app: &mut App| app.text_in(pane, |pane| Some(of(&mut pane.device.tools))))
}

/// A field in the room it has, faded while it takes nothing.
fn held(field: El, disabled: bool) -> El {
    let field = if disabled { field.opacity(0.5) } else { field };
    col().grow(1.0).min_w(0.0).child(field)
}

fn field(
    look: &Look,
    edit: &TextEdit,
    (key, name): (&'static str, &str),
    placeholder: &str,
    disabled: bool,
    (pane, of): (PaneId, TextOf),
) -> El {
    let field = input(edit, name, placeholder, disabled, (pane, of))
        .build(&look.kit)
        .key(key);
    held(field, disabled)
}

fn button(
    look: &Look,
    key: &'static str,
    words: &'static str,
    variant: Variant,
    disabled: bool,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(words)
        .variant(variant)
        .size(Size::Xs)
        .disabled(disabled)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
        .key(key)
}

fn frames_switch(look: &Look, main: &Main) -> El {
    let name = "Overlay element frames";
    let on = main.device.tools.overlay;
    let switch = settings_page::switch(look, on)
        .key("device-switch:frames")
        .label(name)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_device_overlay();
            }
        });
    line(look, name, switch)
}

/// The frames of the elements, over a screen of this size.
pub(crate) fn overlay(look: &Look, main: &Main, wide: f32, high: f32) -> Option<El> {
    let elements = &main.device.tools.elements;
    if elements.is_empty() {
        return None;
    }
    #[expect(clippy::cast_possible_truncation, reason = "parts of a screen")]
    let frames = elements.iter().enumerate().map(|(index, one)| {
        let (x, y) = (one.x as f32 * wide, one.y as f32 * high);
        let (w, h) = (one.width as f32 * wide, one.height as f32 * high);
        let name = if one.label.is_empty() {
            &one.role
        } else {
            &one.label
        };
        let words = text(name.clone())
            .font(TINY)
            .color(look.window)
            .truncate()
            .px(2.0)
            .fill(look.working);
        el().key(format!("device-frame:{index}:{}", one.id))
            .role("img")
            .label(name.clone())
            .absolute(x, y)
            .size(w, h)
            .radius(2.0)
            .border(1.0, look.working)
            .child(words.absolute(0.0, -14.0).max_w(w))
    });
    Some(el().absolute(0.0, 0.0).w(wide).h(high).children(frames))
}

fn log(look: &Look, main: &Main) -> El {
    let open = main.device.tools.log_open;
    let head = row()
        .key("device-log")
        .role("button")
        .focusable(true)
        .label("Event log")
        .expanded(open)
        .w_full()
        .items_center()
        .justify_between()
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_device_log();
            }
        })
        .child(text("Event log").font(TITLE).color(look.section))
        .child(icon(&icons::CHEVRON_DOWN, 14.0).color(look.muted));
    let mut body = col()
        .key("device-section:Event log")
        .w_full()
        .gap(6.0)
        .px(12.0)
        .py(10.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(head);
    if !open {
        return body;
    }
    let entries = &main.device.tools.log;
    if entries.is_empty() {
        let words = text("No events yet.").font(TINY).color(look.muted);
        return body.child(words);
    }
    let lines = entries.iter().map(|entry| {
        let time = entry.timestamp.get(11..19).unwrap_or_default();
        row()
            .key(format!("device-event:{}", entry.id))
            .w_full()
            .gap(8.0)
            .child(text(time.to_owned()).font(TINY).color(look.muted))
            .child(
                text(entry.summary.clone())
                    .font(TINY)
                    .color(look.text)
                    .truncate()
                    .min_w(0.0),
            )
    });
    let list = col()
        .key("device-log-lines")
        .w_full()
        .max_h(256.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .children(lines);
    body = body.child(list);
    body
}

fn app_section(look: &Look, main: &Main, ios: bool) -> El {
    let state = &main.device.tools;
    let disabled = main.device_tools_disabled();
    let front = main.device_front_app();
    let shown = text(front.unwrap_or("-").to_owned())
        .font(SMALL)
        .color(look.text)
        .truncate()
        .min_w(0.0);
    let mut children = vec![line(look, "Foreground", shown)];
    if let Some(app) = front {
        let act = |key, words, action: Action| {
            let neutral = Variant::Secondary;
            button(look, key, words, neutral, disabled, move |main| {
                main.device_act(action.clone());
            })
        };
        let end = Action::Terminate(app.to_owned());
        let again = Action::Launch(app.to_owned());
        children.push(
            row()
                .key("device-front-actions")
                .gap(6.0)
                .child(act("device-terminate", "Terminate", end))
                .child(act("device-relaunch", "Relaunch", again)),
        );
    }
    let launch = if ios {
        "Bundle ID to launch"
    } else {
        "Package name to launch"
    };
    children.push(submit(
        look,
        main,
        &state.url,
        ("device-url", "https://… or myapp://"),
        ("device-open-url", "Open"),
        Line::Url,
        |tools| &mut tools.url,
    ));
    children.push(submit(
        look,
        main,
        &state.launch,
        ("device-launch-id", launch),
        ("device-launch", "Launch"),
        Line::Launch,
        |tools| &mut tools.launch,
    ));
    section(look, "App", children)
}

fn push(look: &Look, main: &Main) -> El {
    let mut children = vec![submit(
        look,
        main,
        &main.device.tools.push,
        ("device-alert", "Alert text"),
        ("device-push", "Send"),
        Line::Push,
        |tools| &mut tools.push,
    )];
    if main.device_front_app().is_none() {
        let words = text("Open an app first.").font(TINY).color(look.muted);
        children.push(words);
    }
    section(look, "Push notification", children)
}

/// A field with a button that sends what it says; Return does the same.
fn submit(
    look: &Look,
    main: &Main,
    edit: &TextEdit,
    (key, placeholder): (&'static str, &str),
    (press, words): (&'static str, &'static str),
    line: Line,
    of: TextOf,
) -> El {
    let disabled =
        main.device_tools_disabled() || (line == Line::Push && main.device_front_app().is_none());
    let field = input(edit, placeholder, placeholder, disabled, (main.pane(), of))
        .on_submit(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.device_send(line);
            }
        })
        .build(&look.kit)
        .key(key);
    let none = disabled || main.device_line(line).is_none();
    let neutral = Variant::Secondary;
    let send = button(look, press, words, neutral, none, move |main| {
        main.device_send(line);
    });
    // By key: the buttons for the app in front come and go above it.
    row()
        .key(format!("{key}-row"))
        .w_full()
        .gap(6.0)
        .items_center()
        .child(held(field, disabled))
        .child(send)
}

fn glass(look: &Look, main: &Main) -> El {
    let detail = main.device.tools.reading.detail.as_ref();
    let current = detail.and_then(|detail| detail.liquid_glass);
    let disabled = main.device_tools_disabled() || current.is_none();
    let styles = tools::LIQUID_GLASS.iter().map(|&(value, words)| {
        let key = format!("device-glass:{value}");
        let on = current == Some(value);
        segment(look, key, words, on, disabled, move |app| {
            act(app, Action::LiquidGlass(value));
        })
    });
    row()
        .gap(2.0)
        .role("radiogroup")
        .label("Liquid Glass")
        .children(styles)
}

fn switch(look: &Look, main: &Main, which: Toggle, on: Option<bool>) -> El {
    let checked = on == Some(true);
    let switch = settings_page::switch(look, checked)
        .key(format!("device-switch:{}", which.name()))
        .label(which.name());
    if main.device_tools_disabled() || on.is_none() {
        return switch.aria_disabled(true).opacity(0.5);
    }
    switch.on_press(move |app: &mut App| {
        let action = Action::Toggle {
            setting: which,
            on: !checked,
        };
        act(app, action);
    })
}

/// One of a row of choices that are all in sight.
fn segment(
    look: &Look,
    key: String,
    words: &'static str,
    on: bool,
    disabled: bool,
    press: impl Fn(&mut App) + 'static,
) -> El {
    let one = el()
        .key(key)
        .role("radio")
        .label(words)
        .checked(on)
        .px(10.0)
        .h(24.0)
        .center()
        .radius(6.0)
        .child(text(words).font(SMALL).color(look.text));
    let one = if on { one.fill(look.hover) } else { one };
    if disabled {
        return one.aria_disabled(true).opacity(0.5);
    }
    one.focusable(true).hover_fill(look.hover).on_press(press)
}

fn location(look: &Look, main: &Main, platform: Platform, layer: &mut Vec<El>) -> El {
    let state = &main.device.tools;
    let disabled = main.device_tools_disabled();
    let valid = tools::location(&state.latitude.text, &state.longitude.text).is_some();
    let fields = row()
        .w_full()
        .gap(6.0)
        .child(field(
            look,
            &state.latitude,
            ("device-latitude", "Latitude"),
            "Latitude",
            disabled,
            (main.pane(), |tools| &mut tools.latitude),
        ))
        .child(field(
            look,
            &state.longitude,
            ("device-longitude", "Longitude"),
            "Longitude",
            disabled,
            (main.pane(), |tools| &mut tools.longitude),
        ));
    let presets: Vec<SelectOption> = (tools::PRESETS.iter())
        .map(|one| SelectOption::new(one.0, one.0))
        .collect();
    let mut preset = Select::options("device-preset", presets)
        .label("Location preset")
        .placeholder("Preset…")
        .current(None)
        .open(state.menu == Some(Open::Preset) && !disabled)
        .on_toggle(|app: &mut App| toggle(app, Open::Preset))
        .on_close(close_menu)
        .on_choose(|app: &mut App, name, _| {
            if let Some(main) = app.main_mut() {
                main.device.tools.menu = None;
                main.device_preset(name);
            }
        });
    if disabled {
        preset = preset.state(rune_kit::State::Disabled);
    }
    let mut actions = row()
        .gap(6.0)
        .items_center()
        .child(preset.build(&look.kit, layer))
        .child(button(
            look,
            "device-locate",
            "Set",
            Variant::Secondary,
            disabled || !valid,
            Main::device_locate,
        ));
    if platform == Platform::Ios {
        actions = actions.child(button(
            look,
            "device-unlocate",
            "Clear",
            Variant::Ghost,
            disabled,
            move |main| main.device_forget_location(platform),
        ));
    }
    section(look, "Location", vec![fields, actions])
}

fn rights(look: &Look, main: &Main, platform: Platform, layer: &mut Vec<El>) -> El {
    let state = &main.device.tools;
    let disabled = main.device_tools_disabled();
    let front = state
        .reading
        .detail
        .as_ref()
        .and_then(|one| one.app.as_deref());
    let app = field(
        look,
        &state.app,
        ("device-app", "App ID"),
        front.unwrap_or("App ID"),
        disabled,
        (main.pane(), |tools| &mut tools.app),
    );
    let kind = choice(
        look,
        state.menu,
        Choice {
            open: Open::Permission,
            key: "device-permission",
            name: "Permission",
            options: tools::permissions(platform),
            current: Some(state.permission),
            empty: "Unknown",
            disabled,
        },
        layer,
        |main, value| main.device.tools.permission = value,
    );
    let none = disabled || main.device_right_app().is_none();
    let decide = |key, words, variant, decision| {
        button(look, key, words, variant, none, move |main| {
            main.device_right(decision);
        })
    };
    let neutral = Variant::Secondary;
    let mut actions = row()
        .gap(6.0)
        .items_center()
        .child(decide("device-grant", "Grant", neutral, Decision::Grant))
        .child(decide("device-revoke", "Revoke", neutral, Decision::Revoke));
    if platform == Platform::Ios {
        let ghost = Variant::Ghost;
        actions = actions.child(decide("device-reset", "Reset", ghost, Decision::Reset));
    }
    section(
        look,
        "Permissions",
        vec![row().w_full().child(app), row().child(kind), actions],
    )
}
