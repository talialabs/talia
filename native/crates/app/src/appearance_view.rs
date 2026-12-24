//! Fonts, sizes, themes, contrast, the width of the conversation: what is drawn, on the page
//! Appearance under the choice of light and dark (`AppearanceSettingsPanel.tsx`,
//! `TypographySettings.tsx`).

use rune::{El, col, el, icon, row, text};
use rune_kit::{Menu, Placement, Select, SelectOption, Slider};
use serde_json::{Value, json};
use talia_native_client::appearance::{
    self, CHAT_WIDTH, CONTRAST, CONTRAST_RANGE, CONTRAST_STEP, FONT_SMOOTHING, Face,
    HTML_PREVIEW_WIDTH, PANEL_ANIMATION, PANEL_ANIMATION_RANGE, PANEL_ANIMATION_STEP, SEPARATE,
    Width,
};
use talia_native_client::layout_prefs::SHARED_WIDTH;
use talia_native_client::preferences::{Device, HIDE_WINDOW_CONTROLS};

use crate::app::appearance::Open;
use crate::app::{App, Main};
use crate::details_card_view::items_menu;
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::motion_preview;
use crate::preferences_view::{marked, section};
use crate::row_layout_view;
use crate::settings_page::{card, heading, setting, switch};
use crate::style_view;
use crate::themes_view;

/// Under the choice of light and dark.
pub(crate) fn page(look: &Look, app: &App, main: &Main, column: f32, layer: &mut Vec<El>) -> El {
    let mut rows = vec![
        marked(
            look,
            main,
            "setting-appearance-contrast",
            contrast(look, main),
        ),
        marked(
            look,
            main,
            "shared-panel-width",
            shared_width(look, main.device()),
        ),
        marked(look, main, "chat-width", width(look, main, layer)),
        marked(
            look,
            main,
            "html-preview-width",
            preview_width(look, main, layer),
        ),
        marked(
            look,
            main,
            "thread-details-items",
            thread_details(look, main, layer),
        ),
    ];
    // As the web app: only a Mac has these buttons in the window.
    if cfg!(target_os = "macos") {
        let row = hide_window_controls(look, main.device());
        rows.insert(1, marked(look, main, "hide-window-controls", row));
    }
    let interface = section(look, main, layer, "appearance", "Interface", rows);
    let motion = col()
        .key("appearance-motion")
        .gap(10.0)
        .child(heading(look, "Motion"))
        .child(card(
            look,
            vec![marked(
                look,
                main,
                "panel-animations",
                panel_animations(look, main),
            )],
        ));
    // A search can lead to a font that only shows with fonts of their own.
    let apart = appearance::separate(main.device())
        || matches!(main.marked_setting(), Some("prompt-font" | "terminal-font"));
    let mut fonts = vec![font(look, main, layer, Face::Interface, apart)];
    if apart {
        fonts.push(font(look, main, layer, Face::Prompt, apart));
    }
    fonts.push(font(look, main, layer, Face::Code, apart));
    if apart {
        fonts.push(font(look, main, layer, Face::Terminal, apart));
    }
    fonts.push(marked(look, main, "word-wrap", word_wrap(look, app)));
    let unfolded = main.typography_unfolded()
        || matches!(
            main.marked_setting(),
            Some("separate-fonts" | "font-smoothing")
        );
    fonts.push(advanced(look, unfolded));
    if unfolded {
        let row = separate_fonts(look, main.device());
        fonts.push(marked(look, main, "separate-fonts", row));
        // As the web app: only a Mac has a smoothing of its own to leave.
        if cfg!(target_os = "macos") {
            let row = font_smoothing(look, main.device());
            fonts.push(marked(look, main, "font-smoothing", row));
        }
    }
    let typography = col()
        .key("appearance-typography")
        .gap(10.0)
        .child(heading(look, "Typography"))
        .child(card(look, fonts));
    col()
        .key("appearance-more")
        .gap(16.0)
        .child(marked(
            look,
            main,
            "theme",
            themes_view::section(look, main, column),
        ))
        .child(marked(
            look,
            main,
            "surface-style",
            style_view::section(look, main, column),
        ))
        .child(interface)
        .child(motion)
        .child(typography)
        .child(row_layout_view::settings(look, app, main))
}

