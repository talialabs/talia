//! The icons of other sites beside links and the icons of the registry's agents, for pictures. The
//! files come the way the service's and the registry's would; nothing is asked of the internet.

use std::sync::Arc;

use rune::Color;
use serde_json::json;
use talia_native_client::attached::{File, Source};
use talia_native_client::{Action, Event};

use crate::app::model_picker::Whose;
use crate::app::{App, Server};
use crate::field::Menu;
use crate::{model_picker_scenes, providers_scenes, scenes};

const BUOY: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32">
<path d="M16 3 29 29H3z" fill="#dc2626"/><rect x="9" y="18" width="14" height="4" fill="#fff"/></svg>"##;

/// Links to several hosts, one of them a public site that has an icon.
pub(crate) fn sites(app: &mut App, dark: bool) {
    crate::links_scenes::forges(app, dark);
    app.ask_site_icons_of("http://127.0.0.1:9/icons");
    let _ = app.site_icon("https://example.com/tides");
    let now = app.time();
    app.icons_tick(now);
    let Some(main) = app.main_mut() else { return };
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked = actions.iter().rev().find_map(|action| match action {
        Action::Fetch { number, decode, .. } => Some((*number, *decode)),
        _ => None,
    });
    if let Some((number, decode)) = asked {
        let file = Ok(File {
            bytes: Arc::from(BUOY),
            decoded: decode(BUOY),
        });
        main.heard(Event::Fetched { number, file });
    }
}

/// Marks as the registry's icons are: 16 points square, in the colour of the text around them.
const SPARK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
<path d="M8 1 10 6 15 8 10 10 8 15 6 10 1 8 6 6z" fill="currentColor"/></svg>"##;
const RING: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none">
<circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="2"/></svg>"##;

/// Wants the icons of these agents, as drawing them would, and hands each file over.
fn hand_over(app: &mut App, icons: &[(&str, &[u8])]) {
    let address =
        |id: &str| format!("https://cdn.agentclientprotocol.com/registry/v1/latest/{id}.svg");
    for (id, _) in icons {
        let _ = app.icons.agent(&address(id), Color::srgb(0));
    }
    let now = app.time();
    app.icons_tick(now);
    let Some(main) = app.main_mut() else { return };
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked: Vec<_> = actions
        .iter()
        .filter_map(|action| match action {
            Action::Fetch {
                number,
                source: Source::AgentIcon(asked),
                decode,
            } => Some((*number, asked.clone(), *decode)),
            _ => None,
        })
        .collect();
    for (number, asked, decode) in asked {
        let Some((_, bytes)) = icons.iter().find(|(id, _)| address(id) == asked) else {
            continue;
        };
        let file = Ok(File {
            bytes: Arc::from(*bytes),
            decoded: decode(bytes),
        });
        main.heard(Event::Fetched { number, file });
    }
}

/// The registry's list, where one agent has no icon.
pub(crate) fn listed(app: &mut App, dark: bool) {
    providers_scenes::registry(app, dark, false);
    hand_over(app, &[("goose", SPARK), ("auggie", RING)]);
}

/// The card of an agent of the registry.
pub(crate) fn card(app: &mut App, dark: bool) {
    providers_scenes::agent(app, dark, false);
    hand_over(app, &[("devin", SPARK)]);
}

/// A thread's list of models, at the tab of an agent of the registry.
pub(crate) fn models(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let mut config = model_picker_scenes::config();
    if let Some(providers) = config["providers"].as_array_mut() {
        providers.push(json!({"instanceId": "goose", "driver": "acpRegistry",
            "displayName": "Goose", "enabled": true, "status": "ready",
            "models": [{"slug": "auto", "name": "Auto"}]}));
    }
    config["settings"]["providerInstances"] = json!({"goose": {"driver": "acpRegistry",
        "displayName": "Goose", "config": {"agentId": "goose"}}});
    let Some(main) = app.main_mut() else { return };
    main.set_config(&config);
    main.open_menu(Menu::Model);
    main.show_model_tab(Whose::Message, Some("goose".to_owned()));
    hand_over(app, &[("goose", SPARK)]);
}
