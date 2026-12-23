//! The icon of another site beside a link, for a picture. The file comes the way the service's
//! would; nothing is asked of the internet.

use std::sync::Arc;

use talia_native_client::attached::File;
use talia_native_client::{Action, Event};

use crate::app::{App, Server};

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