/// The arrow that takes a choice back.
pub(crate) fn back(look: &Look, key: &str, name: &str, press: impl Fn(&mut App) + 'static) -> El {
    el().key(format!("reset-{key}"))
        .size(20.0, 20.0)
        .radius(5.0)
        .center()
        .role("button")
        .focusable(true)
        .label(name)
        .help(name)
        .hover_fill(look.hover)
        .child(icon(&icons::RESET, 12.0).color(look.muted))
        .on_press(press)
}

fn contrast(look: &Look, main: &Main) -> El {
    let value = appearance::contrast(main.device());
    let (low, high, normal) = CONTRAST_RANGE;
    let said = if value == normal {
        "Normal".to_owned()
    } else {
        format!("{value}%")
    };
    let reset = (value != normal).then(|| {
        back(look, "contrast", "Reset contrast to default", |app| {
            app.set_look(CONTRAST, Value::Null);
        })
    });
    let slider = Slider::new("contrast", f32::from(value))
        .range(f32::from(low)..=f32::from(high))
        .step(f32::from(CONTRAST_STEP))
        .label("Contrast")
        .hide_label()
        .width(160.0)
        .value_text(said.clone())
        .on_change(|app: &mut App, value: f32, _| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "the slider's range"
            )]
            app.set_look(CONTRAST, json!(value.round() as u16));
        })
        .build(&look.kit);
    let said = el().w(52.0).child(text(said).font(TINY).color(look.muted));
    setting(
        look,
        "Contrast",
        "Adjust the contrast of colors and borders across the interface.",
        reset,
        vec![row().gap(8.0).items_center().child(slider).child(said)],
    )
}

/// "Thread details": how much of the card is on, and the card's own menu behind it.
fn thread_details(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let items = main.details_items();
    let on = items.iter().filter(|(_, _, shown)| *shown).count();
    let total = items.len();
    let reset = (!main.card_is_first()).then(|| {
        back(
            look,
            "thread-details",
            "Reset thread details to default",
            |app| {
                if let Some(main) = app.main_mut() {
                    main.reset_card();
                }
            },
        )
    });
    let button = row()
        .h(28.0)
        .px(10.0)
        .gap(8.0)
        .radius(7.0)
        .border(1.0, look.line)
        .items_center()
        .role("button")
        .focusable(true)
        .label(format!("Thread details: {on} of {total} on"))
        .hover_fill(look.hover)
        .child(
            text(format!("{on} of {total} on"))
                .font(TINY)
                .color(look.text),
        )
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted));
    let menu = Menu::new("thread-details-menu")
        .label("Thread details")
        .trigger(button)
        .placement(Placement::BottomEnd)
        .open(main.appearance_open() == Some(Open::ThreadDetails))
        .on_toggle(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_appearance_list(Open::ThreadDetails);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_appearance_list();
            }
        });
    let menu = items_menu(menu, main, Main::close_appearance_list).build(&look.kit, layer);
    setting(
        look,
        "Thread details",
        "Choose what the thread details card shows. On the card, right-click for this list or \
         drag an item to move it.",
        reset,
        vec![menu],
    )
}

fn panel_animations(look: &Look, main: &Main) -> El {
    let value = appearance::panel_animation(main.device());
    let (low, high, normal) = PANEL_ANIMATION_RANGE;
    let said = format!("{value} ms");
    let reset = (value != normal).then(|| {
        back(
            look,
            "panel-animations",
            "Reset panel animations to default",
            |app| app.set_look(PANEL_ANIMATION, Value::Null),
        )
    });
    let slider = Slider::new("panel-animation-duration", f32::from(value))
        .range(f32::from(low)..=f32::from(high))
        .step(f32::from(PANEL_ANIMATION_STEP))
        .label("Panel animation duration")
        .hide_label()
        .width(140.0)
        .value_text(said.clone())
        .on_change(|app: &mut App, value: f32, _| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "the slider's range"
            )]
            app.set_look(PANEL_ANIMATION, json!(value.round() as u16));
        })
        .build(&look.kit);
    let said = el().w(48.0).child(text(said).font(TINY).color(look.muted));
    let control = row()
        .gap(12.0)
        .items_center()
        .child(motion_preview::view(look, main))
        .child(said)
        .child(slider);
    setting(
        look,
        "Panel animations",
        "Set how fast panels open and close.",
        reset,
        vec![control],
    )
}

