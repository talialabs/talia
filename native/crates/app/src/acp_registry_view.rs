//! The ACP Registry in the wizard that adds a provider: the search with its list, and the card of
//! the picked agent. Words and order are those of the web app's `AcpRegistrySearchStep` and
//! `AddProviderInstanceDialog`.

use rune::{El, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::acp_registry::{Agent, icon_url};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::sign_in_view::button;
use crate::{agent_sign, icons};

/// So much of what is typed into the search is seen at least.
const SEARCH: f32 = 200.0;

fn search_field(app: &mut App) -> &mut TextEdit {
    app.field(Main::registry_search_mut)
}

/// The agent's own icon, else the general sign.
fn sign(look: &Look, agent: &Agent) -> El {
    let address = icon_url(agent.icon.as_deref(), Some(&agent.id));
    let own = agent_sign::at(look, address.as_deref(), 16.0, look.muted);
    let sign = own.unwrap_or_else(|| icon(&icons::AGENT, 16.0).color(look.muted));
    el().size(20.0, 20.0).center().child(sign)
}

/// A button that opens a page.
fn link(look: &Look, key: String, words: &str, label: String, url: &str) -> El {
    let url = url.to_owned();
    Button::new(words)
        .variant(Variant::Ghost)
        .size(Size::Compact)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if tx.open_url(&url).is_err()
                && let Some(main) = app.main_mut()
            {
                main.notify(Notice::error("Unable to open link").text(url.clone()));
            }
        })
        .key(key)
        .label(label)
}

fn agent_row(look: &Look, main: &Main, agent: &Agent, preparing: Option<&str>) -> El {
    let name = &agent.name;
    let added = main.registry_added(&agent.id);
    let (words, label) = if added {
        ("Added", format!("Already added {name}"))
    } else if preparing != Some(agent.id.as_str()) {
        ("Add", format!("Add {name}"))
    } else if agent.distribution == "binary" {
        ("Downloading", format!("Downloading {name}"))
    } else {
        ("Preparing", format!("Preparing {name}"))
    };
    let mut about = col().min_w(0.0).grow(1.0).gap(2.0).child(
        text(name.clone())
            .font(SMALL_MEDIUM)
            .color(look.text)
            .truncate(),
    );
    if !agent.description.is_empty() {
        let words = text(agent.description.clone());
        about = about.child(words.font(TINY).color(look.muted).truncate());
    }
    let picked = agent.clone();
    let add = Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .disabled(added || preparing.is_some())
        .busy(!added && preparing == Some(agent.id.as_str()))
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_agent(&picked);
            }
        })
        .key(format!("registry-add-{}", agent.id))
        .label(label);
    let id = &agent.id;
    row()
        .key(format!("registry-agent-{id}"))
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .items_center()
        .child(sign(look, agent))
        .child(about)
        .children(agent.about().map(|url| {
            let label = format!("About {name}");
            link(look, format!("registry-about-{id}"), "About", label, url)
        }))
        .child(add)
}

/// The line above the registry, between the drivers and it.
pub(crate) fn divider(look: &Look) -> El {
    let rule = || el().h(1.0).grow(1.0).fill(look.line);
    let words = text("Or choose from ACP Registry");
    row()
        .key("registry-divider")
        .gap(10.0)
        .items_center()
        .child(rule())
        .child(words.font(TINY).color(look.muted))
        .child(rule())
}

/// "Or choose from ACP Registry", under the other drivers.
pub(crate) fn search(look: &Look, main: &Main) -> Vec<El> {
    let Some(adding) = main.adding_provider() else {
        return Vec::new();
    };
    if !main.registry_allowed() {
        return Vec::new();
    }
    let registry = &adding.registry;
    let field = TextInput::new(&registry.search)
        .label("Search ACP Registry")
        .placeholder("Search agents…")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(search_field)
        .on_input_selection(|app: &mut App, tx: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut()
                && let Some(due) = main.registry_typed(now)
            {
                tx.wake_at_unix_key(crate::app::acp_registry::WAKE, due);
            }
        })
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.submit_registry_search();
            }
        })
        .build(&look.kit)
        .key("registry-search")
        .radius(values::CONTROL);
    let preparing = registry.preparing.is_some();
    let typed = |key, label, local| {
        button(
            look,
            key,
            label,
            Variant::Secondary,
            preparing,
            move |main| main.configure_agent(local),
        )
    };
    let line = row()
        .key("registry-search-row")
        .gap(8.0)
        .items_center()
        // In a narrow window the buttons go under the field, both together.
        .flex_wrap()
        .child(col().grow(1.0).min_w(SEARCH).child(field))
        .child(
            row()
                .key("registry-typed")
                .gap(8.0)
                .child(typed("registry-manual", "Enter manually", false))
                .child(typed("registry-local", "Local ACP command", true)),
        );
    let mut rows = vec![divider(look), line];
    let wrong = registry.prepare_error.as_ref();
    if let Some(words) = wrong.or(registry.search_error.as_ref()) {
        let words = text(words.clone()).font(SMALL).color(look.failed).wrap();
        rows.push(words.key("registry-error").role("alert"));
    }
    // "Next" was pressed with nothing picked: also said here, not only over what is typed in.
    if let Some(words) = adding.selection_error().filter(|_| adding.attempted) {
        let words = text(words).font(TINY).color(look.failed).wrap();
        rows.push(words.key("add-agent-error").role("alert"));
    }
    match &registry.agents {
        None if registry.searching => {
            let words = text("Searching the registry...");
            rows.push(
                words
                    .font(SMALL)
                    .color(look.muted)
                    .key("registry-searching"),
            );
        }
        None => {}
        Some(agents) if agents.is_empty() => rows.push(
            col()
                .key("registry-none")
                .gap(2.0)
                .py(20.0)
                .items_center()
                .child(
                    text("No compatible agents found")
                        .font(SMALL_MEDIUM)
                        .color(look.text),
                )
                .child(text("Try a broader search.").font(TINY).color(look.muted)),
        ),
        Some(agents) => {
            let preparing = registry.preparing.as_deref();
            let list = col()
                .key("registry-list")
                .max_h(208.0)
                .radius(values::ROW_CARD)
                .border(1.0, look.line)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .children(
                    agents
                        .iter()
                        .map(|agent| agent_row(look, main, agent, preparing)),
                );
            rows.push(list);
        }
    }
    rows
}

/// The card of the picked agent, over the fields of its instance.
pub(crate) fn picked(look: &Look, main: &Main) -> Option<El> {
    let adding = main.adding_provider()?;
    if !adding.of_registry() {
        return None;
    }
    let agent = adding.registry.picked.as_ref()?;
    let (name, id) = (&agent.name, &agent.id);
    let about = col()
        .min_w(0.0)
        .grow(1.0)
        .gap(2.0)
        .child(
            text(name.clone())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate(),
        )
        .child(
            text(format!("v{}", agent.version))
                .font(TINY)
                .color(look.muted),
        );
    let docs = agent.website.as_deref().map(|url| {
        let label = format!("Open documentation for {name} ({id})");
        link(look, "registry-docs".to_owned(), "Docs", label, url)
    });
    let source = agent.repository.as_deref().map(|url| {
        let label = format!("Open source for {name} ({id})");
        link(look, "registry-source".to_owned(), "Source", label, url)
    });
    Some(
        row()
            .key("registry-picked")
            .px(14.0)
            .py(10.0)
            .gap(8.0)
            .items_center()
            .radius(values::ROW_CARD)
            .border(1.0, look.line)
            .child(sign(look, agent))
            .child(about)
            .children(docs)
            .children(source),
    )
}