/// A select over the page; `list` says which of the page's lists is open.
fn select(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    (list, key, name): (Open, String, &str),
    (options, current, words): (Vec<SelectOption>, String, Option<String>),
    chosen: impl Fn(&mut App, &str) + Clone + 'static,
) -> El {
    let mut select = Select::options(key, options)
        .label(name)
        .current(Some(current.as_str()))
        .open(main.appearance_open() == Some(list))
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_appearance_list(list);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_appearance_list();
            }
        })
        .on_choose(move |app: &mut App, id, _| {
            if let Some(main) = app.main_mut() {
                main.close_appearance_list();
            }
            chosen(app, id);
        });
    if let Some(words) = words {
        select = select.current_label(Some(words));
    }
    select.build(&look.kit, layer)
}

fn width_name(width: Width) -> &'static str {
    match width {
        Width::Comfortable => "Comfortable",
        Width::Wide => "Wide",
        Width::Full => "Full",
    }
}

fn width(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let current = appearance::chat_width(main.device());
    let options = Width::ALL
        .into_iter()
        .map(|width| {
            let label = if width == Width::Comfortable {
                "Comfortable (default)"
            } else {
                width_name(width)
            };
            SelectOption::new(width.value(), label)
        })
        .collect();
    let reset = (current != Width::Comfortable).then(|| {
        back(look, "chat-width", "Reset chat width to default", |app| {
            app.set_look(CHAT_WIDTH, Value::Null);
        })
    });
    let control = select(
        look,
        main,
        layer,
        (Open::Width, "chat-width".to_owned(), "Chat width"),
        (
            options,
            current.value().to_owned(),
            Some(width_name(current).to_owned()),
        ),
        |app, id| app.set_look(CHAT_WIDTH, id.into()),
    );
    setting(
        look,
        "Chat width",
        "Set how wide messages and the composer can grow on large screens.",
        reset,
        vec![control],
    )
}

fn preview_width(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let current = appearance::html_preview_width(main.device());
    let (value, name) = match current {
        Some(width) => (width.value(), width_name(width)),
        None => ("chat", "Match chat"),
    };
    let options = vec![
        SelectOption::new("chat", "Match chat (default)"),
        SelectOption::new(Width::Wide.value(), width_name(Width::Wide)),
        SelectOption::new(Width::Full.value(), width_name(Width::Full)),
    ];
    let reset = current.map(|_| {
        back(
            look,
            "html-preview-width",
            "Reset HTML preview width to default",
            |app| {
                app.set_look(HTML_PREVIEW_WIDTH, Value::Null);
            },
        )
    });
    let control = select(
        look,
        main,
        layer,
        (
            Open::PreviewWidth,
            "html-preview-width".to_owned(),
            "HTML preview width",
        ),
        (options, value.to_owned(), Some(name.to_owned())),
        |app, id| app.set_look(HTML_PREVIEW_WIDTH, id.into()),
    );
    setting(
        look,
        "HTML preview width",
        "Let HTML previews in a chat grow wider than its messages, which stay centered.",
        reset,
        vec![control],
    )
}

/// The name of the sans or mono font the app has when none is chosen.
fn default_family(face: Face, device: &Device) -> String {
    let (sans, mono) = crate::FAMILIES;
    let named = |list: &str| match appearance::names(list).into_iter().next() {
        Some(name) if name == "system-ui" => "System default".to_owned(),
        Some(name) if name == "ui-monospace" => "System monospace".to_owned(),
        Some(name) => name,
        None => String::new(),
    };
    match face {
        Face::Interface => named(sans),
        // The message field's is the interface's.
        Face::Prompt => {
            let interface = appearance::family(device, Face::Interface);
            if interface.is_empty() {
                named(sans)
            } else {
                interface
            }
        }
        Face::Code | Face::Terminal => named(mono),
    }
}

/// What the list of a font offers: the app's own, then what is installed.
fn families(face: Face, default: &str) -> Vec<SelectOption> {
    let mono = matches!(face, Face::Code | Face::Terminal);
    let mut names: Vec<&str> = rune::text::installed_families()
        .iter()
        .filter(|family| !mono || family.monospace())
        .map(rune::text::InstalledFamily::name)
        .collect();
    names.sort_unstable_by_key(|name| name.to_lowercase());
    names.dedup();
    let mut options = vec![SelectOption::new(DEFAULT, default.to_owned())];
    options.extend(
        names
            .into_iter()
            .map(|name| SelectOption::new(name.to_owned(), name.to_owned())),
    );
    options
}

/// The entry of a font's list that chooses none.
const DEFAULT: &str = "\u{1}default";

struct Words {
    id: &'static str,
    title: &'static str,
    about: &'static str,
    reset: &'static str,
    family: &'static str,
    size: &'static str,
}

fn words(face: Face, apart: bool) -> Words {
    match face {
        Face::Interface => Words {
            id: "interface-font",
            title: "Interface font",
            about: "Everything outside code blocks and the terminal.",
            reset: "Reset interface font to default",
            family: "Interface font family",
            size: "Interface font size",
        },
        Face::Prompt => Words {
            id: "prompt-font",
            title: "Prompt font",
            about: "Only the box you write prompts in. Mono works well here.",
            reset: "Reset prompt font to default",
            family: "Prompt font family",
            size: "Prompt font size",
        },
        Face::Code if apart => Words {
            id: "code-font",
            title: "Code font",
            about: "Code blocks, diffs, and file previews.",
            reset: "Reset code font to default",
            family: "Code font family",
            size: "Code font size",
        },
        Face::Code => Words {
            id: "code-font",
            title: "Monospace font",
            about: "Code blocks, diffs, file previews, and the terminal.",
            reset: "Reset monospace font to default",
            family: "Monospace font family",
            size: "Code font size",
        },
        Face::Terminal => Words {
            id: "terminal-font",
            title: "Terminal font",
            about: "Terminal output, independent from code blocks and diffs.",
            reset: "Reset terminal font to default",
            family: "Terminal font family",
            size: "Terminal font size",
        },
    }
}

/// A choice of a font that only counts with fonts of their own turns them on.
fn choose(app: &mut App, face: Face, chosen: Vec<(&'static str, Value)>) {
    let apart = matches!(face, Face::Prompt | Face::Terminal).then(|| (SEPARATE, true.into()));
    app.set_looks(chosen.into_iter().chain(apart));
}

fn font(look: &Look, main: &Main, layer: &mut Vec<El>, face: Face, apart: bool) -> El {
    let words = words(face, apart);
    let device = main.device();
    let family = appearance::family(device, face);
    let size = appearance::size(device, face);
    let (low, high, normal) = face.sizes();
    let default = default_family(face, device);
    let reset = (!family.is_empty() || size != normal).then(|| {
        back(look, words.id, words.reset, move |app| {
            app.set_looks([
                (face.family_key(), Value::Null),
                (face.size_key(), Value::Null),
            ]);
        })
    });
    // The installed fonts are asked for only when their list is open.
    let list = Open::Family(face);
    let current = if family.is_empty() {
        DEFAULT.to_owned()
    } else {
        family.clone()
    };
    let options = if main.appearance_open() == Some(list) {
        families(face, &default)
    } else {
        vec![SelectOption::new(current.clone(), family.clone())]
    };
    let shown = if family.is_empty() { default } else { family };
    let family = select(
        look,
        main,
        layer,
        (list, format!("family-{}", words.id), words.family),
        (options, current, Some(shown)),
        move |app, id| {
            let name = if id == DEFAULT { "" } else { id };
            choose(app, face, vec![(face.family_key(), name.into())]);
        },
    );
    let sizes = (low..=high)
        .map(|size| SelectOption::new(size.to_string(), format!("{size} px")))
        .collect();
    let size = select(
        look,
        main,
        layer,
        (Open::Size(face), format!("size-{}", words.id), words.size),
        (sizes, size.to_string(), None),
        move |app, id| {
            if let Ok(size) = id.parse::<u8>() {
                choose(app, face, vec![(face.size_key(), size.into())]);
            }
        },
    );
    let controls = col().gap(6.0).items_end().child(family).child(size);
    let row = setting(look, words.title, words.about, reset, vec![controls]);
    marked(look, main, words.id, row)
}

fn word_wrap(look: &Look, app: &App) -> El {
    let on = app.word_wrap();
    let reset = (!on).then(|| {
        back(look, "word-wrap", "Reset word wrapping to default", |app| {
            app.set_word_wrap(true);
        })
    });
    let switch = switch(look, on)
        .key("word-wrap")
        .focusable(true)
        .label("Wrap code, diffs, and file previews by default")
        .on_press(move |app: &mut App| app.set_word_wrap(!on));
    setting(
        look,
        "Word wrap",
        "Wrap long lines in code blocks, diffs, and file previews by default.",
        reset,
        vec![switch],
    )
}

fn advanced(look: &Look, unfolded: bool) -> El {
    let sign = icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted);
    let sign = if unfolded { sign.rotate(180.0) } else { sign };
    row()
        .key("typography-advanced")
        .role("button")
        .focusable(true)
        .label("Advanced")
        .checked(unfolded)
        .px(16.0)
        .py(10.0)
        .gap(6.0)
        .items_center()
        .child(text("Advanced").font(SMALL_MEDIUM).color(look.muted))
        .child(sign)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.unfold_typography();
            }
        })
}

fn hide_window_controls(look: &Look, device: &Device) -> El {
    let on = device.on(HIDE_WINDOW_CONTROLS);
    let switch = switch(look, on)
        .key("set-hide-window-controls")
        .focusable(true)
        .label("Hide window controls when the sidebar is collapsed")
        .on_press(move |app: &mut App| app.set_look(HIDE_WINDOW_CONTROLS, (!on).into()));
    setting(
        look,
        "Hide window controls when the sidebar is collapsed",
        "They come back when you expand the sidebar.",
        None,
        vec![switch],
    )
}

fn shared_width(look: &Look, device: &Device) -> El {
    let on = device.on(SHARED_WIDTH);
    let reset = on.then(|| {
        back(
            look,
            "shared-panel-width",
            "Reset shared panel width to default",
            |app| app.set_look(SHARED_WIDTH, Value::Null),
        )
    });
    let switch = switch(look, on)
        .key("set-shared-panel-width")
        .focusable(true)
        .label("Use the same right panel width in every thread")
        .on_press(move |app: &mut App| app.set_look(SHARED_WIDTH, (!on).into()));
    setting(
        look,
        "Shared panel width",
        "Use one right panel width in every thread. When off, each thread keeps its own width.",
        reset,
        vec![switch],
    )
}

fn font_smoothing(look: &Look, device: &Device) -> El {
    let on = appearance::font_smoothing(device);
    let reset = (!on).then(|| {
        back(
            look,
            "font-smoothing",
            "Reset font smoothing to default",
            |app| app.set_look(FONT_SMOOTHING, Value::Null),
        )
    });
    let switch = switch(look, on)
        .key("set-font-smoothing")
        .focusable(true)
        .label("Font smoothing")
        .on_press(move |app: &mut App| app.set_look(FONT_SMOOTHING, (!on).into()));
    setting(
        look,
        "Font smoothing",
        "Use thinner grayscale text smoothing instead of the macOS default.",
        reset,
        vec![switch],
    )
}

fn separate_fonts(look: &Look, device: &Device) -> El {
    let on = appearance::separate(device);
    let switch = switch(look, on)
        .key("set-separate-fonts")
        .focusable(true)
        .label("Separate fonts")
        .on_press(move |app: &mut App| app.set_look(SEPARATE, (!on).into()));
    setting(
        look,
        "Separate fonts",
        "Set the prompt, code, and terminal fonts separately instead of one monospace font.",
        None,
        vec![switch],
    )
}
